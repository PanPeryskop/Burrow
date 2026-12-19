use crate::model::{Host, Vault};
use crate::ssh::{self, AppEvent, Progress, SftpConn};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::{Color32, Key, Pos2, Rect, RichText, Sense, Vec2};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use parking_lot::Mutex;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: String,
    pub perms: String,
}

impl Entry {
    pub fn kind(&self) -> String {
        if self.is_dir {
            "folder".into()
        } else if self.is_link {
            "link".into()
        } else {
            match self.name.rsplit_once('.') {
                Some((a, ext)) if !a.is_empty() && ext.len() <= 6 => format!("{} file", ext.to_uppercase()),
                _ => "file".into(),
            }
        }
    }
}

pub fn human_size(n: u64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.2} {}", units[i])
    }
}

fn is_archive(name: &str) -> bool {
    let n = name.to_lowercase();
    [".zip", ".tar.gz", ".tgz", ".tar", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".gz", ".7z", ".rar"]
        .iter()
        .any(|e| n.ends_with(e))
}

fn looks_textual(name: &str) -> bool {
    let n = name.to_lowercase();
    let bin = [
        ".zip", ".gz", ".tgz", ".tar", ".bz2", ".xz", ".7z", ".rar", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico",
        ".pdf", ".exe", ".dll", ".so", ".bin", ".iso", ".mp3", ".mp4", ".mkv", ".avi", ".mov", ".woff", ".woff2",
        ".ttf", ".otf", ".db", ".sqlite", ".jar", ".class", ".o", ".a", ".deb", ".rpm", ".img", ".bak",
    ];
    !bin.iter().any(|e| n.ends_with(e))
}

pub struct RemoteState {
    pub host: Host,
    pub conn: Option<Arc<SftpConn>>,
    pub connecting: bool,
    pub error: Option<String>,
    pub log: Vec<String>,
    pub show_log: bool,
    pub started: Instant,
}

#[derive(PartialEq)]
pub enum Mode {
    Local,
    Picker,
    Remote,
}

type ViewKey = (u64, String, bool, u8, bool);

pub struct Pane {
    pub mode: Mode,
    round: u64,
    version: u64,
    view: Option<(ViewKey, Arc<Vec<Entry>>)>,
    cursor: Option<usize>,
    scroll: f32,
    reveal: bool,
    pub remote: Option<RemoteState>,
    pub path: String,
    pub entries: Vec<Entry>,
    pub selected: HashSet<String>,
    anchor: Option<usize>,
    pub filter: String,
    pub show_filter: bool,
    pub show_hidden: bool,
    back: Vec<String>,
    fwd: Vec<String>,
    sort_col: u8,
    sort_asc: bool,
    pub loading: bool,
    pub error: Option<String>,
    renaming: Option<(String, String)>,
    editing_path: Option<String>,
    picker_search: String,
    rect: Rect,
    row_rects: Vec<(String, bool, Rect)>,
}

impl Pane {
    fn new(mode: Mode) -> Pane {
        let path = if mode == Mode::Local {
            dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        Pane {
            mode,
            round: next_round(),
            version: 0,
            view: None,
            cursor: None,
            scroll: 0.0,
            reveal: false,
            remote: None,
            path,
            entries: vec![],
            selected: HashSet::new(),
            anchor: None,
            filter: String::new(),
            show_filter: false,
            show_hidden: false,
            back: vec![],
            fwd: vec![],
            sort_col: 0,
            sort_asc: true,
            loading: false,
            error: None,
            renaming: None,
            editing_path: None,
            picker_search: String::new(),
            rect: Rect::NOTHING,
            row_rects: vec![],
        }
    }

    pub fn conn(&self) -> Option<Arc<SftpConn>> {
        self.remote.as_ref().and_then(|r| r.conn.clone())
    }

    pub fn title(&self) -> String {
        match self.mode {
            Mode::Local => "Local".into(),
            Mode::Picker => "Select a server".into(),
            Mode::Remote => self.remote.as_ref().map(|r| r.host.display_name()).unwrap_or_default(),
        }
    }

    fn ready(&self) -> bool {
        match self.mode {
            Mode::Local => !self.path.is_empty(),
            Mode::Remote => self.conn().is_some(),
            Mode::Picker => false,
        }
    }

    fn full(&self, name: &str) -> String {
        match self.mode {
            Mode::Remote => ssh::join_remote(&self.path, name),
            _ => {
                if self.path.is_empty() {
                    name.to_string()
                } else {
                    PathBuf::from(&self.path).join(name).to_string_lossy().to_string()
                }
            }
        }
    }

    fn parent(&self) -> Option<String> {
        match self.mode {
            Mode::Remote => {
                if self.path == "/" || self.path.is_empty() {
                    None
                } else {
                    Some(ssh::parent_remote(&self.path))
                }
            }
            _ => {
                if self.path.is_empty() {
                    return None;
                }
                match Path::new(&self.path).parent() {
                    Some(p) => Some(p.to_string_lossy().to_string()),
                    None => {
                        if cfg!(windows) {
                            Some(String::new())
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }

    fn visible(&mut self) -> Arc<Vec<Entry>> {
        let key = (self.version, self.filter.to_lowercase(), self.show_hidden, self.sort_col, self.sort_asc);
        if let Some((_, v)) = self.view.as_ref().filter(|(k, _)| *k == key) {
            return v.clone();
        }
        let v = Arc::new(self.arrange(&key.1));
        self.view = Some((key, v.clone()));
        v
    }

    fn arrange(&self, filter: &str) -> Vec<Entry> {
        let mut v: Vec<(String, &Entry)> = self
            .entries
            .iter()
            .filter(|e| self.show_hidden || !e.name.starts_with('.'))
            .map(|e| (e.name.to_lowercase(), e))
            .filter(|(low, _)| filter.is_empty() || low.contains(filter))
            .collect();
        let by_rights = self.mode == Mode::Remote;
        v.sort_by(|(an, a), (bn, b)| {
            let o = match self.sort_col {
                1 => a.modified.cmp(&b.modified),
                2 => a.size.cmp(&b.size),
                3 if by_rights => a.perms.cmp(&b.perms),
                3 => a.kind().cmp(&b.kind()),
                _ => an.cmp(bn),
            };
            let o = if self.sort_asc { o } else { o.reverse() };
            b.is_dir.cmp(&a.is_dir).then(o).then_with(|| an.cmp(bn))
        });
        v.into_iter().map(|(_, e)| e.clone()).collect()
    }

    fn set_entries(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.version += 1;
    }

    fn hidden_count(&self) -> usize {
        self.entries.iter().filter(|e| e.name.starts_with('.')).count()
    }

    fn pick(&mut self, rows: &[Entry], at: usize, extend: bool) {
        let Some(e) = rows.get(at) else { return };
        let from = self.anchor.filter(|_| extend).filter(|a| *a < rows.len());
        self.selected = match from {
            Some(a) => rows[a.min(at)..=a.max(at)].iter().map(|x| x.name.clone()).collect(),
            None => std::iter::once(e.name.clone()).collect(),
        };
        if from.is_none() {
            self.anchor = Some(at);
        }
        self.cursor = Some(at);
        self.reveal = true;
    }

    fn crumbs(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        match self.mode {
            Mode::Remote => {
                out.push(("/".to_string(), "/".to_string()));
                let mut acc = String::new();
                for part in self.path.split('/').filter(|s| !s.is_empty()) {
                    acc.push('/');
                    acc.push_str(part);
                    out.push((part.to_string(), acc.clone()));
                }
            }
            _ => {
                if cfg!(windows) {
                    out.push(("This PC".to_string(), String::new()));
                }
                let p = PathBuf::from(&self.path);
                let mut acc = PathBuf::new();
                for comp in p.components() {
                    acc.push(comp.as_os_str());
                    let s = comp.as_os_str().to_string_lossy().to_string();
                    if s == "\\" || s == "/" {
                        if !cfg!(windows) {
                            out.push(("/".into(), "/".into()));
                        }
                        continue;
                    }
                    let mut path = acc.to_string_lossy().to_string();
                    if path.ends_with(':') {
                        path.push('\\');
                    }
                    out.push((s.trim_end_matches('\\').to_string(), path));
                }
            }
        }
        out
    }
}

fn next_round() -> u64 {
    static ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    ROUND.fetch_add(1, Ordering::Relaxed)
}

fn file_manager() -> &'static str {
    if cfg!(windows) {
        "Explorer"
    } else if cfg!(target_os = "macos") {
        "Finder"
    } else {
        "the file manager"
    }
}

fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

fn check_trash(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        bail!("Nothing to delete");
    }
    match paths.iter().find(|p| !p.is_absolute() || p.parent().is_none() || p.file_name().is_none()) {
        Some(p) => bail!("{} can't be deleted", p.display()),
        None => Ok(()),
    }
}

#[cfg(windows)]
fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    check_trash(paths)?;
    let mut from: Vec<u16> = vec![];
    for p in paths {
        from.extend(p.as_os_str().encode_wide().map(|c| if c == u16::from(b'/') { u16::from(b'\\') } else { c }));
        from.push(0);
    }
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as u16;
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        bail!("Windows could not move it to the Recycle Bin (code {code}). Is a file still open?");
    }
    if op.fAnyOperationsAborted != 0 {
        bail!("Stopped. Some items were not deleted.");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    check_trash(paths)?;
    let bin = dirs::home_dir().ok_or_else(|| anyhow!("No home folder"))?.join(".Trash");
    for p in paths {
        let name = p.file_name().ok_or_else(|| anyhow!("{} can't be deleted", p.display()))?.to_string_lossy().to_string();
        let mut to = bin.join(&name);
        if to.symlink_metadata().is_ok() {
            to = bin.join(format!("{name} {}", chrono::Local::now().format("%H.%M.%S%.3f")));
        }
        std::fs::rename(p, &to).map_err(|e| anyhow!("Could not move {name} to the Trash: {e}"))?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    check_trash(paths)?;
    let out = std::process::Command::new("gio").arg("trash").arg("--").args(paths).output().map_err(|_| anyhow!("Could not use the Trash: the gio command is missing. Nothing was deleted."))?;
    if !out.status.success() {
        bail!("Could not move to the Trash: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn rename_local(from: &str, to: &str) -> Result<()> {
    if Path::new(to).symlink_metadata().is_ok() && from.to_lowercase() != to.to_lowercase() {
        bail!("{to} already exists");
    }
    std::fs::rename(from, to).map_err(|e| anyhow!("{from}: {e}"))
}

fn free_name(taken: &HashSet<String>, name: &str) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let first = format!("{stem} copy{ext}");
    if !taken.contains(&first) {
        return first;
    }
    (2..).map(|n| format!("{stem} copy {n}{ext}")).find(|n| !taken.contains(n)).unwrap_or(first)
}

fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." {
        bail!("Type a name first");
    }
    Ok(n.to_string())
}

fn fit_crumbs(widths: &[f32], room: f32) -> usize {
    let mut used = 0.0;
    let mut first = widths.len();
    for (k, w) in widths.iter().enumerate().rev() {
        used += w;
        if used > room && first < widths.len() {
            break;
        }
        first = k;
    }
    first
}

fn list_local(path: &str) -> Result<Vec<Entry>> {
    if path.is_empty() {
        #[cfg(windows)]
        {
            let mut v = vec![];
            for l in b'A'..=b'Z' {
                let d = format!("{}:\\", l as char);
                if Path::new(&d).exists() {
                    v.push(Entry { name: d, is_dir: true, is_link: false, size: 0, modified: String::new(), perms: "drive".into() });
                }
            }
            return Ok(v);
        }
        #[cfg(not(windows))]
        return list_local("/");
    }
    let mut v = vec![];
    for e in std::fs::read_dir(path).map_err(|e| anyhow!("Cannot open {path}: {e}"))?.flatten() {
        let md = e.metadata();
        let ft = e.file_type().ok();
        let (is_dir, size, modified) = match &md {
            Ok(m) => (
                m.is_dir(),
                if m.is_dir() { 0 } else { m.len() },
                m.modified()
                    .ok()
                    .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default(),
            ),
            Err(_) => (false, 0, String::new()),
        };
        v.push(Entry {
            name: e.file_name().to_string_lossy().to_string(),
            is_dir,
            is_link: ft.map(|t| t.is_symlink()).unwrap_or(false),
            size,
            modified,
            perms: String::new(),
        });
    }
    Ok(v)
}

fn copy_local_recursive(src: &Path, dst: &Path, prog: &Progress) -> Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)?.flatten() {
            if prog.cancel.load(Ordering::Relaxed) {
                bail!("Cancelled");
            }
            copy_local_recursive(&e.path(), &dst.join(e.file_name()), prog)?;
        }
    } else {
        let n = std::fs::copy(src, dst)?;
        prog.done.fetch_add(n, Ordering::Relaxed);
        prog.files.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

fn copy_into(paths: &[PathBuf], dest: &Path, prog: &Progress) -> Result<()> {
    for p in paths {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let to = dest.join(&name);
        if &to == p {
            bail!("Source and destination are the same");
        }
        let full = |x: &Path| x.canonicalize().unwrap_or_else(|_| x.to_path_buf());
        if p.is_dir() && full(dest).starts_with(full(p)) {
            bail!("Can't copy {name} into itself");
        }
        prog.total.fetch_add(local_size(p), Ordering::Relaxed);
        copy_local_recursive(p, &to, prog)?;
    }
    Ok(())
}

fn keep_in_downloads(paths: &[PathBuf]) -> Result<PathBuf> {
    let dir = dirs::download_dir().or_else(dirs::home_dir).ok_or_else(|| anyhow!("No Downloads folder"))?;
    for p in paths {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let to = std::iter::once(name.clone()).chain((1..).map(|n| format!("{n} {name}"))).map(|n| dir.join(n)).find(|t| !t.exists()).unwrap_or_else(|| dir.join(&name));
        std::fs::copy(p, &to).map_err(|e| anyhow!("Could not save {name}: {e}"))?;
    }
    Ok(dir)
}

fn local_size(p: &Path) -> u64 {
    if p.is_dir() {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| local_size(&e.path())).sum()).unwrap_or(0)
    } else {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }
}

fn run_local(dir: &str, prog: &str, args: &[String]) -> Result<String> {
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args).current_dir(dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| anyhow!("Could not run {prog}: {e}"))?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn runs_code(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        ".exe", ".com", ".scr", ".msi", ".msix", ".appx", ".jar", ".lnk", ".pif", ".cpl", ".dll", ".app", ".pkg", ".dmg", ".appimage", ".deb", ".rpm", ".bat", ".cmd", ".ps1", ".psm1", ".vbs", ".vbe", ".js", ".jse", ".wsf",
        ".wsh", ".hta", ".msc", ".reg", ".scf", ".url", ".chm", ".application", ".appref-ms", ".settingcontent-ms", ".command", ".sh", ".desktop",
    ]
        .iter()
        .any(|e| n.ends_with(e))
}

pub fn open_with_system(path: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, file) = (wide("open"), wide(path));
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

const EDIT_LIMIT: u64 = 5_000_000;

fn local_stamp(path: &str) -> Option<u32> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as u32)
}

fn save_local(path: &str, text: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    if !force && crate::remote_edit::conflict(known, local_stamp(path)) {
        return Err(SaveProblem::Changed);
    }
    std::fs::write(path, text).map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(local_stamp(path))
}

async fn save_remote(c: &SftpConn, path: &str, text: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    let stamp = || async { c.sftp.metadata(path.to_string()).await.ok().and_then(|m| m.mtime) };
    if !force && crate::remote_edit::conflict(known, stamp().await) {
        return Err(SaveProblem::Changed);
    }
    ssh::write_remote(c, path, text.as_bytes()).await.map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(stamp().await)
}

fn name_list(ui: &mut egui::Ui, names: &[String]) {
    for n in names.iter().take(6) {
        ui.add(egui::Label::new(RichText::new(n).strong().color(pal::TEXT())).truncate());
    }
    if names.len() > 6 {
        ui.label(RichText::new(format!("and {} more", names.len() - 6)).color(pal::MUTED()));
    }
}

async fn remote_sh(conn: &SftpConn, cmd: &str) -> Result<String> {
    let r = ssh::exec(&conn.handle, cmd, Duration::from_secs(1800), None).await?;
    if r.exit_code.unwrap_or(1) != 0 {
        let msg = if r.stderr.trim().is_empty() { r.stdout } else { r.stderr };
        bail!("{}", msg.trim());
    }
    Ok(r.stdout)
}

pub fn extract_cmd(name: &str) -> String {
    let q = ssh::operand(name);
    let n = name.to_lowercase();
    if n.ends_with(".zip") {
        format!("{{ command -v unzip >/dev/null 2>&1 || {{ echo 'unzip is not installed on this server' >&2; exit 127; }}; }} && unzip -o -q {q}")
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        format!("tar -xzf {q}")
    } else if n.ends_with(".tar.bz2") || n.ends_with(".tbz2") {
        format!("tar -xjf {q}")
    } else if n.ends_with(".tar.xz") || n.ends_with(".txz") {
        format!("tar -xJf {q}")
    } else if n.ends_with(".tar") {
        format!("tar -xf {q}")
    } else if n.ends_with(".gz") {
        format!("gunzip -k {q}")
    } else if n.ends_with(".7z") {
        format!("7z x -y {q}")
    } else {
        format!("unrar x -o+ {q}")
    }
}

pub fn compress_cmd(dir: &str, names: &[String], archive: &str, zip: bool) -> String {
    let items: Vec<String> = names.iter().map(|n| ssh::operand(n)).collect();
    let a = ssh::operand(archive);
    if zip {
        format!(
            "cd {} && {{ command -v zip >/dev/null 2>&1 || {{ echo 'zip is not installed on this server - choose .tar.gz instead' >&2; exit 127; }}; }} && zip -r -q {a} {}",
            ssh::shell_quote(dir),
            items.join(" ")
        )
    } else {
        format!("cd {} && tar -czf {a} {}", ssh::shell_quote(dir), items.join(" "))
    }
}

fn swap_ext(name: &str, ext: &str) -> String {
    let base = name.trim_end_matches(".tar.gz").trim_end_matches(".zip");
    format!("{base}{ext}")
}

fn perm_to_octal(p: &str) -> String {
    if p.len() != 9 {
        return "644".into();
    }
    let mut v = 0u32;
    for (k, ch) in p.chars().enumerate() {
        if ch != '-' {
            v |= 1 << (8 - k);
        }
    }
    format!("{:o}", v)
}

fn column_x(rect: Rect) -> [f32; 4] {
    let w = rect.width();
    if w < 480.0 {
        let size = rect.right() - 110.0;
        return [rect.left(), size, size, rect.right()];
    }
    [rect.left(), rect.left() + w * 0.46, rect.left() + w * 0.69, rect.left() + w * 0.84]
}

enum Msg {
    Connected(usize, u64, Result<(Arc<SftpConn>, String)>),
    Listed(usize, u64, String, Result<Vec<Entry>>),
    Done { msg: String, ok: bool, refresh: [bool; 2] },
    OpDone(u64),
    EditorLoaded(u64, Option<u32>, Result<String>),
    EditorSaved(u64, String, std::result::Result<Option<u32>, SaveProblem>),
    OpenLocal(String),
    ExternalReady(usize, String, PathBuf, Arc<SftpConn>, Option<u32>),
    DragReady(Result<Vec<PathBuf>>),
}

enum SaveProblem {
    Changed,
    Failed(String),
}

const ROW_H: f32 = 28.0;
const TRANSFER_HEAD: f32 = 34.0;
const TRANSFER_ROW: f32 = 30.0;

pub struct Transfer {
    pub label: String,
    pub prog: Arc<Progress>,
    pub state: Arc<Mutex<Option<Result<(), String>>>>,
    pub started: Instant,
    pub finished_at: Option<Instant>,
    retry: Option<Retry>,
}

#[derive(Clone)]
enum Retry {
    Upload { paths: Vec<PathBuf>, conn: Arc<SftpConn>, host: String, to: usize, dest: String },
    Download { conn: Arc<SftpConn>, srcs: Vec<String>, dir: PathBuf, refresh: Option<usize> },
}

enum Dialog {
    NewFolder(usize, String),
    NewFile(usize, String),
    Delete(usize, Vec<String>),
    Compress(usize, Vec<String>, String, bool),
    Chmod(usize, Vec<String>, String, bool),
    GoTo(usize, String),
    Replace(Vec<String>, Box<Act>),
    Unsaved,
}

struct Editor {
    id: u64,
    pane: usize,
    remote: Option<Arc<SftpConn>>,
    path: String,
    text: String,
    original: String,
    loading: bool,
    saving: bool,
    close_after: bool,
    changed_elsewhere: bool,
    stamp: Option<u32>,
    error: Option<String>,
}

impl Editor {
    fn dirty(&self) -> bool {
        self.text != self.original
    }
}

struct Drag {
    from: usize,
    names: Vec<String>,
    last: Option<Pos2>,
}

pub struct FilesCx<'a> {
    pub vault: &'a Vault,
    pub events: &'a mpsc::Sender<AppEvent>,
    pub toasts: &'a mut Vec<(String, bool)>,
    pub open_terminal: &'a mut Option<(Host, String)>,
    pub edit_host: &'a mut Option<String>,
}

enum Act {
    Navigate(usize, String),
    Refresh(usize),
    Back(usize),
    Fwd(usize),
    Open(usize, String),
    Transfer { from: usize, names: Vec<String>, to: usize, dest: String, sure: bool },
    Put { paths: Vec<PathBuf>, to: usize, dest: String, sure: bool },
    Reconnect(usize),
    Move { pane: usize, names: Vec<String>, dest: String },
    Rename(usize, String, String),
    Extract(usize, String),
    Edit(usize, String),
    Duplicate(usize, String),
    TerminalHere(usize),
    PickHost(usize, Host),
    SetLocal(usize),
    SetPicker(usize),
    Upload(usize, bool),
    DownloadTo(usize, Vec<String>),
    CopyPath(usize, Vec<String>),
    DragOut(usize, Vec<String>),
    Dialog(Dialog),
    OpenExternal(usize, String),
}

pub struct FilesTab {
    pub id: u64,
    pub panes: [Pane; 2],
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    pub transfers: Vec<Transfer>,
    drag: Option<Drag>,
    dialog: Option<Dialog>,
    editor: Option<Editor>,
    pub drag_out_request: Option<Vec<PathBuf>>,
    last_hover_pane: usize,
    active_pane: usize,
    ops: Vec<(u64, String)>,
    ctx: egui::Context,
    rt: tokio::runtime::Handle,
    acts: Vec<Act>,
    initialised: bool,
    watches: Vec<crate::remote_edit::Watch>,
    editor_label: String,
    pub start_path: Option<String>,
    pub uploads: Vec<PathBuf>,
}

impl FilesTab {
    pub fn new(ctx: &egui::Context, rt: &tokio::runtime::Handle, id: u64) -> FilesTab {
        let (tx, rx) = mpsc::channel();
        FilesTab {
            id,
            panes: [Pane::new(Mode::Local), Pane::new(Mode::Picker)],
            tx,
            rx,
            transfers: vec![],
            drag: None,
            dialog: None,
            editor: None,
            drag_out_request: None,
            last_hover_pane: 1,
            active_pane: 0,
            ops: vec![],
            ctx: ctx.clone(),
            rt: rt.clone(),
            acts: vec![],
            initialised: false,
            watches: vec![],
            editor_label: "VS Code".into(),
            start_path: None,
            uploads: vec![],
        }
    }

    pub fn title(&self) -> String {
        for p in self.panes.iter().rev() {
            if p.mode == Mode::Remote {
                return p.title();
            }
        }
        "SFTP".into()
    }

    pub fn host_color(&self) -> Option<[u8; 3]> {
        self.panes.iter().rev().find_map(|p| p.remote.as_ref().map(|r| r.host.color))
    }

    pub fn connect(&mut self, i: usize, host: Host, vault: &Vault, events: &mpsc::Sender<AppEvent>) {
        self.active_pane = i;
        let p = &mut self.panes[i];
        p.mode = Mode::Remote;
        p.round = next_round();
        let round = p.round;
        p.loading = false;
        p.set_entries(vec![]);
        p.selected.clear();
        p.path.clear();
        p.back.clear();
        p.fwd.clear();
        p.error = None;
        p.remote = Some(RemoteState {
            host: host.clone(),
            conn: None,
            connecting: true,
            error: None,
            log: vec![format!("{} Connecting to {}", crate::model::now(), host.target())],
            show_log: false,
            started: Instant::now(),
        });
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let vault = vault.clone();
        let events = events.clone();
        self.rt.spawn(async move {
            let r = async {
                let (conn, known) = ssh::open_sftp(&host, &vault).await?;
                let _ = events.send(AppEvent::Connected { host: host.clone(), known, kind: "SFTP", by_agent: false });
                let home = conn.sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into());
                Ok((Arc::new(conn), home))
            }
            .await;
            let _ = tx.send(Msg::Connected(i, round, r));
            ctx.request_repaint();
        });
    }

    fn load(&mut self, i: usize, path: String) {
        let p = &mut self.panes[i];
        if p.mode == Mode::Picker || (p.mode == Mode::Remote && p.conn().is_none()) {
            return;
        }
        p.round = next_round();
        p.loading = true;
        let (round, conn) = (p.round, p.conn().filter(|_| p.mode == Mode::Remote));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = match conn {
                Some(conn) => ssh::list_dir(&conn.sftp, &path).await.map(|v| {
                    v.into_iter().map(|e| Entry { name: e.name, is_dir: e.is_dir, is_link: e.is_link, size: e.size, modified: e.modified, perms: e.permissions }).collect()
                }),
                None => {
                    let dir = path.clone();
                    tokio::task::spawn_blocking(move || list_local(&dir)).await.unwrap_or_else(|e| Err(anyhow!("{e}")))
                }
            };
            let _ = tx.send(Msg::Listed(i, round, path, r));
            ctx.request_repaint();
        });
    }

    fn navigate(&mut self, i: usize, path: String) {
        let old = self.panes[i].path.clone();
        if old != path {
            self.panes[i].back.push(old);
            self.panes[i].fwd.clear();
        }
        self.panes[i].filter.clear();
        self.load(i, path);
    }

    fn begin_op(&mut self, label: String) -> u64 {
        let id = next_round();
        self.ops.push((id, label));
        id
    }

    fn spawn_op<F, Fut>(&mut self, label: impl Into<String>, refresh: [bool; 2], f: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<String>> + Send + 'static,
    {
        let id = self.begin_op(label.into());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let (msg, ok) = match f().await {
                Ok(m) => (m, true),
                Err(e) => (e.to_string(), false),
            };
            let _ = tx.send(Msg::OpDone(id));
            let _ = tx.send(Msg::Done { msg, ok, refresh });
            ctx.request_repaint();
        });
    }

    fn spawn_local<F>(&mut self, label: impl Into<String>, refresh: [bool; 2], f: F)
    where
        F: FnOnce() -> Result<String> + Send + 'static,
    {
        self.spawn_op(label, refresh, move || async move { tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| Err(anyhow!("{e}"))) });
    }

    pub fn unfinished(&self) -> Option<String> {
        if let Some(ed) = self.editor.as_ref().filter(|e| e.dirty()) {
            return Some(format!("{} has changes that are not saved.", crate::remote_edit::file_name(&ed.path.replace('\\', "/"))));
        }
        if let Some(w) = self.watches.iter().find(|w| w.problem().is_some()) {
            return Some(format!("Your last save of {} did not reach the server.", w.name()));
        }
        let n = self.transfers.iter().filter(|t| t.state.lock().is_none()).count();
        match n {
            0 => None,
            1 => Some("1 transfer is still running.".into()),
            _ => Some(format!("{n} transfers are still running.")),
        }
    }

    fn rf(i: usize) -> [bool; 2] {
        let mut r = [false; 2];
        r[i] = true;
        r
    }

    pub fn poll(&mut self, cx: &mut FilesCx) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Connected(i, round, _) if self.panes[i].round != round => {}
                Msg::Connected(i, _, r) => {
                    let start = self.start_path.take();
                    let p = &mut self.panes[i];
                    let mut load = None;
                    if let Some(rs) = p.remote.as_mut() {
                        rs.connecting = false;
                        match r {
                            Ok((conn, home)) => {
                                rs.log.push(format!("{} Connected, home is {home}", crate::model::now()));
                                rs.conn = Some(conn);
                                let dir = match start.as_deref() {
                                    Some("~") => home.clone(),
                                    Some(s) if s.starts_with("~/") => ssh::join_remote(&home, &s[2..]),
                                    Some(s) if s.starts_with('/') => s.to_string(),
                                    _ => home.clone(),
                                };
                                p.path = dir.clone();
                                load = Some(dir);
                            }
                            Err(e) => {
                                rs.log.push(format!("{} {e}", crate::model::now()));
                                rs.error = Some(e.to_string());
                                rs.show_log = true;
                            }
                        }
                    }
                    if let Some(h) = load {
                        self.load(i, h.clone());
                        let up = std::mem::take(&mut self.uploads);
                        if !up.is_empty() {
                            self.put(up, i, h, false);
                        }
                    }
                }
                Msg::Listed(i, round, ..) if self.panes[i].round != round => {}
                Msg::Listed(i, _, path, r) => {
                    let p = &mut self.panes[i];
                    p.loading = false;
                    match r {
                        Ok(v) => {
                            if p.path != path {
                                p.selected.clear();
                                p.cursor = None;
                                p.anchor = None;
                                p.scroll = 0.0;
                            }
                            p.set_entries(v);
                            p.path = path;
                            p.error = None;
                            let names: HashSet<String> = p.entries.iter().map(|e| e.name.clone()).collect();
                            p.selected.retain(|n| names.contains(n));
                        }
                        Err(e) => p.error = Some(e.to_string()),
                    }
                }
                Msg::Done { msg, ok, refresh } => {
                    if !msg.is_empty() {
                        cx.toasts.push((msg, ok));
                    }
                    for (i, r) in refresh.iter().enumerate() {
                        if *r {
                            let path = self.panes[i].path.clone();
                            self.load(i, path);
                        }
                    }
                }
                Msg::OpDone(id) => self.ops.retain(|o| o.0 != id),
                Msg::EditorLoaded(id, stamp, r) => {
                    if let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) {
                        ed.loading = false;
                        ed.stamp = stamp;
                        match r {
                            Ok(t) => {
                                ed.text = t.clone();
                                ed.original = t;
                            }
                            Err(e) => ed.error = Some(e.to_string()),
                        }
                    }
                }
                Msg::EditorSaved(id, text, r) => {
                    let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) else { continue };
                    ed.saving = false;
                    match r {
                        Ok(stamp) => {
                            ed.original = text;
                            ed.stamp = stamp;
                            ed.error = None;
                            ed.changed_elsewhere = false;
                            cx.toasts.push((format!("Saved {}", ed.path), true));
                            let (pane, done) = (ed.pane, ed.close_after && !ed.dirty());
                            if done {
                                self.editor = None;
                            }
                            self.acts.push(Act::Refresh(pane));
                        }
                        Err(SaveProblem::Changed) => {
                            ed.close_after = false;
                            ed.changed_elsewhere = true;
                        }
                        Err(SaveProblem::Failed(e)) => {
                            ed.close_after = false;
                            ed.error = Some(format!("Not saved: {e}"));
                        }
                    }
                }
                Msg::DragReady(r) => match r {
                    Ok(paths) if self.ctx.input(|i| i.pointer.primary_down()) => self.drag_out_request = Some(paths),
                    Ok(paths) => match keep_in_downloads(&paths) {
                        Ok(dir) => cx.toasts.push((format!("Saved to {}", dir.display()), true)),
                        Err(e) => cx.toasts.push((e.to_string(), false)),
                    },
                    Err(e) => cx.toasts.push((format!("Could not prepare files: {e}"), false)),
                },
                Msg::OpenLocal(p) => open_with_system(&p),
                Msg::ExternalReady(pane, remote, local, conn, stamp) => {
                    let name = crate::remote_edit::file_name(&remote);
                    let opened = match crate::remote_edit::launch(&cx.vault.settings.external_editor, &local) {
                        Ok(()) => {
                            cx.toasts.push((format!("Opened {name} in {}. Every save goes back to the server.", self.editor_label), true));
                            true
                        }
                        Err(e) if runs_code(&name) => {
                            crate::remote_edit::remove_copy(&local);
                            cx.toasts.push((format!("{e}. {name} is a program, so Burrow won't open it with the default app."), false));
                            false
                        }
                        Err(e) => {
                            open_with_system(&local.to_string_lossy());
                            cx.toasts.push((format!("{e}. Opened {name} with the default app instead; saves still go back to the server."), false));
                            true
                        }
                    };
                    if opened {
                        self.watches.retain(|w| w.remote != remote || w.pane != pane);
                        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                        let tell = move |msg: String, ok: bool| {
                            let _ = tx.send(Msg::Done { msg, ok, refresh: if ok { Self::rf(pane) } else { [false; 2] } });
                            ctx.request_repaint();
                        };
                        self.watches.push(crate::remote_edit::Watch::start(&self.rt, pane, remote, conn, local, stamp, tell));
                    }
                }
            }
        }
        for t in self.transfers.iter_mut() {
            if t.finished_at.is_none() && t.state.lock().is_some() {
                t.finished_at = Some(Instant::now());
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut FilesCx) {
        if !self.initialised {
            self.initialised = true;
            let p = self.panes[0].path.clone();
            self.load(0, p);
        }
        let full = ui.available_rect_before_wrap();
        self.editor_label = crate::remote_edit::editor_name(&cx.vault.settings.external_editor);
        let watch_h = if self.watches.is_empty() { 0.0 } else { 34.0 };
        let transfers_h = self.transfers_height(full.height());
        let body = Rect::from_min_max(full.min, Pos2::new(full.max.x, full.max.y - transfers_h - watch_h));
        let mid = body.center().x;
        let rects = [
            Rect::from_min_max(body.min, Pos2::new(mid - 1.0, body.max.y)),
            Rect::from_min_max(Pos2::new(mid + 1.0, body.min.y), body.max),
        ];
        ui.painter().rect_filled(Rect::from_min_max(Pos2::new(mid - 1.0, body.min.y), Pos2::new(mid + 1.0, body.max.y)), 0.0, pal::LINE());
        for i in 0..2 {
            self.panes[i].rect = rects[i];
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rects[i]).id_salt(("pane", self.id, i)));
            child.set_clip_rect(rects[i]);
            self.pane_ui(&mut child, i, cx);
        }
        if watch_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - transfers_h - watch_h), Pos2::new(full.max.x, full.max.y - transfers_h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("watches", self.id)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            child.painter().rect_filled(r, 0.0, pal::ACCENT().gamma_multiply(0.12));
            child.painter().hline(r.x_range(), r.top(), (1.0, pal::LINE()));
            child.add_space(12.0);
            let stuck = self.watches.iter().position(|w| w.problem().is_some());
            match stuck.map(|k| (k, self.watches[k].name(), self.watches[k].problem().unwrap_or_default())) {
                Some((k, name, problem)) => {
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        if ui.button("Stop").on_hover_text(format!("Stop watching {name}. Your copy stays in {}", self.watches[k].local().display())).clicked() {
                            self.watches.remove(k);
                        } else if ui.button("Upload anyway").on_hover_text("Replace the file on the server with your version").clicked() {
                            self.watches[k].push_anyway();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(format!("{}  {name}: {problem}", egui_phosphor::regular::WARNING)).color(pal::DANGER())).truncate()).on_hover_text(&problem);
                        });
                    });
                }
                None => {
                    let names: Vec<String> = self.watches.iter().map(|w| w.name()).collect();
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        if ui.button("Stop").on_hover_text("Stop uploading changes from these files").clicked() {
                            self.watches.clear();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let text = format!("{}  Editing in {}: {}. Every save goes to the server.", egui_phosphor::regular::CODE, self.editor_label, names.join(", "));
                            ui.add(egui::Label::new(RichText::new(text).color(pal::TEXT())).truncate());
                        });
                    });
                }
            }
        }
        if transfers_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - transfers_h), full.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("transfers", self.id)));
            self.transfers_ui(&mut child);
        }

        self.handle_drag(ui);
        self.handle_os_drop(ui);
        self.dialogs(ui.ctx(), cx);
        self.editor_ui(ui.ctx());

        let acts = std::mem::take(&mut self.acts);
        for a in acts {
            self.apply(a, cx);
        }
    }

    fn pane_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        ui.painter().rect_filled(rect, 0.0, pal::BG());
        if ui.rect_contains_pointer(rect) {
            self.last_hover_pane = i;
            if ui.input(|inp| inp.pointer.any_pressed()) {
                self.active_pane = i;
            }
        }
        match self.panes[i].mode {
            Mode::Picker => return self.picker_ui(ui, i, cx),
            Mode::Remote => {
                if self.panes[i].conn().is_none() {
                    return self.connecting_ui(ui, i, cx);
                }
            }
            Mode::Local => {}
        }

        // header
        let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 80.0));
        ui.painter().rect_filled(header, 0.0, pal::PANEL());
        let mut hu = ui.new_child(egui::UiBuilder::new().max_rect(header.shrink2(Vec2::new(14.0, 7.0))));
        hu.horizontal(|ui| {
            ui.set_height(30.0);
            let (color, initials) = match self.panes[i].mode {
                Mode::Local => (pal::ACCENT(), "\u{E560}".to_string()),
                _ => {
                    let h = &self.panes[i].remote.as_ref().unwrap().host;
                    (Color32::from_rgb(h.color[0], h.color[1], h.color[2]), h.initials())
                }
            };
            kit::avatar(ui, &initials, color, 26.0);
            ui.add(egui::Label::new(RichText::new(self.panes[i].title()).strong().size(15.0).color(if self.active_pane == i { pal::ACCENT() } else { pal::TEXT() })).truncate());
            if self.panes[i].remote.as_ref().is_some_and(|r| r.host.production) {
                kit::prod_badge(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button(RichText::new("Actions \u{E136}").strong().color(pal::TEXT()), |ui| self.actions_menu(ui, i));
                if kit::ghost(ui, egui::Button::new(RichText::new("\u{E30C} Filter").strong().color(pal::TEXT())).frame(false)).clicked() {
                    let p = &mut self.panes[i];
                    p.show_filter = !p.show_filter;
                    if !p.show_filter {
                        p.filter.clear();
                    }
                }
                if self.panes[i].show_filter {
                    ui.add(kit::field(&mut self.panes[i].filter).hint_text("Filter by name").desired_width(150.0));
                }
            });
        });
        hu.add_space(4.0);
        hu.horizontal(|ui| {
            let can_back = !self.panes[i].back.is_empty();
            let can_fwd = !self.panes[i].fwd.is_empty();
            if kit::ghost_enabled(ui, can_back, egui::Button::new("\u{E138}").frame(false)).on_hover_text("Back").clicked() {
                self.acts.push(Act::Back(i));
            }
            if kit::ghost_enabled(ui, can_fwd, egui::Button::new("\u{E13A}").frame(false)).on_hover_text("Forward").clicked() {
                self.acts.push(Act::Fwd(i));
            }
            let parent = self.panes[i].parent();
            if kit::ghost_enabled(ui, parent.is_some(), egui::Button::new("\u{E13C}").frame(false)).on_hover_text("Up one folder (Backspace)").clicked() {
                if let Some(p) = parent {
                    self.acts.push(Act::Navigate(i, p));
                }
            }
            if kit::ghost(ui, egui::Button::new("\u{E036}").frame(false)).on_hover_text("Refresh (F5)").clicked() {
                self.acts.push(Act::Refresh(i));
            }
            ui.add_space(4.0);
            if let Some(mut s) = self.panes[i].editing_path.take() {
                let r = ui.add(kit::field(&mut s).desired_width(ui.available_width() - 10.0));
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        self.acts.push(Act::Navigate(i, s.trim().to_string()));
                    }
                } else {
                    r.request_focus();
                    self.panes[i].editing_path = Some(s);
                }
            } else {
                let crumbs = self.panes[i].crumbs();
                let n = crumbs.len();
                let font = egui::TextStyle::Button.resolve(ui.style());
                let gap = ui.spacing().item_spacing.x * 2.0 + ui.spacing().button_padding.x * 2.0 + 34.0;
                let widths: Vec<f32> = crumbs.iter().map(|(label, _)| ui.painter().layout_no_wrap(label.clone(), font.clone(), pal::TEXT()).size().x + gap).collect();
                let first = fit_crumbs(&widths, ui.available_width() - 60.0);
                if first > 0 {
                    ui.menu_button(RichText::new("...").color(pal::TEXT()), |ui| {
                        for (label, path) in &crumbs[..first] {
                            if ui.button(label).clicked() {
                                self.acts.push(Act::Navigate(i, path.clone()));
                                ui.close_menu();
                            }
                        }
                    });
                }
                for (k, (label, path)) in crumbs.into_iter().enumerate().skip(first) {
                    let resp = kit::ghost(ui, egui::Button::new(RichText::new(format!("\u{E24A} {label}")).color(pal::TEXT())).frame(false));
                    if resp.clicked() {
                        self.acts.push(Act::Navigate(i, path));
                    }
                    if k + 1 < n {
                        ui.label(RichText::new("\u{E13A}").color(pal::MUTED()));
                    }
                }
                let rest = ui.available_rect_before_wrap();
                if rest.width() > 10.0 {
                    let r = ui.allocate_rect(rest, Sense::click());
                    if r.on_hover_text("Click to type a path").clicked() {
                        self.panes[i].editing_path = Some(self.panes[i].path.clone());
                    }
                }
            }
        });

        // column headers
        let head_rect = Rect::from_min_size(Pos2::new(rect.left(), header.bottom()), Vec2::new(rect.width(), 28.0));
        ui.painter().rect_filled(head_rect, 0.0, pal::PANEL2());
        let col_x = column_x(rect);
        let names = ["Name", "Modified", "Size", if self.panes[i].mode == Mode::Remote { "Permissions" } else { "Kind" }];
        for (k, name) in names.iter().enumerate() {
            let x0 = col_x[k];
            let x1 = if k < 3 { col_x[k + 1] } else { rect.right() };
            if x1 - x0 < 20.0 {
                continue;
            }
            let r = Rect::from_min_max(Pos2::new(x0, head_rect.top()), Pos2::new(x1, head_rect.bottom()));
            let resp = ui.interact(r, ui.id().with(("col", i, k)), Sense::click());
            let p = &self.panes[i];
            let arrow = if p.sort_col == k as u8 { if p.sort_asc { "  \u{E13C}" } else { "  \u{E136}" } } else { "" };
            ui.painter().text(
                Pos2::new(x0 + 16.0, r.center().y),
                egui::Align2::LEFT_CENTER,
                format!("{name}{arrow}"),
                egui::FontId::proportional(12.5),
                if resp.hovered() { pal::TEXT() } else { pal::TEXT().gamma_multiply(0.85) },
            );
            if k > 0 {
                ui.painter().vline(x0, r.y_range(), (1.0, pal::LINE()));
            }
            if resp.clicked() {
                let p = &mut self.panes[i];
                if p.sort_col == k as u8 {
                    p.sort_asc = !p.sort_asc;
                } else {
                    p.sort_col = k as u8;
                    p.sort_asc = true;
                }
            }
        }

        // rows
        let footer_h = 26.0;
        let list_rect = Rect::from_min_max(Pos2::new(rect.left(), head_rect.bottom()), Pos2::new(rect.right(), rect.bottom() - footer_h));
        let visible = self.panes[i].visible();
        let remote = self.panes[i].mode == Mode::Remote;
        let row_h = ROW_H;
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect).id_salt(("list", i)));
        list_ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        self.panes[i].row_rects.clear();
        let parent = self.panes[i].parent();
        let total_rows = visible.len() + parent.is_some() as usize;
        let mut area = egui::ScrollArea::vertical().id_salt(("list", self.id, i, self.panes[i].path.clone())).auto_shrink([false, false]);
        if std::mem::take(&mut self.panes[i].reveal) {
            let row = self.panes[i].cursor.unwrap_or(0) + parent.is_some() as usize;
            let (top, bottom) = (row as f32 * row_h, (row + 1) as f32 * row_h);
            let seen = self.panes[i].scroll;
            let target = if top < seen { top } else { seen.max(bottom - list_rect.height()) };
            area = area.vertical_scroll_offset(target.max(0.0));
        }
        let list_resp = area
            .show_rows(&mut list_ui, row_h, total_rows, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for idx in range {
                    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                    if parent.is_some() && idx == 0 {
                        let resp = ui.interact(row_rect, ui.id().with(("up", i)), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(row_rect, 0.0, pal::HOVER());
                        }
                        kit::folder_icon(ui.painter(), Pos2::new(col_x[0] + 28.0, row_rect.center().y), pal::FOLDER());
                        ui.painter().text(Pos2::new(col_x[0] + 46.0, row_rect.center().y), egui::Align2::LEFT_CENTER, "..", egui::FontId::proportional(13.5), pal::TEXT());
                        if resp.double_clicked() {
                            self.acts.push(Act::Navigate(i, parent.clone().unwrap()));
                        }
                        self.panes[i].row_rects.push(("..".into(), true, row_rect));
                        continue;
                    }
                    let at = idx - parent.is_some() as usize;
                    self.row_ui(ui, i, at, row_rect, &col_x, &visible);
                }
            });
        self.panes[i].scroll = list_resp.state.offset.y;
        let used = total_rows as f32 * row_h - list_resp.state.offset.y;
        let empty_area = Rect::from_min_max(Pos2::new(list_rect.left(), (list_rect.top() + used).max(list_rect.top())), list_rect.max);
        if empty_area.height() > 4.0 {
            let resp = ui.interact(empty_area, ui.id().with(("empty", i)), Sense::click());
            if resp.clicked() {
                self.panes[i].selected.clear();
            }
            resp.context_menu(|ui| self.actions_menu(ui, i));
        }
        if let Some(err) = &self.panes[i].error {
            let lost = self.panes[i].conn().is_some_and(|c| c.handle.is_closed());
            let r = Rect::from_center_size(list_rect.center(), Vec2::new(list_rect.width() * 0.8, if lost { 110.0 } else { 80.0 }));
            ui.painter().rect_filled(r, 8.0, pal::PANEL2());
            let mut box_ui = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(12.0)).layout(egui::Layout::top_down(egui::Align::Center)));
            box_ui.add(egui::Label::new(RichText::new(err).color(pal::DANGER())).wrap());
            if lost && box_ui.add(kit::primary_button("Reconnect")).clicked() {
                self.acts.push(Act::Reconnect(i));
            }
        }
        if self.panes[i].loading {
            ui.painter().text(Pos2::new(list_rect.right() - 16.0, list_rect.top() + 12.0), egui::Align2::RIGHT_CENTER, "Loading…", egui::FontId::proportional(12.0), pal::MUTED());
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        // footer
        let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - footer_h), rect.max);
        ui.painter().rect_filled(foot, 0.0, pal::PANEL());
        let p = &self.panes[i];
        let sel_size: u64 = p.entries.iter().filter(|e| p.selected.contains(&e.name)).map(|e| e.size).sum();
        let hidden = p.hidden_count();
        let mut txt = if p.selected.is_empty() {
            format!("{} items", visible.len())
        } else {
            format!("{} of {} selected · {}", p.selected.len(), visible.len(), human_size(sel_size))
        };
        if let Some((_, op)) = self.ops.last().filter(|_| self.active_pane == i) {
            txt = format!("{op}...");
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let mut sel: Vec<String> = self.panes[i].selected.iter().cloned().collect();
        sel.sort();
        let other = 1 - i;
        let other_ready = self.panes[other].ready();
        let mut foot_ui = ui.new_child(egui::UiBuilder::new().max_rect(foot.shrink2(Vec2::new(14.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        foot_ui.label(RichText::new(txt).size(12.0).color(pal::MUTED()));
        if hidden > 0 && sel.is_empty() {
            let text = if self.panes[i].show_hidden { "Hide hidden files".to_string() } else { format!("{hidden} hidden") };
            if foot_ui.link(RichText::new(text).size(12.0)).on_hover_text("Show or hide files whose name starts with a dot").clicked() {
                self.panes[i].show_hidden = !self.panes[i].show_hidden;
            }
        }
        foot_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let wide = rect.width() > 520.0;
            if !sel.is_empty() {
                if ui.link(RichText::new("Delete").size(12.0).color(pal::DANGER())).clicked() {
                    self.acts.push(Act::Dialog(Dialog::Delete(i, sel.clone())));
                }
                if other_ready && ui.link(RichText::new(format!("Copy to {}", self.panes[other].title())).size(12.0)).clicked() {
                    let dest = self.panes[other].path.clone();
                    self.acts.push(Act::Transfer { from: i, names: sel.clone(), to: other, dest, sure: false });
                } else if remote && !other_ready && ui.link(RichText::new("Download").size(12.0)).clicked() {
                    self.acts.push(Act::DownloadTo(i, sel.clone()));
                }
            } else if wide {
                let hint = if remote { "Drop files here to upload" } else { "Drag to the other side to copy" };
                ui.label(RichText::new(hint).size(11.5).color(pal::MUTED().gamma_multiply(0.8)));
            }
        });

        if self.active_pane == i && !crate::changes_page::modal_open(ui.ctx()) && !ui.ctx().wants_keyboard_input() && self.dialog.is_none() && self.editor.is_none() {
            self.keys(ui, i, &visible, sel, list_rect.height());
        }
    }

    fn keys(&mut self, ui: &egui::Ui, i: usize, visible: &[Entry], sel: Vec<String>, height: f32) {
        let hit = |k: Key| ui.input(|inp| inp.key_pressed(k));
        let (command, shift) = ui.input(|inp| (inp.modifiers.command, inp.modifiers.shift));
        if hit(Key::Delete) && !sel.is_empty() {
            self.acts.push(Act::Dialog(Dialog::Delete(i, sel.clone())));
        }
        if hit(Key::F2) && sel.len() == 1 {
            self.panes[i].renaming = Some((sel[0].clone(), sel[0].clone()));
        }
        if hit(Key::F5) {
            self.acts.push(Act::Refresh(i));
        }
        if hit(Key::Backspace) {
            if let Some(p) = self.panes[i].parent() {
                self.acts.push(Act::Navigate(i, p));
            }
        }
        if hit(Key::Enter) && sel.len() == 1 {
            self.acts.push(Act::Open(i, sel[0].clone()));
        }
        if command && hit(Key::A) {
            self.panes[i].selected = visible.iter().map(|e| e.name.clone()).collect();
        }
        if hit(Key::Escape) {
            self.panes[i].selected.clear();
        }
        if (hit(Key::ArrowLeft) && i == 1 || hit(Key::ArrowRight) && i == 0) && self.panes[1 - i].ready() {
            self.active_pane = 1 - i;
            return;
        }
        if visible.is_empty() {
            return;
        }
        let last = visible.len() - 1;
        let page = ((height / ROW_H) as usize).saturating_sub(1).max(1);
        let at = self.panes[i].cursor.filter(|c| *c <= last);
        let to = if hit(Key::ArrowDown) {
            Some(at.map_or(0, |c| (c + 1).min(last)))
        } else if hit(Key::ArrowUp) {
            Some(at.map_or(0, |c| c.saturating_sub(1)))
        } else if hit(Key::PageDown) {
            Some(at.map_or(0, |c| (c + page).min(last)))
        } else if hit(Key::PageUp) {
            Some(at.map_or(0, |c| c.saturating_sub(page)))
        } else if hit(Key::Home) {
            Some(0)
        } else if hit(Key::End) {
            Some(last)
        } else {
            None
        };
        if let Some(to) = to {
            self.panes[i].pick(visible, to, shift);
        }
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, i: usize, at: usize, row_rect: Rect, col_x: &[f32; 4], visible: &[Entry]) {
        let e = &visible[at];
        let remote = self.panes[i].mode == Mode::Remote;
        let id = ui.id().with(("row", i, &e.name));
        let resp = ui.interact(row_rect, id, Sense::click_and_drag());
        let selected = self.panes[i].selected.contains(&e.name);
        let drop_target = self.drag.as_ref().map(|d| !(d.from == i && d.names.contains(&e.name))).unwrap_or(false)
            && e.is_dir
            && ui.rect_contains_pointer(row_rect);
        if selected {
            ui.painter().rect_filled(row_rect, 0.0, pal::SELECTED());
        } else if resp.hovered() || drop_target {
            ui.painter().rect_filled(row_rect, 0.0, pal::HOVER());
        }
        if drop_target {
            ui.painter().rect_stroke(row_rect.shrink(1.0), 4.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
        }
        self.panes[i].row_rects.push((e.name.clone(), e.is_dir, row_rect));
        let cy = row_rect.center().y;
        let icon_pos = Pos2::new(col_x[0] + 28.0, cy);
        if e.is_link {
            ui.painter().text(icon_pos, egui::Align2::CENTER_CENTER, "\u{E024}", egui::FontId::proportional(18.0), pal::FOLDER());
        } else if e.is_dir {
            kit::folder_icon(ui.painter(), icon_pos, if e.perms == "drive" { pal::MUTED() } else { pal::FOLDER() });
        } else {
            kit::file_icon(ui.painter(), icon_pos, if is_archive(&e.name) { pal::WARN() } else { pal::FILE() });
        }
        let name_x = col_x[0] + 46.0;
        let renaming = self.panes[i].renaming.as_ref().map(|(o, _)| o == &e.name).unwrap_or(false);
        if renaming {
            let r = Rect::from_min_max(Pos2::new(name_x, cy - 12.0), Pos2::new(col_x[1] - 8.0, cy + 12.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            let (old, mut new) = self.panes[i].renaming.take().unwrap();
            let te = child.add(egui::TextEdit::singleline(&mut new).desired_width(r.width()));
            te.request_focus();
            if te.lost_focus() {
                if child.input(|i| i.key_pressed(Key::Enter)) && new != old && !new.trim().is_empty() {
                    self.acts.push(Act::Rename(i, old, new));
                }
            } else {
                self.panes[i].renaming = Some((old, new));
            }
        } else {
            let font = egui::FontId::proportional(13.5);
            let galley = ui.painter().layout_no_wrap(e.name.clone(), font, pal::TEXT());
            let clip = Rect::from_min_max(Pos2::new(name_x, row_rect.top()), Pos2::new(col_x[1] - 8.0, row_rect.bottom()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(Pos2::new(name_x, cy - galley.size().y / 2.0), galley, pal::TEXT());
        }
        let cell = |k: usize, text: &str| {
            let right = if k < 3 { col_x[k + 1] } else { row_rect.right() };
            if right - col_x[k] < 20.0 {
                return;
            }
            let clip = Rect::from_min_max(Pos2::new(col_x[k], row_rect.top()), Pos2::new(right - 4.0, row_rect.bottom()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(Pos2::new(col_x[k] + 16.0, cy), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(12.5), pal::MUTED());
        };
        cell(1, &e.modified);
        cell(2, &if e.is_dir { "-".to_string() } else { human_size(e.size) });
        if remote && !e.perms.is_empty() {
            cell(3, &format!("{}{}", if e.is_dir { "d" } else if e.is_link { "l" } else { "-" }, e.perms));
        } else {
            cell(3, &e.kind());
        }

        if resp.clicked() || resp.secondary_clicked() {
            let mods = ui.input(|i| i.modifiers);
            let p = &mut self.panes[i];
            if resp.secondary_clicked() {
                if !p.selected.contains(&e.name) {
                    p.pick(visible, at, false);
                }
            } else if mods.command {
                if !p.selected.remove(&e.name) {
                    p.selected.insert(e.name.clone());
                }
                p.anchor = Some(at);
                p.cursor = Some(at);
            } else {
                p.pick(visible, at, mods.shift);
            }
            p.reveal = false;
        }
        if resp.double_clicked() {
            self.acts.push(Act::Open(i, e.name.clone()));
        }
        if resp.drag_started() {
            let p = &mut self.panes[i];
            if !p.selected.contains(&e.name) {
                p.selected.clear();
                p.selected.insert(e.name.clone());
            }
            let names: Vec<String> = p.selected.iter().cloned().collect();
            self.drag = Some(Drag { from: i, names, last: None });
        }
        resp.context_menu(|ui| self.row_menu(ui, i, e));
    }

    fn row_menu(&mut self, ui: &mut egui::Ui, i: usize, e: &Entry) {
        let sel: Vec<String> = {
            let p = &self.panes[i];
            if p.selected.contains(&e.name) {
                p.selected.iter().cloned().collect()
            } else {
                vec![e.name.clone()]
            }
        };
        let other = 1 - i;
        let remote = self.panes[i].mode == Mode::Remote;
        let other_ready = self.panes[other].ready();
        let mut close = false;
        ui.set_min_width(230.0);
        if ui.button(if e.is_dir { "\u{E256}  Open" } else { "\u{E230}  Open" }).clicked() {
            self.acts.push(Act::Open(i, e.name.clone()));
            close = true;
        }
        if !e.is_dir && ui.button("\u{E3B4}  Edit as text").clicked() {
            self.acts.push(Act::Edit(i, e.name.clone()));
            close = true;
        }
        if !e.is_dir && ui.button(format!("{}  Open in {}", egui_phosphor::regular::CODE, self.editor_label)).on_hover_text(if remote { "Edit it in your editor; every save goes back to the server" } else { "Open it in your editor" }).clicked() {
            let full = self.panes[i].full(&e.name);
            self.acts.push(Act::OpenExternal(i, full));
            close = true;
        }
        ui.separator();
        let arrow = if i == 0 { "→" } else { "←" };
        if ui.add_enabled(other_ready, egui::Button::new(format!("{arrow}  Copy to {}", self.panes[other].title()))).clicked() {
            let dest = self.panes[other].path.clone();
            self.acts.push(Act::Transfer { from: i, names: sel.clone(), to: other, dest, sure: false });
            close = true;
        }
        if remote && ui.button("\u{E20C}  Download to…").clicked() {
            self.acts.push(Act::DownloadTo(i, sel.clone()));
            close = true;
        }
        ui.separator();
        if sel.len() == 1 && ui.button("\u{E3B4}  Rename            F2").clicked() {
            self.panes[i].renaming = Some((e.name.clone(), e.name.clone()));
            close = true;
        }
        if sel.len() == 1 && ui.button("\u{E1CA}  Duplicate").clicked() {
            self.acts.push(Act::Duplicate(i, e.name.clone()));
            close = true;
        }
        if ui.button("\u{E958}  Compress (zip / tar.gz)…").clicked() {
            let base = if sel.len() == 1 { sel[0].trim_end_matches('/').to_string() } else { "archive".into() };
            self.acts.push(Act::Dialog(Dialog::Compress(i, sel.clone(), format!("{base}.zip"), true)));
            close = true;
        }
        if !e.is_dir && is_archive(&e.name) && ui.button("\u{E390}  Extract here").clicked() {
            self.acts.push(Act::Extract(i, e.name.clone()));
            close = true;
        }
        if remote && ui.button("\u{E2FA}  Permissions…").clicked() {
            self.acts.push(Act::Dialog(Dialog::Chmod(i, sel.clone(), perm_to_octal(&e.perms), false)));
            close = true;
        }
        if ui.button("\u{E198}  Copy path").clicked() {
            self.acts.push(Act::CopyPath(i, sel.clone()));
            close = true;
        }
        ui.separator();
        if ui.button(RichText::new("\u{E4A6}  Delete            Del").color(pal::DANGER())).clicked() {
            self.acts.push(Act::Dialog(Dialog::Delete(i, sel)));
            close = true;
        }
        if close {
            ui.close_menu();
        }
    }

    fn actions_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        ui.set_min_width(230.0);
        let mut close = false;
        let remote = self.panes[i].mode == Mode::Remote;
        if ui.button("\u{E24A}  New folder").clicked() {
            self.acts.push(Act::Dialog(Dialog::NewFolder(i, "New folder".into())));
            close = true;
        }
        if ui.button("\u{E236}  New file").clicked() {
            self.acts.push(Act::Dialog(Dialog::NewFile(i, "untitled.txt".into())));
            close = true;
        }
        if remote {
            if ui.button("\u{E4C0}  Upload files…").clicked() {
                self.acts.push(Act::Upload(i, false));
                close = true;
            }
            if ui.button("\u{E4C0}  Upload folder…").clicked() {
                self.acts.push(Act::Upload(i, true));
                close = true;
            }
            if ui.button(">_  Open terminal here").clicked() {
                self.acts.push(Act::TerminalHere(i));
                close = true;
            }
        } else if ui.button(format!("\u{E5DA}  Open in {}", file_manager())).clicked() {
            open_with_system(&self.panes[i].path);
            close = true;
        }
        if ui.button("\u{E092}  Go to path…").clicked() {
            let p = self.panes[i].path.clone();
            self.acts.push(Act::Dialog(Dialog::GoTo(i, p)));
            close = true;
        }
        if ui.button("\u{E036}  Refresh            F5").clicked() {
            self.acts.push(Act::Refresh(i));
            close = true;
        }
        if ui.button("\u{E186}  Select all        Ctrl+A").clicked() {
            self.panes[i].selected = self.panes[i].visible().iter().map(|e| e.name.clone()).collect();
            close = true;
        }
        ui.checkbox(&mut self.panes[i].show_hidden, "Show hidden files");
        ui.separator();
        if remote {
            if ui.button("\u{E0A0}  Connect another server...").clicked() {
                self.acts.push(Act::SetPicker(i));
                close = true;
            }
            if ui.button("\u{E560}  Show this computer here").clicked() {
                self.acts.push(Act::SetLocal(i));
                close = true;
            }
        } else if ui.button("\u{E0A0}  Show a server here…").clicked() {
            self.acts.push(Act::SetPicker(i));
            close = true;
        }
        if close {
            ui.close_menu();
        }
    }

    fn picker_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(20.0, 14.0))));
        let ui = &mut child;
        if cx.vault.hosts.is_empty() {
            ui.add_space(rect.height() * 0.32);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, "\u{E24A}");
                ui.add_space(10.0);
                ui.label(RichText::new("Connect to a server").size(18.0).strong().color(pal::TEXT()));
                ui.label(RichText::new("Save a server on the Servers page first,\nthen manage its files here.").color(pal::MUTED()));
            });
            return;
        }
        let hosts: Vec<Host> = cx.vault.hosts.iter().filter(|h| h.matches(&self.panes[i].picker_search)).cloned().collect();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Select a server").strong().size(15.0).color(pal::TEXT()));
                ui.label(RichText::new("Pick a server to browse its files").size(11.5).color(pal::MUTED()));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(kit::primary_button("\u{E560} Local")).on_hover_text("Show this computer here").clicked() {
                    self.acts.push(Act::SetLocal(i));
                }
            });
        });
        ui.add_space(10.0);
        ui.add(kit::field(&mut self.panes[i].picker_search).hint_text("\u{E30C}  Search").desired_width(f32::INFINITY));
        ui.add_space(14.0);
        egui::ScrollArea::vertical().id_salt(("picker", self.id, i)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(12.0, 12.0);
                for h in hosts {
                    if kit::host_pick(ui, &h, 250.0).clicked() {
                        self.acts.push(Act::PickHost(i, h.clone()));
                    }
                }
            });
        });
    }

    fn connecting_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        let w = 400.0f32.min(rect.width() - 40.0);
        let area = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, rect.top() + 90.0), Vec2::new(w, rect.height() - 100.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let rs = self.panes[i].remote.as_mut().unwrap();
        let host = rs.host.clone();
        let mut out = kit::CardOut::default();
        kit::connect_card(&mut child, &host, rs.connecting, rs.error.as_deref(), rs.started.elapsed().as_secs_f32(), &mut rs.show_log, &rs.log, &mut out);
        if rs.connecting {
            child.ctx().request_repaint_after(Duration::from_millis(30));
        }
        if out.retry {
            self.connect(i, host, cx.vault, cx.events);
        } else if out.close {
            self.acts.push(Act::SetPicker(i));
        } else if out.edit {
            *cx.edit_host = Some(host.id.clone());
        }
    }

    fn transfers_height(&self, room: f32) -> f32 {
        if self.transfers.is_empty() {
            0.0
        } else {
            let rows = if room < 620.0 { 2 } else { 4 };
            TRANSFER_HEAD + TRANSFER_ROW * self.transfers.len().min(rows) as f32 + 6.0
        }
    }

    fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, pal::PANEL());
        painter.hline(rect.x_range(), rect.top(), (1.0, pal::LINE()));
        let inner = rect.shrink2(Vec2::new(14.0, 0.0));
        let head = Rect::from_min_size(inner.min, Vec2::new(inner.width(), TRANSFER_HEAD));
        let active = self.transfers.iter().filter(|t| t.finished_at.is_none()).count();
        let title = if active > 0 { format!("Transfers · {active} running") } else { "Transfers".to_string() };
        painter.text(head.left_center(), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.5), pal::TEXT());
        let mut clear = false;
        if self.transfers.iter().any(|t| t.finished_at.is_some()) {
            let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(egui::Layout::right_to_left(egui::Align::Center)));
            clear = head_ui.button("Clear finished").clicked();
        }
        let mut remove = None;
        let mut retry = None;
        let list = Rect::from_min_max(Pos2::new(inner.left(), head.bottom()), Pos2::new(inner.right(), rect.bottom() - 4.0));
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
        egui::ScrollArea::vertical().id_salt(("transfer-list", self.id)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(&mut list_ui, TRANSFER_ROW, self.transfers.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for k in range {
            let t = &self.transfers[k];
            let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TRANSFER_ROW), Sense::hover());
            let painter = ui.painter().clone();
            let done = t.prog.done.load(Ordering::Relaxed);
            let total = t.prog.total.load(Ordering::Relaxed);
            let state = t.state.lock().clone();
            let (icon, color) = match &state {
                None => ("\u{E2B2}", pal::ACCENT()),
                Some(Ok(())) => ("\u{E182}", pal::OK()),
                Some(Err(_)) => ("\u{E4F6}", pal::DANGER()),
            };
            let frac = match &state {
                Some(Ok(())) => 1.0,
                _ if total > 0 => (done as f32 / total as f32).clamp(0.0, 1.0),
                _ => 0.0,
            };
            let secs = t.finished_at.unwrap_or_else(Instant::now).duration_since(t.started).as_secs_f32().max(0.1);
            let txt = match &state {
                Some(Err(e)) => e.clone(),
                Some(Ok(())) => format!("{} · {} files · {:.0}s", human_size(done), t.prog.files.load(Ordering::Relaxed), secs),
                None if total > 0 => format!("{} of {} · {}/s", human_size(done), human_size(total), human_size((done as f32 / secs) as u64)),
                None => format!("{} · {}/s", human_size(done), human_size((done as f32 / secs) as u64)),
            };
            painter.text(Pos2::new(row.left() + 8.0, row.center().y), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), color);
            let name_w = (row.width() * 0.3).clamp(140.0, 380.0);
            let name_rect = Rect::from_min_max(Pos2::new(row.left() + 24.0, row.top()), Pos2::new(row.left() + 24.0 + name_w, row.bottom()));
            painter.with_clip_rect(name_rect).text(name_rect.left_center(), egui::Align2::LEFT_CENTER, &t.label, egui::FontId::proportional(13.0), pal::TEXT());
            let buttons_w = 64.0;
            let status_w = (row.width() * 0.24).clamp(150.0, 320.0);
            let status_rect = Rect::from_min_max(Pos2::new(row.right() - buttons_w - status_w, row.top()), Pos2::new(row.right() - buttons_w - 8.0, row.bottom()));
            let status_color = if matches!(state, Some(Err(_))) { pal::DANGER() } else { pal::MUTED() };
            painter.with_clip_rect(status_rect).text(status_rect.right_center(), egui::Align2::RIGHT_CENTER, &txt, egui::FontId::proportional(11.5), status_color);
            let bar = Rect::from_min_max(Pos2::new(name_rect.right() + 14.0, row.center().y - 3.0), Pos2::new(status_rect.left() - 14.0, row.center().y + 3.0));
            if bar.width() > 24.0 {
                painter.rect_filled(bar, 3.0, pal::CARD_HOVER());
                if frac > 0.0 {
                    painter.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())), 3.0, color);
                }
            }
            ui.interact(Rect::from_min_max(row.min, Pos2::new(status_rect.right(), row.bottom())), ui.id().with(("transfer-row", k)), Sense::hover()).on_hover_text(format!("{}\n{txt}", t.label));
            let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(Pos2::new(row.right() - buttons_w, row.top()), row.max)).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let size = Vec2::new(26.0, 24.0);
            if state.is_none() {
                if kit::icon_toggle(&mut buttons, "×", false, size).on_hover_text("Cancel").clicked() {
                    t.prog.cancel.store(true, Ordering::Relaxed);
                }
            } else {
                if kit::icon_toggle(&mut buttons, "×", false, size).on_hover_text("Remove from the list").clicked() {
                    remove = Some(k);
                }
                if matches!(state, Some(Err(_))) && t.retry.is_some() && kit::icon_toggle(&mut buttons, "\u{E036}", false, size).on_hover_text("Try again, continuing where it stopped").clicked() {
                    retry = Some(k);
                }
            }
        }
        });
        if clear {
            self.transfers.retain(|t| t.finished_at.is_none());
            return;
        }
        if let Some(k) = retry {
            let t = self.transfers.remove(k);
            match t.retry {
                Some(Retry::Upload { paths, conn, host, to, dest }) => {
                    let current = self.panes[to].remote.as_ref().filter(|r| r.host.id == host).and_then(|r| r.conn.clone());
                    self.upload_job(current.unwrap_or(conn), host, paths, to, dest);
                }
                Some(Retry::Download { conn, srcs, dir, refresh }) => self.download_job(conn, srcs, dir, refresh),
                None => {}
            }
        } else if let Some(k) = remove {
            self.transfers.remove(k);
        }
        if self.transfers.iter().any(|t| t.finished_at.is_none()) {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
    }

    fn pane_at(&self, p: Pos2) -> Option<usize> {
        (0..2).find(|&i| self.panes[i].rect.contains(p))
    }

    fn folder_at(&self, pane: usize, p: Pos2) -> Option<String> {
        self.panes[pane].row_rects.iter().find(|(_, is_dir, r)| *is_dir && r.contains(p)).map(|(n, _, _)| n.clone())
    }

    fn dest_for(&self, pane: usize, folder: Option<&str>) -> String {
        match folder {
            Some("..") => self.panes[pane].parent().unwrap_or_else(|| self.panes[pane].path.clone()),
            Some(f) => self.panes[pane].full(f),
            None => self.panes[pane].path.clone(),
        }
    }

    fn handle_drag(&mut self, ui: &mut egui::Ui) {
        let (pos, released, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.any_released(), i.pointer.primary_down()));
        let screen = ui.ctx().screen_rect();
        let outside = {
            let Some(drag) = self.drag.as_mut() else { return };
            let outside = match pos {
                Some(p) => !screen.shrink(2.0).contains(p),
                None => drag.last.is_some_and(|p| !screen.shrink(24.0).contains(p)),
            };
            if pos.is_some() {
                drag.last = pos;
            }
            outside
        };
        let Some(drag) = &self.drag else { return };
        if outside && down {
            let (from, names) = (drag.from, drag.names.clone());
            self.drag = None;
            self.acts.push(Act::DragOut(from, names));
            return;
        }
        if let Some(p) = pos {
            let label = if drag.names.len() == 1 { drag.names[0].clone() } else { format!("{} items", drag.names.len()) };
            let target = self.pane_at(p);
            let verb = match target {
                Some(t) if t != drag.from => format!("Copy to {}", self.panes[t].title()),
                Some(t) => match self.folder_at(t, p) {
                    Some(f) if !drag.names.contains(&f) => format!("Move into {f}"),
                    _ => format!("Drop on the other side to copy, or drag out of the window to {}", file_manager()),
                },
                None => String::new(),
            };
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dragtip")));
            let g = painter.layout_no_wrap(format!("\u{E230} {label}\n{verb}"), egui::FontId::proportional(12.5), Color32::WHITE);
            let r = Rect::from_min_size(p + Vec2::new(16.0, 12.0), g.size()).expand(8.0);
            painter.rect_filled(r, 8.0, pal::ACCENT().gamma_multiply(0.95));
            painter.galley(r.min + Vec2::splat(8.0), g, Color32::WHITE);
            if let Some(t) = target {
                if t != drag.from {
                    painter.rect_stroke(self.panes[t].rect.shrink(3.0), 8.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if released || !down {
            let drag = self.drag.take().unwrap();
            if let Some(p) = pos {
                if let Some(t) = self.pane_at(p) {
                    let folder = self.folder_at(t, p);
                    if t != drag.from {
                        if self.panes[t].ready() {
                            let dest = self.dest_for(t, folder.as_deref());
                            self.acts.push(Act::Transfer { from: drag.from, names: drag.names, to: t, dest, sure: false });
                        }
                    } else if let Some(f) = folder {
                        if !drag.names.contains(&f) {
                            let dest = self.dest_for(t, Some(&f));
                            self.acts.push(Act::Move { pane: t, names: drag.names, dest });
                        }
                    }
                }
            }
        }
    }

    fn handle_os_drop(&mut self, ui: &mut egui::Ui) {
        let (hovered, dropped, pos) = ui.input(|i| (i.raw.hovered_files.len(), i.raw.dropped_files.clone(), i.pointer.latest_pos()));
        if hovered == 0 && dropped.is_empty() {
            return;
        }
        let mut target = pos.and_then(|p| self.pane_at(p)).unwrap_or(self.last_hover_pane);
        if self.panes[1 - target].mode == Mode::Remote && self.panes[target].mode != Mode::Remote && pos.is_none() {
            target = 1 - target;
        }
        if hovered > 0 {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("osdrop")));
            let r = self.panes[target].rect.shrink(6.0);
            painter.rect_filled(r, 10.0, pal::ACCENT().gamma_multiply(0.18));
            painter.rect_stroke(r, 10.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
            let what = match self.panes[target].mode {
                Mode::Remote => format!("Drop to upload to {}\n{}", self.panes[target].title(), self.panes[target].path),
                Mode::Local => format!("Drop to copy into\n{}", self.panes[target].path),
                Mode::Picker => "Connect to a server first".to_string(),
            };
            painter.text(r.center(), egui::Align2::CENTER_CENTER, what, egui::FontId::proportional(18.0), Color32::WHITE);
        }
        let paths: Vec<PathBuf> = dropped.iter().filter_map(|f| f.path.clone()).collect();
        if paths.is_empty() || !self.panes[target].ready() {
            return;
        }
        let dest = self.panes[target].path.clone();
        self.acts.push(Act::Put { paths, to: target, dest, sure: false });
    }

    fn clashes(&self, to: usize, dest: &str, names: &[String]) -> Vec<String> {
        let p = &self.panes[to];
        if p.path != dest {
            return vec![];
        }
        let there: HashSet<&str> = p.entries.iter().map(|e| e.name.as_str()).collect();
        names.iter().filter(|n| there.contains(n.as_str())).cloned().collect()
    }

    fn put(&mut self, paths: Vec<PathBuf>, to: usize, dest: String, sure: bool) {
        let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|s| s.to_string_lossy().to_string())).collect();
        let clash = if sure { vec![] } else { self.clashes(to, &dest, &names) };
        if clash.is_empty() {
            self.start_transfer_paths(paths, to, dest);
        } else {
            self.dialog = Some(Dialog::Replace(clash, Box::new(Act::Put { paths, to, dest, sure: true })));
        }
    }

    fn upload_job(&mut self, conn: Arc<SftpConn>, host: String, paths: Vec<PathBuf>, to: usize, dest: String) {
        let label = if paths.len() == 1 { paths[0].file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() } else { format!("{} items", paths.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        self.transfers.push(Transfer {
            label: format!("{label} → {dest}"),
            prog: prog.clone(),
            state: state.clone(),
            started: Instant::now(),
            finished_at: None,
            retry: Some(Retry::Upload { paths: paths.clone(), conn: conn.clone(), host, to, dest: dest.clone() }),
        });
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let items = paths.iter().map(|p| (p.clone(), ssh::join_remote(&dest, &p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))).collect();
            let r = crate::transfer::upload_many(&conn, items, &prog).await;
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
            ctx.request_repaint();
        });
    }

    fn start_transfer_paths(&mut self, paths: Vec<PathBuf>, to: usize, dest: String) {
        if let (Mode::Remote, Some(conn)) = (&self.panes[to].mode, self.panes[to].conn()) {
            let host = self.panes[to].remote.as_ref().map(|r| r.host.id.clone()).unwrap_or_default();
            self.upload_job(conn, host, paths, to, dest);
            return;
        }
        if self.panes[to].mode != Mode::Local || dest.is_empty() {
            return;
        }
        let label = if paths.len() == 1 { paths[0].file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() } else { format!("{} items", paths.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        self.transfers.push(Transfer { label: format!("{label} → {dest}"), prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: None });
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || copy_into(&paths, &PathBuf::from(dest), &prog)).await.unwrap_or_else(|e| Err(anyhow!("{e}")));
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
            ctx.request_repaint();
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context, cx: &mut FilesCx) {
        let Some(mut d) = self.dialog.take() else { return };
        let mut keep = true;
        let mut ok = false;
        let title = match &d {
            Dialog::NewFolder(..) => "New folder",
            Dialog::NewFile(..) => "New file",
            Dialog::Delete(..) => "Delete",
            Dialog::Compress(..) => "Compress",
            Dialog::Chmod(..) => "Permissions",
            Dialog::GoTo(..) => "Go to path",
            Dialog::Replace(..) => "Replace files?",
            Dialog::Unsaved => "Unsaved changes",
        };
        let mut discard = false;
        egui::Window::new(title)
            .id(egui::Id::new(("files-dialog", self.id)))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(340.0);
                match &mut d {
                    Dialog::NewFolder(_, name) | Dialog::NewFile(_, name) | Dialog::GoTo(_, name) => {
                        let r = ui.add(kit::field(name).desired_width(f32::INFINITY));
                        r.request_focus();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            ok = true;
                        }
                    }
                    Dialog::Delete(i, names) => {
                        ui.set_max_width(460.0);
                        let p = &self.panes[*i];
                        let what = if names.len() == 1 { "this item".to_string() } else { format!("these {} items", names.len()) };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("Delete {what} from {}?", if p.mode == Mode::Local { "this computer".to_string() } else { p.title() }));
                            if p.remote.as_ref().is_some_and(|r| r.host.production) {
                                kit::prod_badge(ui);
                            }
                        });
                        ui.add_space(4.0);
                        name_list(ui, names);
                        ui.label(RichText::new(format!("in {}", p.path)).size(12.0).color(pal::MUTED()));
                        ui.add_space(4.0);
                        if p.mode == Mode::Local {
                            ui.label(RichText::new(format!("They go to the {}.", trash_name())).color(pal::MUTED()));
                        } else {
                            ui.label(RichText::new("Folders go with everything inside. This cannot be undone.").color(pal::DANGER()));
                        }
                    }
                    Dialog::Replace(names, _) => {
                        ui.set_max_width(460.0);
                        ui.label(if names.len() == 1 { "This is already there and would be replaced:".to_string() } else { format!("These {} are already there and would be replaced:", names.len()) });
                        ui.add_space(4.0);
                        name_list(ui, names);
                    }
                    Dialog::Unsaved => {
                        ui.set_max_width(460.0);
                        let path = self.editor.as_ref().map(|e| e.path.clone()).unwrap_or_default();
                        ui.label(format!("{path} has changes that are not saved."));
                    }
                    Dialog::Compress(_, names, archive, zip) => {
                        ui.label(format!("Pack {} item(s) into one archive.", names.len()));
                        ui.horizontal(|ui| {
                            if ui.radio(*zip, ".zip").clicked() {
                                *zip = true;
                                *archive = swap_ext(archive, ".zip");
                            }
                            if ui.radio(!*zip, ".tar.gz").clicked() {
                                *zip = false;
                                *archive = swap_ext(archive, ".tar.gz");
                            }
                        });
                        ui.add(kit::field(archive).desired_width(f32::INFINITY));
                    }
                    Dialog::Chmod(_, names, mode, rec) => {
                        ui.label(format!("{} item(s)", names.len()));
                        let valid = u32::from_str_radix(mode, 8).is_ok();
                        let mut bits = u32::from_str_radix(mode, 8).unwrap_or(0o644);
                        let mut changed = false;
                        egui::Grid::new("chmod").show(ui, |ui| {
                            ui.label("");
                            for h in ["Read", "Write", "Run"] {
                                ui.label(h);
                            }
                            ui.end_row();
                            for (row, who) in ["Owner", "Group", "Everyone"].iter().enumerate() {
                                ui.label(*who);
                                for col in 0..3 {
                                    let bit = 1 << (8 - (row * 3 + col));
                                    let mut on = bits & bit != 0;
                                    if ui.checkbox(&mut on, "").changed() {
                                        changed = true;
                                        if on {
                                            bits |= bit;
                                        } else {
                                            bits &= !bit;
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                        if changed || !valid && mode.is_empty() {
                            *mode = format!("{:o}", bits);
                        }
                        ui.horizontal(|ui| {
                            ui.label("Numeric:");
                            ui.add(kit::field(mode).desired_width(60.0));
                        });
                        ui.checkbox(rec, "Apply to everything inside folders too");
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match &d {
                            Dialog::Delete(..) => "Delete",
                            Dialog::GoTo(..) => "Go",
                            Dialog::Replace(..) => "Replace",
                            Dialog::Unsaved => "Save",
                            _ => "OK",
                        };
                        let danger = matches!(d, Dialog::Delete(..) | Dialog::Replace(..));
                        let b = if danger { kit::danger_button(label) } else { kit::primary_button(label) };
                        if ui.add(b).clicked() {
                            ok = true;
                        }
                        if matches!(d, Dialog::Unsaved) && ui.button("Don't save").clicked() {
                            discard = true;
                        }
                    });
                });
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
            });
        if discard {
            self.editor = None;
        } else if ok {
            self.run_dialog(d, cx);
        } else if keep {
            self.dialog = Some(d);
        }
    }

    fn run_dialog(&mut self, d: Dialog, cx: &mut FilesCx) {
        match d {
            Dialog::GoTo(i, path) => self.navigate(i, path),
            Dialog::Replace(_, act) => self.apply(*act, cx),
            Dialog::Unsaved => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.close_after = true;
                }
                self.save_editor(false);
            }
            Dialog::NewFolder(i, name) | Dialog::NewFile(i, name) if check_name(&name).is_err() || !self.panes[i].ready() => {
                let why = if self.panes[i].ready() { "Type a name first" } else { "Open a folder first" };
                cx.toasts.push((why.into(), false));
            }
            Dialog::NewFolder(i, name) => {
                let full = self.panes[i].full(name.trim());
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local("Creating the folder", Self::rf(i), move || {
                        if Path::new(&full).exists() {
                            bail!("{full} already exists");
                        }
                        std::fs::create_dir_all(&full).map_err(|e| anyhow!("{full}: {e}"))?;
                        Ok(String::new())
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Creating the folder", Self::rf(i), move || async move {
                        if c.sftp.symlink_metadata(full.clone()).await.is_ok() {
                            bail!("{full} already exists");
                        }
                        c.sftp.create_dir(full.clone()).await.map_err(|e| anyhow!("Could not create {full}: {e}"))?;
                        Ok(String::new())
                    });
                }
            }
            Dialog::NewFile(i, name) => {
                let full = self.panes[i].full(name.trim());
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local("Creating the file", Self::rf(i), move || {
                        std::fs::OpenOptions::new().write(true).create_new(true).open(&full).map_err(|e| match e.kind() {
                            std::io::ErrorKind::AlreadyExists => anyhow!("{full} already exists"),
                            _ => anyhow!("{full}: {e}"),
                        })?;
                        Ok(String::new())
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Creating the file", Self::rf(i), move || async move {
                        use russh_sftp::protocol::OpenFlags;
                        use tokio::io::AsyncWriteExt;
                        if c.sftp.symlink_metadata(full.clone()).await.is_ok() {
                            bail!("{full} already exists");
                        }
                        let flags = OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE;
                        let mut f = c.sftp.open_with_flags(full.clone(), flags).await.map_err(|e| anyhow!("Could not create {full}: {e}"))?;
                        f.shutdown().await?;
                        Ok(String::new())
                    });
                }
            }
            Dialog::Delete(i, names) => {
                let fulls: Vec<String> = names.iter().filter(|n| *n != "..").map(|n| self.panes[i].full(n)).collect();
                let n = fulls.len();
                if self.panes[i].mode == Mode::Local {
                    if self.panes[i].path.is_empty() {
                        cx.toasts.push(("A drive can't be deleted".into(), false));
                        return;
                    }
                    self.spawn_local("Deleting", Self::rf(i), move || {
                        let paths: Vec<PathBuf> = fulls.into_iter().map(PathBuf::from).collect();
                        move_to_trash(&paths)?;
                        Ok(format!("Moved {n} item(s) to the {}", trash_name()))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Deleting", Self::rf(i), move || async move {
                        for f in fulls {
                            ssh::remove_tree(&c, &f).await?;
                        }
                        Ok(format!("Deleted {n} item(s)"))
                    });
                }
            }
            Dialog::Compress(i, _, archive, _) if self.panes[i].entries.iter().any(|e| e.name == archive) => {
                cx.toasts.push((format!("{archive} already exists. Choose another name."), false));
            }
            Dialog::Compress(i, names, archive, zip) => {
                let dir = self.panes[i].path.clone();
                let label = format!("Creating {archive}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        let use_tar = cfg!(windows) || !zip;
                        let local_operand = |s: &str| if s.starts_with('-') { format!("./{s}") } else { s.to_string() };
                        let mut args: Vec<String> = if use_tar {
                            let flag = if zip { "-a" } else { "-z" };
                            vec![flag.into(), "-c".into(), "-f".into(), local_operand(&archive)]
                        } else {
                            vec!["-r".into(), "-q".into(), local_operand(&archive)]
                        };
                        args.extend(names.iter().map(|n| local_operand(n)));
                        run_local(&dir, if use_tar { "tar" } else { "zip" }, &args).map_err(|e| anyhow!("Compress failed: {e}"))?;
                        Ok(format!("Created {archive}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = compress_cmd(&dir, &names, &archive, zip);
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Created {archive}"))
                    });
                }
            }
            Dialog::Chmod(i, names, mode, rec) => {
                let Some(c) = self.panes[i].conn() else { return };
                if u32::from_str_radix(&mode, 8).is_err() {
                    cx.toasts.push(("Permissions must be a number like 755".into(), false));
                    return;
                }
                let items: Vec<String> = names.iter().map(|n| ssh::shell_quote(&self.panes[i].full(n))).collect();
                let cmd = format!("chmod {}{} -- {}", if rec { "-R " } else { "" }, mode, items.join(" "));
                self.spawn_op("Changing permissions", Self::rf(i), move || async move {
                    remote_sh(&c, &cmd).await?;
                    Ok(format!("Permissions set to {mode}"))
                });
            }
        }
    }

    fn save_editor(&mut self, force: bool) {
        let Some(ed) = self.editor.as_mut() else { return };
        if ed.saving || ed.loading {
            return;
        }
        ed.saving = true;
        ed.error = None;
        ed.changed_elsewhere = false;
        let (id, text, path, known) = (ed.id, ed.text.clone(), ed.path.clone(), ed.stamp);
        let remote = ed.remote.clone();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = match remote {
                Some(c) => save_remote(&c, &path, &text, known, force).await,
                None => {
                    let data = text.clone();
                    tokio::task::spawn_blocking(move || save_local(&path, &data, known, force)).await.unwrap_or_else(|e| Err(SaveProblem::Failed(e.to_string())))
                }
            };
            let _ = tx.send(Msg::EditorSaved(id, text, r));
            ctx.request_repaint();
        });
    }

    fn editor_ui(&mut self, ctx: &egui::Context) {
        let editor_label = self.editor_label.clone();
        let asking = self.dialog.is_some();
        let Some(ed) = self.editor.as_mut() else { return };
        let mut open = true;
        let mut save = false;
        let mut overwrite = false;
        let mut open_external: Option<(usize, String)> = None;
        let dirty = ed.dirty();
        let title = format!("{}{}", if dirty { "● " } else { "" }, ed.path);
        let room = ctx.screen_rect().size() * 0.86;
        egui::Window::new(title)
            .id(egui::Id::new(("editor", self.id)))
            .open(&mut open)
            .default_size([760.0_f32.min(room.x), 520.0_f32.min(room.y)])
            .max_size(room)
            .show(ctx, |ui| {
                if ed.loading {
                    ui.spinner();
                    return;
                }
                if let Some(e) = &ed.error {
                    ui.colored_label(pal::DANGER(), e);
                }
                if ed.changed_elsewhere {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(pal::WARN(), "Someone changed this file after you opened it.");
                        if ui.button("Replace it with mine").clicked() {
                            overwrite = true;
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(dirty && !ed.saving, kit::primary_button(if ed.saving { "Saving..." } else { "Save  (Ctrl+S)" })).clicked() {
                        save = true;
                    }
                    if ui.add_enabled(dirty && !ed.saving, egui::Button::new("Revert")).clicked() {
                        ed.text = ed.original.clone();
                    }
                    ui.label(RichText::new(format!("{} lines", ed.text.lines().count())).color(pal::MUTED()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = format!("{}  Open in {}", egui_phosphor::regular::CODE, editor_label);
                        let r = ui.add_enabled(!dirty, egui::Button::new(label));
                        let r = if dirty { r.on_disabled_hover_text("Save or revert your changes first") } else { r.on_hover_text("Continue in your editor; every save goes back to the server") };
                        if r.clicked() {
                            open_external = Some((ed.pane, ed.path.clone()));
                        }
                    });
                });
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut ed.text).code_editor().desired_width(f32::INFINITY).desired_rows(20));
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::S)) {
                    save = dirty;
                }
            });
        let locked = ed.error.is_some() && ed.original.is_empty() && ed.text.is_empty();
        if (save && !locked) || overwrite {
            self.save_editor(overwrite);
        }
        if let Some((pane, path)) = open_external {
            self.acts.push(Act::OpenExternal(pane, path));
            self.editor = None;
        } else if !open && !asking {
            if dirty {
                self.dialog = Some(Dialog::Unsaved);
            } else {
                self.editor = None;
            }
        }
    }

    fn apply(&mut self, a: Act, cx: &mut FilesCx) {
        match a {
            Act::Navigate(i, p) => self.navigate(i, p),
            Act::Refresh(i) => {
                let p = self.panes[i].path.clone();
                self.load(i, p);
            }
            Act::Reconnect(i) => {
                let Some(h) = self.panes[i].remote.as_ref().map(|r| r.host.clone()) else { return };
                self.start_path = Some(self.panes[i].path.clone());
                self.connect(i, h, cx.vault, cx.events);
            }
            Act::Back(i) => {
                if let Some(p) = self.panes[i].back.pop() {
                    let cur = self.panes[i].path.clone();
                    self.panes[i].fwd.push(cur);
                    self.load(i, p);
                }
            }
            Act::Fwd(i) => {
                if let Some(p) = self.panes[i].fwd.pop() {
                    let cur = self.panes[i].path.clone();
                    self.panes[i].back.push(cur);
                    self.load(i, p);
                }
            }
            Act::Open(i, name) => {
                if name == ".." {
                    if let Some(p) = self.panes[i].parent() {
                        self.navigate(i, p);
                    }
                    return;
                }
                let Some(e) = self.panes[i].entries.iter().find(|e| e.name == name).cloned() else { return };
                let full = self.panes[i].full(&name);
                if e.is_dir || (e.is_link && self.panes[i].mode == Mode::Remote) {
                    self.navigate(i, full);
                } else if self.panes[i].mode == Mode::Local {
                    open_with_system(&full);
                } else if looks_textual(&name) && e.size < 3_000_000 {
                    self.apply(Act::Edit(i, name), cx);
                } else if runs_code(&name) {
                    cx.toasts.push((format!("{name} is a program, so Burrow won't run it straight from the server. Download it first if you trust it."), false));
                } else if let Some(c) = self.panes[i].conn() {
                    let local_name = match ssh::safe_local_name(&name) {
                        Ok(n) => n.to_string(),
                        Err(e) => {
                            cx.toasts.push((e.to_string(), false));
                            return;
                        }
                    };
                    let dir = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                    let _ = std::fs::create_dir_all(&dir);
                    let local = dir.join(local_name);
                    let tx = self.tx.clone();
                    let ctx = self.ctx.clone();
                    cx.toasts.push((format!("Opening {name}…"), true));
                    self.rt.spawn(async move {
                        let prog = Progress::default();
                        match crate::transfer::download_file(&c, &full, &local, &prog).await {
                            Ok(_) => {
                                let _ = tx.send(Msg::OpenLocal(local.to_string_lossy().to_string()));
                            }
                            Err(e) => {
                                let _ = tx.send(Msg::Done { msg: e.to_string(), ok: false, refresh: [false; 2] });
                            }
                        }
                        ctx.request_repaint();
                    });
                }
            }
            Act::OpenExternal(i, full) => {
                if self.panes[i].mode == Mode::Local {
                    if let Err(e) = crate::remote_edit::launch(&cx.vault.settings.external_editor, std::path::Path::new(&full)) {
                        cx.toasts.push((e.to_string(), false));
                    }
                    return;
                }
                let Some(c) = self.panes[i].conn() else { return };
                let name = crate::remote_edit::file_name(&full);
                let local = match crate::remote_edit::temp_path(&name) {
                    Ok(p) => p,
                    Err(e) => {
                        cx.toasts.push((e.to_string(), false));
                        return;
                    }
                };
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                cx.toasts.push((format!("Opening {name}…"), true));
                self.rt.spawn(async move {
                    let prog = Progress::default();
                    match crate::transfer::download_file(&c, &full, &local, &prog).await {
                        Ok(_) => {
                            let stamp = c.sftp.metadata(full.clone()).await.ok().and_then(|m| m.mtime);
                            let _ = tx.send(Msg::ExternalReady(i, full, local, c, stamp));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Done { msg: format!("Could not open {name}: {e}"), ok: false, refresh: [false; 2] });
                        }
                    }
                    ctx.request_repaint();
                });
            }
            Act::Edit(i, name) => {
                if let Some(ed) = self.editor.as_ref().filter(|e| e.dirty() || e.saving) {
                    cx.toasts.push((format!("Save or close {} first", ed.path), false));
                    return;
                }
                let full = self.panes[i].full(&name);
                if self.panes[i].entries.iter().any(|e| e.name == name && e.size > EDIT_LIMIT) {
                    cx.toasts.push((format!("{name} is too big to edit here. Use \"Open in {}\".", self.editor_label), false));
                    return;
                }
                let remote = self.panes[i].conn().filter(|_| self.panes[i].mode == Mode::Remote);
                let id = next_round();
                self.editor = Some(Editor {
                    id,
                    pane: i,
                    remote: remote.clone(),
                    path: full.clone(),
                    text: String::new(),
                    original: String::new(),
                    loading: true,
                    saving: false,
                    close_after: false,
                    changed_elsewhere: false,
                    stamp: None,
                    error: None,
                });
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                self.rt.spawn(async move {
                    let (stamp, r) = match remote {
                        Some(c) => {
                            let stamp = c.sftp.metadata(full.clone()).await.ok().and_then(|m| m.mtime);
                            (stamp, c.sftp.read(full.clone()).await.map_err(|e| anyhow!("Could not read {full}: {e}")))
                        }
                        None => (local_stamp(&full), tokio::fs::read(&full).await.map_err(|e| anyhow!("Could not read {full}: {e}"))),
                    };
                    let r = r.and_then(|b| String::from_utf8(b).map_err(|_| anyhow!("This file is not plain text")));
                    let _ = tx.send(Msg::EditorLoaded(id, stamp, r));
                    ctx.request_repaint();
                });
            }
            Act::Transfer { from, names, to, dest, sure } => {
                let clash = if sure { vec![] } else { self.clashes(to, &dest, &names) };
                if clash.is_empty() {
                    self.transfer(from, names, to, dest);
                } else {
                    self.dialog = Some(Dialog::Replace(clash, Box::new(Act::Transfer { from, names, to, dest, sure: true })));
                }
            }
            Act::Put { paths, to, dest, sure } => self.put(paths, to, dest, sure),
            Act::Move { pane, names, dest } => {
                let remote = self.panes[pane].mode == Mode::Remote;
                let srcs: Vec<(String, String)> = names
                    .iter()
                    .filter(|n| *n != "..")
                    .map(|n| {
                        let to = if remote { ssh::join_remote(&dest, n) } else { PathBuf::from(&dest).join(n).to_string_lossy().to_string() };
                        (self.panes[pane].full(n), to)
                    })
                    .collect();
                if !remote {
                    self.spawn_local("Moving", Self::rf(pane), move || {
                        let n = srcs.len();
                        for (a, b) in srcs {
                            rename_local(&a, &b)?;
                        }
                        Ok(format!("Moved {n} item(s)"))
                    });
                } else if let Some(c) = self.panes[pane].conn() {
                    self.spawn_op("Moving", Self::rf(pane), move || async move {
                        let n = srcs.len();
                        for (a, b) in srcs {
                            c.sftp.rename(a.clone(), b).await.map_err(|e| anyhow!("Could not move {a}: {e}"))?;
                        }
                        Ok(format!("Moved {n} item(s)"))
                    });
                }
            }
            Act::Rename(i, old, new) => {
                let new = new.trim().to_string();
                let a = self.panes[i].full(&old);
                let b = self.panes[i].full(&new);
                if self.panes[i].mode == Mode::Local {
                    if let Err(e) = rename_local(&a, &b) {
                        cx.toasts.push((e.to_string(), false));
                    }
                    self.acts.push(Act::Refresh(i));
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Renaming", Self::rf(i), move || async move {
                        if c.sftp.symlink_metadata(b.clone()).await.is_ok() {
                            bail!("{new} already exists");
                        }
                        c.sftp.rename(a, b).await.map_err(|e| anyhow!("Rename failed: {e}"))?;
                        Ok(format!("Renamed to {new}"))
                    });
                }
            }
            Act::Duplicate(i, name) => {
                let taken = self.panes[i].entries.iter().map(|e| e.name.clone()).collect();
                let new = free_name(&taken, &name);
                let a = self.panes[i].full(&name);
                let b = self.panes[i].full(&new);
                let label = format!("Copying {name}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        copy_local_recursive(Path::new(&a), Path::new(&b), &Progress::default())?;
                        Ok(format!("Created {new}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = format!("cp -a -- {} {}", ssh::shell_quote(&a), ssh::shell_quote(&b));
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Created {new}"))
                    });
                }
            }
            Act::Extract(i, name) => {
                let dir = self.panes[i].path.clone();
                let label = format!("Extracting {name}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        let operand = if name.starts_with('-') { format!("./{name}") } else { name.clone() };
                        run_local(&dir, "tar", &["-xf".into(), operand]).map_err(|e| anyhow!("Extract failed: {e}"))?;
                        Ok(format!("Extracted {name}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = format!("cd {} && {}", ssh::shell_quote(&dir), extract_cmd(&name));
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Extracted {name}"))
                    });
                }
            }
            Act::TerminalHere(i) => {
                if let Some(rs) = &self.panes[i].remote {
                    *cx.open_terminal = Some((rs.host.clone(), self.panes[i].path.clone()));
                }
            }
            Act::PickHost(i, h) => self.connect(i, h, cx.vault, cx.events),
            Act::SetLocal(i) => {
                let mut p = Pane::new(Mode::Local);
                p.show_hidden = self.panes[i].show_hidden;
                self.panes[i] = p;
                let path = self.panes[i].path.clone();
                self.load(i, path);
            }
            Act::SetPicker(i) => self.panes[i] = Pane::new(Mode::Picker),
            Act::Upload(i, folder) => {
                let picked: Vec<PathBuf> = if folder {
                    rfd::FileDialog::new().pick_folder().into_iter().collect()
                } else {
                    rfd::FileDialog::new().pick_files().unwrap_or_default()
                };
                if !picked.is_empty() {
                    let dest = self.panes[i].path.clone();
                    self.put(picked, i, dest, false);
                }
            }
            Act::DownloadTo(i, names) => {
                if let (Some(dir), Some(c)) = (rfd::FileDialog::new().pick_folder(), self.panes[i].conn()) {
                    let srcs: Vec<String> = names.iter().map(|n| self.panes[i].full(n)).collect();
                    self.download_job(c, srcs, dir, None);
                }
            }
            Act::CopyPath(i, names) => {
                let s: Vec<String> = names.iter().map(|n| self.panes[i].full(n)).collect();
                self.ctx.copy_text(s.join("\n"));
                cx.toasts.push(("Path copied".into(), true));
            }
            Act::DragOut(i, names) => self.drag_out(i, names, cx),
            Act::Dialog(d) => self.dialog = Some(d),
        }
    }

    fn download_job(&mut self, c: Arc<SftpConn>, srcs: Vec<String>, dir: PathBuf, refresh_pane: Option<usize>) {
        let label = if srcs.len() == 1 { srcs[0].rsplit('/').next().unwrap_or("").to_string() } else { format!("{} items", srcs.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        let retry = Retry::Download { conn: c.clone(), srcs: srcs.clone(), dir: dir.clone(), refresh: refresh_pane };
        self.transfers.push(Transfer { label: format!("{label} → {}", dir.display()), prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: Some(retry) });
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn(async move {
            let r: Result<()> = async {
                let mut items = vec![];
                for s in &srcs {
                    let name = s.trim_end_matches('/').rsplit('/').next().unwrap_or("download");
                    items.push((s.clone(), dir.join(ssh::safe_local_name(name)?)));
                }
                crate::transfer::download_many(&c, items, &prog).await
            }
            .await;
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let mut refresh = [false; 2];
            if let Some(p) = refresh_pane {
                refresh[p] = true;
            }
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh });
            ctx.request_repaint();
        });
    }

    fn transfer(&mut self, from: usize, names: Vec<String>, to: usize, dest: String) {
        let srcs: Vec<String> = names.iter().filter(|n| *n != "..").map(|n| self.panes[from].full(n)).collect();
        if srcs.is_empty() {
            return;
        }
        match (&self.panes[from].mode, &self.panes[to].mode) {
            (Mode::Local, _) => {
                let paths = srcs.into_iter().map(PathBuf::from).collect();
                self.start_transfer_paths(paths, to, dest);
            }
            (Mode::Remote, Mode::Local) => {
                if let Some(c) = self.panes[from].conn() {
                    self.download_job(c, srcs, PathBuf::from(dest), Some(to));
                }
            }
            (Mode::Remote, Mode::Remote) => {
                let (Some(a), Some(b)) = (self.panes[from].conn(), self.panes[to].conn()) else { return };
                let same = Arc::ptr_eq(&a, &b) || self.panes[from].remote.as_ref().map(|r| &r.host.id) == self.panes[to].remote.as_ref().map(|r| &r.host.id);
                if same {
                    let items: Vec<String> = srcs.iter().map(|s| ssh::shell_quote(s)).collect();
                    let cmd = format!("cp -a -- {} {}", items.join(" "), ssh::shell_quote(&dest));
                    self.spawn_op("Copying", Self::rf(to), move || async move {
                        remote_sh(&a, &cmd).await?;
                        Ok("Copied".into())
                    });
                } else {
                    let label = format!("{} item(s) → {}", srcs.len(), self.panes[to].title());
                    let prog = Arc::new(Progress::default());
                    let state = Arc::new(Mutex::new(None));
                    self.transfers.push(Transfer { label, prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: None });
                    let tx = self.tx.clone();
                    let ctx = self.ctx.clone();
                    self.rt.spawn(async move {
                        let tmp = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                        let r: Result<()> = async {
                            std::fs::create_dir_all(&tmp)?;
                            for s in &srcs {
                                let name = s.trim_end_matches('/').rsplit('/').next().unwrap_or("item").to_string();
                                let local = tmp.join(ssh::safe_local_name(&name)?);
                                crate::transfer::download(&a, s, &local, &prog).await?;
                                crate::transfer::upload(&b, &local, &ssh::join_remote(&dest, &name), &prog).await?;
                            }
                            Ok(())
                        }
                        .await;
                        let _ = std::fs::remove_dir_all(&tmp);
                        *state.lock() = Some(r.map_err(|e| e.to_string()));
                        let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
                        ctx.request_repaint();
                    });
                }
            }
            _ => {}
        }
    }

    fn drag_out(&mut self, i: usize, names: Vec<String>, cx: &mut FilesCx) {
        let names: Vec<String> = names.into_iter().filter(|n| n != "..").collect();
        if names.is_empty() {
            return;
        }
        match self.panes[i].mode {
            Mode::Local => {
                self.drag_out_request = Some(names.iter().map(|n| PathBuf::from(self.panes[i].full(n))).collect());
            }
            Mode::Remote => {
                let Some(c) = self.panes[i].conn() else { return };
                let picked: Vec<&Entry> = self.panes[i].entries.iter().filter(|e| names.contains(&e.name)).collect();
                let total: u64 = picked.iter().map(|e| e.size).sum();
                if total > 20_000_000 || picked.iter().any(|e| e.is_dir || e.is_link) {
                    let Some(dir) = dirs::download_dir() else {
                        cx.toasts.push(("Use Download to… for folders and large files.".into(), false));
                        return;
                    };
                    let srcs = names.iter().map(|n| self.panes[i].full(n)).collect();
                    self.download_job(c, srcs, dir.clone(), None);
                    cx.toasts.push((format!("Folders and large files download in the background to {}", dir.display()), true));
                    return;
                }
                let tmp = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                let _ = std::fs::create_dir_all(&tmp);
                if let Some(bad) = names.iter().find(|n| ssh::safe_local_name(n).is_err()) {
                    cx.toasts.push((format!("Refusing unsafe file name from server: {bad:?}"), false));
                    return;
                }
                let srcs: Vec<(String, PathBuf)> = names.iter().map(|n| (self.panes[i].full(n), tmp.join(n))).collect();
                cx.toasts.push(("Preparing the files. Keep holding the mouse button, or let go to save them to Downloads.".into(), true));
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                self.rt.spawn(async move {
                    let r: Result<Vec<PathBuf>> = async {
                        let prog = Progress::default();
                        let mut out = vec![];
                        for (s, l) in &srcs {
                            tokio::time::timeout(Duration::from_secs(60), crate::transfer::download(&c, s, l, &prog)).await.map_err(|_| anyhow!("Download took too long"))??;
                            out.push(l.clone());
                        }
                        Ok(out)
                    }
                    .await;
                    let _ = tx.send(Msg::DragReady(r));
                    ctx.request_repaint();
                });
            }
            Mode::Picker => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry { name: name.into(), is_dir, is_link: false, size, modified: String::new(), perms: String::new() }
    }

    #[test]
    fn lists_are_sorted_once_and_hide_dotfiles() {
        let mut p = Pane::new(Mode::Local);
        p.set_entries(vec![entry("b.txt", false, 1), entry(".env", false, 2), entry("A.txt", false, 3), entry("src", true, 0)]);
        let names = |v: &[Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let first = p.visible();
        assert_eq!(names(&first), ["src", "A.txt", "b.txt"]);
        assert!(Arc::ptr_eq(&first, &p.visible()));
        assert_eq!(p.hidden_count(), 1);
        p.show_hidden = true;
        assert_eq!(names(&p.visible()), ["src", ".env", "A.txt", "b.txt"]);
        p.filter = "TXT".into();
        assert_eq!(names(&p.visible()), ["A.txt", "b.txt"]);
        let rows = p.visible();
        p.pick(&rows, 0, false);
        p.pick(&rows, 1, true);
        assert_eq!(p.selected.len(), 2);
        p.pick(&rows, 1, false);
        assert_eq!(p.selected.len(), 1);
    }

    #[test]
    fn local_changes_never_replace_silently() {
        let dir = std::env::temp_dir().join(format!("burrow-files-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |n: &str| dir.join(n).to_string_lossy().to_string();
        std::fs::write(at("a"), "a").unwrap();
        std::fs::write(at("b"), "b").unwrap();
        assert!(rename_local(&at("a"), &at("b")).is_err());
        assert_eq!(std::fs::read_to_string(at("b")).unwrap(), "b");
        rename_local(&at("a"), &at("c")).unwrap();
        assert!(matches!(save_local(&at("b"), "new", Some(1), false), Err(SaveProblem::Changed)));
        assert!(save_local(&at("b"), "new", Some(1), true).is_ok());
        assert!(copy_into(std::slice::from_ref(&dir), &dir, &Progress::default()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        let taken: HashSet<String> = ["a copy.txt".to_string()].into();
        assert_eq!(free_name(&taken, "a.txt"), "a copy 2.txt");
        assert_eq!(free_name(&taken, ".env"), ".env copy");
        assert!(check_name("  ").is_err() && check_name("..").is_err());
        assert_eq!(fit_crumbs(&[50.0, 50.0, 50.0], 110.0), 1);
        assert_eq!(fit_crumbs(&[50.0, 500.0], 110.0), 1);
    }

    #[test]
    fn drives_and_loose_names_are_never_deleted() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        assert!(check_trash(&[PathBuf::from(root)]).is_err());
        assert!(check_trash(&[PathBuf::from("loose.txt")]).is_err());
        assert!(check_trash(&[]).is_err());
        assert!(check_trash(&[std::env::temp_dir().join("some-file.txt")]).is_ok());
    }

    #[test]
    #[ignore = "puts a folder in the real Recycle Bin"]
    fn deleted_files_go_to_the_trash() {
        let dir = std::env::temp_dir().join(format!("burrow-trash-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        move_to_trash(std::slice::from_ref(&dir)).unwrap();
        assert!(!dir.exists());
    }
}
