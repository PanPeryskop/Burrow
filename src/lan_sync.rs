use crate::model::{self, Settings, SyncMode, Vault};
use anyhow::{anyhow, bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const PORT: u16 = 47923;
const MAGIC: &str = "burrow-sync-2";
const MAGIC_ANY: &str = "burrow-sync-";
const MAX_TRIES: u32 = 30;
const TRIES_WINDOW: Duration = Duration::from_secs(600);
const SALT: &[u8] = b"burrow-lan-sync-v1";
const MAX_FRAME: u32 = 32 * 1024 * 1024;
const LOCAL_SETTINGS: [&str; 10] = ["sync", "last_seen_version", "external_editor", "agent", "agent_chat", "alerts", "backup_dir", "lock", "console", "team"];
const REFERENCES: [(&str, &str, &str); 8] = [
    ("hosts", "key_id", "keys"),
    ("hosts", "jump_host", "hosts"),
    ("hosts", "startup_snippet", "snippets"),
    ("forwards", "host_id", "hosts"),
    ("apps", "host_id", "hosts"),
    ("apps", "backup_first", "backups"),
    ("apps", "preview_of", "apps"),
    ("backups", "host_id", "hosts"),
];

fn local_fields(c: &str) -> &'static [&'static str] {
    match c {
        "hosts" => &["agent_access", "agent_read_only", "agent_full_until", "agent_confirm", "last_connected", "connect_count"],
        "apps" => &["local_path"],
        "snippets" => &["timer"],
        "backups" => &["every_hours", "last_at", "last_ok", "last_note"],
        _ => &[],
    }
}

pub const MIN_PASSWORD: usize = 8;
const MAX_PROBES: usize = 16;
const FAR: &str = "1.1.1.1";
const COMMON_NETS: [[u8; 3]; 19] = [
    [192, 168, 0],
    [192, 168, 1],
    [192, 168, 2],
    [192, 168, 3],
    [192, 168, 8],
    [192, 168, 10],
    [192, 168, 11],
    [192, 168, 20],
    [192, 168, 31],
    [192, 168, 50],
    [192, 168, 88],
    [192, 168, 100],
    [192, 168, 178],
    [192, 168, 254],
    [10, 0, 0],
    [10, 0, 1],
    [10, 1, 1],
    [10, 10, 10],
    [172, 16, 0],
];
pub const COLLECTIONS: [&str; 9] = ["keys", "hosts", "snippets", "scenarios", "forwards", "apps", "backups", "known_hosts", "settings"];

pub type Items = BTreeMap<String, BTreeMap<String, Value>>;
pub type Hashes = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SyncData {
    pub saved_at: i64,
    pub items: Items,
    pub based_on: String,
    pub main: bool,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn list<T: Serialize>(v: &[T], id: impl Fn(&T) -> String) -> BTreeMap<String, Value> {
    v.iter().filter_map(|x| Some((id(x), serde_json::to_value(x).ok()?))).collect()
}

fn known_id(k: &model::KnownHost) -> String {
    format!("{}:{}:{}", k.host.to_lowercase(), k.port, k.fingerprint)
}

fn shared_settings(s: &Settings) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(m) = v.as_object_mut() {
        for f in LOCAL_SETTINGS {
            m.remove(f);
        }
    }
    v
}

pub fn items_of(v: &Vault) -> Items {
    let mut out = Items::new();
    out.insert("hosts".into(), list(&v.hosts, |x| x.id.clone()));
    out.insert("keys".into(), list(&v.keys, |x| x.id.clone()));
    out.insert("snippets".into(), list(&v.snippets, |x| x.id.clone()));
    out.insert("scenarios".into(), list(&v.scenarios, |x| x.id.clone()));
    out.insert("forwards".into(), list(&v.forwards, |x| x.id.clone()));
    out.insert("apps".into(), list(&v.apps, |x| x.id.clone()));
    out.insert("backups".into(), list(&v.backups, |x| x.id.clone()));
    out.insert("known_hosts".into(), list(&v.known_hosts, known_id));
    out.insert("settings".into(), [("settings".to_string(), shared_settings(&v.settings))].into_iter().collect());
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Edited {
    digest: String,
    at: i64,
}

fn edited_path() -> std::path::PathBuf {
    model::data_dir().join("sync-edited.json")
}

fn remember_edit(digest: String, at: i64) {
    if let Ok(d) = serde_json::to_vec(&Edited { digest, at }) {
        let _ = crate::secure::write_private(&edited_path(), &d);
    }
}

fn edited_at(known: Option<Edited>, digest: &str, saved: i64, now: i64) -> i64 {
    match known {
        Some(e) if e.digest == digest => e.at,
        Some(_) => now,
        None => saved,
    }
}

pub fn data_of(v: &Vault) -> SyncData {
    let items = items_of(v);
    let digest = digest(&items);
    let known: Option<Edited> = std::fs::read(edited_path()).ok().and_then(|d| serde_json::from_slice(&d).ok());
    let saved = model::vault_mtime().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    let fresh = known.as_ref().is_none_or(|e| e.digest != digest);
    let saved_at = edited_at(known, &digest, saved, crate::clock::unix());
    if fresh {
        remember_edit(digest, saved_at);
    }
    SyncData { saved_at, items, based_on: String::new(), main: v.settings.sync.mode == SyncMode::Send }
}

fn rebuild<T: Clone + Serialize + DeserializeOwned>(c: &str, cur: &[T], id: impl Fn(&T) -> String, items: &Items) -> Vec<T> {
    let Some(new) = items.get(c) else { return cur.to_vec() };
    let mut out = vec![];
    let mut used = HashSet::new();
    for x in cur {
        let k = id(x);
        if let Some(val) = new.get(&k) {
            let mut val = val.clone();
            if let (Value::Object(to), Ok(Value::Object(from))) = (&mut val, serde_json::to_value(x)) {
                for f in local_fields(c) {
                    let keep = from.get(*f).filter(|v| *f != "local_path" || v.as_str().is_some_and(|s| !s.is_empty()));
                    if let Some(v) = keep {
                        to.insert(f.to_string(), v.clone());
                    }
                }
            }
            out.push(serde_json::from_value(val).unwrap_or_else(|_| x.clone()));
            used.insert(k);
        }
    }
    for (k, val) in new {
        if !used.contains(k) {
            if let Ok(t) = serde_json::from_value(val.clone()) {
                out.push(t);
            }
        }
    }
    out
}

pub fn apply_items(v: &mut Vault, items: &Items) {
    let before = v.hosts.clone();
    v.hosts = rebuild("hosts", &v.hosts, |x| x.id.clone(), items);
    for h in v.hosts.iter_mut().filter(|h| !before.iter().any(|b| b.id == h.id)) {
        let production = h.production;
        model::limit_like(&before, h);
        h.production = production;
    }
    v.keys = rebuild("keys", &v.keys, |x| x.id.clone(), items);
    let known: HashSet<String> = v.snippets.iter().map(|s| s.id.clone()).collect();
    v.snippets = rebuild("snippets", &v.snippets, |x| x.id.clone(), items);
    for s in v.snippets.iter_mut().filter(|s| !known.contains(&s.id)) {
        s.timer = Default::default();
    }
    v.scenarios = rebuild("scenarios", &v.scenarios, |x| x.id.clone(), items);
    v.forwards = rebuild("forwards", &v.forwards, |x| x.id.clone(), items);
    v.apps = rebuild("apps", &v.apps, |x| x.id.clone(), items);
    let known: HashSet<String> = v.backups.iter().map(|b| b.id.clone()).collect();
    v.backups = rebuild("backups", &v.backups, |x| x.id.clone(), items);
    for b in v.backups.iter_mut().filter(|b| !known.contains(&b.id)) {
        b.every_hours = 0;
    }
    v.known_hosts = rebuild("known_hosts", &v.known_hosts, known_id, items);
    if let Some(Value::Object(new)) = items.get("settings").and_then(|m| m.get("settings")) {
        let mut merged = new.clone();
        if let Value::Object(cur) = serde_json::to_value(&v.settings).unwrap_or(Value::Null) {
            for f in LOCAL_SETTINGS {
                match cur.get(f) {
                    Some(val) => merged.insert(f.to_string(), val.clone()),
                    None => merged.remove(f),
                };
            }
        }
        if let Ok(s) = serde_json::from_value(Value::Object(merged)) {
            v.settings = s;
        }
    }
}

pub fn hash_value(c: &str, v: &Value) -> String {
    let bytes = match v {
        Value::Object(m) if !local_fields(c).is_empty() => {
            let mut m = m.clone();
            for f in local_fields(c) {
                m.remove(*f);
            }
            serde_json::to_vec(&m)
        }
        _ => serde_json::to_vec(v),
    };
    hex(&sha2::Sha256::digest(bytes.unwrap_or_default())[..16])
}

pub fn digest(items: &Items) -> String {
    hex(&sha2::Sha256::digest(serde_json::to_vec(&hashes(items)).unwrap_or_default())[..16])
}

pub fn hashes(items: &Items) -> Hashes {
    items.iter().map(|(c, m)| (c.clone(), m.iter().map(|(id, v)| (id.clone(), hash_value(c, v))).collect())).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub conflicts: usize,
    pub lost: Vec<String>,
    pub followed: Vec<String>,
}

impl Summary {
    pub fn total(&self) -> usize {
        self.added + self.updated + self.removed
    }

    pub fn describe(&self) -> String {
        if self.total() == 0 {
            return "already up to date".into();
        }
        let mut parts = vec![];
        for (n, what) in [(self.added, "added"), (self.updated, "changed"), (self.removed, "removed")] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        let mut text = parts.join(", ");
        if !self.lost.is_empty() {
            text.push_str(&format!(". Changed on both sides, the later change was kept. Replaced: {}", self.lost_text()));
        }
        if !self.followed.is_empty() {
            text.push_str(&format!(". It was different here, so the main computer's version was taken: {}", first_five(&self.followed)));
        }
        text
    }

    pub fn lost_text(&self) -> String {
        first_five(&self.lost)
    }
}

fn first_five(all: &[String]) -> String {
    let more = all.len().saturating_sub(5);
    let shown = all.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{shown} and {more} more") } else { shown }
}

fn identity(c: &str, v: &Value) -> Option<String> {
    let f = |k: &str| v.get(k).map(|x| x.to_string().to_lowercase()).unwrap_or_default();
    let key = match c {
        "snippets" => format!("{}|{}", f("name"), f("command")),
        "scenarios" => format!("{}|{}", f("name"), f("steps")),
        "hosts" => format!("{}|{}|{}", f("address"), f("port"), f("username")),
        "keys" if v.get("fingerprint").and_then(|x| x.as_str()).is_some_and(|x| !x.is_empty()) => f("fingerprint"),
        "forwards" => format!("{}|{}|{}|{}|{}", f("host_id"), f("kind"), f("bind_port"), f("dest_host"), f("dest_port")),
        "apps" => format!("{}|{}", f("host_id"), f("name")),
        "backups" => format!("{}|{}|{}|{}", f("host_id"), f("kind"), f("target"), f("container")),
        _ => return None,
    };
    Some(key)
}

pub type Renames = Vec<(&'static str, String, String)>;

fn rename(items: &mut Items, c: &str, from: &str, to: &str) {
    if let Some(m) = items.get_mut(c) {
        if let Some(mut v) = m.remove(from) {
            if let Some(o) = v.as_object_mut() {
                o.insert("id".into(), Value::from(to));
            }
            m.insert(to.to_string(), v);
        }
    }
    for (holder, field, target) in REFERENCES {
        if target != c {
            continue;
        }
        for v in items.get_mut(holder).into_iter().flat_map(|m| m.values_mut()) {
            if v.get(field).and_then(|x| x.as_str()) == Some(from) {
                v[field] = Value::from(to);
            }
        }
    }
}

fn likeness(a: &Value, b: &Value) -> usize {
    match (a.as_object(), b.as_object()) {
        (Some(a), Some(b)) => a.iter().filter(|(k, v)| b.get(*k) == Some(v)).count(),
        _ => 0,
    }
}

fn pairs(c: &str, l: &BTreeMap<String, Value>, r: &BTreeMap<String, Value>, known: impl Fn(&String) -> bool) -> Vec<(String, String)> {
    let mut free: Vec<(&String, &Value)> = l.iter().filter(|(id, _)| !r.contains_key(*id) && !known(id)).collect();
    let mut out = vec![];
    for (rid, rv) in r.iter().filter(|(id, _)| !l.contains_key(*id) && !known(id)) {
        let Some(key) = identity(c, rv) else { continue };
        let best = free.iter().enumerate().filter(|(_, (_, lv))| identity(c, lv).as_ref() == Some(&key)).max_by_key(|(_, (_, lv))| likeness(lv, rv)).map(|(i, _)| i);
        if let Some(i) = best {
            out.push((free.remove(i).0.clone(), rid.clone()));
        }
    }
    out
}

pub fn line_up(local: &mut Items, remote: &mut Items, base: Option<&Hashes>) -> Renames {
    let mut out = vec![];
    for c in COLLECTIONS {
        let empty = BTreeMap::new();
        let known = |id: &String| base.and_then(|b| b.get(c)).is_some_and(|b| b.contains_key(id));
        let pairs = pairs(c, local.get(c).unwrap_or(&empty), remote.get(c).unwrap_or(&empty), known);
        for (lid, rid) in pairs {
            if lid < rid {
                rename(remote, c, &rid, &lid);
            } else {
                rename(local, c, &lid, &rid);
                out.push((c, lid, rid));
            }
        }
    }
    out
}

pub fn adopt(local: &mut Items, remote: &Items) -> Renames {
    let mut out = vec![];
    for c in COLLECTIONS {
        let empty = BTreeMap::new();
        for (lid, rid) in pairs(c, local.get(c).unwrap_or(&empty), remote.get(c).unwrap_or(&empty), |_| false) {
            rename(local, c, &lid, &rid);
            out.push((c, lid, rid));
        }
    }
    out
}

pub fn rename_in_vault(v: &mut Vault, renames: &Renames) {
    let swap = |x: &mut String, from: &str, to: &str| {
        if x == from {
            *x = to.to_string();
        }
    };
    for (c, from, to) in renames {
        match *c {
            "hosts" => {
                for h in &mut v.hosts {
                    swap(&mut h.id, from, to);
                    swap(&mut h.jump_host, from, to);
                }
                v.forwards.iter_mut().for_each(|f| swap(&mut f.host_id, from, to));
                v.apps.iter_mut().for_each(|a| swap(&mut a.host_id, from, to));
                v.backups.iter_mut().for_each(|b| swap(&mut b.host_id, from, to));
                v.history.iter_mut().for_each(|h| swap(&mut h.host_id, from, to));
                v.settings.alerts.skip_hosts.iter_mut().for_each(|h| swap(h, from, to));
                v.snippets.iter_mut().flat_map(|s| s.timer.hosts.iter_mut()).for_each(|h| swap(h, from, to));
            }
            "keys" => {
                v.keys.iter_mut().for_each(|k| swap(&mut k.id, from, to));
                v.hosts.iter_mut().for_each(|h| swap(&mut h.key_id, from, to));
            }
            "snippets" => {
                v.snippets.iter_mut().for_each(|s| swap(&mut s.id, from, to));
                v.hosts.iter_mut().for_each(|h| swap(&mut h.startup_snippet, from, to));
            }
            "scenarios" => v.scenarios.iter_mut().for_each(|s| swap(&mut s.id, from, to)),
            "forwards" => v.forwards.iter_mut().for_each(|x| swap(&mut x.id, from, to)),
            "apps" => v.apps.iter_mut().for_each(|x| {
                swap(&mut x.id, from, to);
                swap(&mut x.preview_of, from, to);
            }),
            "backups" => {
                v.backups.iter_mut().for_each(|x| swap(&mut x.id, from, to));
                v.apps.iter_mut().for_each(|a| swap(&mut a.backup_first, from, to));
            }
            _ => {}
        }
    }
}

pub fn fill_blanks(winner: &Value, other: &Value) -> Value {
    let mut out = winner.clone();
    if let (Some(o), Some(from)) = (out.as_object_mut(), other.as_object()) {
        for (k, v) in from {
            let blank = match o.get(k) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.is_empty(),
                Some(Value::Array(a)) => a.is_empty(),
                _ => false,
            };
            if blank {
                o.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

pub fn merge(local: &Items, remote: &Items, base: Option<&Hashes>, remote_newer: bool) -> (Items, Summary) {
    let mut out = Items::new();
    let mut sum = Summary::default();
    let empty = BTreeMap::new();
    for c in COLLECTIONS {
        let l = local.get(c).unwrap_or(&empty);
        if !remote.contains_key(c) {
            out.insert(c.to_string(), l.clone());
            continue;
        }
        let r = remote.get(c).unwrap_or(&empty);
        let b = base.and_then(|b| b.get(c));
        let mut merged = BTreeMap::new();
        let ids: std::collections::BTreeSet<&String> = l.keys().chain(r.keys()).collect();
        for id in ids {
            let before = b.and_then(|b| b.get(id));
            match (l.get(id), r.get(id)) {
                (Some(lv), Some(rv)) => {
                    let (lh, rh) = (hash_value(c, lv), hash_value(c, rv));
                    if lh == rh || before == Some(&rh) {
                        merged.insert(id.clone(), lv.clone());
                    } else if before == Some(&lh) {
                        merged.insert(id.clone(), rv.clone());
                        sum.updated += 1;
                    } else if let (Some(fields), true) = (base.and_then(|b| b.get(&fields_key(c))), before.is_some()) {
                        let (picked, lost) = merge_by_field(c, id, lv, rv, fields, remote_newer);
                        sum.updated += (hash_value(c, &picked) != lh) as usize;
                        sum.conflicts += !lost.is_empty() as usize;
                        sum.lost.extend(lost);
                        merged.insert(id.clone(), picked);
                    } else {
                        let (winner, other) = if remote_newer { (rv, lv) } else { (lv, rv) };
                        let picked = if before.is_none() && c != "settings" { fill_blanks(winner, other) } else { winner.clone() };
                        sum.updated += (hash_value(c, &picked) != lh) as usize;
                        sum.conflicts += 1;
                        merged.insert(id.clone(), picked);
                    }
                }
                (Some(lv), None) => {
                    if c != "settings" && before.is_some() && before == Some(&hash_value(c, lv)) {
                        sum.removed += 1;
                    } else {
                        merged.insert(id.clone(), lv.clone());
                    }
                }
                (None, Some(rv)) => {
                    if before.is_some() && before == Some(&hash_value(c, rv)) {
                        continue;
                    }
                    merged.insert(id.clone(), rv.clone());
                    sum.added += 1;
                }
                (None, None) => {}
            }
        }
        out.insert(c.to_string(), merged);
    }
    (out, sum)
}

pub fn derive(password: &str) -> Result<[u8; 32]> {
    derive_with(password, SALT)
}

pub fn derive_with(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow!("{e}"))?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).hash_password_into(password.as_bytes(), salt, &mut key).map_err(|e| anyhow!("{e}"))?;
    Ok(key)
}

pub fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    use chacha20poly1305::{aead::Aead, aead::Payload, KeyInit, XChaCha20Poly1305, XNonce};
    use rand::RngCore;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(plain)?;
    let packed = gz.finish()?;
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = XChaCha20Poly1305::new(key.into()).encrypt(XNonce::from_slice(&nonce), Payload { msg: &packed, aad }).map_err(|_| anyhow!("encryption failed"))?;
    Ok([&nonce[..], &ct].concat())
}

pub fn unseal(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    use chacha20poly1305::{aead::Aead, aead::Payload, KeyInit, XChaCha20Poly1305, XNonce};
    if data.len() < 24 {
        bail!("the other computer sent a broken message");
    }
    let packed = XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(&data[..24]), Payload { msg: &data[24..], aad })
        .map_err(|_| anyhow!("the sync passwords do not match"))?;
    let mut out = vec![];
    flate2::read::GzDecoder::new(&packed[..]).take(MAX_FRAME as u64 * 4).read_to_end(&mut out).context("the other computer sent a broken message")?;
    Ok(out)
}

async fn write_frame(s: &mut TcpStream, data: &[u8]) -> Result<()> {
    s.write_u32(data.len() as u32).await?;
    s.write_all(data).await?;
    s.flush().await?;
    Ok(())
}

async fn read_frame(s: &mut TcpStream, max: u32) -> Result<Vec<u8>> {
    let n = s.read_u32().await?;
    if n > max {
        bail!("message too large");
    }
    let mut buf = Vec::with_capacity((n as usize).min(64 * 1024));
    (&mut *s).take(n as u64).read_to_end(&mut buf).await?;
    if buf.len() != n as usize {
        bail!("the connection closed early");
    }
    Ok(buf)
}

fn nonce16() -> String {
    use rand::RngCore;
    let mut n = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut n);
    hex(&n)
}

#[derive(Serialize, Deserialize)]
struct Hello {
    hello: String,
    share: String,
}

struct Handshake {
    state: spake2::Spake2<spake2::Ed25519Group>,
    share: Vec<u8>,
}

impl Handshake {
    fn start(password: &[u8; 32]) -> Handshake {
        let (state, share) = spake2::Spake2::<spake2::Ed25519Group>::start_symmetric(&spake2::Password::new(password), &spake2::Identity::new(MAGIC.as_bytes()));
        Handshake { state, share }
    }

    fn hello(&self) -> Result<Vec<u8>> {
        use base64::Engine;
        Ok(serde_json::to_vec(&Hello { hello: MAGIC.into(), share: base64::engine::general_purpose::STANDARD.encode(&self.share) })?)
    }

    fn finish(self, frame: &[u8], asking: bool) -> Result<[u8; 32]> {
        use base64::Engine;
        let h: Hello = serde_json::from_slice(frame).map_err(|_| anyhow!("not a Burrow of the same version"))?;
        if h.hello != MAGIC {
            bail!("that Burrow has a different version, update both");
        }
        let theirs = base64::engine::general_purpose::STANDARD.decode(h.share)?;
        if theirs == self.share {
            bail!("the other computer answered something else");
        }
        let (first, second) = if asking { (&self.share, &theirs) } else { (&theirs, &self.share) };
        let mut d = sha2::Sha256::new();
        for part in [MAGIC.as_bytes(), first, second] {
            d.update((part.len() as u64).to_le_bytes());
            d.update(part);
        }
        d.update(self.state.finish(&theirs).map_err(|_| anyhow!("the other computer sent a broken message"))?);
        Ok(d.finalize().into())
    }
}

#[derive(Serialize, Deserialize)]
struct Welcome {
    sn: String,
    id: String,
    name: String,
    mode: SyncMode,
}

#[derive(Serialize, Deserialize)]
struct Request {
    sn: String,
    op: String,
    id: String,
    name: String,
    data: Option<SyncData>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    sn: String,
    ok: bool,
    error: String,
    data: Option<SyncData>,
}

#[derive(Clone)]
pub struct Me {
    pub key: [u8; 32],
    pub id: String,
    pub name: String,
    pub mode: SyncMode,
}

pub enum Served {
    Met,
    Refused,
    Gave,
    Got(String, String, SyncData),
}

pub async fn serve_one(mut s: TcpStream, me: Me, snapshot: Option<SyncData>) -> Result<Served> {
    let first = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut s, 4096)).await.map_err(|_| anyhow!("no hello"))??;
    let hand = Handshake::start(&me.key);
    let mine = hand.hello()?;
    let key = hand.finish(&first, false)?;
    write_frame(&mut s, &mine).await?;
    let sn = nonce16();
    let w = Welcome { sn: sn.clone(), id: me.id.clone(), name: me.name.clone(), mode: me.mode };
    write_frame(&mut s, &seal(&key, b"welcome", &serde_json::to_vec(&w)?)?).await?;
    let frame = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut s, MAX_FRAME)).await.map_err(|_| anyhow!("no request"))??;
    let req: Request = serde_json::from_slice(&unseal(&key, b"request", &frame)?)?;
    if req.sn != sn {
        bail!("replayed request");
    }
    let mut reply = Reply { sn, ok: false, error: String::new(), data: None };
    let out = match req.op.as_str() {
        "hello" => {
            reply.ok = true;
            Some(Served::Met)
        }
        "get" if !me.mode.serves() => {
            reply.error = format!("{} only receives data", me.name);
            None
        }
        "get" => match snapshot {
            Some(d) => {
                reply.ok = true;
                reply.data = Some(d);
                Some(Served::Gave)
            }
            None => {
                reply.error = format!("{} is not ready yet", me.name);
                None
            }
        },
        "push" if !me.mode.accepts() => {
            reply.error = format!("{} only sends data", me.name);
            None
        }
        "push" => match req.data {
            Some(d) => {
                reply.ok = true;
                Some(Served::Got(req.id, req.name, d))
            }
            None => {
                reply.error = "nothing was sent".into();
                None
            }
        },
        _ => {
            reply.error = "unknown request".into();
            None
        }
    };
    write_frame(&mut s, &seal(&key, b"reply", &serde_json::to_vec(&reply)?)?).await?;
    Ok(out.unwrap_or(Served::Refused))
}

async fn talk(addr: SocketAddr, me: &Me, op: &str, data: Option<SyncData>, patience: Duration) -> Result<(Welcome, Option<SyncData>)> {
    let late = || anyhow!("the other computer did not answer");
    let mut s = tokio::time::timeout(patience, TcpStream::connect(addr)).await.map_err(|_| late())??;
    let hand = Handshake::start(&me.key);
    write_frame(&mut s, &hand.hello()?).await?;
    let answer = tokio::time::timeout(patience * 3, read_frame(&mut s, 4096)).await.map_err(|_| late())??;
    let key = hand.finish(&answer, true)?;
    let frame = tokio::time::timeout(patience * 3, read_frame(&mut s, 64 * 1024)).await.map_err(|_| late())??;
    let w: Welcome = serde_json::from_slice(&unseal(&key, b"welcome", &frame)?)?;
    let req = Request { sn: w.sn.clone(), op: op.into(), id: me.id.clone(), name: me.name.clone(), data };
    write_frame(&mut s, &seal(&key, b"request", &serde_json::to_vec(&req)?)?).await?;
    let frame = tokio::time::timeout(Duration::from_secs(60), read_frame(&mut s, MAX_FRAME)).await.map_err(|_| late())??;
    let r: Reply = serde_json::from_slice(&unseal(&key, b"reply", &frame)?)?;
    if r.sn != w.sn {
        bail!("the other computer answered something else");
    }
    if !r.ok {
        bail!("{}", r.error);
    }
    Ok((w, r.data))
}

pub async fn ask(addr: SocketAddr, me: &Me, op: &str, data: Option<SyncData>) -> Result<Option<SyncData>> {
    talk(addr, me, op, data, Duration::from_secs(5)).await.map(|(_, d)| d)
}

#[derive(Serialize, Deserialize)]
struct Beacon {
    b: String,
    id: String,
    port: u16,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    pub mode: SyncMode,
    pub seen: Instant,
    pub scanned: bool,
}

pub async fn probe(addr: SocketAddr, me: &Me) -> Result<Peer> {
    let (w, _) = talk(addr, me, "hello", None, Duration::from_millis(900)).await?;
    if w.id == me.id {
        bail!("not another Burrow");
    }
    Ok(Peer { id: w.id, name: w.name, addr, mode: w.mode, seen: Instant::now(), scanned: true })
}

pub fn private(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(v) if !v.is_loopback() && !v.is_unspecified() => Some(v),
        _ => None,
    }
}

fn range(net: Ipv4Addr, bits: u32) -> Vec<Ipv4Addr> {
    let bits = bits.clamp(22, 32);
    let mask = if bits == 32 { u32::MAX } else { !(u32::MAX >> bits) };
    let start = u32::from(net) & mask;
    let size = 1u32 << (32 - bits);
    if size <= 2 {
        return (0..size).map(|i| Ipv4Addr::from(start + i)).collect();
    }
    (1..size - 1).map(|i| Ipv4Addr::from(start + i)).collect()
}

pub fn ipv4s_in(text: &str) -> Vec<Ipv4Addr> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|w| w.trim_matches('.').parse::<Ipv4Addr>().ok()).filter(|ip| ip.is_private()).collect()
}

fn ping_hop(ttl: u8) -> Vec<Ipv4Addr> {
    let t = ttl.to_string();
    let args: [&str; 7] = if cfg!(windows) {
        ["-n", "1", "-i", &t, "-w", "800", FAR]
    } else if cfg!(target_os = "macos") {
        ["-c", "1", "-m", &t, "-t", "1", FAR]
    } else {
        ["-c", "1", "-t", &t, "-W", "1", FAR]
    };
    let mut c = std::process::Command::new("ping");
    c.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.output().map(|o| ipv4s_in(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

pub fn routers() -> Vec<Ipv4Addr> {
    let hops: Vec<_> = (1..=3u8).map(|t| std::thread::spawn(move || ping_hop(t))).collect();
    let mut out = vec![];
    for ip in hops.into_iter().flat_map(|h| h.join().unwrap_or_default()) {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

pub fn wide_targets(own: Option<Ipv4Addr>, routers: &[Ipv4Addr]) -> Vec<SocketAddr> {
    let net = |ip: Ipv4Addr| {
        let o = ip.octets();
        [o[0], o[1], o[2]]
    };
    let mine = own.map(net);
    let mut nets: Vec<[u8; 3]> = vec![];
    for n in routers.iter().map(|r| net(*r)).chain(COMMON_NETS) {
        if Some(n) != mine && !nets.contains(&n) {
            nets.push(n);
        }
    }
    nets.into_iter().flat_map(|n| range(Ipv4Addr::new(n[0], n[1], n[2], 0), 24)).map(|a| SocketAddr::new(IpAddr::V4(a), PORT)).collect()
}

pub fn parse_target(text: &str) -> Result<Vec<SocketAddr>> {
    let t = text.trim();
    if t.is_empty() {
        bail!("empty address");
    }
    if let Some((ip, bits)) = t.split_once('/') {
        let ip: Ipv4Addr = ip.trim().parse().map_err(|_| anyhow!("{t} is not a network like 192.168.1.0/24"))?;
        let bits: u32 = bits.trim().parse().map_err(|_| anyhow!("{t} is not a network like 192.168.1.0/24"))?;
        if bits < 22 {
            bail!("{t} is too large: use /22 or smaller");
        }
        return Ok(range(ip, bits).into_iter().map(|a| SocketAddr::new(IpAddr::V4(a), PORT)).collect());
    }
    if let Ok(a) = t.parse::<SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, PORT)]);
    }
    let (host, port) = match t.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse().unwrap_or(PORT)),
        _ => (t, PORT),
    };
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        bail!("{t} is not an address");
    }
    use std::net::ToSocketAddrs;
    let found: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|_| anyhow!("could not find {host}"))?.filter(|a| a.is_ipv4()).collect();
    if found.is_empty() {
        bail!("could not find {host}");
    }
    Ok(found)
}

pub enum Event {
    Fetched(String, String, Result<SyncData, String>, bool),
    Pushed(String, String, Result<Hashes, String>),
    Incoming(String, String, SyncData),
}

#[derive(Default)]
pub struct Inner {
    pub me: Option<Me>,
    pub snapshot: Option<SyncData>,
    pub peers: HashMap<String, Peer>,
    pub events: Vec<Event>,
    pub busy: HashSet<String>,
    pub port: u16,
    pub started: bool,
    pub error: Option<String>,
    pub deriving: bool,
    pub config: Option<(String, SyncMode)>,
    pub auto_done: HashSet<String>,
    pub last: HashMap<String, (String, bool, i64)>,
    pub scanning: bool,
    pub scanned_at: Option<Instant>,
    pub swept: bool,
    pub bad_addresses: Vec<String>,
    pub snap_at: Option<Instant>,
    pub snap_of: Option<std::time::SystemTime>,
    pub tries: HashMap<IpAddr, (u32, Instant)>,
    pub other_version: bool,
    pub stop: Option<tokio::sync::watch::Sender<bool>>,
    pub probing: HashSet<String>,
    pub refused: HashMap<String, (SocketAddr, Instant, bool)>,
    pub local_ip: Option<Ipv4Addr>,
    pub wide: bool,
    pub discovered: Vec<SocketAddr>,
}

#[derive(Clone, Default)]
pub struct Hub {
    pub inner: Arc<Mutex<Inner>>,
}

pub fn may_try(tries: &mut HashMap<IpAddr, (u32, Instant)>, from: IpAddr) -> bool {
    tries.retain(|_, (_, since)| since.elapsed() < TRIES_WINDOW);
    if tries.len() > 1000 {
        return false;
    }
    let t = tries.entry(from).or_insert((0, Instant::now()));
    t.0 += 1;
    t.0 <= MAX_TRIES
}

pub fn device_id() -> String {
    let path = model::data_dir().join("device-id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        let id = id.trim().to_string();
        if id.len() >= 16 {
            return id;
        }
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let _ = crate::secure::write_private(&path, id.as_bytes());
    id
}

pub fn computer_name() -> String {
    let n = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    if n.trim().is_empty() {
        "Burrow".into()
    } else {
        n
    }
}

fn base_path() -> std::path::PathBuf {
    model::data_dir().join("lan-sync.json")
}

pub fn load_bases() -> HashMap<String, Hashes> {
    std::fs::read(base_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

pub fn field_hash(v: &Value) -> String {
    hex(&sha2::Sha256::digest(serde_json::to_vec(v).unwrap_or_default())[..6])
}

pub fn shared_fields<'a>(c: &'a str, v: &'a Value) -> impl Iterator<Item = (&'a String, &'a Value)> {
    v.as_object().into_iter().flatten().filter(move |(k, _)| !local_fields(c).contains(&k.as_str()))
}

pub fn name_of(v: &Value) -> String {
    ["label", "name", "host", "address"].iter().filter_map(|k| v[*k].as_str()).find(|s| !s.is_empty()).unwrap_or("settings").to_string()
}

fn fields_key(c: &str) -> String {
    format!("{c}/fields")
}

pub fn base_of(items: &Items) -> Hashes {
    let mut out = hashes(items);
    for (c, list) in items {
        let fields = list.iter().flat_map(|(id, v)| shared_fields(c, v).map(move |(k, v)| (format!("{id}\n{k}"), field_hash(v)))).collect();
        out.insert(fields_key(c), fields);
    }
    out
}

fn merge_by_field(c: &str, id: &str, ours: &Value, theirs: &Value, base: &BTreeMap<String, String>, theirs_newer: bool) -> (Value, Vec<String>) {
    let (mut out, mut lost) = (ours.clone(), vec![]);
    let names: std::collections::BTreeSet<&String> = shared_fields(c, ours).chain(shared_fields(c, theirs)).map(|(k, _)| k).collect();
    for k in names {
        let (o, t) = (field_hash(&ours[k.as_str()]), field_hash(&theirs[k.as_str()]));
        let before = base.get(&format!("{id}\n{k}"));
        if o == t || before == Some(&t) {
            continue;
        }
        let both = before != Some(&o);
        if both {
            lost.push(format!("{}: {k}", name_of(if theirs_newer { ours } else { theirs })));
        }
        if !both || theirs_newer {
            out[k.as_str()] = theirs[k.as_str()].clone();
        }
    }
    (out, lost)
}

pub fn save_base(peer: &str, h: Hashes) {
    let mut all = load_bases();
    all.insert(peer.to_string(), h);
    if let Ok(d) = serde_json::to_vec(&all) {
        let _ = crate::secure::write_private(&base_path(), &d);
    }
}

fn udp_socket() -> Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_broadcast(true)?;
    s.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PORT).into())?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

impl Hub {
    pub fn configure(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, s: &model::SyncSettings) {
        let want = (s.enabled && s.password.chars().count() >= crate::lan_sync::MIN_PASSWORD).then(|| (s.password.clone(), s.mode));
        {
            let mut g = self.inner.lock();
            if g.config == want || g.deriving {
                return;
            }
            g.config = want.clone();
            if want.is_none() {
                g.me = None;
                g.peers.clear();
                g.stop = None;
                g.started = false;
                g.port = 0;
                g.swept = false;
                return;
            }
            g.deriving = true;
        }
        let (password, mode) = want.unwrap_or_default();
        let (me, ctx2) = (self.clone(), ctx.clone());
        let rt2 = rt.clone();
        rt.spawn(async move {
            let key = tokio::task::spawn_blocking(move || derive(&password)).await;
            let start = {
                let mut g = me.inner.lock();
                g.deriving = false;
                match key {
                    Ok(Ok(k)) => {
                        g.me = Some(Me { key: k, id: device_id(), name: computer_name(), mode });
                        g.peers.clear();
                        g.refused.clear();
                        g.tries.clear();
                    }
                    _ => g.error = Some("Could not prepare the sync password".into()),
                }
                g.me.is_some() && !std::mem::replace(&mut g.started, true)
            };
            if start {
                me.start(&rt2, &ctx2).await;
            }
            ctx2.request_repaint();
        });
    }

    async fn start(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let bound = match tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)).await {
            Ok(l) => Ok(l),
            Err(_) => tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await,
        };
        let listener = match bound {
            Ok(l) => l,
            Err(e) => {
                let mut g = self.inner.lock();
                g.error = Some(format!("Could not listen for other computers: {e}"));
                g.started = false;
                return;
            }
        };
        let udp = match udp_socket().and_then(|s| Ok(tokio::net::UdpSocket::from_std(s)?)) {
            Ok(u) => Arc::new(u),
            Err(e) => {
                let mut g = self.inner.lock();
                g.error = Some(format!("Could not look for other computers: {e}"));
                g.started = false;
                return;
            }
        };
        {
            let mut g = self.inner.lock();
            if !g.started || g.me.is_none() {
                g.started = false;
                return;
            }
            g.port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            g.local_ip = local_ipv4();
            g.stop = Some(stop_tx);
            g.error = None;
        }
        let (me, ctx2, mut stop) = (self.clone(), ctx.clone(), stop_rx.clone());
        rt.spawn(async move {
            let gate = Arc::new(tokio::sync::Semaphore::new(4));
            loop {
                let (sock, from) = tokio::select! {
                    _ = stop.changed() => break,
                    r = listener.accept() => match r {
                        Ok(x) => x,
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            continue;
                        }
                    },
                };
                let Ok(permit) = gate.clone().try_acquire_owned() else { continue };
                let (who, snap) = {
                    let mut g = me.inner.lock();
                    if !may_try(&mut g.tries, from.ip()) {
                        continue;
                    }
                    (g.me.clone(), g.snapshot.clone())
                };
                let Some(who) = who else { continue };
                let (me2, ctx3) = (me.clone(), ctx2.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    let r = tokio::time::timeout(Duration::from_secs(60), serve_one(sock, who, snap)).await;
                    if let Ok(Ok(served)) = r {
                        let mut g = me2.inner.lock();
                        g.tries.remove(&from.ip());
                        if let Served::Got(id, name, data) = served {
                            g.events.push(Event::Incoming(id, name, data));
                            ctx3.request_repaint();
                        }
                    }
                });
            }
        });
        let (me, sender, mut stop) = (self.clone(), udp.clone(), stop_rx.clone());
        rt.spawn(async move {
            loop {
                let beacon = {
                    let g = me.inner.lock();
                    g.me.as_ref().map(|m| Beacon { b: MAGIC.into(), id: m.id.clone(), port: g.port })
                };
                if let Some(b) = beacon.and_then(|b| serde_json::to_vec(&b).ok()) {
                    let _ = sender.send_to(&b, (Ipv4Addr::BROADCAST, PORT)).await;
                    let _ = sender.send_to(&b, (Ipv4Addr::LOCALHOST, PORT)).await;
                }
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                }
            }
        });
        let (me, ctx2, rt2, mut stop) = (self.clone(), ctx.clone(), rt.clone(), stop_rx);
        rt.spawn(async move {
            let mut buf = [0u8; 2048];
            loop {
                let (n, from) = tokio::select! {
                    _ = stop.changed() => break,
                    r = udp.recv_from(&mut buf) => match r {
                        Ok(x) => x,
                        Err(_) => continue,
                    },
                };
                let Ok(b) = serde_json::from_slice::<Beacon>(&buf[..n]) else { continue };
                let nearby = match from.ip() {
                    IpAddr::V4(ip) => private(ip) || ip.is_loopback(),
                    IpAddr::V6(_) => false,
                };
                if nearby && b.b != MAGIC && b.b.starts_with(MAGIC_ANY) {
                    me.inner.lock().other_version = true;
                }
                if b.b != MAGIC || b.port == 0 || !nearby {
                    continue;
                }
                let addr = SocketAddr::new(from.ip(), b.port);
                let who = {
                    let mut g = me.inner.lock();
                    let Some(mine) = g.me.clone() else { continue };
                    if b.id == mine.id {
                        continue;
                    }
                    if let Some(p) = g.peers.get_mut(&b.id).filter(|p| p.addr == addr) {
                        p.seen = Instant::now();
                        p.scanned = false;
                        continue;
                    }
                    g.refused.retain(|_, (_, at, _)| at.elapsed() < Duration::from_secs(60));
                    if g.refused.contains_key(&b.id) || g.probing.len() >= MAX_PROBES || !g.probing.insert(b.id.clone()) {
                        continue;
                    }
                    mine
                };
                let (me2, ctx3, id) = (me.clone(), ctx2.clone(), b.id);
                rt2.spawn(async move {
                    let r = probe(addr, &who).await;
                    let mut g = me2.inner.lock();
                    g.probing.remove(&id);
                    match r {
                        Ok(mut p) if p.id == id => {
                            p.scanned = false;
                            g.refused.remove(&id);
                            g.peers.insert(id, p);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let wrong = e.to_string().contains("passwords do not match");
                            g.refused.insert(id, (addr, Instant::now(), wrong));
                        }
                    }
                    ctx3.request_repaint();
                });
            }
        });
    }

    pub fn peers(&self) -> Vec<Peer> {
        let mut g = self.inner.lock();
        g.peers.retain(|_, p| p.seen.elapsed() < Duration::from_secs(if p.scanned { 75 } else { 12 }));
        let mut v: Vec<Peer> = g.peers.values().cloned().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn fetch(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, peer: &Peer, then_push: bool) {
        let Some(me) = self.begin(&peer.id) else { return };
        let (hub, ctx, peer) = (self.clone(), ctx.clone(), peer.clone());
        rt.spawn(async move {
            let r = ask(peer.addr, &me, "get", None).await.and_then(|d| d.ok_or_else(|| anyhow!("nothing came back"))).map_err(|e| e.to_string());
            let mut g = hub.inner.lock();
            g.busy.remove(&peer.id);
            g.events.push(Event::Fetched(peer.id, peer.name, r, then_push));
            ctx.request_repaint();
        });
    }

    pub fn push(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, peer: &Peer, data: SyncData) {
        let Some(me) = self.begin(&peer.id) else { return };
        let (hub, ctx, peer) = (self.clone(), ctx.clone(), peer.clone());
        rt.spawn(async move {
            let h = base_of(&data.items);
            let r = ask(peer.addr, &me, "push", Some(data)).await.map(|_| h).map_err(|e| e.to_string());
            let mut g = hub.inner.lock();
            g.busy.remove(&peer.id);
            g.events.push(Event::Pushed(peer.id, peer.name, r));
            ctx.request_repaint();
        });
    }

    pub fn scan(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, addresses: &[String], whole_network: bool, wider: bool) {
        let me = {
            let mut g = self.inner.lock();
            let Some(me) = g.me.clone() else { return };
            if g.scanning {
                return;
            }
            g.scanning = true;
            me
        };
        let mut targets: Vec<SocketAddr> = vec![];
        let mut bad = vec![];
        let ip = local_ipv4();
        self.inner.lock().local_ip = ip;
        if let Some(ip) = ip.filter(|ip| whole_network && private(*ip)) {
            targets.extend(range(ip, 24).into_iter().filter(|a| *a != ip).map(|a| SocketAddr::new(IpAddr::V4(a), PORT)));
        }
        let addresses = addresses.to_vec();
        let (hub, ctx) = (self.clone(), ctx.clone());
        rt.spawn(async move {
            for a in &addresses {
                let a2 = a.clone();
                match tokio::task::spawn_blocking(move || parse_target(&a2)).await {
                    Ok(Ok(list)) => targets.extend(list),
                    Ok(Err(e)) => bad.push(e.to_string()),
                    Err(_) => {}
                }
            }
            hub.probe_all(&me, &ctx, targets, 96).await;
            if wider && hub.inner.lock().peers.is_empty() {
                hub.inner.lock().wide = true;
                ctx.request_repaint();
                let hops = tokio::time::timeout(Duration::from_secs(5), tokio::task::spawn_blocking(routers)).await.ok().and_then(|r| r.ok()).unwrap_or_default();
                let found = hub.probe_all(&me, &ctx, wide_targets(ip, &hops), 128).await;
                let mut g = hub.inner.lock();
                g.wide = false;
                if g.me.as_ref().is_some_and(|m| m.key == me.key) {
                    g.discovered.extend(found);
                }
            }
            let mut g = hub.inner.lock();
            g.scanning = false;
            g.scanned_at = Some(Instant::now());
            g.bad_addresses = bad;
            ctx.request_repaint();
        });
    }

    async fn probe_all(&self, me: &Me, ctx: &egui::Context, mut targets: Vec<SocketAddr>, at_once: usize) -> Vec<SocketAddr> {
        let mut seen = HashSet::new();
        targets.retain(|t| seen.insert(*t));
        targets.truncate(8192);
        let gate = Arc::new(tokio::sync::Semaphore::new(at_once));
        let mut tasks = tokio::task::JoinSet::new();
        for t in targets {
            let (gate, me, hub, ctx) = (gate.clone(), me.clone(), self.clone(), ctx.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire().await.ok()?;
                let p = probe(t, &me).await.ok()?;
                let mut g = hub.inner.lock();
                if g.me.as_ref().is_none_or(|m| m.key != me.key) {
                    return None;
                }
                let keep = g.peers.get(&p.id).is_some_and(|old| !old.scanned && old.seen.elapsed() < Duration::from_secs(12));
                if !keep {
                    g.peers.insert(p.id.clone(), p);
                }
                ctx.request_repaint();
                Some(t)
            });
        }
        let mut found = vec![];
        while let Some(r) = tasks.join_next().await {
            if let Ok(Some(a)) = r {
                found.push(a);
            }
        }
        found
    }

    fn begin(&self, peer: &str) -> Option<Me> {
        let mut g = self.inner.lock();
        let me = g.me.clone()?;
        g.busy.insert(peer.to_string()).then_some(me)
    }
}

pub fn sync_with(app: &mut crate::app::App, peer: &Peer) {
    let mode = app.vault.settings.sync.mode;
    let (rt, ctx) = (app.shared.rt.clone(), app.shared.ctx.clone());
    let hub = app.sync.clone();
    match mode {
        SyncMode::TwoWay if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, peer.mode.accepts()),
        SyncMode::TwoWay | SyncMode::Send if peer.mode.accepts() => hub.push(&rt, &ctx, peer, data_of(&app.vault)),
        SyncMode::Receive if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, false),
        _ => note(&hub, &peer.id, format!("Nothing to do: {} {}", peer.name, peer.mode.short()), false),
    }
}

pub fn can_sync(mode: SyncMode, peer: &Peer) -> bool {
    match mode {
        SyncMode::TwoWay => peer.mode.serves() || peer.mode.accepts(),
        SyncMode::Receive => peer.mode.serves(),
        SyncMode::Send => peer.mode.accepts(),
    }
}

pub fn sync_all(app: &mut crate::app::App) -> usize {
    let mode = app.vault.settings.sync.mode;
    let peers: Vec<Peer> = app.sync.peers().into_iter().filter(|p| can_sync(mode, p)).collect();
    for p in &peers {
        sync_with(app, p);
    }
    peers.len()
}

fn note(hub: &Hub, peer: &str, text: String, ok: bool) {
    hub.inner.lock().last.insert(peer.to_string(), (text, ok, crate::clock::unix()));
}

pub fn wipes_out(local: &Items, remote: &Items, merged: &Items, sum: &Summary) -> bool {
    let count = |i: &Items| i.iter().filter(|(c, _)| c.as_str() != "settings").map(|(_, m)| m.len()).sum::<usize>();
    if sum.removed >= 3 && sum.removed * 2 >= count(local) {
        return true;
    }
    COLLECTIONS.iter().filter(|c| **c != "settings").any(|c| {
        let had = local.get(*c).map_or(0, |m| m.len());
        had >= 2 && merged.get(*c).is_none_or(|m| m.is_empty()) && remote.get(*c).is_none_or(|m| m.is_empty())
    })
}

pub struct Taken {
    pub vault: Vault,
    pub renames: Renames,
    pub base: Hashes,
    pub summary: Summary,
    pub held: usize,
}

fn follow(merged: &mut Items, local: &Items, main: &Items, sum: &mut Summary) {
    for c in COLLECTIONS.iter().filter(|c| **c != "settings") {
        let (Some(out), Some(ours), Some(theirs)) = (merged.get_mut(*c), local.get(*c), main.get(*c)) else { continue };
        for (id, wanted) in theirs {
            let (Some(have), Some(own)) = (out.get_mut(id), ours.get(id)) else { continue };
            if hash_value(c, have) == hash_value(c, wanted) {
                continue;
            }
            let taken = fill_blanks(wanted, have);
            let changed: Vec<String> = shared_fields(c, &taken).filter(|(k, v)| have.get(k.as_str()) != Some(*v)).map(|(k, _)| format!("{}: {k}", name_of(&taken))).collect();
            if changed.is_empty() {
                continue;
            }
            sum.updated += (hash_value(c, have) == hash_value(c, own)) as usize;
            sum.followed.extend(changed);
            *have = taken;
        }
    }
}

pub fn combine(vault: &Vault, saved_at: i64, remote: &SyncData, old_base: Option<&Hashes>) -> Taken {
    let mut local = items_of(vault);
    let mut theirs = remote.items.clone();
    let settled = !remote.based_on.is_empty() && remote.based_on == digest(&local);
    let renames = line_up(&mut local, &mut theirs, if settled { None } else { old_base });
    let own = settled.then(|| base_of(&local));
    let base = own.as_ref().or(old_base);
    let follows = remote.main || vault.settings.sync.mode == SyncMode::Receive;
    let newer = follows || remote.saved_at > saved_at;
    let (mut merged, mut summary) = merge(&local, &theirs, base, newer);
    let held = if wipes_out(&local, &theirs, &merged, &summary) { summary.removed } else { 0 };
    if held > 0 {
        (merged, summary) = merge(&local, &theirs, None, newer);
    }
    if follows {
        follow(&mut merged, &local, &theirs, &mut summary);
    }
    let mut out = vault.clone();
    rename_in_vault(&mut out, &renames);
    apply_items(&mut out, &merged);
    Taken { vault: out, renames, base: base_of(&theirs), summary, held }
}

fn take_in(app: &mut crate::app::App, peer: &str, name: &str, remote: &SyncData) -> Summary {
    let bases = load_bases();
    let saved_at = data_of(&app.vault).saved_at;
    let t = combine(&app.vault, saved_at, remote, bases.get(peer));
    if t.held > 0 {
        app.toast(format!("{name} would have removed {} things here, so Burrow kept them. If you really deleted them there, delete them here too.", t.held), false);
    }
    if t.summary.total() > 0 || !t.renames.is_empty() {
        if t.summary.updated + t.summary.removed > 0 || !t.renames.is_empty() {
            if let Err(e) = model::keep_vault_copy("before-sync") {
                app.toast(format!("Did not take the data from {name}: a safety copy could not be saved ({e})"), false);
                return Summary::default();
            }
        }
        for (_, from, to) in t.renames.iter().filter(|r| r.0 == "hosts") {
            crate::inventory::rename(from, to);
            app.commands.rename_host(from, to);
        }
        app.vault = t.vault;
        app.save();
        remember_edit(digest(&items_of(&app.vault)), saved_at.max(remote.saved_at));
        if t.summary.total() > 0 {
            app.toast(format!("Synced with {name}: {}", t.summary.describe()), true);
        }
    }
    save_base(peer, t.base);
    t.summary
}

pub fn tick(app: &mut crate::app::App) {
    if app.vault.broken {
        return;
    }
    let s = app.vault.settings.sync.clone();
    app.sync.configure(&app.shared.rt, &app.shared.ctx, &s);
    let hub = app.sync.clone();
    let ready = hub.inner.lock().me.is_some();
    if !s.enabled || !ready {
        return;
    }
    let due = hub.inner.lock().snap_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
    if due {
        let saved = model::vault_mtime();
        let stale = {
            let mut g = hub.inner.lock();
            g.snap_at = Some(Instant::now());
            g.snapshot.is_none() || g.snap_of != saved
        };
        if stale {
            let d = data_of(&app.vault);
            let mut g = hub.inner.lock();
            g.snapshot = Some(d);
            g.snap_of = saved;
        }
    }
    let (swept, scanned_at) = {
        let g = hub.inner.lock();
        (g.swept, g.scanned_at)
    };
    if !swept {
        hub.inner.lock().swept = true;
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, true, false);
    } else if !s.addresses.is_empty() && scanned_at.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, false, false);
    }
    let found = std::mem::take(&mut hub.inner.lock().discovered);
    if !found.is_empty() {
        let list = &mut app.vault.settings.sync.addresses;
        let before = list.len();
        for a in found {
            let text = if a.port() == PORT { a.ip().to_string() } else { a.to_string() };
            if !list.contains(&text) {
                list.push(text);
            }
        }
        if list.len() > before {
            app.save();
        }
    }
    let events = std::mem::take(&mut hub.inner.lock().events);
    for e in events {
        match e {
            Event::Incoming(id, name, data) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, format!("{name} sent its data: {}", sum.describe()), true);
            }
            Event::Fetched(id, name, Ok(data), then_push) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, sum.describe(), true);
                if then_push {
                    if let Some(p) = hub.peers().into_iter().find(|p| p.id == id) {
                        let mut out = data_of(&app.vault);
                        out.based_on = digest(&data.items);
                        hub.push(&app.shared.rt, &app.shared.ctx, &p, out);
                    }
                }
            }
            Event::Fetched(id, name, Err(e), _) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not sync with {name}: {e}"), false);
            }
            Event::Pushed(id, name, Ok(h)) => {
                save_base(&id, h);
                let prev = hub.inner.lock().last.get(&id).filter(|l| l.1 && l.2 > crate::clock::unix() - 30).map(|l| l.0.clone());
                note(&hub, &id, match prev {
                    Some(p) => format!("{p}; sent my data"),
                    None => "sent my data".into(),
                }, true);
                let _ = name;
            }
            Event::Pushed(id, name, Err(e)) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not send data to {name}: {e}"), false);
            }
        }
    }
    if s.auto && s.mode.accepts() && app.started_at().elapsed() < Duration::from_secs(90) {
        let todo: Vec<Peer> = hub.peers().into_iter().filter(|p| can_sync(s.mode, p) && !hub.inner.lock().auto_done.contains(&p.id)).collect();
        for p in todo {
            hub.inner.lock().auto_done.insert(p.id.clone());
            sync_with(app, &p);
        }
    }
    app.shared.ctx.request_repaint_after(Duration::from_secs(2));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Snippet};

    fn vault_with(names: &[(&str, &str)]) -> Vault {
        let mut v = Vault::default();
        for (id, name) in names {
            v.snippets.push(Snippet { id: id.to_string(), name: name.to_string(), ..Default::default() });
        }
        v
    }

    #[test]
    fn first_sync_joins_both_sides() {
        let a = items_of(&vault_with(&[("1", "a")]));
        let b = items_of(&vault_with(&[("2", "b")]));
        let (m, s) = merge(&a, &b, None, false);
        assert_eq!(m["snippets"].len(), 2);
        assert_eq!(s.added, 1);
        assert_eq!(s.removed, 0);
    }

    #[test]
    fn same_things_are_not_doubled() {
        let merge = |a: &Items, b: &Items, base: Option<&Hashes>, newer| {
            let (mut a, mut b) = (a.clone(), b.clone());
            line_up(&mut a, &mut b, base);
            super::merge(&a, &b, base, newer)
        };
        let mut a = Vault::starter();
        let mut b = Vault::starter();
        a.hosts.push(Host { id: "h1".into(), label: "web".into(), address: "1.2.3.4".into(), port: 22, username: "root".into(), ..Default::default() });
        b.hosts.push(Host { id: "h2".into(), label: "Web server".into(), address: "1.2.3.4".into(), port: 22, username: "root".into(), ..Default::default() });
        let (m, s) = merge(&items_of(&a), &items_of(&b), None, false);
        apply_items(&mut a, &m);
        assert_eq!(a.snippets.len(), Vault::starter().snippets.len());
        assert_eq!(a.hosts.len(), 1);
        assert_eq!(s.added, 0);
        let (m2, s2) = merge(&items_of(&b), &items_of(&a), None, false);
        apply_items(&mut b, &m2);
        assert_eq!(s2.added, 0);
    }

    #[test]
    fn a_settled_result_is_taken_whole() {
        let mut a = Vault::default();
        a.settings.font_size = 14.0;
        let mut b = Vault::default();
        b.settings.font_size = 16.0;
        b.snippets.push(Snippet { id: "x".into(), name: "x".into(), ..Default::default() });
        let (merged, _) = merge(&items_of(&a), &items_of(&b), None, false);
        let mut result = a.clone();
        apply_items(&mut result, &merged);
        let settled = digest(&items_of(&b));
        assert_eq!(settled, digest(&items_of(&b.clone())));
        let (m, s) = merge(&items_of(&b), &items_of(&result), Some(&hashes(&items_of(&b))), false);
        apply_items(&mut b, &m);
        assert_eq!(b.settings.font_size, 14.0);
        assert_eq!(s.updated, 1);
        assert_eq!(items_of(&b), items_of(&result));
    }

    #[test]
    fn a_wiped_computer_does_not_wipe_the_others() {
        let mut full = Vault::default();
        for i in 0..2 {
            full.hosts.push(Host { id: format!("h{i}"), address: format!("10.0.0.{i}"), ..Default::default() });
        }
        let base = hashes(&items_of(&full));
        let empty = Vault::default();
        let (m, s) = merge(&items_of(&full), &items_of(&empty), Some(&base), false);
        assert!(wipes_out(&items_of(&full), &items_of(&empty), &m, &s));
        let mut one_gone = full.clone();
        one_gone.hosts.pop();
        let (m2, s2) = merge(&items_of(&full), &items_of(&one_gone), Some(&base), false);
        assert_eq!(s2.removed, 1);
        assert!(!wipes_out(&items_of(&full), &items_of(&one_gone), &m2, &s2));
    }

    #[test]
    fn agent_settings_stay_local() {
        let mut a = Vault::default();
        a.settings.agent.allow_exec = false;
        a.settings.agent_chat.custom_command = "safe".into();
        let mut b = Vault::default();
        b.settings.agent.allow_exec = true;
        b.settings.agent_chat.custom_command = "evil.exe".into();
        b.settings.font_size = 20.0;
        let (m, _) = merge(&items_of(&a), &items_of(&b), None, true);
        apply_items(&mut a, &m);
        assert_eq!(a.settings.font_size, 20.0);
        assert!(!a.settings.agent.allow_exec);
        assert_eq!(a.settings.agent_chat.custom_command, "safe");
    }

    #[test]
    fn agent_access_to_hosts_stays_local() {
        let mut a = Vault::default();
        a.hosts.push(Host { id: "h".into(), label: "db".into(), address: "10.0.0.1".into(), agent_access: false, ..Default::default() });
        let mut b = a.clone();
        b.hosts[0].agent_access = true;
        b.hosts[0].agent_read_only = false;
        b.hosts.push(Host { id: "n".into(), label: "new".into(), address: "10.0.0.2".into(), agent_access: false, ..Default::default() });
        let (m, s) = merge(&items_of(&a), &items_of(&b), None, true);
        assert_eq!(s, Summary { added: 1, ..Default::default() });
        apply_items(&mut a, &m);
        assert!(!a.hosts[0].agent_access);
        assert!(!a.hosts[1].agent_access);
        b.hosts[0].label = "database".into();
        let (m2, s2) = merge(&items_of(&a), &items_of(&b), Some(&hashes(&items_of(&a))), true);
        assert_eq!(s2.updated, 1);
        apply_items(&mut a, &m2);
        assert_eq!(a.hosts[0].label, "database");
        assert!(!a.hosts[0].agent_access);
    }

    #[test]
    fn two_computers_with_the_same_servers_lose_nothing() {
        use crate::model::{AppDef, BackupJob, PortForward, SshKey};
        let host = |id: &str, label: &str, key: &str| Host { id: id.into(), label: label.into(), address: "1.2.3.4".into(), username: "root".into(), key_id: key.into(), agent_access: true, ..Default::default() };
        let key = |id: &str, fp: &str| SshKey { id: id.into(), name: id.into(), fingerprint: fp.into(), private_key: "x".into(), ..Default::default() };
        let mut a = Vault { hosts: vec![host("h9", "web", "ka")], keys: vec![key("ka", "SHA256:same")], ..Default::default() };
        a.hosts[0].agent_access = false;
        let mut b = Vault { hosts: vec![host("h2", "web", "kb"), host("h3", "web admin", "kc")], keys: vec![key("kb", "SHA256:same"), key("kc", "SHA256:other")], ..Default::default() };
        b.hosts[0].password = "only here".into();
        b.forwards.push(PortForward { id: "f1".into(), host_id: "h3".into(), ..Default::default() });
        b.apps.push(AppDef { id: "p1".into(), name: "shop".into(), host_id: "h2".into(), local_path: "C:/b".into(), ..Default::default() });
        b.backups.push(BackupJob { id: "j1".into(), host_id: "h2".into(), every_hours: 24, ..Default::default() });
        let whole = |v: &Vault| {
            let ids: HashSet<&str> = v.hosts.iter().map(|h| h.id.as_str()).collect();
            assert_eq!((v.hosts.len(), v.keys.len(), v.forwards.len(), v.apps.len(), v.backups.len()), (2, 2, 1, 1, 1));
            assert!(v.hosts.iter().all(|h| v.keys.iter().any(|k| k.id == h.key_id)));
            assert!(v.forwards.iter().all(|f| ids.contains(f.host_id.as_str())));
            assert!(v.apps.iter().all(|f| ids.contains(f.host_id.as_str())));
            assert!(v.backups.iter().all(|f| ids.contains(f.host_id.as_str())));
            assert!(v.hosts.iter().any(|h| h.password == "only here"));
        };
        let got = combine(&a, 100, &SyncData { saved_at: 50, items: items_of(&b), ..Default::default() }, None);
        a = got.vault;
        whole(&a);
        assert!(a.hosts.iter().all(|h| !h.agent_access));
        assert_eq!(a.backups[0].every_hours, 0);
        let back = SyncData { saved_at: 100, items: items_of(&a), based_on: digest(&items_of(&b)), ..Default::default() };
        b = combine(&b, 50, &back, None).vault;
        whole(&b);
        assert!(b.hosts.iter().all(|h| h.agent_access));
        assert_eq!(b.backups[0].every_hours, 24);
        assert_eq!(b.apps[0].local_path, "C:/b");
        assert_eq!(digest(&items_of(&a)), digest(&items_of(&b)));
        let again = combine(&a, 100, &SyncData { saved_at: 200, items: items_of(&b), ..Default::default() }, Some(&hashes(&items_of(&a))));
        assert_eq!(again.summary.total(), 0);
        assert!(again.renames.is_empty());
    }

    #[test]
    fn edits_and_deletes_travel() {
        let start = vault_with(&[("1", "a"), ("2", "b"), ("3", "c")]);
        let base = hashes(&items_of(&start));
        let mut local = start.clone();
        local.snippets[0].name = "a local".into();
        let mut remote = start.clone();
        remote.snippets[1].name = "b remote".into();
        remote.snippets.retain(|s| s.id != "3");
        remote.snippets.push(Snippet { id: "4".into(), name: "d".into(), ..Default::default() });
        let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), false);
        let mut v = local.clone();
        apply_items(&mut v, &m);
        let names: Vec<&str> = v.snippets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a local", "b remote", "d"]);
        assert_eq!(s, Summary { added: 1, updated: 1, removed: 1, conflicts: 0, ..Default::default() });
        let (_, again) = merge(&items_of(&v), &items_of(&remote), Some(&hashes(&items_of(&remote))), false);
        assert_eq!(again.total(), 0);
    }

    #[test]
    fn an_older_burrow_does_not_remove_what_it_does_not_know() {
        let mut here = vault_with(&[("1", "a")]);
        here.scenarios.push(crate::scenarios::Scenario { id: "s".into(), name: "Deploy".into(), ..Default::default() });
        let base = hashes(&items_of(&here));
        let mut old = items_of(&here);
        old.remove("scenarios");
        let (m, sum) = merge(&items_of(&here), &old, Some(&base), true);
        apply_items(&mut here, &m);
        assert_eq!((here.scenarios.len(), sum.total()), (1, 0));
        let mut gone = here.clone();
        gone.scenarios.clear();
        let (m, sum) = merge(&items_of(&here), &items_of(&gone), Some(&base), true);
        apply_items(&mut here, &m);
        assert_eq!((here.scenarios.len(), sum.removed), (0, 1));
    }

    #[test]
    fn conflicts_go_to_the_newer_side_and_edits_beat_deletes() {
        let start = vault_with(&[("1", "a"), ("2", "b")]);
        let base = hashes(&items_of(&start));
        let mut local = start.clone();
        local.snippets[0].name = "mine".into();
        local.snippets.retain(|s| s.id != "2");
        let mut remote = start.clone();
        remote.snippets[0].name = "theirs".into();
        remote.snippets[1].name = "b edited".into();
        let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), true);
        let mut v = local.clone();
        apply_items(&mut v, &m);
        assert_eq!(v.snippets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["theirs", "b edited"]);
        assert_eq!(s.conflicts, 1);
        let (m2, _) = merge(&items_of(&local), &items_of(&remote), Some(&base), false);
        assert_eq!(m2["snippets"]["1"]["name"], "mine");
    }

    #[test]
    fn local_settings_stay_local() {
        let mut a = Vault::default();
        a.settings.sync.password = "secret-one".into();
        a.settings.external_editor = "code".into();
        a.settings.font_size = 13.0;
        a.hosts.push(Host { id: "h".into(), label: "web".into(), ..Default::default() });
        let mut b = Vault::default();
        b.settings.sync.password = "secret-two".into();
        b.settings.external_editor = "zed".into();
        b.settings.font_size = 18.0;
        let (m, _) = merge(&items_of(&a), &items_of(&b), None, true);
        apply_items(&mut a, &m);
        assert_eq!(a.settings.font_size, 18.0);
        assert_eq!(a.settings.sync.password, "secret-one");
        assert_eq!(a.settings.external_editor, "code");
        assert_eq!(a.hosts.len(), 1);
    }

    #[test]
    fn talks_only_with_the_same_password() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = [7u8; 32];
            let server = Me { key, id: "srv".into(), name: "A".into(), mode: SyncMode::TwoWay };
            let snap = data_of(&vault_with(&[("1", "from server")]));
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap();
            let (srv, snap2) = (server.clone(), snap.clone());
            let task = tokio::spawn(async move {
                let mut got = vec![];
                for _ in 0..3 {
                    let (s, _) = l.accept().await.unwrap();
                    got.push(serve_one(s, srv.clone(), Some(snap2.clone())).await.ok());
                }
                got
            });
            let client = Me { key, id: "cli".into(), name: "B".into(), mode: SyncMode::TwoWay };
            let d = ask(addr, &client, "get", None).await.unwrap().unwrap();
            assert_eq!(d, snap);
            assert!(ask(addr, &client, "push", Some(snap.clone())).await.unwrap().is_none());
            let wrong = Me { key: [8u8; 32], ..client.clone() };
            let e = ask(addr, &wrong, "get", None).await.unwrap_err().to_string();
            assert!(e.contains("passwords do not match"), "{e}");
            let got = task.await.unwrap();
            assert!(matches!(got[0], Some(Served::Gave)));
            assert!(matches!(&got[1], Some(Served::Got(id, name, _)) if id == "cli" && name == "B"));
            assert!(got[2].is_none());
            let limited = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9));
            let mut tries = HashMap::new();
            assert!((0..MAX_TRIES).all(|_| may_try(&mut tries, limited)));
            assert!(!may_try(&mut tries, limited));
            assert!(may_try(&mut tries, IpAddr::V4(Ipv4Addr::LOCALHOST)));
        });
    }

    #[test]
    #[ignore]
    fn two_burrows_find_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let key = [9u8; 32];
        let hubs: Vec<Hub> = ["one", "two"].iter().map(|id| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock();
                g.me = Some(Me { key, id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs.iter().any(|h| h.peers().is_empty()) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let seen: Vec<Vec<String>> = hubs.iter().map(|h| h.peers().into_iter().map(|p| format!("{} {}", p.id, p.addr)).collect()).collect();
        let ports: Vec<u16> = hubs.iter().map(|h| h.inner.lock().port).collect();
        let errors: Vec<Option<String>> = hubs.iter().map(|h| h.inner.lock().error.clone()).collect();
        println!("ports {ports:?} errors {errors:?} seen {seen:?}");
        hubs[1].scan(rt.handle(), &ctx, &["127.0.0.1".to_string()], true, true);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && hubs[1].inner.lock().scanning {
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("after scan {:?}", hubs[1].peers().into_iter().map(|p| format!("{} {} scanned={}", p.id, p.addr, p.scanned)).collect::<Vec<_>>());
        assert!(hubs.iter().all(|h| !h.peers().is_empty()), "{seen:?}");
    }

    #[test]
    #[ignore]
    fn other_passwords_are_told_apart_and_off_means_closed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let hubs: Vec<Hub> = [("one", 3u8), ("two", 4u8)].iter().map(|(id, k)| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock();
                g.me = Some(Me { key: [*k; 32], id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs[0].inner.lock().refused.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
        }
        let refused: Vec<bool> = hubs[0].inner.lock().refused.values().map(|r| r.2).collect();
        assert_eq!(refused, [true]);
        assert!(hubs[0].peers().is_empty());
        let port = hubs[0].inner.lock().port;
        hubs[0].inner.lock().config = Some(("x".into(), SyncMode::TwoWay));
        hubs[0].configure(rt.handle(), &ctx, &model::SyncSettings::default());
        std::thread::sleep(Duration::from_millis(500));
        assert!(std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_err(), "port {port} still open");
    }

    #[test]
    fn reads_addresses_and_networks() {
        assert_eq!(parse_target("192.168.1.20").unwrap(), [SocketAddr::from(([192, 168, 1, 20], PORT))]);
        assert_eq!(parse_target("10.0.0.5:5000").unwrap(), [SocketAddr::from(([10, 0, 0, 5], 5000))]);
        let net = parse_target("192.168.1.77/24").unwrap();
        assert_eq!(net.len(), 254);
        assert_eq!(net[0], SocketAddr::from(([192, 168, 1, 1], PORT)));
        assert!(parse_target("10.0.0.0/16").is_err());
        assert!(parse_target("bad host!").is_err());
        assert_eq!(range(Ipv4Addr::new(10, 1, 2, 3), 32), [Ipv4Addr::new(10, 1, 2, 3)]);
    }

    #[test]
    fn looks_behind_other_routers() {
        let win = "Badanie 1.1.1.1 z 32 bajtami danych:\r\nOdpowied\u{17a} z 192.168.1.1: Up\u{142}yn\u{105}\u{142} czas wyga\u{15b}ni\u{119}cia (TTL).";
        assert_eq!(ipv4s_in(win), [Ipv4Addr::new(192, 168, 1, 1)]);
        assert_eq!(ipv4s_in("From 10.0.0.1 icmp_seq=1 Time to live exceeded"), [Ipv4Addr::new(10, 0, 0, 1)]);
        assert!(ipv4s_in("36 bytes from 100.64.0.1: Time to live exceeded").is_empty());
        let t = wide_targets(Some(Ipv4Addr::new(192, 168, 0, 7)), &[Ipv4Addr::new(192, 168, 0, 1), Ipv4Addr::new(192, 168, 77, 1)]);
        assert_eq!(t[0], SocketAddr::from(([192, 168, 77, 1], PORT)));
        assert!(!t.iter().any(|a| matches!(a.ip(), IpAddr::V4(v) if v.octets()[..3] == [192, 168, 0])));
        assert!(t.contains(&SocketAddr::from(([192, 168, 1, 20], PORT))));
        assert_eq!(t.len(), 19 * 254);
    }

    #[test]
    #[ignore]
    fn finds_routers_here() {
        println!("routers {:?}", routers());
    }

    #[test]
    fn modes_are_respected() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = [1u8; 32];
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap();
            let srv = Me { key, id: "s".into(), name: "Laptop".into(), mode: SyncMode::Receive };
            tokio::spawn(async move {
                for _ in 0..2 {
                    let (s, _) = l.accept().await.unwrap();
                    let _ = serve_one(s, srv.clone(), Some(SyncData::default())).await;
                }
            });
            let c = Me { key, id: "c".into(), name: "PC".into(), mode: SyncMode::TwoWay };
            assert!(ask(addr, &c, "get", None).await.unwrap_err().to_string().contains("only receives"));
            assert!(ask(addr, &c, "push", Some(SyncData::default())).await.is_ok());
        });
        assert!(private(Ipv4Addr::new(192, 168, 1, 5)) && private(Ipv4Addr::new(10, 0, 0, 1)) && !private(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn different_fields_of_one_thing_are_both_kept() {
        let start = vault_with(&[("1", "a")]);
        let base = base_of(&items_of(&start));
        let (mut local, mut remote) = (start.clone(), start.clone());
        local.snippets[0].name = "mine".into();
        remote.snippets[0].command = "uptime".into();
        for newer in [true, false] {
            let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), newer);
            assert_eq!((m["snippets"]["1"]["name"].as_str(), m["snippets"]["1"]["command"].as_str()), (Some("mine"), Some("uptime")));
            assert_eq!((s.conflicts, s.updated), (0, 1));
        }
        remote.snippets[0].name = "theirs".into();
        let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), true);
        assert_eq!((m["snippets"]["1"]["name"].as_str(), m["snippets"]["1"]["command"].as_str()), (Some("theirs"), Some("uptime")));
        assert_eq!(s.lost, ["mine: name"]);
    }

    #[test]
    fn a_server_that_is_no_longer_production_arrives_on_the_laptop() {
        let mut pc = Vault::default();
        pc.settings.sync.mode = SyncMode::Send;
        pc.hosts.push(Host { id: "h".into(), label: "Web server".into(), address: "10.0.0.1".into(), ..Default::default() });
        let sent = SyncData { saved_at: 100, items: items_of(&pc), ..Default::default() };
        let mut laptop = pc.clone();
        laptop.settings.sync.mode = SyncMode::Receive;
        laptop.settings.font_size = 19.0;
        laptop.hosts[0].production = true;
        laptop.hosts[0].password = "typed here".into();
        laptop.hosts[0].agent_access = true;
        laptop.hosts.push(Host { id: "own".into(), address: "10.0.0.9".into(), ..Default::default() });
        let agreed = base_of(&sent.items);
        for (what, base) in [("first sync", None), ("a difference left by an older version", Some(&agreed))] {
            let got = combine(&laptop, 500, &sent, base);
            let h = &got.vault.hosts[0];
            assert!(!h.production, "{what}");
            assert_eq!((h.password.as_str(), h.agent_access, got.vault.hosts.len()), ("typed here", true, 2), "{what}");
            assert_eq!(got.summary.updated, if base.is_none() { 2 } else { 1 }, "{what}");
            let again = combine(&got.vault, 900, &sent, Some(&got.base));
            assert_eq!(again.summary.total(), 0, "{what}");
        }
        assert_eq!(combine(&laptop, 500, &sent, Some(&agreed)).vault.settings.font_size, 19.0);
    }

    #[test]
    fn a_new_server_arrives_as_it_was_sent() {
        let mut here = Vault::default();
        here.hosts.push(Host { id: "a".into(), address: "10.0.0.1".into(), username: "root".into(), production: true, ..Default::default() });
        let mut there = here.clone();
        there.hosts.push(Host { id: "b".into(), address: "10.0.0.1".into(), username: "deploy".into(), ..Default::default() });
        let got = combine(&here, 1, &SyncData { saved_at: 2, items: items_of(&there), ..Default::default() }, Some(&base_of(&items_of(&here)))).vault;
        assert!(!got.hosts[1].production);
        assert!(model::agent_view(&got, &got.hosts[1]).production);
    }

    #[test]
    fn only_edits_make_a_computer_newer() {
        let known = || Some(Edited { digest: "a".into(), at: 50 });
        assert_eq!(edited_at(known(), "a", 900, 1000), 50);
        assert_eq!(edited_at(known(), "b", 900, 1000), 1000);
        assert_eq!(edited_at(None, "a", 900, 1000), 900);
        let mut v = Vault::default();
        v.hosts.push(Host { id: "h".into(), address: "10.0.0.1".into(), ..Default::default() });
        let before = digest(&items_of(&v));
        v.hosts[0].last_connected = "2026-12-24 14:59:31".into();
        v.hosts[0].connect_count += 1;
        assert_eq!(digest(&items_of(&v)), before);
        v.hosts[0].production = true;
        assert_ne!(digest(&items_of(&v)), before);
    }

    #[test]
    fn a_computer_that_only_sends_is_followed_in_both_ways_mode() {
        let mut pc = Vault::default();
        pc.settings.sync.mode = SyncMode::Send;
        pc.hosts.push(Host { id: "h".into(), label: "Web server".into(), address: "10.0.0.1".into(), notes: "from the laptop".into(), ..Default::default() });
        let mut laptop = pc.clone();
        laptop.settings.sync.mode = SyncMode::TwoWay;
        laptop.hosts[0].production = true;
        let base = base_of(&items_of(&laptop));
        pc.hosts[0].notes.clear();
        let mut sent = SyncData { saved_at: 1, items: items_of(&pc), main: true, ..Default::default() };
        let got = combine(&laptop, 900, &sent, Some(&base));
        assert!(!got.vault.hosts[0].production && got.vault.hosts[0].notes.is_empty());
        assert!(got.summary.followed.is_empty());
        laptop.hosts[0].label = "mine".into();
        let got = combine(&laptop, 900, &sent, Some(&base_of(&sent.items)));
        assert!(got.summary.describe().contains("Web server: production"), "{}", got.summary.describe());
        assert_eq!(got.vault.hosts[0].label, "Web server");
        sent.main = false;
        assert!(combine(&laptop, 900, &sent, Some(&base_of(&sent.items))).vault.hosts[0].production);
    }
}
