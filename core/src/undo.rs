use crate::model::{self, Host, Vault};
use crate::ssh::{self, SshHandle};
use anyhow::{anyhow, bail, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

pub const SNAPSHOT_LIMIT_KB: u64 = 512_000;
pub const SNAPSHOT_TOTAL_KB: u64 = 2_048_000;
const SNAPSHOT_ROOM_KB: u64 = 200_000;
pub const FILE_LIMIT: u64 = 2_000_000;
pub const KEEP_DAYS: i64 = 14;
pub const CONFLICT: &str = "Changed since: ";
const REMOTE_DIR: &str = "$HOME/.cache/burrow-undo";
const SECTIONS: [&str; 7] = ["hosts", "keys", "snippets", "forwards", "known_hosts", "apps", "backups"];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub id: String,
    pub client: String,
    pub started: String,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub id: String,
    pub at: String,
    pub tool: String,
    pub summary: String,
    pub host_id: String,
    pub host: String,
    pub ok: bool,
    pub steps: Vec<Step>,
    pub vault: Vec<VaultItem>,
    pub reason: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    Snapshot {
        path: String,
        existed: bool,
        archive: String,
        #[serde(default)]
        after: String,
    },
    File { path: String, old: Option<String>, new: String, mode: Option<u32> },
    Move { from: String, to: String },
    Mode { path: String, mode: String },
    Modes { path: String, list: String },
    RemoveEmptyDirs { path: String },
    RemoveNew {
        dir: String,
        before: Vec<String>,
        #[serde(default)]
        created: Option<Vec<String>>,
    },
    AuthorizedKey { key: String },
    Release { app_id: String, release: String },
    Env { app_id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultItem {
    pub section: String,
    pub id: String,
    pub label: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub undone: bool,
    pub error: String,
    pub at: String,
    pub done: usize,
}

impl Change {
    pub fn undoable(&self) -> bool {
        !self.steps.is_empty() || !self.vault.is_empty()
    }

    pub fn file_diff(&self) -> Option<(&str, Option<&str>, &str)> {
        self.steps.iter().find_map(|s| match s {
            Step::File { path, old, new, .. } => Some((path.as_str(), old.as_deref(), new.as_str())),
            _ => None,
        })
    }

    pub fn remote_files(&self) -> Vec<String> {
        self.steps
            .iter()
            .filter_map(|s| match s {
                Step::Snapshot { archive, existed: true, .. } => Some(archive.clone()),
                Step::Modes { list, .. } => Some(list.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn describe(&self) -> String {
        let mut parts = vec![];
        for s in &self.steps {
            parts.push(match s {
                Step::Snapshot { path, existed: true, .. } => format!("Put back {path} as it was"),
                Step::Snapshot { path, existed: false, .. } => format!("Delete {path} (it didn't exist before)"),
                Step::File { path, old: Some(_), .. } => format!("Put back the old content of {path}"),
                Step::File { path, old: None, .. } => format!("Delete {path} (it didn't exist before)"),
                Step::Move { from, to } => format!("Move {to} back to {from}"),
                Step::Mode { path, mode } => format!("Set permissions of {path} back to {mode}"),
                Step::Modes { path, .. } => format!("Set permissions inside {path} back"),
                Step::RemoveEmptyDirs { path } => format!("Remove the empty folders created at {path}"),
                Step::RemoveNew { dir, .. } => format!("Remove what was unpacked into {dir}"),
                Step::AuthorizedKey { .. } => "Remove the key from authorized_keys".to_string(),
                Step::Release { release, .. } => format!("Switch the app back to release {release}"),
                Step::Env { .. } => "Restore the app's environment variables and restart it".to_string(),
            });
        }
        for v in &self.vault {
            let what = section_noun(&v.section);
            parts.push(match (&v.before, &v.after) {
                (None, Some(_)) => format!("Remove {what} {}", v.label),
                (Some(_), None) => format!("Bring back {what} {}", v.label),
                _ => format!("Restore {what} {}", v.label),
            });
        }
        parts.join("\n")
    }
}

fn section_noun(s: &str) -> &'static str {
    match s {
        "hosts" => "host",
        "keys" => "key",
        "snippets" => "snippet",
        "forwards" => "tunnel",
        "known_hosts" => "server identity",
        "backups" => "backup",
        _ => "app",
    }
}

fn dir() -> PathBuf {
    let d = model::data_dir().join("changes");
    let _ = std::fs::create_dir_all(&d);
    crate::secure::restrict_dir(&d);
    d
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn session_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

fn status_path(id: &str) -> PathBuf {
    dir().join(format!("{id}.state.json"))
}

fn blob_dir(id: &str) -> PathBuf {
    dir().join(id)
}

pub fn new_session_id() -> String {
    format!("{}-{}", crate::clock::text("%Y%m%d-%H%M%S"), &uuid::Uuid::new_v4().simple().to_string()[..6])
}

pub fn save_session(s: &Session) -> Result<()> {
    if !safe_id(&s.id) {
        bail!("bad session id");
    }
    let sealed = crate::secure::seal(&serde_json::to_string(s)?)?;
    let p = session_path(&s.id);
    let tmp = p.with_extension("json.tmp");
    crate::secure::write_private(&tmp, sealed.as_bytes())?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

pub fn load_session(id: &str) -> Option<Session> {
    if !safe_id(id) {
        return None;
    }
    let text = std::fs::read_to_string(session_path(id)).ok()?;
    serde_json::from_str(&crate::secure::open(&text).ok()?).ok()
}

pub fn list_sessions() -> Vec<Session> {
    let mut out: Vec<Session> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".json")?;
            if id.ends_with(".state") {
                return None;
            }
            load_session(id)
        })
        .collect();
    out.sort_by(|a, b| b.started.cmp(&a.started));
    out
}

pub fn save_blob(session: &str, data: &[u8]) -> Result<String> {
    let d = blob_dir(session);
    std::fs::create_dir_all(&d)?;
    crate::secure::restrict_dir(&d);
    let name = model::new_id();
    let sealed = crate::secure::seal(&base64::engine::general_purpose::STANDARD.encode(data))?;
    crate::secure::write_private(&d.join(&name), sealed.as_bytes())?;
    Ok(name)
}

pub fn load_blob(session: &str, name: &str) -> Result<Vec<u8>> {
    if !safe_id(session) || !safe_id(name) {
        bail!("bad backup name");
    }
    let text = std::fs::read_to_string(blob_dir(session).join(name)).map_err(|_| anyhow!("The saved copy is missing"))?;
    Ok(base64::engine::general_purpose::STANDARD.decode(crate::secure::open(&text)?.trim())?)
}

pub fn blob_names(session: &str) -> Vec<String> {
    if !safe_id(session) {
        return vec![];
    }
    std::fs::read_dir(blob_dir(session)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| safe_id(n)).collect()
}

pub fn write_blob(session: &str, name: &str, data: &[u8]) -> Result<()> {
    if !safe_id(session) || !safe_id(name) {
        bail!("bad backup name");
    }
    let d = blob_dir(session);
    std::fs::create_dir_all(&d)?;
    crate::secure::restrict_dir(&d);
    let sealed = crate::secure::seal(&base64::engine::general_purpose::STANDARD.encode(data))?;
    crate::secure::write_private(&d.join(name), sealed.as_bytes())?;
    Ok(())
}

pub fn save_status_all(session: &str, all: &HashMap<String, Status>) {
    if !safe_id(session) {
        return;
    }
    if let Ok(t) = serde_json::to_string_pretty(all) {
        let _ = crate::secure::write_private(&status_path(session), t.as_bytes());
    }
}

pub fn load_status(id: &str) -> HashMap<String, Status> {
    std::fs::read_to_string(status_path(id)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn set_status(session: &str, change: &str, status: Status) {
    let mut all = load_status(session);
    all.insert(change.to_string(), status);
    if let Ok(t) = serde_json::to_string_pretty(&all) {
        let _ = crate::secure::write_private(&status_path(session), t.as_bytes());
    }
}

pub fn forget_local(id: &str) {
    if !safe_id(id) {
        return;
    }
    let _ = std::fs::remove_file(session_path(id));
    let _ = std::fs::remove_file(status_path(id));
    let _ = std::fs::remove_dir_all(blob_dir(id));
}

pub fn expired(s: &Session) -> bool {
    crate::clock::seconds_since(&s.started).is_some_and(|t| t >= (KEEP_DAYS * crate::clock::DAY) as f32)
}

pub struct Recorder {
    pub session: Session,
}

impl Default for Recorder {
    fn default() -> Recorder {
        Recorder::new()
    }
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder { session: Session { id: new_session_id(), client: "AI agent".into(), started: model::now(), changes: vec![] } }
    }

    pub fn push(&mut self, c: Change) {
        self.session.changes.push(c);
        let _ = save_session(&self.session);
    }
}

fn item_key(section: &str, v: &Value) -> String {
    if section == "known_hosts" {
        format!("{}:{}", v["host"].as_str().unwrap_or("").to_lowercase(), v["port"].as_u64().unwrap_or(22))
    } else {
        v["id"].as_str().unwrap_or("").to_string()
    }
}

fn item_label(section: &str, v: &Value) -> String {
    match section {
        "hosts" => v["label"].as_str().filter(|s| !s.is_empty()).or(v["address"].as_str()).unwrap_or("").to_string(),
        "known_hosts" => format!("{}:{}", v["host"].as_str().unwrap_or(""), v["port"].as_u64().unwrap_or(22)),
        _ => v["name"].as_str().unwrap_or("").to_string(),
    }
}

fn comparable(section: &str, v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        let volatile: &[&str] = match section {
            "hosts" => &["last_connected", "connect_count"],
            "known_hosts" => &["added"],
            _ => &[],
        };
        for k in volatile {
            o.remove(*k);
        }
    }
    v
}

fn items(v: &Value, section: &str) -> Vec<(String, Value)> {
    v[section].as_array().map(|a| a.iter().map(|x| (item_key(section, x), x.clone())).collect()).unwrap_or_default()
}

pub fn sections_for(tool: &str) -> &'static [&'static str] {
    match tool {
        "add_host" | "update_host" => &["hosts", "forwards"],
        "delete_host" => &["hosts", "forwards", "apps", "backups"],
        "save_snippet" | "delete_snippet" => &["snippets"],
        "generate_key" | "delete_key" => &["keys", "hosts"],
        "install_key_on_host" => &["hosts"],
        "save_port_forward" | "delete_port_forward" => &["forwards"],
        "forget_known_host" => &["known_hosts"],
        "deploy_app" | "app_rollback" | "app_remove" | "set_app_env" | "expose_app" => &["apps"],
        _ => &[],
    }
}

pub fn vault_diff(before: &Vault, after: &Vault, sections: &[&str]) -> Vec<VaultItem> {
    let (Ok(b), Ok(a)) = (serde_json::to_value(before), serde_json::to_value(after)) else { return vec![] };
    let mut out = vec![];
    for section in SECTIONS.iter().filter(|s| sections.contains(s)) {
        let bi = items(&b, section);
        let ai = items(&a, section);
        let mut keys: Vec<String> = bi.iter().map(|x| x.0.clone()).collect();
        for (k, _) in &ai {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
        for k in keys {
            let bv = bi.iter().find(|x| x.0 == k).map(|x| x.1.clone());
            let av = ai.iter().find(|x| x.0 == k).map(|x| x.1.clone());
            let same = match (&bv, &av) {
                (Some(x), Some(y)) => comparable(section, x) == comparable(section, y),
                (None, None) => true,
                _ => false,
            };
            if !same {
                let label = item_label(section, av.as_ref().or(bv.as_ref()).unwrap_or(&Value::Null));
                out.push(VaultItem { section: section.to_string(), id: k, label, before: bv, after: av });
            }
        }
    }
    out
}

fn status_fields(section: &str) -> &'static [&'static str] {
    match section {
        "apps" => &["last_status", "last_deploy", "current_release", "detected_kind"],
        "hosts" => &["last_connected", "connect_count"],
        "known_hosts" => &["added"],
        _ => &[],
    }
}

fn changed_fields(before: &Value, after: &Value) -> Vec<String> {
    let empty = serde_json::Map::new();
    let b = before.as_object().unwrap_or(&empty);
    let a = after.as_object().unwrap_or(&empty);
    let mut keys: Vec<String> = b.keys().cloned().collect();
    for k in a.keys() {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys.into_iter().filter(|k| b.get(k) != a.get(k)).collect()
}

pub fn vault_undo(v: &mut Vault, list: &[VaultItem], force: bool) -> Result<()> {
    let mut j = serde_json::to_value(&*v)?;
    for item in list.iter().rev() {
        let section = item.section.as_str();
        let arr = j[section].as_array_mut().ok_or_else(|| anyhow!("unknown part of the vault: {section}"))?;
        let pos = arr.iter().position(|x| item_key(section, x) == item.id);
        let conflict = || anyhow!("{CONFLICT}{} {} was changed again after the agent", section_noun(section), item.label);
        match (pos, &item.before, &item.after) {
            (Some(p), Some(b), Some(a)) => {
                let fields = changed_fields(b, a);
                if !force && fields.iter().any(|f| !status_fields(section).contains(&f.as_str()) && arr[p].get(f) != a.get(f)) {
                    bail!(conflict());
                }
                if let Some(cur) = arr[p].as_object_mut() {
                    for f in fields {
                        match b.get(&f) {
                            Some(val) => {
                                cur.insert(f, val.clone());
                            }
                            None => {
                                cur.remove(&f);
                            }
                        }
                    }
                }
            }
            (Some(p), None, Some(a)) => {
                if !force && comparable(section, &arr[p]) != comparable(section, a) {
                    bail!(conflict());
                }
                arr.remove(p);
            }
            (Some(p), Some(b), None) => {
                if !force {
                    bail!(conflict());
                }
                arr[p] = b.clone();
            }
            (None, Some(b), after) => {
                if !force && after.is_some() {
                    bail!(conflict());
                }
                arr.push(b.clone());
            }
            (Some(_), None, None) | (None, None, _) => {}
        }
    }
    let broken = v.broken;
    *v = serde_json::from_value(j)?;
    v.broken = broken;
    Ok(())
}

pub fn safe_target(p: &str) -> bool {
    let t = model::clean_remote(p);
    !matches!(t.as_str(), "" | "/" | "~" | "." | ".." | "$HOME" | "/root" | "/home" | "/etc" | "/usr" | "/var" | "/bin" | "/sbin" | "/lib" | "/boot" | "/opt" | "/srv") && !t.contains('\0')
}

fn q(s: &str) -> String {
    ssh::shell_quote(s)
}

pub fn archive_name(change: &str, n: usize) -> String {
    format!("{change}-{n}.tgz")
}

pub enum Snap {
    Saved(Step),
    Missing(Step),
    Skipped(String),
}

pub fn snapshot_cmd(path: &str, archive: &str, total_kb: u64) -> String {
    format!(
        "p={p}; c=\"{REMOTE_DIR}\"; a=\"$c/{archive}\"; mkdir -p \"$c\" && chmod 700 \"$c\" || exit 3; \
         if [ -e \"$p\" ] || [ -L \"$p\" ]; then \
           s=$(du -sk -- \"$p\" 2>/dev/null | cut -f1); s=${{s:-0}}; \
           if [ \"$s\" -gt {SNAPSHOT_LIMIT_KB} ]; then echo \"BIG $s\"; exit 0; fi; \
           f=$(df -Pk \"$c\" 2>/dev/null | awk 'NR==2 {{ print $4 }}'); \
           if [ -n \"$f\" ] && [ \"$f\" -lt $((s + {SNAPSHOT_ROOM_KB})) ]; then echo \"FULL $f\"; exit 0; fi; \
           for o in $(ls -tr \"$c\" | grep '\\.tgz$'); do u=$(du -sk \"$c\" | cut -f1); [ $((u + s)) -le {total_kb} ] && break; rm -f -- \"$c/$o\"; done; \
           d=$(dirname -- \"$p\"); b=$(basename -- \"$p\"); \
           if e=$(tar -czf \"$a\" -C \"$d\" -- \"$b\" 2>&1); then echo SAVED; else echo \"FAIL $(printf '%s' \"$e\" | head -c 300)\"; rm -f \"$a\"; fi; \
         else echo MISSING; fi",
        p = q(path)
    )
}

pub fn fingerprint_cmd(path: &str) -> String {
    let p = ssh::operand(path);
    format!(
        "{{ find {p} -type d -exec printf 'folder %s\\n' {{}} +; find {p} -type l -exec sh -c 'for l; do printf \"link %s %s\\n\" \"$l\" \"$(readlink \"$l\")\"; done' - {{}} +; \
         find {p} -type f -exec cksum {{}} +; find {p} ! -type d ! -type l ! -type f -exec printf 'other %s\\n' {{}} +; }} 2>/dev/null | sort | cksum"
    )
}

pub async fn fingerprint(h: &SshHandle, path: &str) -> String {
    ssh::exec(h, &fingerprint_cmd(path), Duration::from_secs(60), None).await.map(|r| r.stdout.trim().to_string()).unwrap_or_default()
}

pub fn restore_cmd(path: &str, existed: bool, archive: &str, after: &str, force: bool) -> String {
    let check = if force {
        String::new()
    } else if after.is_empty() {
        format!("echo {} >&2; exit 1; ", q(&format!("{CONFLICT}Burrow could not note how {path} looked after the agent, so it can't tell if anyone changed it later")))
    } else {
        format!("[ \"$({})\" = {} ] || {{ echo {} >&2; exit 1; }}; ", fingerprint_cmd(path), q(after), q(&format!("{CONFLICT}{path} was changed again after the agent")))
    };
    format!(
        "p={p}; a=\"{REMOTE_DIR}/{archive}\"; d=$(dirname -- \"$p\"); \
         if [ {e} = 1 ] && [ ! -f \"$a\" ]; then echo 'The backup copy is no longer on the server' >&2; exit 1; fi; \
         {check}\
         if [ {e} = 0 ]; then rm -rf -- \"$p\"; exit $?; fi; \
         b=$(basename -- \"$p\"); mkdir -p -- \"$d\" && t=$(mktemp -d \"$d/.burrow-undo.XXXXXX\") || exit 1; \
         if ! tar -xzf \"$a\" -C \"$t\" || {{ [ ! -e \"$t/$b\" ] && [ ! -L \"$t/$b\" ]; }}; then rm -rf -- \"$t\"; echo 'The backup copy could not be unpacked, nothing was changed' >&2; exit 1; fi; \
         if [ -e \"$p\" ] || [ -L \"$p\" ]; then mv -- \"$p\" \"$t/.burrow-old\" || {{ rm -rf -- \"$t\"; exit 1; }}; fi; \
         if mv -- \"$t/$b\" \"$p\"; then rm -rf -- \"$t\" \"$a\"; else [ -e \"$t/.burrow-old\" ] && mv -- \"$t/.burrow-old\" \"$p\"; exit 1; fi",
        p = q(path),
        e = if existed { 1 } else { 0 }
    )
}

pub async fn snapshot(h: &SshHandle, path: &str, change: &str, n: usize) -> Snap {
    if !safe_target(path) {
        return Snap::Skipped(format!("{path} is too big a folder to back up"));
    }
    let archive = archive_name(change, n);
    let cmd = snapshot_cmd(path, &archive, SNAPSHOT_TOTAL_KB);
    match ssh::exec(h, &cmd, Duration::from_secs(300), None).await {
        Ok(r) => {
            let out = r.stdout.trim().to_string();
            if out == "SAVED" {
                Snap::Saved(Step::Snapshot { path: path.into(), existed: true, archive, after: String::new() })
            } else if out == "MISSING" {
                Snap::Missing(Step::Snapshot { path: path.into(), existed: false, archive, after: String::new() })
            } else if let Some(kb) = out.strip_prefix("BIG ") {
                let mb = kb.trim().parse::<u64>().unwrap_or(0) / 1024;
                Snap::Skipped(format!("{path} is {mb} MB, too big to keep a copy"))
            } else if let Some(kb) = out.strip_prefix("FULL ") {
                Snap::Skipped(format!("Only {} MB is free on the server, so no copy of {path} was kept", kb.trim().parse::<u64>().unwrap_or(0) / 1024))
            } else if let Some(e) = out.strip_prefix("FAIL") {
                Snap::Skipped(format!("Could not back up {path}: {}", e.trim()))
            } else {
                Snap::Skipped(format!("Could not back up {path}: {}", if r.stderr.trim().is_empty() { "tar is missing on the server" } else { r.stderr.trim() }))
            }
        }
        Err(e) => Snap::Skipped(format!("Could not back up {path}: {e}")),
    }
}

async fn sh(h: &SshHandle, cmd: &str) -> Result<String> {
    let r = ssh::exec(h, cmd, Duration::from_secs(600), None).await?;
    if r.exit_code != Some(0) {
        let msg = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
        bail!("{}", if msg.is_empty() { "the command failed on the server" } else { msg });
    }
    Ok(r.stdout)
}

pub async fn first_missing_dir(h: &SshHandle, path: &str) -> Option<String> {
    let cmd = format!("c={}; m=; while [ -n \"$c\" ] && [ \"$c\" != / ] && [ \"$c\" != . ] && [ ! -e \"$c\" ]; do m=$c; c=$(dirname -- \"$c\"); done; printf '%s' \"$m\"", q(path.trim_end_matches('/')));
    let out = sh(h, &cmd).await.ok()?;
    (!out.is_empty()).then_some(out)
}

fn save_modes_cmd(path: &str, list: &str) -> String {
    format!("mkdir -p \"{REMOTE_DIR}\" && chmod 700 \"{REMOTE_DIR}\" && if stat -c %a / >/dev/null 2>&1; then find {p} -exec stat -c '%a %n' {{}} +; else find {p} -exec stat -f '%Lp %N' {{}} +; fi > \"{REMOTE_DIR}/{list}\"", p = ssh::operand(path))
}

pub async fn save_modes(h: &SshHandle, path: &str, change: &str) -> Result<Step> {
    let list = format!("{change}.modes");
    sh(h, &save_modes_cmd(path, &list)).await?;
    Ok(Step::Modes { path: path.into(), list })
}

pub async fn current_mode(h: &SshHandle, path: &str) -> Result<Step> {
    let mode = sh(h, &format!("stat -c %a -- {p} 2>/dev/null || stat -f %Lp -- {p}", p = q(path))).await?.trim().to_string();
    if mode.is_empty() || !mode.chars().all(|c| c.is_ascii_digit()) {
        bail!("could not read the permissions of {path}");
    }
    Ok(Step::Mode { path: path.into(), mode })
}

pub async fn key_present(h: &SshHandle, key: &str) -> bool {
    sh(h, &format!("grep -qxF {} ~/.ssh/authorized_keys", q(key.trim()))).await.is_ok()
}

pub struct Undoer<'a> {
    pub session: &'a str,
    pub host: Option<Host>,
    pub vault: Vault,
    pub force: bool,
    conn: Option<std::sync::Arc<ssh::SftpConn>>,
}

impl<'a> Undoer<'a> {
    pub fn new(session: &'a str, host: Option<Host>, vault: Vault, force: bool) -> Undoer<'a> {
        Undoer { session, host, vault, force, conn: None }
    }

    async fn conn(&mut self) -> Result<std::sync::Arc<ssh::SftpConn>> {
        if let Some(c) = &self.conn {
            return Ok(c.clone());
        }
        let host = self.host.clone().ok_or_else(|| anyhow!("The server for this change is no longer saved in Burrow"))?;
        let (c, _) = ssh::open_sftp(&host, &self.vault).await?;
        let c = std::sync::Arc::new(c);
        self.conn = Some(c.clone());
        Ok(c)
    }

    pub async fn step(&mut self, s: &Step) -> Result<()> {
        match s {
            Step::Snapshot { path, existed, archive, after } => {
                if !safe_target(path) {
                    bail!("Refusing to touch {path}");
                }
                let c = self.conn().await?;
                let cmd = restore_cmd(path, *existed, archive, after, self.force);
                sh(&c.handle, &cmd).await?;
            }
            Step::File { path, old, new, mode } => {
                use tokio::io::AsyncReadExt;
                let c = self.conn().await?;
                if !self.force {
                    let expected = load_blob(self.session, new)?;
                    let now = match c.sftp.open(path.clone()).await {
                        Ok(f) => {
                            let mut data = vec![];
                            let mut f = f.take(FILE_LIMIT * 4);
                            f.read_to_end(&mut data).await?;
                            Some(data)
                        }
                        Err(_) => None,
                    };
                    if now.as_deref() != Some(expected.as_slice()) {
                        bail!("{CONFLICT}{path} was changed again after the agent wrote it");
                    }
                }
                match old {
                    Some(b) => {
                        let data = load_blob(self.session, b)?;
                        ssh::write_remote(&c, path, &data).await?;
                        if let Some(m) = mode {
                            let _ = sh(&c.handle, &format!("chmod {:o} -- {}", m & 0o7777, q(path))).await;
                        }
                    }
                    None => {
                        if c.sftp.try_exists(path.clone()).await.unwrap_or(false) {
                            c.sftp.remove_file(path.clone()).await.map_err(|e| anyhow!("Cannot delete {path}: {e}"))?;
                        }
                    }
                }
            }
            Step::Move { from, to } => {
                let c = self.conn().await?;
                sh(&c.handle, &format!("if [ -e {f} ]; then echo 'Something is already at {fd}' >&2; exit 1; fi; mkdir -p -- \"$(dirname -- {f})\" && mv -- {t} {f}", f = q(from), t = q(to), fd = from.replace('\'', ""))).await?;
            }
            Step::Mode { path, mode } => {
                let c = self.conn().await?;
                sh(&c.handle, &format!("chmod {mode} -- {}", q(path))).await?;
            }
            Step::Modes { list, .. } => {
                let c = self.conn().await?;
                sh(&c.handle, &format!("f=\"{REMOTE_DIR}/{list}\"; [ -f \"$f\" ] || {{ echo 'The saved permissions are no longer on the server' >&2; exit 1; }}; while IFS= read -r l; do chmod \"${{l%% *}}\" -- \"${{l#* }}\" 2>/dev/null; done < \"$f\"; rm -f -- \"$f\"")).await?;
            }
            Step::RemoveEmptyDirs { path } => {
                if !safe_target(path) {
                    bail!("Refusing to touch {path}");
                }
                let c = self.conn().await?;
                let out = sh(&c.handle, &format!("p={p}; [ -d \"$p\" ] && find {o} -depth -type d -empty -delete; [ -e \"$p\" ] && echo KEPT; true", p = q(path), o = ssh::operand(path))).await?;
                if out.contains("KEPT") {
                    bail!("{path} is not empty any more, so it was kept");
                }
            }
            Step::RemoveNew { dir, before, created } => {
                let Some(created) = created else { bail!("Burrow did not note which files were unpacked into {dir}, so remove them by hand") };
                let c = self.conn().await?;
                for e in ssh::list_dir(&c.sftp, dir).await? {
                    if created.contains(&e.name) && !before.contains(&e.name) {
                        ssh::remove_tree(&c, &ssh::join_remote(dir, &e.name)).await?;
                    }
                }
            }
            Step::AuthorizedKey { key } => {
                let c = self.conn().await?;
                sh(&c.handle, &format!("f=~/.ssh/authorized_keys; [ -f \"$f\" ] || exit 0; grep -vxF {k} \"$f\" > \"$f.burrow-tmp\"; cat \"$f.burrow-tmp\" > \"$f\"; rm -f \"$f.burrow-tmp\"", k = q(key.trim()))).await?;
            }
            Step::Release { app_id, release } => {
                let app = self.vault.apps.iter().find(|a| a.id == *app_id).cloned().ok_or_else(|| anyhow!("The app is no longer saved in Burrow"))?;
                let host = self.host.clone().ok_or_else(|| anyhow!("The server for this app is no longer saved in Burrow"))?;
                let rt = tokio::runtime::Handle::current();
                let (vault, rel) = (self.vault.clone(), release.clone());
                let job = crate::deploy::spawn(&rt, &format!("Undo: roll back {}", app.name), move |job| crate::deploy::rollback(job, host, vault, app, Some(rel)));
                while !job.is_done() {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                if let Some(Err(e)) = job.result() {
                    bail!("{e}");
                }
            }
            Step::Env { app_id } => {
                let app = self.vault.apps.iter().find(|a| a.id == *app_id).cloned().ok_or_else(|| anyhow!("The app is no longer saved in Burrow"))?;
                let host = self.host.clone().ok_or_else(|| anyhow!("The server for this app is no longer saved in Burrow"))?;
                crate::deploy::apply_env(&host, &self.vault, &app).await?;
            }
        }
        Ok(())
    }
}

pub async fn undo_change(session: &str, change: &Change, force: bool) -> Result<()> {
    if !change.undoable() {
        bail!("{}", if change.reason.is_empty() { "This change can't be undone" } else { &change.reason });
    }
    let mut vault = Vault::try_load()?;
    vault_undo(&mut vault, &change.vault, force)?;
    let host = vault.host_by_id(&change.host_id).cloned();
    let mut u = Undoer::new(session, host, vault, force);
    let count = change.steps.len();
    let before = load_status(session).remove(&change.id).map_or(0, |s| s.done);
    for (i, s) in change.steps.iter().rev().enumerate().skip(before) {
        match u.step(s).await {
            Ok(()) => set_status(session, &change.id, Status { done: i + 1, at: model::now(), ..Default::default() }),
            Err(e) if i > 0 && !e.to_string().starts_with(CONFLICT) => bail!("{i} of {count} steps were undone, then: {e}. Undo again to go on from there."),
            Err(e) => return Err(e),
        }
    }
    if !change.vault.is_empty() {
        Vault::change(|v| vault_undo(v, &change.vault, force))?;
    }
    Ok(())
}

pub async fn cleanup_remote(session: &Session) {
    let vault = Vault::load();
    let mut by_host: HashMap<String, Vec<String>> = HashMap::new();
    for c in &session.changes {
        let files = c.remote_files();
        if !files.is_empty() {
            by_host.entry(c.host_id.clone()).or_default().extend(files);
        }
    }
    for (hid, files) in by_host {
        let Some(host) = vault.host_by_id(&hid).cloned() else { continue };
        let names: Vec<String> = files.iter().filter(|f| safe_id(f.trim_end_matches(".tgz").trim_end_matches(".modes"))).map(|f| q(f)).collect();
        if names.is_empty() {
            continue;
        }
        let fut = async {
            let c = ssh::connect(&host, &vault).await?;
            ssh::exec(&c.handle, &format!("cd \"{REMOTE_DIR}\" 2>/dev/null && rm -f -- {}", names.join(" ")), Duration::from_secs(30), None).await
        };
        let _ = tokio::time::timeout(Duration::from_secs(20), fut).await;
    }
}

pub fn forget(rt: &tokio::runtime::Handle, session: Session) {
    forget_local(&session.id);
    rt.spawn(async move { cleanup_remote(&session).await });
}

pub fn prune_old(rt: &tokio::runtime::Handle) {
    let rt2 = rt.clone();
    rt.spawn_blocking(move || {
        for s in list_sessions().into_iter().filter(expired) {
            forget(&rt2, s);
        }
    });
}

pub fn line_diff(old: &str, new: &str) -> Vec<(char, String)> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a.len() * b.len() > 4_000_000 {
        let mut out: Vec<(char, String)> = a.iter().map(|l| ('-', l.to_string())).collect();
        out.extend(b.iter().map(|l| ('+', l.to_string())));
        return out;
    }
    let (n, m) = (a.len(), b.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let mut out = vec![];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((' ', a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(('-', a[i].to_string()));
            i += 1;
        } else {
            out.push(('+', b[j].to_string()));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| ('-', l.to_string())));
    out.extend(b[j..].iter().map(|l| ('+', l.to_string())));
    out
}

pub fn compact_diff(lines: &[(char, String)], context: usize) -> Vec<Option<(char, String)>> {
    let keep: Vec<bool> = (0..lines.len()).map(|i| {
        let lo = i.saturating_sub(context);
        let hi = (i + context + 1).min(lines.len());
        lines[lo..hi].iter().any(|(k, _)| *k != ' ')
    }).collect();
    let mut out = vec![];
    let mut skipped = false;
    for (i, l) in lines.iter().enumerate() {
        if keep[i] {
            out.push(Some(l.clone()));
            skipped = false;
        } else if !skipped {
            out.push(None);
            skipped = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Snippet};

    #[test]
    fn vault_changes_round_trip() {
        let base = Vault { hosts: vec![Host { id: "a".into(), label: "A".into(), address: "a.example".into(), ..Default::default() }], ..Default::default() };
        let mut after = base.clone();
        after.hosts[0].label = "renamed".into();
        after.hosts.push(Host { id: "b".into(), label: "B".into(), address: "b.example".into(), ..Default::default() });
        after.snippets.push(Snippet { id: "s".into(), name: "x".into(), ..Default::default() });
        let diff = vault_diff(&base, &after, &SECTIONS);
        assert_eq!(diff.len(), 3);
        let mut v = after.clone();
        vault_undo(&mut v, &diff, false).unwrap();
        assert_eq!(v.hosts, base.hosts);
        assert!(v.snippets.is_empty());
    }

    #[test]
    fn vault_undo_notices_later_edits() {
        let base = Vault { hosts: vec![Host { id: "a".into(), label: "A".into(), ..Default::default() }], ..Default::default() };
        let mut after = base.clone();
        after.hosts[0].label = "agent".into();
        let diff = vault_diff(&base, &after, &SECTIONS);
        let mut later = after.clone();
        later.hosts[0].label = "user".into();
        let err = vault_undo(&mut later.clone(), &diff, false).unwrap_err().to_string();
        assert!(err.starts_with(CONFLICT));
        vault_undo(&mut later, &diff, true).unwrap();
        assert_eq!(later.hosts[0].label, "A");
    }

    #[test]
    fn connecting_is_not_a_conflict() {
        let base = Vault { hosts: vec![Host { id: "a".into(), label: "A".into(), ..Default::default() }], ..Default::default() };
        let mut after = base.clone();
        after.hosts[0].label = "agent".into();
        let diff = vault_diff(&base, &after, &SECTIONS);
        let mut later = after.clone();
        later.hosts[0].connect_count += 1;
        later.hosts[0].last_connected = "now".into();
        assert!(vault_undo(&mut later, &diff, false).is_ok());
    }

    #[test]
    fn undo_keeps_unrelated_later_edits() {
        let base = Vault { hosts: vec![Host { id: "a".into(), label: "A".into(), notes: "old".into(), ..Default::default() }], ..Default::default() };
        let mut after = base.clone();
        after.hosts[0].notes = "agent".into();
        let diff = vault_diff(&base, &after, &SECTIONS);
        let mut later = after.clone();
        later.hosts[0].label = "renamed by user".into();
        vault_undo(&mut later, &diff, false).unwrap();
        assert_eq!(later.hosts[0].notes, "old");
        assert_eq!(later.hosts[0].label, "renamed by user");
    }

    #[test]
    fn diff_only_looks_at_the_tools_sections() {
        let base = Vault::default();
        let mut after = base.clone();
        after.hosts.push(Host { id: "h".into(), ..Default::default() });
        after.snippets.push(Snippet { id: "s".into(), name: "x".into(), ..Default::default() });
        let d = vault_diff(&base, &after, sections_for("save_snippet"));
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].section, "snippets");
        assert!(vault_diff(&base, &after, sections_for("run_command")).is_empty());
    }

    #[test]
    fn app_status_changes_are_not_conflicts() {
        let app = crate::model::AppDef { id: "x".into(), name: "api".into(), env: vec![("A".into(), "1".into())], ..Default::default() };
        let base = Vault { apps: vec![app], ..Default::default() };
        let mut after = base.clone();
        after.apps[0].env = vec![("A".into(), "2".into())];
        let diff = vault_diff(&base, &after, sections_for("set_app_env"));
        let mut later = after.clone();
        later.apps[0].last_status = "ok".into();
        later.apps[0].current_release = "r2".into();
        vault_undo(&mut later, &diff, false).unwrap();
        assert_eq!(later.apps[0].env, vec![("A".to_string(), "1".to_string())]);
        assert_eq!(later.apps[0].current_release, "r2");
    }

    #[test]
    fn refuses_dangerous_targets() {
        for p in ["/", "~", "", ".", "/etc/", "$HOME"] {
            assert!(!safe_target(p), "{p}");
        }
        assert!(safe_target("/etc/nginx/nginx.conf"));
        assert!(safe_target("~/site"));
    }

    #[test]
    fn diffs_lines() {
        let d = line_diff("a\nb\nc", "a\nx\nc");
        assert_eq!(d, vec![(' ', "a".into()), ('-', "b".into()), ('+', "x".into()), (' ', "c".into())]);
        let c = compact_diff(&line_diff("1\n2\n3\n4\n5\n6\n7\n8", "1\n2\n3\n4\n5\n6\n7\nX"), 1);
        assert_eq!(c.first(), Some(&None));
    }

    #[test]
    fn sessions_and_blobs_persist() {
        let mut r = Recorder::new();
        let blob = save_blob(&r.session.id, b"hello").unwrap();
        assert_eq!(load_blob(&r.session.id, &blob).unwrap(), b"hello");
        r.push(Change { id: "c1".into(), tool: "write_file".into(), ..Default::default() });
        let back = load_session(&r.session.id).unwrap();
        assert_eq!(back.changes.len(), 1);
        set_status(&r.session.id, "c1", Status { undone: true, ..Default::default() });
        assert!(load_status(&r.session.id)["c1"].undone);
        forget_local(&r.session.id);
        assert!(load_session(&r.session.id).is_none());
    }

    fn agent_made(dir: &crate::test_shell::Folder) -> String {
        use crate::test_shell::run;
        assert_eq!(run(dir, &snapshot_cmd("site", "a.tgz", SNAPSHOT_TOTAL_KB)).out.trim(), "MISSING");
        dir.write("site/index.html", "agent");
        run(dir, &fingerprint_cmd("site")).out.trim().to_string()
    }

    #[test]
    fn undo_stops_when_someone_added_files_later() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        let after = agent_made(&dir);
        dir.write("site/mine.txt", "user");
        let r = run(&dir, &restore_cmd("site", false, "a.tgz", &after, false));
        assert!(r.code != 0 && r.err.starts_with(CONFLICT), "{} {}", r.code, r.err);
        assert_eq!(dir.read("site/mine.txt"), "user");
        assert_eq!(run(&dir, &restore_cmd("site", false, "a.tgz", &after, true)).code, 0);
        assert!(!dir.has("site"));
    }

    #[test]
    fn two_changes_of_one_file_are_undone_one_after_another() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("site/index.html", "mine");
        let mut after = vec![];
        for (archive, text) in [("a.tgz", "first"), ("b.tgz", "second")] {
            assert_eq!(run(&dir, &snapshot_cmd("site", archive, SNAPSHOT_TOTAL_KB)).out.trim(), "SAVED");
            dir.write("site/index.html", text);
            after.push(run(&dir, &fingerprint_cmd("site")).out.trim().to_string());
        }
        assert_ne!(after[0], after[1]);
        let r = run(&dir, &restore_cmd("site", true, "b.tgz", &after[1], false));
        assert_eq!((r.code, dir.read("site/index.html").as_str()), (0, "first"), "{}", r.err);
        dir.write("site/index.html", "first");
        let r = run(&dir, &restore_cmd("site", true, "a.tgz", &after[0], false));
        assert_eq!((r.code, dir.read("site/index.html").as_str()), (0, "mine"), "{}", r.err);
    }

    #[test]
    fn undo_sees_a_change_that_keeps_the_size() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        let after = agent_made(&dir);
        dir.write("site/index.html", "users");
        assert!(run(&dir, &restore_cmd("site", false, "a.tgz", &after, false)).err.starts_with(CONFLICT));
    }

    #[test]
    fn undo_goes_ahead_when_nothing_changed_since() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        let after = agent_made(&dir);
        assert_eq!(run(&dir, &restore_cmd("site", false, "a.tgz", &after, false)).code, 0);
        assert!(!dir.has("site"));
    }

    #[test]
    fn undo_asks_when_burrow_did_not_note_the_state() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        agent_made(&dir);
        assert!(run(&dir, &restore_cmd("site", false, "a.tgz", "", false)).err.starts_with(CONFLICT));
        assert!(dir.has("site/index.html"));
    }

    #[test]
    fn a_copy_is_not_made_on_a_nearly_full_disk() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("site/index.html", "old");
        let r = run(&dir, &format!("df() {{ echo Filesystem; echo 'disk 100 99 1 99% /'; }}; {}", snapshot_cmd("site", "a.tgz", SNAPSHOT_TOTAL_KB)));
        assert!(r.out.starts_with("FULL"), "{} {}", r.out, r.err);
        assert!(!dir.has("home/.cache/burrow-undo/a.tgz"));
    }

    #[test]
    fn old_copies_make_room_for_new_ones() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("site/index.html", "old");
        dir.write("home/.cache/burrow-undo/older.tgz", &"x".repeat(300_000));
        assert_eq!(run(&dir, &snapshot_cmd("site", "a.tgz", 200)).out.trim(), "SAVED");
        assert!(!dir.has("home/.cache/burrow-undo/older.tgz"));
        assert!(dir.has("home/.cache/burrow-undo/a.tgz"));
    }

    #[test]
    fn copies_leave_nothing_in_the_shared_temp_folder() {
        assert!(!snapshot_cmd("site", "a.tgz", 1).contains("/tmp/"));
    }

    #[test]
    fn saved_settings_stay_when_the_server_part_fails() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let snippet = Snippet { id: model::new_id(), name: "from the agent".into(), ..Default::default() };
        Vault::change(|v| {
            v.snippets.push(snippet.clone());
            Ok(())
        })
        .unwrap();
        let item = VaultItem { section: "snippets".into(), id: snippet.id.clone(), label: snippet.name.clone(), before: None, after: Some(serde_json::to_value(&snippet).unwrap()) };
        let change = Change { id: "c".into(), host_id: "gone".into(), vault: vec![item], steps: vec![Step::Mode { path: "/srv/x".into(), mode: "755".into() }], ..Default::default() };
        assert!(rt.block_on(undo_change("nosession", &change, false)).is_err());
        assert!(Vault::load().snippets.iter().any(|s| s.id == snippet.id));
    }

    #[test]
    fn permissions_are_saved_with_basic_tools() {
        let f = crate::test_shell::Folder::new();
        f.write("in/a b.txt", "x");
        let r = crate::test_shell::run(&f, &format!("find() {{ for a in \"$@\"; do [ \"$a\" != -printf ] || return 9; done; command find \"$@\"; }}; {}; cat \"{REMOTE_DIR}/x.modes\"", save_modes_cmd("in", "x.modes")));
        assert_eq!(r.code, 0, "{}", r.err);
        let mut lines: Vec<&str> = r.out.lines().map(|l| l.split_once(' ').unwrap()).inspect(|(m, _)| assert!(m.len() >= 3 && m.chars().all(|c| c.is_digit(8)))).map(|(_, p)| p).collect();
        lines.sort();
        assert_eq!(lines, ["in", "in/a b.txt"]);
    }
}
