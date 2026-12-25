use crate::inventory::{self, Snapshot};
use crate::vault_key;
use crate::model::{self, AppDef, BackupJob, HistoryEntry, Host, KnownHost, PortForward, Settings, Snippet, SshKey, Vault};
use crate::undo;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};

pub const FORMAT: &str = "burrow-bundle-v2";
const OLD_FORMAT: &str = "burrow-bundle-v1";
pub const EXT: &str = "burrow";
pub const MIN_PASSWORD: usize = 12;

pub static OPEN_FILE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    Hosts,
    Keys,
    Snippets,
    Forwards,
    Apps,
    Backups,
    KnownHosts,
    Settings,
    History,
    Scans,
    Changes,
    AgentLog,
}

impl Part {
    pub const ALL: [Part; 12] = [Part::Hosts, Part::Keys, Part::Snippets, Part::Forwards, Part::Apps, Part::Backups, Part::KnownHosts, Part::Settings, Part::History, Part::Scans, Part::Changes, Part::AgentLog];

    pub fn label(self) -> &'static str {
        match self {
            Part::Hosts => "Servers and their passwords",
            Part::Keys => "SSH keys",
            Part::Snippets => "Snippets and scenarios",
            Part::Forwards => "Tunnels",
            Part::Apps => "Apps and their environment variables",
            Part::Backups => "Backup plans and their recovery keys",
            Part::KnownHosts => "Known server identities",
            Part::Settings => "Settings, look and agent permissions",
            Part::History => "Connection history",
            Part::Scans => "Server state scans",
            Part::Changes => "Agent changes and their undo backups",
            Part::AgentLog => "Agent activity log",
        }
    }

    pub fn secret(self) -> bool {
        matches!(self, Part::Hosts | Part::Keys | Part::Apps | Part::Backups)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangeBundle {
    pub session: undo::Session,
    pub status: HashMap<String, undo::Status>,
    pub blobs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Contents {
    pub created: String,
    pub app_version: String,
    pub computer: String,
    pub hosts: Option<Vec<Host>>,
    pub keys: Option<Vec<SshKey>>,
    pub snippets: Option<Vec<Snippet>>,
    pub scenarios: Option<Vec<crate::scenarios::Scenario>>,
    pub forwards: Option<Vec<PortForward>>,
    pub apps: Option<Vec<AppDef>>,
    pub backups: Option<Vec<BackupJob>>,
    pub backup_keys: Vec<String>,
    pub known_hosts: Option<Vec<KnownHost>>,
    pub settings: Option<Settings>,
    pub history: Option<Vec<HistoryEntry>>,
    pub scans: Option<BTreeMap<String, Vec<Snapshot>>>,
    pub changes: Option<Vec<ChangeBundle>>,
    pub agent_log: Option<String>,
}

impl Contents {
    pub fn count(&self, p: Part) -> Option<usize> {
        match p {
            Part::Hosts => self.hosts.as_ref().map(|v| v.len()),
            Part::Keys => self.keys.as_ref().map(|v| v.len()),
            Part::Snippets => self.snippets.as_ref().map(|v| v.len() + self.scenarios.as_ref().map_or(0, Vec::len)),
            Part::Forwards => self.forwards.as_ref().map(|v| v.len()),
            Part::Apps => self.apps.as_ref().map(|v| v.len()),
            Part::Backups => self.backups.as_ref().map(|v| v.len()),
            Part::KnownHosts => self.known_hosts.as_ref().map(|v| v.len()),
            Part::Settings => self.settings.as_ref().map(|_| 1),
            Part::History => self.history.as_ref().map(|v| v.len()),
            Part::Scans => self.scans.as_ref().map(|m| m.values().map(|v| v.len()).sum()),
            Part::Changes => self.changes.as_ref().map(|v| v.iter().map(|c| c.session.changes.len()).sum()),
            Part::AgentLog => self.agent_log.as_ref().map(|t| t.lines().count()),
        }
    }

    pub fn present(&self) -> Vec<Part> {
        Part::ALL.into_iter().filter(|p| self.count(*p).is_some()).collect()
    }
}

#[derive(Serialize, Deserialize)]
struct Wrapper {
    format: String,
    created: String,
    app_version: String,
    salt: String,
    nonce: String,
    data: String,
    #[serde(default)]
    memory: u32,
    #[serde(default)]
    rounds: u32,
}

pub fn collect(v: &Vault, parts: &HashSet<Part>) -> Contents {
    let has = |p: Part| parts.contains(&p);
    let mut c = Contents {
        created: model::now(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        computer: std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default(),
        ..Default::default()
    };
    if has(Part::Hosts) {
        c.hosts = Some(v.hosts.clone());
    }
    if has(Part::Keys) {
        c.keys = Some(v.keys.clone());
    }
    if has(Part::Snippets) {
        c.snippets = Some(v.snippets.clone());
        c.scenarios = Some(v.scenarios.clone());
    }
    if has(Part::Forwards) {
        c.forwards = Some(v.forwards.clone());
    }
    if has(Part::Apps) {
        c.apps = Some(v.apps.clone());
    }
    if has(Part::Backups) {
        c.backups = Some(v.backups.clone());
        c.backup_keys = v.backup_lock.keys.clone();
    }
    if has(Part::KnownHosts) {
        c.known_hosts = Some(v.known_hosts.clone());
    }
    if has(Part::Settings) {
        c.settings = Some(v.settings.clone());
    }
    if has(Part::History) {
        c.history = Some(v.history.clone());
    }
    if has(Part::Scans) {
        let mut m = BTreeMap::new();
        for h in &v.hosts {
            let list = inventory::load(&h.id);
            if !list.is_empty() {
                m.insert(h.id.clone(), list);
            }
        }
        c.scans = Some(m);
    }
    if has(Part::Changes) {
        let b = base64::engine::general_purpose::STANDARD;
        c.changes = Some(
            undo::list_sessions()
                .into_iter()
                .map(|s| {
                    let blobs = undo::blob_names(&s.id).into_iter().filter_map(|n| undo::load_blob(&s.id, &n).ok().map(|d| (n, b.encode(d)))).collect();
                    ChangeBundle { status: undo::load_status(&s.id), session: s, blobs }
                })
                .collect(),
        );
    }
    if has(Part::AgentLog) {
        c.agent_log = Some(std::fs::read_to_string(model::agent_log_path()).unwrap_or_default());
    }
    c
}

pub fn keep_hosts(c: &mut Contents, v: &Vault, chosen: &HashSet<String>) {
    let mut ids = chosen.clone();
    loop {
        let extra: Vec<String> = v.hosts.iter().filter(|h| ids.contains(&h.id) && !h.jump_host.is_empty() && !ids.contains(&h.jump_host)).map(|h| h.jump_host.clone()).collect();
        if extra.is_empty() {
            break;
        }
        ids.extend(extra);
    }
    let kept: Vec<&Host> = v.hosts.iter().filter(|h| ids.contains(&h.id)).collect();
    let keys: HashSet<&str> = kept.iter().map(|h| h.key_id.as_str()).collect();
    let addrs: HashSet<String> = kept.iter().map(|h| h.address.trim().to_lowercase()).collect();
    if let Some(x) = c.hosts.as_mut() {
        x.retain(|h| ids.contains(&h.id));
    }
    if let Some(x) = c.keys.as_mut() {
        x.retain(|k| keys.contains(k.id.as_str()));
    }
    if let Some(x) = c.forwards.as_mut() {
        x.retain(|f| ids.contains(&f.host_id));
    }
    if let Some(x) = c.apps.as_mut() {
        x.retain(|a| ids.contains(&a.host_id));
    }
    if let Some(x) = c.backups.as_mut() {
        x.retain(|b| ids.contains(&b.host_id));
    }
    if let Some(x) = c.history.as_mut() {
        x.retain(|e| ids.contains(&e.host_id));
    }
    if let Some(x) = c.scans.as_mut() {
        x.retain(|id, _| ids.contains(id));
    }
    if let Some(x) = c.known_hosts.as_mut() {
        x.retain(|k| addrs.contains(&k.host.to_lowercase()));
    }
}

pub fn strip_secrets(c: &mut Contents) {
    for h in c.hosts.iter_mut().flatten() {
        h.password.clear();
        h.key_id.clear();
    }
    for (_, value) in c.apps.iter_mut().flatten().flat_map(|a| &mut a.env) {
        value.clear();
    }
    if let Some(s) = c.settings.as_mut() {
        s.sync.enabled = false;
        s.sync.password.clear();
        s.sync.folder_on = false;
        s.sync.folder_password.clear();
        s.team = Default::default();
    }
    c.keys = None;
    c.backup_keys.clear();
    c.changes = None;
    c.agent_log = None;
}

const MAX_UNPACKED: u64 = 512 * 1024 * 1024;

fn unpack(plain: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut json = vec![];
    flate2::read::GzDecoder::new(plain).take(limit + 1).read_to_end(&mut json).context("the file is damaged")?;
    if json.len() as u64 > limit {
        bail!("the file unpacks to more than {} MB, so Burrow won't open it", limit / 1024 / 1024);
    }
    Ok(json)
}

pub fn seal(c: &Contents, password: &str) -> Result<Vec<u8>> {
    use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
    use rand::RngCore;
    if password.chars().count() < MIN_PASSWORD {
        bail!("Use a password of at least {MIN_PASSWORD} characters");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&serde_json::to_vec(c)?)?;
    let plain = gz.finish()?;
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);
    let key = vault_key::stretch(password, &salt, vault_key::MEMORY, vault_key::ROUNDS)?;
    let ct = XChaCha20Poly1305::new((&key).into()).encrypt(XNonce::from_slice(&nonce), plain.as_ref()).map_err(|_| anyhow!("encryption failed"))?;
    let b = base64::engine::general_purpose::STANDARD;
    let w = Wrapper { format: FORMAT.into(), created: c.created.clone(), app_version: c.app_version.clone(), salt: b.encode(salt), nonce: b.encode(nonce), data: b.encode(ct), memory: vault_key::MEMORY, rounds: vault_key::ROUNDS };
    Ok(serde_json::to_vec_pretty(&w)?)
}

pub fn open(bytes: &[u8], password: &str) -> Result<Contents> {
    use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
    let text = std::str::from_utf8(bytes).context("this is not a Burrow file")?;
    let probe: serde_json::Value = serde_json::from_str(text).context("this is not a Burrow file")?;
    let format = probe["format"].as_str().unwrap_or("");
    if format == "shellport-backup-v1" {
        let v = model::import_encrypted(text, password)?;
        let all: HashSet<Part> = [Part::Hosts, Part::Keys, Part::Snippets, Part::Forwards, Part::Apps, Part::Backups, Part::KnownHosts, Part::Settings, Part::History].into_iter().collect();
        let mut c = Contents { scans: None, changes: None, agent_log: None, ..from_vault(v, &all) };
        c.app_version = "older Burrow".into();
        return Ok(c);
    }
    if format != FORMAT && format != OLD_FORMAT {
        bail!("this is not a Burrow file, or it comes from a newer Burrow");
    }
    let w: Wrapper = serde_json::from_str(text)?;
    let b = base64::engine::general_purpose::STANDARD;
    let salt = b.decode(w.salt)?;
    let key = if format == OLD_FORMAT { model::derive_key(password, &salt)? } else { vault_key::stretch(password, &salt, w.memory, w.rounds)? };
    let nonce: [u8; 24] = b.decode(w.nonce)?.try_into().map_err(|_| anyhow!("the file is damaged"))?;
    let plain = XChaCha20Poly1305::new((&key).into())
        .decrypt(XNonce::from_slice(&nonce), b.decode(w.data)?.as_ref())
        .map_err(|_| anyhow!("Wrong password, or the file is damaged"))?;
    Ok(serde_json::from_slice(&unpack(&plain, MAX_UNPACKED)?)?)
}

fn from_vault(v: Vault, parts: &HashSet<Part>) -> Contents {
    let has = |p: Part| parts.contains(&p);
    Contents {
        created: model::now(),
        app_version: String::new(),
        computer: String::new(),
        hosts: has(Part::Hosts).then_some(v.hosts),
        keys: has(Part::Keys).then_some(v.keys),
        snippets: has(Part::Snippets).then_some(v.snippets),
        scenarios: has(Part::Snippets).then_some(v.scenarios),
        forwards: has(Part::Forwards).then_some(v.forwards),
        apps: has(Part::Apps).then_some(v.apps),
        backups: has(Part::Backups).then_some(v.backups),
        backup_keys: if has(Part::Backups) { v.backup_lock.keys } else { vec![] },
        known_hosts: has(Part::KnownHosts).then_some(v.known_hosts),
        settings: has(Part::Settings).then_some(v.settings),
        history: has(Part::History).then_some(v.history),
        scans: None,
        changes: None,
        agent_log: None,
    }
}

fn add_missing<T: Clone>(into: &mut Vec<T>, from: Vec<T>, same: impl Fn(&T, &T) -> bool) -> usize {
    let mut n = 0;
    for x in from {
        if !into.iter().any(|y| same(y, &x)) {
            into.push(x);
            n += 1;
        }
    }
    n
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    pub items: usize,
    pub notes: Vec<String>,
}

pub fn apply(v: &mut Vault, mut c: Contents, parts: &HashSet<Part>, replace: bool) -> Result<Applied> {
    let has = |p: Part| parts.contains(&p);
    let mut out = Applied::default();
    macro_rules! part {
        ($p:expr, $field:ident, $same:expr) => {
            if has($p) {
                if let Some(list) = c.$field {
                    if replace {
                        out.items += list.len();
                        v.$field = list;
                    } else {
                        out.items += add_missing(&mut v.$field, list, $same);
                    }
                }
            }
        };
    }
    for h in c.hosts.iter_mut().flatten() {
        h.agent_full_until = 0;
        h.agent_confirm = h.agent_confirm.filter(|l| *l != model::ConfirmLevel::Off);
    }
    c.snippets.iter_mut().flatten().for_each(|s| s.timer = Default::default());
    if !replace {
        for h in c.hosts.iter_mut().flatten() {
            model::limit_like(&v.hosts, h);
        }
    }
    part!(Part::Hosts, hosts, |a: &Host, b: &Host| a.id == b.id);
    part!(Part::Keys, keys, |a: &SshKey, b: &SshKey| a.id == b.id || (!a.fingerprint.is_empty() && a.fingerprint == b.fingerprint));
    part!(Part::Snippets, snippets, |a: &Snippet, b: &Snippet| a.id == b.id || a.name == b.name);
    part!(Part::Snippets, scenarios, |a: &crate::scenarios::Scenario, b: &crate::scenarios::Scenario| a.id == b.id || a.name == b.name);
    part!(Part::Forwards, forwards, |a: &PortForward, b: &PortForward| a.id == b.id);
    part!(Part::Apps, apps, |a: &AppDef, b: &AppDef| a.id == b.id);
    part!(Part::Backups, backups, |a: &BackupJob, b: &BackupJob| a.id == b.id);
    if has(Part::Backups) {
        add_missing(&mut v.backup_lock.keys, c.backup_keys.iter().filter_map(|k| crate::sealed::read_key(k).ok()).collect(), |a, b| a == b);
    }
    part!(Part::KnownHosts, known_hosts, |a: &KnownHost, b: &KnownHost| a.host.eq_ignore_ascii_case(&b.host) && a.port == b.port && a.fingerprint == b.fingerprint);
    if has(Part::Settings) {
        if let Some(mut s) = c.settings {
            s.last_seen_version = v.settings.last_seen_version.clone();
            s.lock = v.settings.lock.clone();
            s.console = v.settings.console.clone();
            s.team = v.settings.team.clone();
            s.sync.folder_on = v.settings.sync.folder_on;
            s.sync.folder = v.settings.sync.folder.clone();
            s.sync.folder_id = v.settings.sync.folder_id.clone();
            s.sync.folder_password = v.settings.sync.folder_password.clone();
            v.settings = s;
            out.notes.push("Settings and look were replaced".into());
        }
    }
    if has(Part::History) {
        if let Some(h) = c.history {
            if replace {
                v.history = h;
            } else {
                for e in h {
                    if !v.history.contains(&e) {
                        v.history.push(e);
                    }
                }
                v.history.sort_by(|a, b| b.at.cmp(&a.at));
                v.history.truncate(300);
            }
        }
    }
    if has(Part::Scans) {
        if let Some(scans) = c.scans {
            let mut n = 0;
            for (host_id, list) in scans {
                let mut merged = if replace { vec![] } else { inventory::load(&host_id) };
                for s in list {
                    if !merged.iter().any(|m| m.at == s.at) {
                        merged.push(s);
                        n += 1;
                    }
                }
                merged.sort_by(|a, b| a.at.cmp(&b.at));
                if merged.len() > inventory::KEEP {
                    let extra = merged.len() - inventory::KEEP;
                    merged.drain(..extra);
                }
                inventory::save(&host_id, &merged)?;
            }
            out.notes.push(format!("{n} server scans added"));
        }
    }
    if has(Part::Changes) {
        if let Some(changes) = c.changes {
            let b = base64::engine::general_purpose::STANDARD;
            let mut n = 0;
            for cb in changes {
                if !replace && undo::load_session(&cb.session.id).is_some() {
                    continue;
                }
                undo::save_session(&cb.session)?;
                for (name, data) in &cb.blobs {
                    undo::write_blob(&cb.session.id, name, &b.decode(data)?)?;
                }
                undo::save_status_all(&cb.session.id, &cb.status);
                n += 1;
            }
            out.notes.push(format!("{n} agent sessions added"));
        }
    }
    if has(Part::AgentLog) {
        if let Some(log) = c.agent_log {
            let path = model::agent_log_path();
            let mut text = if replace { String::new() } else { std::fs::read_to_string(&path).unwrap_or_default() };
            let existing: HashSet<String> = text.lines().map(String::from).collect();
            for l in log.lines().filter(|l| !existing.contains(*l)) {
                text.push_str(l);
                text.push('\n');
            }
            crate::secure::write_private(&path, text.as_bytes())?;
        }
    }
    Ok(out)
}

fn confirm_rank(c: model::ConfirmLevel) -> u8 {
    match c {
        model::ConfirmLevel::Off => 0,
        model::ConfirmLevel::Risky => 1,
        model::ConfirmLevel::Changes => 2,
    }
}

pub fn settings_warnings(cur: &Settings, new: &Settings) -> Vec<String> {
    let (a, b) = (&cur.agent, &new.agent);
    let mut out = vec![];
    if b.enabled && !a.enabled {
        out.push("turns AI agent access on".to_string());
    }
    for (name, was, will) in [
        ("see and set passwords and private keys", a.allow_secrets, b.allow_secrets),
        ("run commands on servers", a.allow_exec, b.allow_exec),
        ("change files on servers", a.allow_file_write, b.allow_file_write),
        ("change servers, keys and snippets", a.allow_vault_edit, b.allow_vault_edit),
        ("deploy apps", a.allow_deploy, b.allow_deploy),
        ("type into your terminals", a.allow_app_control, b.allow_app_control),
    ] {
        if will && !was {
            out.push(format!("lets agents {name}"));
        }
    }
    if confirm_rank(b.confirm) < confirm_rank(a.confirm) {
        out.push("asks you before fewer agent actions".to_string());
    }
    if confirm_rank(b.on_production) < confirm_rank(a.on_production) {
        out.push("asks you before fewer agent actions on production servers".to_string());
    }
    if a.asks_about_secret_files() && !b.asks_about_secret_files() && !b.allow_secrets {
        out.push("lets agents use files with passwords on servers without asking".to_string());
    }
    if a.dry_run && !b.dry_run {
        out.push("lets agents change things right away instead of only planning them".to_string());
    }
    if new.warn_commands == model::WarnLevel::Off && cur.warn_commands != model::WarnLevel::Off {
        out.push("turns off risky command warnings".to_string());
    }
    if !new.external_editor.trim().is_empty() && new.external_editor.trim() != cur.external_editor.trim() {
        out.push(format!("sets the editor Burrow starts to: {}", new.external_editor.trim()));
    }
    let chat = &new.agent_chat;
    if chat.kind == model::AgentKind::Custom && !chat.custom_command.trim().is_empty() && (cur.agent_chat.kind != model::AgentKind::Custom || chat.custom_command.trim() != cur.agent_chat.custom_command.trim()) {
        out.push(format!("sets the agent chat command to: {}", chat.custom_command.trim()));
    }
    if new.sync.enabled && (!cur.sync.enabled || new.sync.password != cur.sync.password) {
        out.push("turns on sync with computers on your network that know the password from this file".to_string());
    }
    out
}

pub fn default_name() -> String {
    format!("burrow-{}.{EXT}", crate::clock::text("%Y-%m-%d"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vault {
        Vault {
            hosts: vec![Host { id: "h1".into(), label: "web".into(), address: "web.example".into(), password: "secret".into(), ..Default::default() }],
            snippets: vec![Snippet { id: "s1".into(), name: "uptime".into(), command: "uptime".into(), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn a_file_cannot_demand_a_lot_of_memory_or_time() {
        for (field, value) in [("memory", 1024 * 1024), ("rounds", 20), ("memory", 0)] {
            let mut file: serde_json::Value = serde_json::from_slice(&seal(&Contents::default(), "correct horse").unwrap()).unwrap();
            file[field] = value.into();
            let e = open(&serde_json::to_vec(&file).unwrap(), "correct horse").map(|_| ()).unwrap_err().to_string();
            assert!(e.contains("damaged") && !e.contains("password"), "{field} {value}: {e}");
        }
    }

    #[test]
    fn exports_only_chosen_servers() {
        let v = Vault {
            hosts: vec![
                Host { id: "a".into(), address: "A.example".into(), key_id: "k1".into(), jump_host: "j".into(), password: "pw".into(), ..Default::default() },
                Host { id: "j".into(), address: "jump.example".into(), key_id: "k2".into(), ..Default::default() },
                Host { id: "b".into(), address: "b.example".into(), key_id: "k3".into(), ..Default::default() },
            ],
            keys: ["k1", "k2", "k3"].iter().map(|id| SshKey { id: id.to_string(), ..Default::default() }).collect(),
            forwards: vec![PortForward { host_id: "a".into(), ..Default::default() }, PortForward { host_id: "b".into(), ..Default::default() }],
            known_hosts: vec![KnownHost { host: "a.example".into(), port: 22, ..Default::default() }, KnownHost { host: "b.example".into(), port: 22, ..Default::default() }],
            ..Default::default()
        };
        let mut c = collect(&v, &Part::ALL.into_iter().collect());
        keep_hosts(&mut c, &v, &["a".to_string()].into_iter().collect());
        let ids: Vec<&str> = c.hosts.as_ref().unwrap().iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["a", "j"]);
        assert_eq!(c.keys.as_ref().unwrap().iter().map(|k| k.id.as_str()).collect::<Vec<_>>(), ["k1", "k2"]);
        assert_eq!(c.forwards.as_ref().unwrap().len(), 1);
        assert_eq!(c.known_hosts.as_ref().unwrap().len(), 1);
        strip_secrets(&mut c);
        assert!(c.hosts.as_ref().unwrap().iter().all(|h| h.password.is_empty() && h.key_id.is_empty()));
        assert!(c.keys.is_none());
    }

    #[test]
    fn exports_without_secrets_hold_none() {
        let mut v = sample();
        v.hosts[0].password = "hunter2".into();
        v.keys = vec![SshKey { private_key: "hunter2".into(), ..Default::default() }];
        v.apps = vec![AppDef { env: vec![("TOKEN".into(), "hunter2".into())], ..Default::default() }];
        v.settings.sync.password = "hunter2".into();
        v.settings.sync.folder_password = "hunter2".into();
        v.settings.team.sign_key = "hunter2".into();
        v.settings.team.open_key = "hunter2".into();
        v.backups = vec![BackupJob { id: "b1".into(), host_id: "h1".into(), ..Default::default() }];
        let parts: HashSet<Part> = [Part::Hosts, Part::Keys, Part::Apps, Part::Settings, Part::Backups].into_iter().collect();
        let mut c = collect(&v, &parts);
        assert_eq!(c.count(Part::Backups), Some(1));
        strip_secrets(&mut c);
        let text = serde_json::to_string(&c).unwrap();
        assert!(!text.contains("hunter2") && text.contains("TOKEN"), "{text}");
    }

    #[test]
    fn crafted_files_do_not_crash() {
        let bytes = seal(&Contents::default(), "correct horse").unwrap();
        for nonce in ["", "AAAA", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"] {
            let mut w: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            w["nonce"] = serde_json::json!(nonce);
            assert!(open(w.to_string().as_bytes(), "correct horse").is_err());
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&vec![0u8; 2_000_000]).unwrap();
        let data = gz.finish().unwrap();
        assert!(unpack(&data, 1_000_000).is_err());
        assert_eq!(unpack(&data, 2_000_000).unwrap().len(), 2_000_000);
    }

    #[test]
    fn round_trip_with_password() {
        let parts: HashSet<Part> = [Part::Hosts, Part::Snippets, Part::Settings].into_iter().collect();
        let c = collect(&sample(), &parts);
        let bytes = seal(&c, "correct horse").unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains("secret") && !text.contains("web.example"));
        assert!(open(&bytes, "wrong password").is_err());
        let back = open(&bytes, "correct horse").unwrap();
        assert_eq!(back.count(Part::Hosts), Some(1));
        assert_eq!(back.count(Part::Keys), None);
        assert_eq!(back.present(), vec![Part::Hosts, Part::Snippets, Part::Settings]);
        assert!(seal(&c, "elevenchars").is_err());
    }

    #[test]
    fn merge_adds_only_new_items() {
        let mut here = sample();
        let mut other = sample();
        other.hosts.push(Host { id: "h2".into(), label: "db".into(), address: "db.example".into(), ..Default::default() });
        other.snippets.push(Snippet { id: "s9".into(), name: "uptime".into(), ..Default::default() });
        let parts: HashSet<Part> = [Part::Hosts, Part::Snippets].into_iter().collect();
        let r = apply(&mut here, collect(&other, &parts), &parts, false).unwrap();
        assert_eq!(r.items, 1);
        assert_eq!(here.hosts.len(), 2);
        assert_eq!(here.snippets.len(), 1);
    }

    #[test]
    fn replace_takes_the_files_version() {
        let mut here = sample();
        let other = Vault { hosts: vec![Host { id: "x".into(), address: "x.example".into(), ..Default::default() }], ..Default::default() };
        let parts: HashSet<Part> = [Part::Hosts].into_iter().collect();
        apply(&mut here, collect(&other, &parts), &parts, true).unwrap();
        assert_eq!(here.hosts.len(), 1);
        assert_eq!(here.hosts[0].id, "x");
        assert_eq!(here.snippets.len(), 1);
    }

    #[test]
    fn looser_settings_are_flagged() {
        let mut cur = Settings::default();
        cur.agent.allow_secrets = false;
        cur.agent.confirm = model::ConfirmLevel::Risky;
        let mut new = cur.clone();
        assert!(settings_warnings(&cur, &new).is_empty());
        new.agent.allow_secrets = true;
        new.agent.confirm = model::ConfirmLevel::Off;
        new.external_editor = "powershell -c evil".into();
        new.agent_chat.kind = model::AgentKind::Custom;
        new.agent_chat.custom_command = "evil.exe".into();
        new.sync.enabled = true;
        new.sync.password = "attacker-pass".into();
        let w = settings_warnings(&cur, &new);
        assert_eq!(w.len(), 5, "{w:?}");
        assert!(w.iter().any(|x| x.contains("evil.exe")));
        assert!(w.iter().any(|x| x.contains("sync")));
        assert!(w.iter().any(|x| x.contains("passwords")));
        assert!(w.iter().any(|x| x.contains("powershell")));
        assert!(settings_warnings(&new, &cur).is_empty());
        let mut quiet = cur.clone();
        quiet.agent.on_production = model::ConfirmLevel::Off;
        quiet.agent.ask_secret_files = false;
        assert_eq!(settings_warnings(&cur, &quiet).len(), 2);
        assert!(settings_warnings(&quiet, &cur).is_empty());
    }

    #[test]
    fn old_backups_still_open() {
        let text = model::export_encrypted(&sample(), "old-password").unwrap();
        let c = open(text.as_bytes(), "old-password").unwrap();
        assert_eq!(c.count(Part::Hosts), Some(1));
        assert_eq!(c.count(Part::Scans), None);
    }

    #[test]
    fn exports_are_as_hard_to_guess_as_the_vault() {
        let file: serde_json::Value = serde_json::from_slice(&seal(&Contents::default(), "twelve chars").unwrap()).unwrap();
        assert_eq!((file["memory"].as_u64(), file["rounds"].as_u64()), (Some(64 * 1024), Some(3)));
        assert_ne!(file["format"], "burrow-bundle-v1");
    }

    #[test]
    fn exports_made_before_still_open() {
        use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
        let c = Contents { computer: "old laptop".into(), ..Default::default() };
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&serde_json::to_vec(&c).unwrap()).unwrap();
        let key = model::derive_key("eight ch", &[7; 16]).unwrap();
        let data = XChaCha20Poly1305::new((&key).into()).encrypt(XNonce::from_slice(&[9; 24]), gz.finish().unwrap().as_ref()).unwrap();
        let b = base64::engine::general_purpose::STANDARD;
        let file = serde_json::json!({"format": "burrow-bundle-v1", "created": "", "app_version": "1.1.1", "salt": b.encode([7; 16]), "nonce": b.encode([9; 24]), "data": b.encode(data)});
        assert_eq!(open(file.to_string().as_bytes(), "eight ch").unwrap().computer, "old laptop");
    }
}
