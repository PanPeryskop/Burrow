use crate::ssh::SftpConn;
use anyhow::{anyhow, Result};
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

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

pub struct Watch {
    pub pane: usize,
    pub remote: String,
    pub conn: Arc<SftpConn>,
    pub tracker: Tracker,
    pub stamp: Arc<Mutex<Option<u32>>>,
}

impl Watch {
    pub fn name(&self) -> String {
        file_name(&self.remote)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        remove_copy(&self.tracker.local);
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
