use crate::app::App;
use crate::folder_sync::{self, Copy, Stamp, Stamps};
use crate::job::Job;
use crate::lan_sync::Items;
use crate::model::{self, Host, TeamMember, TeamSettings, Vault};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use egui::RichText;
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

static ABANDONED: parking_lot::Mutex<BTreeSet<PathBuf>> = parking_lot::Mutex::new(BTreeSet::new());

const KIND: &str = "burrow-team-1";
const ENDING: &str = ".burrow-team";
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_MEMBERS: usize = 100;
const LOOK_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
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
    copy: Copy,
    logins: BTreeMap<String, Login>,
    removed: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Envelope {
    kind: String,
    name: String,
    to: String,
    verify: String,
    data: String,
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

fn verify_text(t: &TeamSettings) -> Result<String> {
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

fn wrap(t: &TeamSettings, letter: &Letter) -> Result<Vec<u8>> {
    let own = crate::sealed::public(&t.open_key)?;
    let to: BTreeSet<String> = t.members.iter().map(|m| m.to.clone()).chain([own.clone()]).collect();
    let data = crate::sealed::seal_for(&to.into_iter().collect::<Vec<_>>(), &serde_json::to_vec(letter)?)?;
    let mut e = Envelope { kind: KIND.into(), name: t.name.trim().to_string(), to: own, verify: verify_text(t)?, data: B64.encode(data), signature: String::new() };
    e.signature = B64.encode(signing_key(t)?.sign(&e.signed()).to_bytes());
    Ok(serde_json::to_vec_pretty(&e)?)
}

fn file_of(id: &str) -> String {
    format!("{id}{ENDING}")
}

type Seen = BTreeSet<(String, u64, Option<std::time::SystemTime>)>;

fn listing(dir: &Path) -> Result<Seen> {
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
struct Read {
    letters: Vec<(TeamMember, Letter)>,
    waiting: Vec<TeamMember>,
    closed: Vec<String>,
    problems: Vec<String>,
    seen: Seen,
    git: bool,
    own_exists: bool,
}

fn read_all(dir: &Path, t: &TeamSettings) -> Result<Read> {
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

fn alive(stamps: &Stamps) -> BTreeSet<String> {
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

fn letter(v: &Vault, stamps: &Stamps) -> Letter {
    let t = &v.settings.team;
    let ids = alive(stamps);
    let logins = if t.passwords {
        v.hosts.iter().filter(|h| ids.contains(&h.id) && !(h.username.is_empty() && h.password.is_empty())).map(|h| (h.id.clone(), Login { username: h.username.clone(), password: h.password.clone() })).collect()
    } else {
        BTreeMap::new()
    };
    Letter { copy: Copy { by: t.id.clone(), name: t.name.clone(), items: items_of(v, &ids), stamps: stamps.clone() }, logins, removed: t.removed.clone() }
}

fn digest(t: &TeamSettings, l: &Letter) -> String {
    let to: BTreeSet<&String> = t.members.iter().map(|m| &m.id).collect();
    let d = sha2::Sha256::digest(serde_json::to_vec(&(&t.name, to, l)).unwrap_or_default());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn stop(v: &mut Vault, stamps: &mut Stamps, ids: &BTreeSet<String>, now: i64) -> Vec<(String, String)> {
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

fn git(dir: &Path, args: &[&str]) -> Result<String> {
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

fn in_git(dir: &Path) -> bool {
    dir.ancestors().any(|d| d.join(".git").exists())
}

fn has_origin(dir: &Path) -> Result<bool> {
    Ok(git(dir, &["remote"])?.lines().any(|r| r == "origin"))
}

fn pull(dir: &Path) -> Result<()> {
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

fn send(dir: &Path, file: &str, name: &str) -> Result<()> {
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
struct Memory {
    id: String,
    stamps: Stamps,
    written: String,
}

fn memory_path() -> PathBuf {
    model::data_dir().join("team.json")
}

fn load_memory(id: &str) -> Memory {
    std::fs::read(memory_path()).ok().and_then(|d| serde_json::from_slice::<Memory>(&d).ok()).filter(|m| m.id == id).unwrap_or_else(|| Memory { id: id.into(), ..Default::default() })
}

fn save_memory(m: &Memory) {
    if let Ok(d) = serde_json::to_vec(m) {
        let _ = crate::secure::write_private(&memory_path(), &d);
    }
}

#[derive(Default)]
pub struct State {
    config: Option<TeamSettings>,
    memory: Option<Memory>,
    looked: Option<Instant>,
    vault_at: Option<std::time::SystemTime>,
    reading: Job<Arc<Read>>,
    writing: Job<()>,
    changed: Job<bool>,
    pending: String,
    pulling: Job<()>,
    sending: Job<()>,
    send_next: bool,
    last: Arc<Read>,
    problem: String,
    sent_at: Option<String>,
    done_at: Option<String>,
    ask_stop: Option<(String, BTreeSet<String>)>,
    ask_leave: bool,
    pick_folder: Job<Option<PathBuf>>,
}

fn ready(t: &TeamSettings) -> bool {
    t.on && !t.folder.trim().is_empty() && !t.id.is_empty() && !t.name.trim().is_empty()
}

fn rename_hosts(app: &mut App, renames: &[(String, String)]) {
    for (from, to) in renames {
        crate::inventory::rename(from, to);
        app.commands.rename_host(from, to);
    }
}

fn take_in(app: &mut App, read: &Read) {
    let Some(memory) = app.pages.team.memory.clone() else { return };
    let r = round(&app.vault, &memory.stamps, &read.letters, crate::clock::unix());
    if r.vault != app.vault {
        if let Err(e) = model::keep_vault_copy("before-team") {
            app.pages.team.problem = format!("Nothing was taken from the team: a safety copy could not be saved ({e})");
            return;
        }
        rename_hosts(app, &r.renames);
        app.vault = r.vault;
        app.save();
        if r.changed > 0 {
            app.toast(if r.changed == 1 { "The team changed 1 server".to_string() } else { format!("The team changed {} servers", r.changed) }, true);
        }
        for n in r.news.iter().take(3) {
            app.toast(n.clone(), false);
        }
        if r.news.len() > 3 {
            app.toast(format!("The team changed or took out {} more servers", r.news.len() - 3), false);
        }
    }
    let memory = Memory { stamps: r.stamps, ..memory };
    save_memory(&memory);
    app.pages.team.memory = Some(memory);
}

fn start_sending(app: &mut App, dir: PathBuf) {
    let t = &app.vault.settings.team;
    let (file, name) = (file_of(&t.id), t.name.trim().to_string());
    app.pages.team.send_next = false;
    app.pages.team.sending.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || send(&dir, &file, &name)).await? });
}

fn write_own(dir: &Path, t: &TeamSettings, letter: &Letter) -> Result<()> {
    let text = wrap(t, letter)?;
    let left = ABANDONED.lock();
    if left.contains(&dir.join(file_of(&t.id))) {
        return Ok(());
    }
    folder_sync::write_whole(dir, &file_of(&t.id), &text)
}

pub fn tick(app: &mut App) {
    let t = app.vault.settings.team.clone();
    let want = (!app.vault.broken && ready(&t)).then(|| t.clone());
    let st = &mut app.pages.team;
    if st.config != want {
        let same = st.config.as_ref().zip(want.as_ref()).is_some_and(|(a, b)| a.id == b.id && a.folder == b.folder);
        if same {
            st.looked = None;
            st.vault_at = None;
            st.config = want.clone();
        } else {
            let memory = want.as_ref().map(|t| load_memory(&t.id));
            *st = State { config: want.clone(), memory, ..Default::default() };
        }
    }
    if want.is_none() {
        return;
    }
    let dir = PathBuf::from(t.folder.trim());
    match st.writing.take() {
        Some(Ok(())) => {
            st.done_at = Some(crate::clock::text("%H:%M"));
            let digest = std::mem::take(&mut st.pending);
            if let Some(m) = st.memory.as_mut() {
                m.written = digest;
                save_memory(m);
            }
            if st.send_next {
                start_sending(app, dir);
                return;
            }
        }
        Some(Err(e)) => st.problem = e,
        None => {}
    }
    match st.pulling.take() {
        Some(Ok(())) => {
            st.looked = None;
            st.vault_at = None;
            st.send_next = true;
        }
        Some(Err(e)) => st.problem = e,
        None => {}
    }
    match st.sending.take() {
        Some(Ok(())) => st.sent_at = Some(crate::clock::text("%H:%M")),
        Some(Err(e)) => st.problem = e,
        None => {}
    }
    match st.reading.take() {
        Some(Ok(read)) => {
            st.last = read.clone();
            if !st.send_next && st.sent_at.is_none() {
                st.problem.clear();
            }
            take_in(app, &read);
            app.save_now();
            let st = &mut app.pages.team;
            st.vault_at = model::vault_mtime();
            let Some(memory) = &st.memory else { return };
            let letter = letter(&app.vault, &memory.stamps);
            let digest = digest(&t, &letter);
            if digest == memory.written && read.own_exists {
                st.done_at = Some(crate::clock::text("%H:%M"));
                if st.send_next {
                    start_sending(app, dir);
                }
                return;
            }
            st.pending = digest;
            st.writing.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || write_own(&dir, &t, &letter)).await? });
        }
        Some(Err(e)) => {
            st.problem = e;
            st.send_next = false;
        }
        None => {
            if [st.reading.running(), st.writing.running(), st.changed.running(), st.pulling.running(), st.sending.running()].contains(&true) {
                return;
            }
            let changed = matches!(st.changed.take(), Some(Ok(true)));
            let saved = st.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) && st.vault_at != model::vault_mtime();
            if changed || saved {
                st.looked = Some(Instant::now());
                st.reading.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || read_all(&dir, &t).map(Arc::new)).await? });
            } else if st.looked.is_none_or(|t| t.elapsed() > LOOK_EVERY) {
                st.looked = Some(Instant::now());
                let last = st.last.clone();
                st.changed.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || listing(&dir).map(|l| l != last.seen).or(Ok(true))).await? });
            }
        }
    }
}

pub fn is_shared(app: &App, host: &str) -> bool {
    app.vault.settings.team.on && app.pages.team.memory.as_ref().and_then(|m| m.stamps.get("hosts")?.get(host)).is_some_and(|s| s.hash.is_some())
}

enum Do {
    Accept(TeamMember),
    Remove(String),
    Share(String),
    AskStop(String, BTreeSet<String>),
    Stop(BTreeSet<String>),
    Sync,
    Leave,
}

fn small(text: &str) -> RichText {
    RichText::new(text).size(12.0).color(pal::MUTED())
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    let mut changed = false;
    let mut todo = None;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Share servers with a team");
        ui.add(egui::Label::new(small("Pick groups of servers and keep them the same for everyone, through a git repository or a shared folder. The files are encrypted for the people you accept. Your passwords and keys stay with you.")).wrap());
        ui.add_space(6.0);
        if ui.checkbox(&mut app.vault.settings.team.on, "Share servers with a team").changed() {
            changed = true;
            if app.vault.settings.team.id.is_empty() {
                new_identity(&mut app.vault.settings.team);
            }
        }
        if !app.vault.settings.team.on {
            return;
        }
        ui.add_space(6.0);
        setup(app, ui, &mut changed);
        if !ready(&app.vault.settings.team) {
            ui.label(RichText::new("Write your name and choose the folder to start.").size(12.0).color(pal::WARN()));
            return;
        }
        status(app, ui, &mut todo);
        ui.add_space(8.0);
        people(app, ui, &mut todo);
        ui.add_space(8.0);
        groups(app, ui, &mut todo, &mut changed);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if !app.pages.team.ask_leave {
                if ui.button("Leave the team…").clicked() {
                    app.pages.team.ask_leave = true;
                }
                return;
            }
            ui.label("The servers stay here, but changes stop coming and your key is deleted.");
            if ui.add(kit::danger_button("Leave")).clicked() {
                todo = Some(Do::Leave);
            }
            if ui.button("Cancel").clicked() {
                app.pages.team.ask_leave = false;
            }
        });
    });
    if let Some(d) = todo {
        changed |= act(app, d);
    }
    if changed {
        app.dirty = true;
        app.pages.settings_saved_at = Some(Instant::now());
    }
}

fn setup(app: &mut App, ui: &mut egui::Ui, changed: &mut bool) {
    if let Some(Ok(Some(p))) = app.pages.team.pick_folder.take() {
        app.vault.settings.team.folder = p.to_string_lossy().to_string();
        *changed = true;
    }
    let t = &mut app.vault.settings.team;
    egui::Grid::new("team-grid").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
        ui.label("Your name");
        *changed |= ui.add(kit::field(&mut t.name).hint_text("as the team knows you").char_limit(60).desired_width(240.0)).changed();
        ui.end_row();
        ui.label("Folder");
        ui.horizontal(|ui| {
            if ui.button(if t.folder.is_empty() { "Choose…" } else { "Change…" }).on_hover_text("A clone of a private git repository, or a folder shared with Syncthing or OneDrive").clicked() {
                let fut = rfd::AsyncFileDialog::new().pick_folder();
                app.pages.team.pick_folder.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
            }
            if !t.folder.is_empty() {
                ui.add(egui::Label::new(RichText::new(&t.folder).color(pal::TEXT())).truncate());
            }
        });
        ui.end_row();
        ui.label("Your code");
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(code(&t.id)).monospace().color(pal::TEXT())).truncate()).on_hover_text("Read it to the others when they accept you");
            if ui.button(icon::COPY).on_hover_text("Copy").clicked() {
                ui.ctx().copy_text(code(&t.id));
            }
        });
        ui.end_row();
    });
}

fn status(app: &App, ui: &mut egui::Ui, todo: &mut Option<Do>) {
    let st = &app.pages.team;
    let busy = [st.reading.running(), st.writing.running(), st.pulling.running(), st.sending.running()].contains(&true);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if st.last.git && ui.add_enabled(!busy, kit::primary_button("Get and send changes")).on_hover_text("git pull, then a commit with only your own file, then git push").clicked() {
            *todo = Some(Do::Sync);
        }
        if busy {
            ui.spinner();
        } else if let Some(at) = if st.last.git { &st.sent_at } else { &st.done_at } {
            ui.label(RichText::new(format!("{}  Up to date at {}", icon::CHECK_CIRCLE, at)).size(12.5).color(pal::OK()));
        }
    });
    for p in st.last.problems.iter().chain(std::iter::once(&st.problem).filter(|p| !p.is_empty())) {
        ui.add(egui::Label::new(RichText::new(p).size(12.0).color(pal::DANGER())).wrap());
    }
}

fn people(app: &App, ui: &mut egui::Ui, todo: &mut Option<Do>) {
    let (t, last) = (&app.vault.settings.team, &app.pages.team.last);
    ui.label(RichText::new("People").strong().color(pal::TEXT()));
    for m in &last.waiting {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icon::USER_PLUS).color(pal::WARN()));
            ui.label(RichText::new(&m.name).color(pal::TEXT()));
            ui.label(RichText::new(code(&m.id)).monospace().size(12.0).color(pal::MUTED()));
            if ui.button("Accept").on_hover_text("Ask them to read you their code first, for example on the phone. It has to be the same as this one.").clicked() {
                *todo = Some(Do::Accept(m.clone()));
            }
        });
    }
    for m in &t.members {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icon::USER).color(pal::MUTED()));
            ui.label(RichText::new(&m.name).color(pal::TEXT())).on_hover_text(code(&m.id));
            let gone: Vec<&str> = last.letters.iter().filter(|(_, l)| l.removed.contains(&m.id)).map(|(o, _)| o.name.as_str()).collect();
            if !gone.is_empty() {
                ui.label(RichText::new(format!("{} removed this person", gone.join(", "))).size(12.0).color(pal::WARN()));
            } else if last.closed.contains(&m.name) {
                ui.label(small("has not accepted you yet"));
            }
            if ui.button("Remove").on_hover_text("They get no more changes from you. What they already have stays with them, so change the passwords they knew.").clicked() {
                *todo = Some(Do::Remove(m.id.clone()));
            }
        });
    }
    if t.members.is_empty() && last.waiting.is_empty() {
        ui.add(egui::Label::new(small("Nobody else yet. Others turn this on with the same folder and show up here.")).wrap());
    } else if !last.waiting.is_empty() {
        ui.add(egui::Label::new(small("Compare the code with that person before you accept. Everyone accepts everyone else once.")).wrap());
    }
}

fn groups(app: &mut App, ui: &mut egui::Ui, todo: &mut Option<Do>, changed: &mut bool) {
    ui.label(RichText::new("Groups you share").strong().color(pal::TEXT()));
    let known = app.pages.team.memory.as_ref().map(|m| alive(&m.stamps)).unwrap_or_default();
    let names: Vec<String> = app.vault.groups().into_iter().filter(|g| g != LEFT).collect();
    if names.is_empty() {
        ui.add(egui::Label::new(small("You have no groups. Put servers in a group on the Servers page first.")).wrap());
    }
    ui.horizontal_wrapped(|ui| {
        for g in &names {
            let mut on = app.vault.settings.team.groups.contains(g);
            if ui.checkbox(&mut on, g).changed() {
                let ids: BTreeSet<String> = app.vault.hosts.iter().filter(|h| h.group == *g && known.contains(&h.id)).map(|h| h.id.clone()).collect();
                *todo = Some(if on { Do::Share(g.clone()) } else { Do::AskStop(g.clone(), ids) });
            }
        }
    });
    if let Some((what, ids)) = app.pages.team.ask_stop.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Stop sharing {what}? The others keep {} in the group \"{LEFT}\".", if ids.len() == 1 { "it".to_string() } else { format!("these {} servers", ids.len()) })).color(pal::WARN()));
            if ui.add(kit::danger_button("Stop sharing")).clicked() {
                *todo = Some(Do::Stop(ids));
            }
            if ui.button("Cancel").clicked() {
                app.pages.team.ask_stop = None;
            }
        });
    }
    let shared: Vec<&Host> = app.vault.hosts.iter().filter(|h| known.contains(&h.id)).collect();
    if !shared.is_empty() {
        let r = egui::CollapsingHeader::new(if shared.len() == 1 { "1 server in the team".to_string() } else { format!("{} servers in the team", shared.len()) }).id_salt("team-hosts").show(ui, |ui| {
            for h in shared {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(h.display_name()).color(pal::TEXT()));
                    ui.label(small(&h.group));
                    if ui.link("Stop sharing").clicked() {
                        *todo = Some(Do::AskStop(h.display_name(), [h.id.clone()].into()));
                    }
                });
            }
        });
        kit::reveal(ui, &r);
    }
    *changed |= ui.checkbox(&mut app.vault.settings.team.passwords, "Also share my user names and passwords of these servers").on_hover_text("Only people who have no login saved for a server take yours. Private keys are never shared.").changed();
    ui.add(egui::Label::new(small("Names, addresses, tags, colours and notes are shared. Agent permissions are not.")).wrap());
}

fn act(app: &mut App, d: Do) -> bool {
    let now = crate::clock::unix();
    match d {
        Do::Accept(m) => {
            let t = &mut app.vault.settings.team;
            t.removed.retain(|r| *r != m.id);
            t.members.retain(|x| x.id != m.id);
            t.members.push(m);
        }
        Do::Remove(id) => {
            let t = &mut app.vault.settings.team;
            t.members.retain(|m| m.id != id);
            t.removed.push(id);
        }
        Do::Share(g) => app.vault.settings.team.groups.push(g),
        Do::AskStop(what, ids) => {
            if ids.is_empty() {
                app.vault.settings.team.groups.retain(|g| *g != what);
                return true;
            }
            app.pages.team.ask_stop = Some((what, ids));
            return false;
        }
        Do::Stop(ids) => {
            let Some(mut memory) = app.pages.team.memory.clone() else { return false };
            let touched: BTreeSet<String> = app.vault.hosts.iter().filter(|h| ids.contains(&h.id)).map(|h| h.group.clone()).collect();
            app.vault.settings.team.groups.retain(|g| !touched.contains(g));
            let renames = stop(&mut app.vault, &mut memory.stamps, &ids, now);
            rename_hosts(app, &renames);
            save_memory(&memory);
            app.pages.team.memory = Some(memory);
            app.pages.team.ask_stop = None;
        }
        Do::Sync => {
            let dir = PathBuf::from(app.vault.settings.team.folder.trim());
            app.pages.team.problem.clear();
            app.pages.team.pulling.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || pull(&dir)).await? });
            return false;
        }
        Do::Leave => {
            let t = &app.vault.settings.team;
            let mut left = ABANDONED.lock();
            let own = Path::new(t.folder.trim()).join(file_of(&t.id));
            let _ = std::fs::remove_file(&own);
            left.insert(own);
            let _ = std::fs::remove_file(memory_path());
            app.vault.settings.team = TeamSettings::default();
            app.pages.team = State::default();
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Person {
        vault: Vault,
        stamps: Stamps,
    }

    fn host(id: &str, label: &str, group: &str, address: &str) -> Host {
        Host { id: id.into(), label: label.into(), group: group.into(), address: address.into(), username: "me".into(), password: "private-pw".into(), ..Default::default() }
    }

    fn card(p: &Person) -> TeamMember {
        let t = &p.vault.settings.team;
        TeamMember { id: t.id.clone(), name: t.name.clone(), to: crate::sealed::public(&t.open_key).unwrap(), verify: verify_text(t).unwrap() }
    }

    impl Person {
        fn new(name: &str, hosts: Vec<Host>, groups: &[&str]) -> Person {
            let mut vault = Vault { hosts, ..Default::default() };
            new_identity(&mut vault.settings.team);
            vault.settings.team.name = name.into();
            vault.settings.team.on = true;
            vault.settings.team.groups = groups.iter().map(|g| g.to_string()).collect();
            Person { vault, stamps: Stamps::new() }
        }

        fn sync(&mut self, dir: &Path, now: i64) -> (Round, Read) {
            let t = self.vault.settings.team.clone();
            let read = read_all(dir, &t).unwrap();
            let r = round(&self.vault, &self.stamps, &read.letters, now);
            self.vault = r.vault.clone();
            self.stamps = r.stamps.clone();
            std::fs::write(dir.join(file_of(&t.id)), wrap(&t, &letter(&self.vault, &self.stamps)).unwrap()).unwrap();
            (r, read)
        }

        fn list(&self) -> Vec<String> {
            let mut l: Vec<String> = self.vault.hosts.iter().map(|h| format!("{}/{}", h.group, h.label)).collect();
            l.sort();
            l
        }

        fn host(&self, label: &str) -> &Host {
            self.vault.hosts.iter().find(|h| h.label == label).unwrap()
        }
    }

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("burrow-team-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn meet(a: &mut Person, b: &mut Person) {
        let (ca, cb) = (card(a), card(b));
        a.vault.settings.team.members.push(cb);
        b.vault.settings.team.members.push(ca);
    }

    #[test]
    fn only_accepted_people_get_the_chosen_groups() {
        let dir = folder();
        let mut a = Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1"), host("2", "home", "Private", "10.0.0.2")], &["Shop"]);
        let mut b = Person::new("Bob", vec![], &[]);
        a.sync(&dir, 100);
        let (_, read) = b.sync(&dir, 110);
        assert_eq!((read.waiting.len(), read.waiting[0].name.as_str(), b.vault.hosts.len()), (1, "Anna", 0));
        assert_eq!(code(&read.waiting[0].id), code(&a.vault.settings.team.id));
        b.vault.settings.team.members.push(read.waiting[0].clone());
        assert_eq!(b.sync(&dir, 120).1.closed, ["Anna"]);
        a.vault.settings.team.members.push(card(&b));
        a.sync(&dir, 130);
        b.sync(&dir, 140);
        assert_eq!(b.list(), ["Shop/web"]);
        assert_eq!((b.host("web").username.as_str(), b.host("web").password.as_str()), ("", ""));
        let text = std::fs::read_to_string(dir.join(file_of(&a.vault.settings.team.id))).unwrap();
        assert!(!text.contains("10.0.0.1") && !text.contains("\"web\""));
        let open = serde_json::to_string(&letter(&a.vault, &a.stamps)).unwrap();
        assert!(open.contains("web") && !open.contains("home") && !open.contains("private-pw"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changes_travel_both_ways_and_logins_stay() {
        let dir = folder();
        let mut a = Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1")], &["Shop"]);
        let mut b = Person::new("Bob", vec![Host { username: "bob".into(), password: "bobs".into(), agent_access: false, ..host("9", "old", "Mine", "10.0.0.1") }], &[]);
        meet(&mut a, &mut b);
        a.sync(&dir, 100);
        b.sync(&dir, 110);
        assert_eq!(b.list(), ["Mine/old", "Shop/web"]);
        let w = b.host("web");
        assert_eq!((w.username.as_str(), w.password.as_str(), w.agent_access), ("bob", "bobs", false));
        b.vault.hosts.iter_mut().filter(|h| h.label == "web").for_each(|h| h.address = "10.0.0.7".into());
        b.sync(&dir, 120);
        let (r, _) = a.sync(&dir, 130);
        assert!(r.news.len() == 1 && r.news[0].starts_with("Bob changed the address of web from 10.0.0.1:22 to 10.0.0.7:22"), "{:?}", r.news);
        assert_eq!((a.host("web").address.as_str(), a.host("web").password.as_str()), ("10.0.0.7", ""));
        assert_eq!(b.sync(&dir, 140).0.changed + a.sync(&dir, 150).0.changed, 0);
        b.vault.hosts.push(host("5", "secret", "Shop", "10.0.0.5"));
        b.sync(&dir, 160);
        a.sync(&dir, 170);
        assert_eq!(a.list(), ["Shop/web"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_server_taken_out_is_never_deleted() {
        let dir = folder();
        let mut a = Person::new("Anna", (0..4).map(|i| host(&i.to_string(), &format!("h{i}"), "Shop", &format!("10.0.0.{i}"))).collect(), &["Shop"]);
        let mut b = Person::new("Bob", vec![], &[]);
        meet(&mut a, &mut b);
        a.sync(&dir, 100);
        b.sync(&dir, 110);
        let mut stamps = a.stamps.clone();
        stop(&mut a.vault, &mut stamps, &["0".to_string()].into(), 120);
        a.stamps = stamps;
        a.vault.settings.team.groups.clear();
        a.sync(&dir, 120);
        assert_eq!(a.list().len(), 4);
        let (r, _) = b.sync(&dir, 130);
        assert!(r.news[0].starts_with("Anna took h0 out of the team"), "{:?}", r.news);
        assert_eq!(b.list(), ["Removed from team/h0", "Shop/h1", "Shop/h2", "Shop/h3"]);
        assert_ne!(b.host("h0").id, "0");
        b.vault.hosts.clear();
        b.sync(&dir, 140);
        assert_eq!(b.list(), ["Shop/h1", "Shop/h2", "Shop/h3"]);
        a.sync(&dir, 150);
        assert_eq!(a.list().iter().filter(|l| l.starts_with("Shop/")).count(), 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn passwords_are_shared_only_when_chosen() {
        let dir = folder();
        let mut a = Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1")], &["Shop"]);
        let mut b = Person::new("Bob", vec![], &[]);
        meet(&mut a, &mut b);
        a.vault.settings.team.passwords = true;
        a.sync(&dir, 100);
        b.sync(&dir, 110);
        assert_eq!((b.host("web").username.as_str(), b.host("web").password.as_str()), ("me", "private-pw"));
        assert!(letter(&b.vault, &b.stamps).logins.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changed_files_and_bad_servers_are_refused() {
        let dir = folder();
        let mut a = Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1"), host("2", "bad", "Shop", "10.0.0.2")], &["Shop"]);
        let mut b = Person::new("Bob", vec![], &[]);
        let eve = Person::new("Eve", vec![], &[]);
        meet(&mut a, &mut b);
        a.sync(&dir, 100);
        let path = dir.join(file_of(&a.vault.settings.team.id));
        let good: Envelope = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for change in [|e: &mut Envelope| e.name = "Boss".into(), |e: &mut Envelope| e.data = B64.encode("x"), |e: &mut Envelope| e.kind = "other".into()] {
            let mut e = good.clone();
            change(&mut e);
            std::fs::write(&path, serde_json::to_vec(&e).unwrap()).unwrap();
            let (_, r) = b.sync(&dir, 110);
            assert_eq!((r.letters.len(), r.problems.len()), (0, 1));
        }
        let mut forged = eve.vault.settings.team.clone();
        forged.name = "Anna".into();
        forged.members = vec![card(&b)];
        std::fs::write(&path, wrap(&forged, &Letter::default()).unwrap()).unwrap();
        assert!(b.sync(&dir, 115).1.problems[0].contains("renamed"));
        let mut l = letter(&a.vault, &a.stamps);
        l.copy.items.get_mut("hosts").unwrap().get_mut("2").unwrap()["address"] = "-oProxyCommand=calc".into();
        std::fs::write(&path, wrap(&a.vault.settings.team, &l).unwrap()).unwrap();
        b.sync(&dir, 120);
        assert_eq!(b.list(), ["Shop/web"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_removed_person_gets_nothing_new() {
        let dir = folder();
        let mut a = Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1")], &["Shop"]);
        let mut b = Person::new("Bob", vec![], &[]);
        meet(&mut a, &mut b);
        a.sync(&dir, 100);
        b.sync(&dir, 110);
        let gone = a.vault.settings.team.members.remove(0);
        a.vault.settings.team.removed.push(gone.id);
        a.vault.hosts[0].address = "10.0.0.50".into();
        let (_, read) = a.sync(&dir, 120);
        assert!(read.waiting.is_empty() && read.letters.is_empty());
        assert_eq!(b.sync(&dir, 130).1.closed, ["Anna"]);
        assert_eq!(b.host("web").address, "10.0.0.1");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_window_accepts_a_person_and_takes_their_servers() {
        let dir = folder();
        let mut b = Person::new("Bob", vec![host("1", "web", "Shop", "10.0.0.1")], &["Shop"]);
        let me = Person::new("Anna", vec![host("2", "db", "Data", "10.0.0.2")], &["Data"]);
        b.vault.settings.team.members.push(card(&me));
        b.sync(&dir, 100);
        let mut v = me.vault.clone();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.settings.team.folder = dir.to_string_lossy().to_string();
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[0], &v, App::new);
        let wait = |s: &mut crate::ui_tests::Screen<App>, done: &dyn Fn(&App) -> bool| {
            let t = Instant::now();
            while !done(&s.app) {
                assert!(t.elapsed() < Duration::from_secs(40), "{} {:?}", s.app.pages.team.problem, s.app.pages.team.last.problems);
                s.settle();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait(&mut s, &|a| a.pages.team.last.waiting.len() == 1 && a.pages.team.done_at.is_some());
        assert_eq!(s.app.vault.hosts.len(), 1);
        let bob = s.app.pages.team.last.waiting[0].clone();
        act(&mut s.app, Do::Accept(bob));
        wait(&mut s, &|a| a.vault.hosts.len() == 2 && is_shared(a, "1") && is_shared(a, "2"));
        let file = dir.join(file_of(&s.app.vault.settings.team.id));
        wait(&mut s, &|_| {
            let mut t = b.vault.settings.team.clone();
            t.members = vec![card(&me)];
            file.exists() && read_all(&dir, &t).is_ok_and(|r| r.letters.iter().any(|(_, l)| l.copy.items["hosts"].len() == 2))
        });
        b.vault.settings.team.members = vec![card(&me)];
        b.vault.hosts[0].label = "renamed".into();
        b.sync(&dir, 9_000_000_000);
        wait(&mut s, &|a| a.vault.hosts.iter().any(|h| h.label == "renamed"));
        act(&mut s.app, Do::Stop(["2".to_string()].into()));
        wait(&mut s, &|a| !is_shared(a, "2") && a.vault.hosts.iter().any(|h| h.label == "db" && h.id != "2"));
        s.settle();
        assert_eq!(s.app.vault.hosts.len(), 2);
        act(&mut s.app, Do::Leave);
        s.settle();
        assert!(!file.exists() && !s.app.vault.settings.team.on && s.app.vault.hosts.len() == 2);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn git_carries_the_files_without_conflicts() {
        if std::process::Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = folder();
        git(&dir, &["init", "--quiet", "--bare", "hub.git"]).unwrap();
        let hub = dir.join("hub.git");
        let mut people = [Person::new("Anna", vec![host("1", "web", "Shop", "10.0.0.1")], &["Shop"]), Person::new("Bob", vec![host("2", "db", "Data", "10.0.0.2")], &["Data"])];
        let (a, b) = people.split_at_mut(1);
        meet(&mut a[0], &mut b[0]);
        for who in ["a", "b"] {
            git(&dir, &["clone", "--quiet", &hub.to_string_lossy(), who]).unwrap();
            for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
                git(&dir.join(who), &["config", k, v]).unwrap();
            }
        }
        for turn in 0..4 {
            for (i, who) in ["a", "b"].iter().enumerate() {
                let clone = dir.join(who);
                if turn > 0 {
                    pull(&clone).unwrap();
                }
                people[i].sync(&clone, 100 + turn * 10 + i as i64);
                send(&clone, &file_of(&people[i].vault.settings.team.id), who).unwrap();
            }
        }
        assert!(in_git(&dir.join("a")));
        assert_eq!(people[0].list(), ["Data/db", "Shop/web"]);
        assert_eq!(people[1].list(), ["Data/db", "Shop/web"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
