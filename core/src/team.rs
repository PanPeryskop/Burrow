use crate::folder_sync::{self, Copy, Stamp, Stamps};
use crate::lan_sync::Items;
use crate::model::{self, Host, TeamMember, TeamSettings, Vault};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub static ABANDONED: parking_lot::Mutex<BTreeSet<PathBuf>> = parking_lot::Mutex::new(BTreeSet::new());

const KIND: &str = "burrow-team-1";

const ENDING: &str = ".burrow-team";

const MAX_FILE: u64 = 16 * 1024 * 1024;

const MAX_MEMBERS: usize = 100;

pub const LOOK_EVERY: Duration = Duration::from_secs(if cfg!(any(test, feature = "testing")) { 1 } else { 15 });

pub const LEFT: &str = "Removed from team";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Shared {
    label: String,
    address: String,
    port: u16,
    group: String,
    tags: Vec<String>,
    color: [u8; 3],
    notes: String,
    jump_host: String,
    production: bool,
    mac: String,
}

impl Shared {
    fn of(h: &Host) -> Shared {
        Shared { label: h.label.clone(), address: h.address.clone(), port: h.port, group: h.group.clone(), tags: h.tags.clone(), color: h.color, notes: h.notes.clone(), jump_host: h.jump_host.clone(), production: h.production, mac: h.mac.clone() }
    }

    fn good(&self) -> bool {
        let one_line = |s: &str| s.len() < 1000 && !s.chars().any(|c| c.is_control());
        let address = self.address.trim();
        !address.is_empty() && !address.starts_with('-') && !address.contains(char::is_whitespace) && self.port > 0 && [&self.label, &self.address, &self.group, &self.jump_host, &self.mac].iter().all(|s| one_line(s)) && self.tags.iter().all(|t| one_line(t))
    }

    fn put(&self, h: &mut Host) {
        h.label = self.label.clone();
        h.address = self.address.clone();
        h.port = self.port;
        h.group = self.group.clone();
        h.tags = self.tags.clone();
        h.color = self.color;
        h.notes = self.notes.clone();
        h.production = self.production;
        h.mac = self.mac.clone();
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Login {
    username: String,
    password: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Letter {
    pub copy: Copy,
    pub logins: BTreeMap<String, Login>,
    pub removed: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Envelope {
    pub kind: String,
    pub name: String,
    to: String,
    verify: String,
    pub data: String,
    signature: String,
}

impl Envelope {
    fn id(&self) -> String {
        id_of(&self.to, &self.verify)
    }

    fn signed(&self) -> Vec<u8> {
        serde_json::to_vec(&(KIND, &self.name, &self.to, &self.verify, &self.data)).unwrap_or_default()
    }

    fn check(&self) -> Result<()> {
        if self.kind != KIND {
            bail!("it was made by a different version of Burrow");
        }
        let key: [u8; 32] = B64.decode(&self.verify)?.try_into().map_err(|_| anyhow!("its key is damaged"))?;
        let signature = ed25519_dalek::Signature::from_slice(&B64.decode(&self.signature)?)?;
        VerifyingKey::from_bytes(&key)?.verify(&self.signed(), &signature).map_err(|_| anyhow!("somebody changed it, the signature does not match"))
    }
}

fn id_of(to: &str, verify: &str) -> String {
    let d = sha2::Sha256::digest(serde_json::to_vec(&(KIND, to, verify)).unwrap_or_default());
    d[..16].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn code(id: &str) -> String {
    id.as_bytes().chunks(4).take(6).map(|c| String::from_utf8_lossy(c).to_uppercase()).collect::<Vec<_>>().join(" ")
}

fn signing_key(t: &TeamSettings) -> Result<SigningKey> {
    let seed: [u8; 32] = B64.decode(&t.sign_key).ok().and_then(|s| s.try_into().ok()).ok_or_else(|| anyhow!("Your team key is damaged"))?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn verify_text(t: &TeamSettings) -> Result<String> {
    Ok(B64.encode(signing_key(t)?.verifying_key().to_bytes()))
}

pub fn new_identity(t: &mut TeamSettings) {
    use rand::RngCore;
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    t.open_key = crate::sealed::new_key();
    t.sign_key = B64.encode(seed);
    t.id = crate::sealed::public(&t.open_key).and_then(|to| Ok(id_of(&to, &verify_text(t)?))).unwrap_or_default();
}

pub fn wrap(t: &TeamSettings, letter: &Letter) -> Result<Vec<u8>> {
    let own = crate::sealed::public(&t.open_key)?;
    let to: BTreeSet<String> = t.members.iter().map(|m| m.to.clone()).chain([own.clone()]).collect();
    let data = crate::sealed::seal_for(&to.into_iter().collect::<Vec<_>>(), &serde_json::to_vec(letter)?)?;
    let mut e = Envelope { kind: KIND.into(), name: t.name.trim().to_string(), to: own, verify: verify_text(t)?, data: B64.encode(data), signature: String::new() };
    e.signature = B64.encode(signing_key(t)?.sign(&e.signed()).to_bytes());
    Ok(serde_json::to_vec_pretty(&e)?)
}

pub fn file_of(id: &str) -> String {
    format!("{id}{ENDING}")
}

type Seen = BTreeSet<(String, u64, Option<std::time::SystemTime>)>;

pub fn listing(dir: &Path) -> Result<Seen> {
    let mut out = Seen::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("Cannot open {}", dir.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with(ENDING) {
            let m = e.metadata()?;
            out.insert((name, m.len(), m.modified().ok()));
        }
    }
    Ok(out)
}

#[derive(Default)]
pub struct Read {
    pub letters: Vec<(TeamMember, Letter)>,
    pub waiting: Vec<TeamMember>,
    pub closed: Vec<String>,
    pub problems: Vec<String>,
    pub seen: Seen,
    pub git: bool,
    pub own_exists: bool,
}

pub fn read_all(dir: &Path, t: &TeamSettings) -> Result<Read> {
    let mut out = Read { seen: listing(dir)?, git: in_git(dir), own_exists: dir.join(file_of(&t.id)).exists(), ..Default::default() };
    for (name, size, _) in out.seen.iter().take(MAX_MEMBERS) {
        let mut one = || -> Result<()> {
            if *size > MAX_FILE {
                bail!("it is too big");
            }
            let e: Envelope = serde_json::from_slice(&std::fs::read(dir.join(name))?).map_err(|_| anyhow!("it is not complete"))?;
            e.check()?;
            let id = e.id();
            if id == t.id {
                return Ok(());
            }
            if *name != file_of(&id) {
                bail!("it was renamed");
            }
            let shown: String = e.name.chars().filter(|c| !c.is_control()).take(60).collect();
            let card = TeamMember { id, name: if shown.trim().is_empty() { "No name".into() } else { shown }, to: e.to.clone(), verify: e.verify.clone() };
            if !t.members.iter().any(|m| m.id == card.id) {
                if !t.removed.contains(&card.id) {
                    out.waiting.push(card);
                }
                return Ok(());
            }
            match crate::sealed::open_with(&t.open_key, &B64.decode(&e.data)?)? {
                Some(text) => out.letters.push((card, serde_json::from_slice(&text)?)),
                None => out.closed.push(card.name),
            }
            Ok(())
        };
        if let Err(e) = one() {
            out.problems.push(format!("{name}: {e}"));
        }
    }
    Ok(out)
}

pub fn alive(stamps: &Stamps) -> BTreeSet<String> {
    stamps.get("hosts").into_iter().flatten().filter(|(_, s)| s.hash.is_some()).map(|(id, _)| id.clone()).collect()
}

pub fn shared_ids(v: &Vault, stamps: &Stamps, me: &str) -> BTreeSet<String> {
    let t = &v.settings.team;
    let known = alive(stamps);
    let foreign = |id: &String| stamps["hosts"].get(id).is_some_and(|s| s.by != me);
    v.hosts
        .iter()
        .filter(|h| known.contains(&h.id) || (t.groups.contains(&h.group) && h.group != LEFT && Shared::of(h).good() && !v.hosts.iter().any(|o| o.id != h.id && known.contains(&o.id) && foreign(&o.id) && model::same_address(o, h))))
        .map(|h| h.id.clone())
        .collect()
}

fn items_of(v: &Vault, ids: &BTreeSet<String>) -> Items {
    let list = v
        .hosts
        .iter()
        .filter(|h| ids.contains(&h.id))
        .map(|h| {
            let mut s = Shared::of(h);
            if !ids.contains(&s.jump_host) {
                s.jump_host.clear();
            }
            (h.id.clone(), serde_json::to_value(s).unwrap_or_default())
        })
        .collect();
    [("hosts".to_string(), list)].into()
}

pub struct Round {
    pub vault: Vault,
    pub stamps: Stamps,
    pub renames: Vec<(String, String)>,
    pub news: Vec<String>,
    pub changed: usize,
}

pub fn round(vault: &Vault, old: &Stamps, letters: &[(TeamMember, Letter)], now: i64) -> Round {
    let me = vault.settings.team.id.clone();
    let mut stamps = old.clone();
    stamps.entry("hosts".into()).or_default();
    let ids = shared_ids(vault, &stamps, &me);
    let mut items = items_of(vault, &ids);
    let known = alive(&stamps);
    let lost: Vec<&String> = known.iter().filter(|id| !ids.contains(*id)).collect();
    if lost.len() >= 3 && lost.len() * 2 >= known.len() {
        let list = stamps.get_mut("hosts").unwrap();
        lost.iter().for_each(|id| {
            list.remove(*id);
        });
    }
    folder_sync::observe(&mut stamps, &items, &me, now, None);
    let mut copies: Vec<Copy> = letters.iter().map(|(_, l)| l.copy.clone()).collect();
    for c in &mut copies {
        let list = c.items.entry("hosts".into()).or_default();
        list.retain(|_, v| serde_json::from_value::<Shared>(v.clone()).is_ok_and(|s| s.good()));
        c.items.retain(|k, _| k == "hosts");
        c.stamps.retain(|k, _| k == "hosts");
    }
    let theirs = folder_sync::latest(&copies);
    let before = items.clone();
    let summary = folder_sync::merge(&mut items, &mut stamps, &theirs);
    let name_of = |id: &str| letters.iter().find(|(m, _)| m.id == id).map(|(m, _)| m.name.clone()).unwrap_or_else(|| "The team".into());
    let mut out = vault.clone();
    let (mut renames, mut news) = (vec![], vec![]);
    let merged = &items["hosts"];
    for (id, value) in merged {
        if before["hosts"].get(id) == Some(value) {
            continue;
        }
        let Ok(s) = serde_json::from_value::<Shared>(value.clone()) else { continue };
        let others = out.hosts.clone();
        let new = !others.iter().any(|h| h.id == *id);
        if new {
            let mut h = Host { id: id.clone(), ..Default::default() };
            s.put(&mut h);
            if let Some(o) = others.iter().find(|o| model::same_address(o, &h)) {
                h.username = o.username.clone();
                h.password = o.password.clone();
                h.key_id = o.key_id.clone();
                h.use_agent = o.use_agent;
                h.agent_confirm = o.agent_confirm;
            }
            let production = h.production;
            model::limit_like(&others, &mut h);
            h.production = production;
            out.hosts.push(h);
        }
        let Some(h) = out.hosts.iter_mut().find(|h| h.id == *id) else { continue };
        if !new && (h.address.trim() != s.address.trim() || h.port != s.port) {
            news.push(format!("{} changed the address of {} from {}:{} to {}:{}. {}", name_of(&stamps["hosts"][id].by), h.display_name(), h.address, h.port, s.address, s.port, if h.password.is_empty() { "Check it with them before you type a password there." } else { "Burrow removed your saved password for it, so it can't go to the wrong server. Check the new address with them, then type the password again." }));
            h.password.clear();
        }
        s.put(h);
        if merged.contains_key(&s.jump_host) || merged.contains_key(&h.jump_host) {
            h.jump_host = s.jump_host.clone();
        }
    }
    for id in before["hosts"].keys().filter(|id| !merged.contains_key(*id)) {
        let to = model::new_id();
        if let Some(h) = out.hosts.iter_mut().find(|h| h.id == *id) {
            h.group = LEFT.into();
            news.push(format!("{} took {} out of the team. It is in the group \"{LEFT}\" now.", name_of(&stamps["hosts"][id].by), h.display_name()));
        }
        renames.push((id.clone(), to));
    }
    crate::lan_sync::rename_in_vault(&mut out, &renames.iter().map(|(a, b)| ("hosts", a.clone(), b.clone())).collect());
    let team = alive(&stamps);
    for (_, l) in letters {
        for (id, login) in l.logins.iter().filter(|(id, _)| team.contains(*id)) {
            if let Some(h) = out.hosts.iter_mut().find(|h| h.id == *id) {
                let fresh = h.username.is_empty() && h.password.is_empty() && h.key_id.is_empty();
                if fresh && !login.username.contains(char::is_control) {
                    h.username = login.username.clone();
                    h.password = login.password.clone();
                }
            }
        }
    }
    let list = stamps.get_mut("hosts").unwrap();
    let now_items = items_of(&out, &team);
    for (id, v) in &now_items["hosts"] {
        if let Some(s) = list.get_mut(id) {
            s.hash = Some(crate::lan_sync::hash_value("hosts", v));
        }
    }
    Round { vault: out, stamps, renames, news, changed: summary.added + summary.updated }
}

pub fn letter(v: &Vault, stamps: &Stamps) -> Letter {
    let t = &v.settings.team;
    let ids = alive(stamps);
    let logins = if t.passwords {
        v.hosts.iter().filter(|h| ids.contains(&h.id) && !(h.username.is_empty() && h.password.is_empty())).map(|h| (h.id.clone(), Login { username: h.username.clone(), password: h.password.clone() })).collect()
    } else {
        BTreeMap::new()
    };
    Letter { copy: Copy { by: t.id.clone(), name: t.name.clone(), items: items_of(v, &ids), stamps: stamps.clone() }, logins, removed: t.removed.clone() }
}

pub fn digest(t: &TeamSettings, l: &Letter) -> String {
    let to: BTreeSet<&String> = t.members.iter().map(|m| &m.id).collect();
    let d = sha2::Sha256::digest(serde_json::to_vec(&(&t.name, to, l)).unwrap_or_default());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn stop(v: &mut Vault, stamps: &mut Stamps, ids: &BTreeSet<String>, now: i64) -> Vec<(String, String)> {
    let me = v.settings.team.id.clone();
    let list = stamps.entry("hosts".into()).or_default();
    let at = now.max(list.values().map(|s| s.at).max().unwrap_or(0).saturating_add(1));
    let mut renames = vec![];
    for id in ids {
        if let Some(s) = list.get_mut(id).filter(|s| s.hash.is_some()) {
            *s = Stamp { at, by: me.clone(), hash: None, ..Default::default() };
            renames.push((id.clone(), model::new_id()));
        }
    }
    crate::lan_sync::rename_in_vault(v, &renames.iter().map(|(a, b)| ("hosts", a.clone(), b.clone())).collect());
    renames
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut c = std::process::Command::new("git");
    c.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow!("Git is not installed on this computer") } else { e.into() })?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let tail: Vec<&str> = text.lines().rev().take(4).collect();
        bail!("git {}: {}", args[0], tail.into_iter().rev().collect::<Vec<_>>().join(" "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn in_git(dir: &Path) -> bool {
    dir.ancestors().any(|d| d.join(".git").exists())
}

fn has_origin(dir: &Path) -> Result<bool> {
    Ok(git(dir, &["remote"])?.lines().any(|r| r == "origin"))
}

pub fn pull(dir: &Path) -> Result<()> {
    if !has_origin(dir)? {
        return Ok(());
    }
    git(dir, &["fetch", "--quiet", "origin"])?;
    let branch = git(dir, &["symbolic-ref", "--short", "HEAD"])?;
    if git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{branch}")]).is_ok() {
        git(dir, &["pull", "--rebase", "--autostash", "--quiet", "origin", &branch])?;
    }
    Ok(())
}

pub fn send(dir: &Path, file: &str, name: &str) -> Result<()> {
    git(dir, &["add", "--", file])?;
    if !git(dir, &["status", "--porcelain", "--", file])?.is_empty() {
        git(dir, &["commit", "--quiet", "-m", &format!("Burrow: servers from {name}"), "--", file])?;
    }
    if !has_origin(dir)? {
        bail!("This git folder has no remote called origin, so nothing was sent. Add one with git remote add origin.");
    }
    if git(dir, &["push", "--quiet", "-u", "origin", "HEAD"]).is_err() {
        pull(dir)?;
        git(dir, &["push", "--quiet", "-u", "origin", "HEAD"])?;
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub id: String,
    pub stamps: Stamps,
    pub written: String,
}

pub fn memory_path() -> PathBuf {
    model::data_dir().join("team.json")
}

pub fn load_memory(id: &str) -> Memory {
    std::fs::read(memory_path()).ok().and_then(|d| serde_json::from_slice::<Memory>(&d).ok()).filter(|m| m.id == id).unwrap_or_else(|| Memory { id: id.into(), ..Default::default() })
}

pub fn save_memory(m: &Memory) {
    if let Ok(d) = serde_json::to_vec(m) {
        let _ = crate::secure::write_private(&memory_path(), &d);
    }
}

pub fn ready(t: &TeamSettings) -> bool {
    t.on && !t.folder.trim().is_empty() && !t.id.is_empty() && !t.name.trim().is_empty()
}

pub fn write_own(dir: &Path, t: &TeamSettings, letter: &Letter) -> Result<()> {
    let text = wrap(t, letter)?;
    let left = ABANDONED.lock();
    if left.contains(&dir.join(file_of(&t.id))) {
        return Ok(());
    }
    folder_sync::write_whole(dir, &file_of(&t.id), &text)
}
