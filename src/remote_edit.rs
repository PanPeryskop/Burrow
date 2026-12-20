use crate::ssh::SftpConn;
use anyhow::{anyhow, bail, Result};
use sha2::Digest;
use std::path::{Path, PathBuf};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub struct Tracker {
    pub local: PathBuf,
    mtime: Option<SystemTime>,
    hash: Vec<u8>,
}

impl Tracker {
    pub fn new(local: PathBuf) -> Tracker {
        let mtime = std::fs::metadata(&local).and_then(|m| m.modified()).ok();
        let hash = std::fs::read(&local).map(|d| digest(&d)).unwrap_or_default();
        Tracker { local, mtime, hash }
    }

    pub fn changed(&mut self) -> Option<Vec<u8>> {
        let mt = std::fs::metadata(&self.local).and_then(|m| m.modified()).ok();
        if mt == self.mtime {
            return None;
        }
        self.mtime = mt;
        let data = std::fs::read(&self.local).ok()?;
        let h = digest(&data);
        if h == self.hash {
            return None;
        }
        self.hash = h;
        Some(data)
    }
}

#[derive(Default)]
struct WatchState {
    stamp: Option<u32>,
    problem: Option<String>,
    again: bool,
    root: bool,
    busy: bool,
    stopped: bool,
}

pub struct Watch {
    pub pane: usize,
    pub remote: String,
    local: PathBuf,
    state: Arc<Mutex<WatchState>>,
}

impl Watch {
    pub fn start(rt: &tokio::runtime::Handle, pane: usize, remote: String, conn: Arc<SftpConn>, local: PathBuf, stamp: Option<u32>, tell: impl Fn(String, bool) + Send + 'static) -> Watch {
        let state = Arc::new(Mutex::new(WatchState { stamp, ..Default::default() }));
        let mut tracker = Tracker::new(local.clone());
        let (path, shared) = (remote.clone(), state.clone());
        rt.spawn(async move {
            let name = file_name(&path);
            loop {
                tokio::time::sleep(Duration::from_millis(800)).await;
                let (again, known, root) = {
                    let mut s = shared.lock();
                    if s.stopped {
                        return;
                    }
                    (std::mem::take(&mut s.again), s.stamp, s.root)
                };
                let data = match tracker.changed() {
                    Some(d) => d,
                    None if again => match std::fs::read(&tracker.local) {
                        Ok(d) => d,
                        Err(_) => continue,
                    },
                    None => continue,
                };
                shared.lock().busy = true;
                let r = if root { send_as_root(&conn, &path, &data, known.filter(|_| !again)).await } else { send(&conn, &path, &data, known, again).await };
                let mut s = shared.lock();
                s.busy = false;
                match r {
                    Ok(stamp) => {
                        s.stamp = stamp;
                        s.problem = None;
                        tell(format!("Uploaded {name}"), true);
                        if s.stopped {
                            remove_copy(&tracker.local);
                        }
                    }
                    Err(e) => {
                        s.problem = Some(e.to_string());
                        tell(format!("{name} was not uploaded: {e}"), false);
                    }
                }
            }
        });
        Watch { pane, remote, local, state }
    }

    pub fn name(&self) -> String {
        file_name(&self.remote)
    }

    pub fn local(&self) -> &Path {
        &self.local
    }

    pub fn problem(&self) -> Option<String> {
        self.state.lock().problem.clone()
    }

    pub fn needs_root(&self) -> bool {
        let s = self.state.lock();
        !s.root && s.problem.as_deref().is_some_and(crate::sudo::denied)
    }

    pub fn push_as_root(&self) {
        self.state.lock().root = true;
        self.push_anyway();
    }

    pub fn push_anyway(&self) {
        let mut s = self.state.lock();
        s.again = true;
        s.problem = None;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut s = self.state.lock();
        s.stopped = true;
        if !s.busy && s.problem.is_none() {
            remove_copy(&self.local);
        }
    }
}

async fn send(conn: &SftpConn, path: &str, data: &[u8], known: Option<u32>, force: bool) -> Result<Option<u32>> {
    let stamp = || async { conn.sftp.metadata(path.to_string()).await.ok().and_then(|m| m.mtime) };
    if !force && conflict(known, stamp().await) {
        bail!("it was changed on the server after you opened it");
    }
    crate::ssh::write_remote(conn, path, data).await?;
    Ok(stamp().await)
}

async fn send_as_root(conn: &SftpConn, path: &str, data: &[u8], known: Option<u32>) -> Result<Option<u32>> {
    match crate::sudo::write(conn, path, data, known).await? {
        crate::sudo::Saved::Done(stamp) => Ok(stamp),
        crate::sudo::Saved::Changed => bail!("it was changed on the server after you opened it"),
    }
}

pub fn conflict(known: Option<u32>, now: Option<u32>) -> bool {
    matches!((known, now), (Some(k), Some(n)) if k != n)
}

pub fn file_name(remote: &str) -> String {
    remote.trim_end_matches('/').rsplit('/').next().unwrap_or(remote).to_string()
}

pub fn digest(data: &[u8]) -> Vec<u8> {
    sha2::Sha256::digest(data).to_vec()
}

pub fn split_command(cmd: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in cmd.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                started = false;
            }
            None => cur.push(c),
        }
    }
    if started || !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn editor_name(cmd: &str) -> String {
    let first = split_command(cmd).into_iter().next().unwrap_or_default();
    let first = first.as_str();
    match first.rsplit(['/', '\\']).next().unwrap_or(first).trim_end_matches(".exe").trim_end_matches(".cmd").to_lowercase().as_str() {
        "" | "code" => "VS Code".into(),
        "cursor" => "Cursor".into(),
        "windsurf" => "Windsurf".into(),
        "zed" => "Zed".into(),
        "subl" => "Sublime Text".into(),
        "notepad++" => "Notepad++".into(),
        "codium" => "VSCodium".into(),
        "notepad" => "Notepad".into(),
        "kate" => "Kate".into(),
        other => other.to_string(),
    }
}

const KNOWN: [(&str, &str, &[&str]); 9] = [
    ("VS Code", "code", &["Programs/Microsoft VS Code/bin/code.cmd", "Microsoft VS Code/bin/code.cmd"]),
    ("Cursor", "cursor", &["Programs/cursor/resources/app/bin/cursor.cmd", "Programs/cursor/Cursor.exe"]),
    ("Windsurf", "windsurf", &["Programs/Windsurf/bin/windsurf.cmd", "Programs/Windsurf/Windsurf.exe"]),
    ("VSCodium", "codium", &["Programs/VSCodium/bin/codium.cmd", "VSCodium/bin/codium.cmd"]),
    ("Zed", "zed", &["Programs/Zed/zed.exe", "Zed/zed.exe"]),
    ("Sublime Text", "subl", &["Sublime Text/subl.exe", "Sublime Text 3/subl.exe"]),
    ("Notepad++", "notepad++", &["Notepad++/notepad++.exe"]),
    ("Kate", "kate", &["Kate/bin/kate.exe"]),
    ("Notepad", "notepad", &[]),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Editor {
    pub name: &'static str,
    pub command: String,
}

pub fn installed() -> Vec<Editor> {
    let roots: Vec<PathBuf> = ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(|v| std::env::var_os(v).map(PathBuf::from)).collect();
    KNOWN
        .iter()
        .filter_map(|(name, cmd, places)| {
            if crate::local::find_program(cmd).is_some() {
                return Some(Editor { name, command: cmd.to_string() });
            }
            roots.iter().flat_map(|r| places.iter().map(move |p| r.join(p))).find(|p| p.is_file()).map(|p| Editor { name, command: shell_words::quote(&p.to_string_lossy()).into_owned() })
        })
        .collect()
}

pub fn launch(cmd: &str, path: &Path) -> Result<()> {
    let words = if cmd.trim().is_empty() { vec!["code".to_string()] } else { split_command(cmd) };
    let (prog, args) = words.split_first().ok_or_else(|| anyhow!("Set an editor command in Settings"))?;
    let found = crate::local::find_program(prog).ok_or_else(|| anyhow!("{} was not found on this computer", editor_name(cmd)))?;
    let mut c = std::process::Command::new(&found);
    c.args(args).arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.spawn().map_err(|e| anyhow!("Could not start {}: {e}", editor_name(cmd)))?;
    Ok(())
}

pub fn edit_root() -> PathBuf {
    std::env::temp_dir().join("Burrow").join("edit")
}

pub fn temp_path(name: &str) -> Result<PathBuf> {
    let safe = crate::ssh::safe_local_name(name)?;
    let dir = edit_root().join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(safe))
}

pub fn remove_copy(local: &Path) {
    let Some(dir) = local.parent() else { return };
    if dir.parent() == Some(edit_root().as_path()) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

pub fn prune_temp() {
    let base = std::env::temp_dir().join("Burrow");
    let day = std::time::Duration::from_secs(24 * 3600);
    for root in [base.clone(), edit_root()] {
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let is_copy = name.len() == 32 && name.chars().all(|c| c.is_ascii_hexdigit());
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > day);
            if p.is_dir() && is_copy && old {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_names_read_well() {
        assert_eq!(editor_name(""), "VS Code");
        assert_eq!(editor_name("code --new-window"), "VS Code");
        assert_eq!(editor_name("C:\\Tools\\cursor.exe"), "Cursor");
        assert_eq!(editor_name("nvim-qt"), "nvim-qt");
        assert_eq!(file_name("/etc/nginx/nginx.conf"), "nginx.conf");
        assert_eq!(split_command(r#""C:\Program Files\Zed\zed.exe" --wait"#), [r"C:\Program Files\Zed\zed.exe", "--wait"]);
        assert_eq!(editor_name(r"'C:\Program Files\Notepad++\notepad++.exe'"), "Notepad++");
    }

    #[test]
    fn notices_real_changes_only() {
        let p = temp_path("burrow-watch-test.txt").unwrap();
        std::fs::write(&p, "one").unwrap();
        let mut t = Tracker::new(p.clone());
        assert!(t.changed().is_none());
        std::fs::write(&p, "two").unwrap();
        t.mtime = None;
        assert_eq!(t.changed().as_deref(), Some(&b"two"[..]));
        t.mtime = None;
        assert!(t.changed().is_none());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn file_names_cannot_inject_commands() {
        let dir = std::env::temp_dir().join(format!("burrow-launch-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-editor.cmd");
        std::fs::write(&script, "@echo %1> \"%~dp0got.txt\"\r\n").unwrap();
        let probe = "burrow_injected_probe";
        let evil = dir.join(format!("a&md,{probe}&b.txt"));
        std::fs::write(&evil, "x").unwrap();
        let cwd = std::env::current_dir().unwrap();
        let _ = launch(&format!("\"{}\"", script.display()), &evil);
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let injected = cwd.join(probe).exists() || dir.join(probe).exists();
        let _ = std::fs::remove_dir_all(cwd.join(probe));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!injected, "the file name ran a command");
    }

    #[test]
    fn copies_are_removed_only_inside_the_edit_folder() {
        let p = temp_path("burrow-remove-test.txt").unwrap();
        std::fs::write(&p, "x").unwrap();
        remove_copy(&p);
        assert!(!p.exists());
        let outside = std::env::temp_dir().join("burrow-keep-me").join("file.txt");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::write(&outside, "keep").unwrap();
        remove_copy(&outside);
        assert!(outside.exists());
        let _ = std::fs::remove_dir_all(outside.parent().unwrap());
        assert!(conflict(Some(1), Some(2)));
        assert!(!conflict(Some(1), Some(1)));
        assert!(!conflict(None, Some(2)));
    }
}
