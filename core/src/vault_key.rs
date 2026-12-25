use crate::model::{self, Vault};
use crate::secure;
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use parking_lot::Mutex;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type Key = [u8; 32];

pub const MIN_PASSWORD: usize = 8;
const FORMAT: &str = "burrow-key-v1";
const START: &str = "{\"format\":\"burrow-key-v1\"";
const WRAP: &str = "burrow-key-wrap-v1";
pub const MEMORY: u32 = 64 * 1024;
pub const ROUNDS: u32 = 3;
const PLAIN_COPY: &str = "vault.before-encryption.json";

static CURRENT: Mutex<Option<(String, Key)>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum Guard {
    Keychain,
    Password { salt: String, nonce: String, wrapped: String, memory: u32, rounds: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyFile {
    pub id: String,
    pub check: String,
    #[serde(flatten)]
    pub guard: Guard,
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    format: String,
    hosts: String,
    nonce: String,
    data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<KeyFile>,
}

pub trait Store: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<Key>>;
    fn set(&self, id: &str, key: &Key) -> Result<()>;
    fn remove(&self, id: &str) -> Result<()>;
}

#[derive(Debug)]
pub struct Locked(pub String);

impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Locked {}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Open(Vec<(String, bool)>),
    AskPassword,
    ChoosePassword(String),
    Lost(String),
}

pub fn is_sealed(text: &str) -> bool {
    text.starts_with(START)
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut out);
    out
}

fn encrypt(key: &Key, label: &str, data: &[u8]) -> Result<(String, String)> {
    let nonce: [u8; 24] = random();
    let ct = XChaCha20Poly1305::new(key.into()).encrypt(XNonce::from_slice(&nonce), Payload { msg: data, aad: label.as_bytes() }).map_err(|_| anyhow!("encryption failed"))?;
    Ok((B64.encode(nonce), B64.encode(ct)))
}

fn decrypt(key: &Key, label: &str, nonce: &str, data: &str) -> Result<Vec<u8>> {
    let nonce = B64.decode(nonce)?;
    if nonce.len() != 24 {
        bail!("the encrypted data is damaged");
    }
    XChaCha20Poly1305::new(key.into()).decrypt(XNonce::from_slice(&nonce), Payload { msg: &B64.decode(data)?, aad: label.as_bytes() }).map_err(|_| anyhow!("the encrypted data does not match the key, or it is damaged"))
}

pub fn seal_with(key: &Key, text: &str, header: Option<&KeyFile>) -> Result<String> {
    let (nonce, data) = encrypt(key, FORMAT, text.as_bytes())?;
    Ok(serde_json::to_string(&Sealed { format: FORMAT.into(), hosts: "encrypted".into(), nonce, data, key: header.cloned() })?)
}

pub fn open_with(key: &Key, text: &str) -> Result<String> {
    let s: Sealed = serde_json::from_str(text).context("the encrypted data is damaged")?;
    Ok(String::from_utf8(decrypt(key, FORMAT, &s.nonce, &s.data)?)?)
}

fn check_of(key: &Key) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"burrow-key-check");
    h.update(key);
    B64.encode(&h.finalize()[..9])
}

pub fn stretch(password: &str, salt: &[u8], memory: u32, rounds: u32) -> Result<Key> {
    if !(MEMORY / 4..=MEMORY * 4).contains(&memory) || !(1..=ROUNDS * 4).contains(&rounds) {
        bail!("the file is damaged, or it comes from a newer Burrow");
    }
    let params = argon2::Params::new(memory, rounds, 1, Some(32)).map_err(|e| anyhow!("{e}"))?;
    let mut out = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).hash_password_into(password.as_bytes(), salt, &mut out).map_err(|e| anyhow!("{e}"))?;
    Ok(out)
}

fn wrap(id: &str, key: &Key, password: &str) -> Result<KeyFile> {
    if password.chars().count() < MIN_PASSWORD {
        bail!("Use at least {MIN_PASSWORD} characters");
    }
    let salt: [u8; 16] = random();
    let (nonce, wrapped) = encrypt(&stretch(password, &salt, MEMORY, ROUNDS)?, WRAP, key)?;
    Ok(KeyFile { id: id.into(), check: check_of(key), guard: Guard::Password { salt: B64.encode(salt), nonce, wrapped, memory: MEMORY, rounds: ROUNDS } })
}

fn unwrap(file: &KeyFile, password: &str) -> Result<Key> {
    let Guard::Password { salt, nonce, wrapped, memory, rounds } = &file.guard else { bail!("this vault has no master password") };
    let plain = decrypt(&stretch(password, &B64.decode(salt)?, *memory, *rounds)?, WRAP, nonce, wrapped).map_err(|_| anyhow!("Wrong password"))?;
    plain.try_into().map_err(|_| anyhow!("the key file is damaged"))
}

fn key_path(dir: &Path) -> PathBuf {
    dir.join("key.json")
}

fn vault_file(dir: &Path) -> PathBuf {
    dir.join("vault.json")
}

fn replace(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", model::new_id()));
    let done = secure::write_private(&tmp, data).and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.with_context(|| format!("saving {}", path.display()))
}

fn save_key_file(dir: &Path, file: &KeyFile) -> Result<()> {
    replace(&key_path(dir), serde_json::to_string_pretty(file)?.as_bytes())
}

fn read_key_file(dir: &Path) -> Result<Option<KeyFile>> {
    match std::fs::read_to_string(key_path(dir)) {
        Ok(t) => serde_json::from_str(&t).map(Some).context("key.json is damaged"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow::Error::from(e).context("key.json could not be read")),
    }
}

fn key_file_in_vault(dir: &Path) -> Option<KeyFile> {
    let text = std::fs::read_to_string(vault_file(dir)).ok().filter(|t| is_sealed(t))?;
    serde_json::from_str::<Sealed>(&text).ok()?.key
}

fn find_key_file(dir: &Path) -> Result<Option<KeyFile>> {
    match read_key_file(dir) {
        Ok(Some(f)) => Ok(Some(f)),
        other => match key_file_in_vault(dir) {
            Some(f) => {
                save_key_file(dir, &f)?;
                Ok(Some(f))
            }
            None if std::fs::read_to_string(vault_file(dir)).is_ok_and(|t| is_sealed(&t)) => bail!("vault.json is encrypted, but the file with its key (key.json) is missing"),
            None => other,
        },
    }
}

fn from_store(store: &dyn Store, file: &KeyFile) -> Result<Key> {
    match store.get(&file.id) {
        Ok(Some(k)) if check_of(&k) == file.check => Ok(k),
        Ok(Some(_)) => Err(anyhow!("The key in {STORE_NAME} does not fit your saved data.")),
        Ok(None) => Err(anyhow!("The key that opens your saved data is missing from {STORE_NAME}. This happens when the data folder comes from another computer, or when {STORE_NAME} was reset.")),
        Err(e) => Err(anyhow!("Burrow did not get the key from {STORE_NAME}: {e}")),
    }
}

fn remember(file: &KeyFile, key: Key) {
    *CURRENT.lock() = Some((file.id.clone(), key));
}

pub fn prepare(dir: &Path, store: &dyn Store) -> Result<Step> {
    let _guard = setup_lock(dir)?;
    let file = match find_key_file(dir) {
        Ok(f) => f,
        Err(e) => return Ok(Step::Lost(format!("{e:#}"))),
    };
    match file {
        Some(f) if f.guard == Guard::Keychain => match from_store(store, &f) {
            Ok(key) => {
                remember(&f, key);
                Ok(Step::Open(finish(dir, &f, &key, true)))
            }
            Err(e) => Ok(Step::Lost(e.to_string())),
        },
        Some(_) => Ok(Step::AskPassword),
        None => {
            let key: Key = random();
            let f = KeyFile { id: model::new_id(), check: check_of(&key), guard: Guard::Keychain };
            if let Err(e) = store.set(&f.id, &key).and_then(|_| from_store(store, &f)) {
                return Ok(Step::ChoosePassword(e.to_string()));
            }
            save_key_file(dir, &f)?;
            remember(&f, key);
            Ok(Step::Open(finish(dir, &f, &key, false)))
        }
    }
}

pub fn choose_password(dir: &Path, password: &str) -> Result<Step> {
    let _guard = setup_lock(dir)?;
    if find_key_file(dir)?.is_some() {
        bail!("Another Burrow window has just set this up. Close this one and open it again.");
    }
    let key: Key = random();
    let f = wrap(&model::new_id(), &key, password)?;
    save_key_file(dir, &f)?;
    remember(&f, key);
    Ok(Step::Open(finish(dir, &f, &key, false)))
}

pub fn unlock(dir: &Path, password: &str) -> Result<Step> {
    let _guard = setup_lock(dir)?;
    let f = find_key_file(dir)?.ok_or_else(|| anyhow!("key.json is missing"))?;
    let key = unwrap(&f, password)?;
    remember(&f, key);
    Ok(Step::Open(finish(dir, &f, &key, true)))
}

pub fn change_password(dir: &Path, old: &str, new: &str) -> Result<()> {
    let _guard = setup_lock(dir)?;
    let f = find_key_file(dir)?.ok_or_else(|| anyhow!("key.json is missing"))?;
    let key = unwrap(&f, old)?;
    let next = wrap(&f.id, &key, new)?;
    save_key_file(dir, &next)?;
    rewrite_vault(dir, |text| seal_with(&key, &open_with(&key, &text)?, Some(&next)))
}

fn rewrite_vault(dir: &Path, text: impl FnOnce(String) -> Result<String>) -> Result<()> {
    let _lock = model::lock_vault_in(dir);
    let path = vault_file(dir);
    if path.exists() {
        let sealed = text(std::fs::read_to_string(&path)?)?;
        replace(&path, sealed.as_bytes())?;
    }
    Ok(())
}

pub fn needs_password(dir: &Path) -> Result<Step> {
    let _guard = setup_lock(dir)?;
    Ok(match find_key_file(dir) {
        Ok(None) => Step::Open(vec![]),
        Ok(Some(KeyFile { guard: Guard::Password { .. }, .. })) => Step::AskPassword,
        Ok(Some(_)) => Step::Lost("This data was encrypted by Burrow on macOS or Linux. Use a .burrow export to move it here.".into()),
        Err(e) => Step::Lost(format!("{e:#}")),
    })
}

pub fn check_password(dir: &Path, password: &str) -> Result<()> {
    let f = read_key_file(dir)?.ok_or_else(|| anyhow!("key.json is missing"))?;
    unwrap(&f, password).map(|_| ())
}

pub fn add_password(dir: &Path, store: &dyn Store, password: &str) -> Result<()> {
    let _guard = setup_lock(dir)?;
    let old = find_key_file(dir)?;
    let key = match &old {
        Some(KeyFile { guard: Guard::Password { .. }, .. }) => bail!("A master password is already set"),
        Some(f) => from_store(store, f)?,
        None => random(),
    };
    let f = wrap(&old.as_ref().map_or_else(model::new_id, |f| f.id.clone()), &key, password)?;
    if unwrap(&f, password)? != key {
        bail!("the new key file could not be checked");
    }
    save_key_file(dir, &f)?;
    remember(&f, key);
    forget_mode();
    match &old {
        Some(_) => {
            rewrite_vault(dir, |text| seal_with(&key, &open_with(&key, &text)?, Some(&f)))?;
            store.remove(&f.id).map_err(|e| anyhow!("The password is set, but the old key could not be removed from {STORE_NAME}: {e}"))?;
        }
        None => {
            if let Err(e) = encrypt_vault(dir, &f, &key) {
                std::fs::remove_file(key_path(dir))?;
                *CURRENT.lock() = None;
                forget_mode();
                return Err(e);
            }
            let _ = std::fs::remove_file(dir.join(PLAIN_COPY));
            for p in other_files(dir) {
                let _ = encrypt_file(&p, &key);
            }
        }
    }
    Ok(())
}

pub fn remove_password(dir: &Path, store: Option<&dyn Store>, password: &str) -> Result<()> {
    let _guard = setup_lock(dir)?;
    let f = find_key_file(dir)?.ok_or_else(|| anyhow!("key.json is missing"))?;
    let key = unwrap(&f, password)?;
    if let Some(store) = store {
        let next = KeyFile { guard: Guard::Keychain, ..f };
        store.set(&next.id, &key).and_then(|_| from_store(store, &next))?;
        save_key_file(dir, &next)?;
        forget_mode();
        return rewrite_vault(dir, |text| seal_with(&key, &open_with(&key, &text)?, Some(&next)));
    }
    let plain_again = |p: &Path| -> Result<()> {
        let text = std::fs::read_to_string(p)?;
        if is_sealed(&text) {
            replace(p, secure::by_system(&open_with(&key, &text)?)?.as_bytes())?;
        }
        Ok(())
    };
    for p in other_files(dir) {
        plain_again(&p)?;
    }
    rewrite_vault(dir, |text| if is_sealed(&text) { secure::by_system(&open_with(&key, &text)?) } else { Ok(text) })?;
    std::fs::remove_file(key_path(dir))?;
    forget_mode();
    for p in other_files(dir) {
        plain_again(&p)?;
    }
    Ok(())
}

pub fn set_aside(dir: &Path) -> Result<()> {
    let _guard = setup_lock(dir)?;
    let _lock = model::lock_vault_in(dir);
    let stamp = crate::clock::text("%Y%m%d-%H%M%S");
    for name in ["vault", "key"] {
        let from = dir.join(format!("{name}.json"));
        if from.exists() {
            std::fs::rename(&from, dir.join(format!("{name}.locked-{stamp}.json")))?;
        }
    }
    *CURRENT.lock() = None;
    forget_mode();
    Ok(())
}

fn setup_lock(dir: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let f = secure::private_options().create(true).truncate(false).write(true).open(dir.join("key.lock"))?;
    f.lock()?;
    Ok(f)
}

fn finish(dir: &Path, file: &KeyFile, key: &Key, proven: bool) -> Vec<(String, bool)> {
    let mut notes = vec![];
    match encrypt_vault(dir, file, key) {
        Ok(true) => notes.push(("Your saved servers, passwords and keys are now encrypted on this computer.".to_string(), true)),
        Ok(false) if proven => {
            let vault_opens = std::fs::read_to_string(vault_file(dir)).ok().filter(|t| is_sealed(t)).and_then(|t| open_with(key, &t).ok()).is_some_and(|t| serde_json::from_str::<Vault>(&t).is_ok());
            if vault_opens {
                let _ = std::fs::remove_file(dir.join(PLAIN_COPY));
            }
        }
        Ok(false) => {}
        Err(e) => notes.push((format!("Your saved data could not be encrypted, so it stays as it was: {e:#}"), false)),
    }
    for p in other_files(dir) {
        let _ = encrypt_file(&p, key);
    }
    notes
}

fn encrypt_vault(dir: &Path, file: &KeyFile, key: &Key) -> Result<bool> {
    let _lock = model::lock_vault_in(dir);
    let path = vault_file(dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if is_sealed(&text) {
        return Ok(false);
    }
    let raw = text;
    let text = secure::open(&raw)?;
    serde_json::from_str::<Vault>(&text).context("vault.json is damaged")?;
    let sealed = seal_with(key, &text, Some(file))?;
    if open_with(key, &sealed)? != text {
        bail!("the encrypted copy does not match");
    }
    replace(&dir.join(PLAIN_COPY), raw.as_bytes())?;
    replace(&path, sealed.as_bytes())?;
    if std::fs::read_to_string(&path).ok().and_then(|t| open_with(key, &t).ok()).as_deref() != Some(text.as_str()) {
        replace(&path, raw.as_bytes())?;
        bail!("the encrypted file could not be read back");
    }
    Ok(true)
}

fn other_files(dir: &Path) -> Vec<PathBuf> {
    let files = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut out: Vec<PathBuf> = files(dir.to_path_buf()).filter(|p| name(p) == "commands.dat" || name(p) == "tabs.dat" || name(p).starts_with("vault.damaged")).collect();
    out.extend(files(dir.join("vault-copies")));
    out.extend(files(dir.join("inventory")));
    for p in files(dir.join("changes")) {
        if p.is_dir() {
            out.extend(files(p));
        } else if name(&p).ends_with(".json") && !name(&p).ends_with(".state.json") {
            out.push(p);
        }
    }
    out.retain(|p| p.is_file());
    out
}

fn encrypt_file(path: &Path, key: &Key) -> Result<()> {
    use std::io::Read;
    let mut head = vec![];
    std::fs::File::open(path)?.take(START.len() as u64).read_to_end(&mut head)?;
    if head == START.as_bytes() {
        return Ok(());
    }
    let before = std::fs::metadata(path)?.modified()?;
    let text = secure::open(&std::fs::read_to_string(path)?)?;
    let sealed = seal_with(key, &text, None)?;
    if std::fs::metadata(path)?.modified()? != before {
        return Ok(());
    }
    replace(path, sealed.as_bytes())
}

fn current(dir: &Path) -> Result<Option<(KeyFile, Key)>> {
    let Some(file) = read_key_file(dir)? else { return Ok(None) };
    if let Some((_, key)) = CURRENT.lock().as_ref().filter(|(id, _)| *id == file.id) {
        return Ok(Some((file, *key)));
    }
    let key = match file.guard {
        Guard::Keychain => from_store(system_store().as_ref(), &file).map_err(|e| Locked(e.to_string()))?,
        Guard::Password { .. } => return Err(Locked("Burrow is locked. Open the Burrow window and type your master password first.".into()).into()),
    };
    remember(&file, key);
    Ok(Some((file, key)))
}

static MODE: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);

fn forget_mode() {
    *MODE.lock() = None;
}

pub fn has_master_password() -> bool {
    let mut mode = MODE.lock();
    if let Some((_, yes)) = mode.filter(|(at, _)| at.elapsed().as_secs() < 2) {
        return yes;
    }
    let yes = matches!(read_key_file(&model::data_dir()), Ok(Some(KeyFile { guard: Guard::Password { .. }, .. })));
    *mode = Some((std::time::Instant::now(), yes));
    yes
}

pub fn in_use() -> bool {
    !cfg!(windows) || key_path(&model::data_dir()).exists()
}

pub fn seal(text: &str, vault: bool) -> Result<String> {
    match current(&model::data_dir())? {
        Some((file, key)) => seal_with(&key, text, vault.then_some(&file)),
        None if cfg!(windows) => secure::by_system(text),
        None => Ok(text.to_string()),
    }
}

pub fn open(text: &str) -> Result<String> {
    match current(&model::data_dir())? {
        Some((_, key)) => open_with(&key, text),
        None => Err(Locked("The file with the key to your saved data (key.json) is missing. Open the Burrow window to repair it.".into()).into()),
    }
}

#[cfg(target_os = "macos")]
pub const STORE_NAME: &str = "the macOS Keychain";
#[cfg(target_os = "android")]
pub const STORE_NAME: &str = "the Android Keystore";
#[cfg(not(any(target_os = "macos", target_os = "android")))]
pub const STORE_NAME: &str = "your system's password store";

#[cfg(not(target_os = "android"))]
struct System;

#[cfg(not(any(windows, target_os = "android")))]
fn entry(id: &str) -> Result<keyring_core::Entry> {
    use keyring_core::api::CredentialStoreApi;
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(not(target_os = "macos"))]
    let store = zbus_secret_service_keyring_store::Store::new()?;
    Ok(store.build("Burrow", id, None)?)
}

#[cfg(not(any(windows, target_os = "android")))]
impl Store for System {
    fn get(&self, id: &str) -> Result<Option<Key>> {
        let id = id.to_string();
        let ask = std::thread::spawn(move || -> Result<Option<Vec<u8>>> {
            match entry(&id)?.get_secret() {
                Ok(k) => Ok(Some(k)),
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(e) => Err(e.into()),
            }
        });
        let found = ask.join().map_err(|_| anyhow!("it stopped working"))??;
        found.map(|k| k.try_into().map_err(|_| anyhow!("the saved key is damaged"))).transpose()
    }

    fn set(&self, id: &str, key: &Key) -> Result<()> {
        let (id, key) = (id.to_string(), *key);
        std::thread::spawn(move || -> Result<()> { Ok(entry(&id)?.set_secret(&key)?) }).join().map_err(|_| anyhow!("it stopped working"))?
    }

    fn remove(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        std::thread::spawn(move || -> Result<()> { Ok(entry(&id)?.delete_credential()?) }).join().map_err(|_| anyhow!("it stopped working"))?
    }
}

#[cfg(windows)]
impl Store for System {
    fn get(&self, _: &str) -> Result<Option<Key>> {
        bail!("not used on Windows")
    }

    fn set(&self, _: &str, _: &Key) -> Result<()> {
        bail!("not used on Windows")
    }

    fn remove(&self, _: &str) -> Result<()> {
        bail!("not used on Windows")
    }
}

#[cfg(target_os = "android")]
struct Missing;

#[cfg(target_os = "android")]
impl Store for Missing {
    fn get(&self, _: &str) -> Result<Option<Key>> {
        bail!("it is not ready")
    }

    fn set(&self, _: &str, _: &Key) -> Result<()> {
        bail!("it is not ready")
    }

    fn remove(&self, _: &str) -> Result<()> {
        bail!("it is not ready")
    }
}

pub fn system_store() -> Box<dyn Store> {
    if let Some(p) = crate::platform::current() {
        return p.key_store();
    }
    #[cfg(target_os = "android")]
    return Box::new(Missing);
    #[cfg(not(target_os = "android"))]
    Box::new(System)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        keys: Mutex<HashMap<String, Key>>,
        broken: bool,
    }

    impl Store for Fake {
        fn get(&self, id: &str) -> Result<Option<Key>> {
            if self.broken {
                bail!("no such service");
            }
            Ok(self.keys.lock().get(id).copied())
        }

        fn set(&self, id: &str, key: &Key) -> Result<()> {
            if self.broken {
                bail!("no such service");
            }
            self.keys.lock().insert(id.into(), *key);
            Ok(())
        }

        fn remove(&self, id: &str) -> Result<()> {
            self.keys.lock().remove(id);
            Ok(())
        }
    }

    const OLD: &str = include_str!("../../tests/fixtures/0.7.3/vault.json");

    fn old_folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("burrow-key-{name}-{}", model::new_id()));
        std::fs::create_dir_all(d.join("changes/s1")).unwrap();
        std::fs::create_dir_all(d.join("inventory")).unwrap();
        std::fs::write(d.join("vault.json"), OLD).unwrap();
        std::fs::write(d.join("commands.dat"), "[]").unwrap();
        std::fs::write(d.join("inventory/h1.json"), "[1]").unwrap();
        std::fs::write(d.join("changes/s1.json"), "{\"id\":\"s1\"}").unwrap();
        std::fs::write(d.join("changes/s1.state.json"), "{}").unwrap();
        std::fs::write(d.join("changes/s1/blob"), "aGk=").unwrap();
        d
    }

    fn text(d: &Path, name: &str) -> String {
        std::fs::read_to_string(d.join(name)).unwrap()
    }

    #[test]
    fn a_plain_vault_moves_into_the_keychain_and_the_copy_goes_after_the_next_start() {
        let d = old_folder("move");
        let store = Fake::default();
        let Step::Open(notes) = prepare(&d, &store).unwrap() else { panic!() };
        assert!(notes[0].1);
        let key = *store.keys.lock().values().next().unwrap();
        for f in ["vault.json", "commands.dat", "inventory/h1.json", "changes/s1.json", "changes/s1/blob"] {
            assert!(is_sealed(&text(&d, f)), "{f}");
        }
        assert_eq!(text(&d, "changes/s1.state.json"), "{}");
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);
        assert_eq!(open_with(&key, &text(&d, "changes/s1/blob")).unwrap(), "aGk=");
        assert_eq!(text(&d, PLAIN_COPY), OLD);
        assert_eq!(prepare(&d, &store).unwrap(), Step::Open(vec![]));
        assert!(!d.join(PLAIN_COPY).exists());
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn without_a_keychain_a_master_password_protects_the_vault() {
        let d = old_folder("password");
        let store = Fake { broken: true, ..Default::default() };
        assert!(matches!(prepare(&d, &store).unwrap(), Step::ChoosePassword(_)));
        assert_eq!(text(&d, "vault.json"), OLD);
        assert!(choose_password(&d, "short").is_err());
        assert!(!d.join("key.json").exists());
        assert!(matches!(choose_password(&d, "correct horse").unwrap(), Step::Open(_)));
        assert!(is_sealed(&text(&d, "vault.json")));
        assert_eq!(prepare(&d, &store).unwrap(), Step::AskPassword);
        assert_eq!(unlock(&d, "wrong horse").unwrap_err().to_string(), "Wrong password");
        assert!(d.join(PLAIN_COPY).exists());
        assert_eq!(unlock(&d, "correct horse").unwrap(), Step::Open(vec![]));
        assert!(!d.join(PLAIN_COPY).exists());

        assert!(change_password(&d, "wrong horse", "battery staple").is_err());
        change_password(&d, "correct horse", "battery staple").unwrap();
        assert!(unlock(&d, "correct horse").is_err());
        std::fs::remove_file(d.join("key.json")).unwrap();
        assert!(matches!(unlock(&d, "battery staple").unwrap(), Step::Open(_)));
        let key = unwrap(&read_key_file(&d).unwrap().unwrap(), "battery staple").unwrap();
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_master_password_can_be_added_and_taken_off() {
        let d = old_folder("optional");
        let store = Fake::default();
        prepare(&d, &store).unwrap();
        assert!(add_password(&d, &store, "short").is_err());
        assert_eq!(store.keys.lock().len(), 1);
        add_password(&d, &store, "correct horse").unwrap();
        assert!(store.keys.lock().is_empty());
        assert!(add_password(&d, &store, "correct horse").is_err());
        assert_eq!(prepare(&d, &store).unwrap(), Step::AskPassword);
        assert!(check_password(&d, "wrong horse").is_err());
        check_password(&d, "correct horse").unwrap();
        assert!(remove_password(&d, Some(&store), "wrong horse").is_err());
        remove_password(&d, Some(&store), "correct horse").unwrap();
        let key = *store.keys.lock().values().next().unwrap();
        assert_eq!(prepare(&d, &store).unwrap(), Step::Open(vec![]));
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);
        assert_eq!(open_with(&key, &text(&d, "changes/s1/blob")).unwrap(), "aGk=");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_moves_between_its_own_encryption_and_a_master_password() {
        let d = old_folder("windows");
        let files = ["vault.json", "commands.dat", "inventory/h1.json", "changes/s1.json", "changes/s1/blob"];
        let plain: Vec<String> = files.iter().map(|f| text(&d, f)).collect();
        for (f, t) in files.iter().zip(&plain) {
            std::fs::write(d.join(f), secure::by_system(t).unwrap()).unwrap();
        }
        assert_eq!(needs_password(&d).unwrap(), Step::Open(vec![]));
        add_password(&d, system_store().as_ref(), "correct horse").unwrap();
        assert_eq!(needs_password(&d).unwrap(), Step::AskPassword);
        assert!(files.iter().all(|f| is_sealed(&text(&d, f))));
        assert!(!d.join(PLAIN_COPY).exists());
        let key = unwrap(&read_key_file(&d).unwrap().unwrap(), "correct horse").unwrap();
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);
        assert!(remove_password(&d, None, "wrong horse").is_err());
        assert_eq!(needs_password(&d).unwrap(), Step::AskPassword);

        std::fs::write(d.join("vault.json"), secure::by_system(OLD).unwrap()).unwrap();
        assert!(matches!(unlock(&d, "correct horse").unwrap(), Step::Open(n) if n.len() == 1));
        assert_eq!(open_with(&key, &text(&d, "vault.json")).unwrap(), OLD);

        remove_password(&d, None, "correct horse").unwrap();
        assert_eq!(needs_password(&d).unwrap(), Step::Open(vec![]));
        for (f, t) in files.iter().zip(&plain) {
            assert!(!is_sealed(&text(&d, f)) && text(&d, f) != *t, "{f}");
            assert_eq!(secure::open(&text(&d, f)).unwrap(), *t);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_missing_key_never_replaces_the_vault() {
        let d = old_folder("lost");
        prepare(&d, &Fake::default()).unwrap();
        let sealed = text(&d, "vault.json");
        for store in [Fake::default(), Fake { broken: true, ..Default::default() }] {
            assert!(matches!(prepare(&d, &store).unwrap(), Step::Lost(_)));
            assert_eq!(text(&d, "vault.json"), sealed);
            assert!(store.keys.lock().is_empty());
            assert!(d.join(PLAIN_COPY).exists());
        }
        std::fs::write(d.join("key.json"), "{").unwrap();
        assert!(matches!(prepare(&d, &Fake::default()).unwrap(), Step::Lost(_)));
        set_aside(&d).unwrap();
        assert!(matches!(prepare(&d, &Fake::default()).unwrap(), Step::Open(_)));
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("vault.locked-") && std::fs::read_to_string(e.path()).unwrap() == sealed));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    #[ignore = "uses the real Keychain or Secret Service"]
    fn the_system_store_keeps_the_key() {
        let (store, id, key) = (system_store(), format!("test-{}", model::new_id()), random());
        assert!(store.get(&id).unwrap().is_none());
        store.set(&id, &key).unwrap();
        let kept = store.get(&id);
        entry(&id).unwrap().delete_credential().unwrap();
        assert_eq!(kept.unwrap(), Some(key));
        assert!(store.get(&id).unwrap().is_none());
    }

    #[test]
    fn a_damaged_vault_is_left_alone() {
        let d = old_folder("damaged");
        std::fs::write(d.join("vault.json"), "{\"hosts\": [").unwrap();
        let Step::Open(notes) = prepare(&d, &Fake::default()).unwrap() else { panic!() };
        assert!(!notes[0].1);
        assert_eq!(text(&d, "vault.json"), "{\"hosts\": [");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_older_burrow_refuses_the_encrypted_file() {
        let sealed = seal_with(&random(), OLD, None).unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("web-1"));
        assert!(serde_json::from_str::<Vault>(&sealed).is_err());
        assert!(open_with(&random(), &sealed).is_err());
    }
}
