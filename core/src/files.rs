use crate::ssh::{self, Progress, SftpConn};
use std::collections::HashSet;
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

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

pub fn next_round() -> u64 {
    static ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    ROUND.fetch_add(1, Ordering::Relaxed)
}

pub fn file_manager() -> &'static str {
    if cfg!(windows) {
        "Explorer"
    } else if cfg!(target_os = "macos") {
        "Finder"
    } else {
        "the file manager"
    }
}

pub fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

pub fn check_trash(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        bail!("Nothing to delete");
    }
    match paths.iter().find(|p| !p.is_absolute() || p.parent().is_none() || p.file_name().is_none()) {
        Some(p) => bail!("{} can't be deleted", p.display()),
        None => Ok(()),
    }
}

#[cfg(windows)]
pub fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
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
pub fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    check_trash(paths)?;
    let bin = dirs::home_dir().ok_or_else(|| anyhow!("No home folder"))?.join(".Trash");
    for p in paths {
        let name = p.file_name().ok_or_else(|| anyhow!("{} can't be deleted", p.display()))?.to_string_lossy().to_string();
        let mut to = bin.join(&name);
        if to.symlink_metadata().is_ok() {
            to = bin.join(format!("{name} {}", crate::clock::text("%H.%M.%S%.3f")));
        }
        std::fs::rename(p, &to).map_err(|e| anyhow!("Could not move {name} to the Trash: {e}"))?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    check_trash(paths)?;
    let out = std::process::Command::new("gio").arg("trash").arg("--").args(paths).output().map_err(|_| anyhow!("Could not use the Trash: the gio command is missing. Nothing was deleted."))?;
    if !out.status.success() {
        bail!("Could not move to the Trash: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn rename_local(from: &str, to: &str) -> Result<()> {
    if Path::new(to).symlink_metadata().is_ok() && from.to_lowercase() != to.to_lowercase() {
        bail!("{to} already exists");
    }
    std::fs::rename(from, to).map_err(|e| anyhow!("{from}: {e}"))
}

pub fn free_name(taken: &HashSet<String>, name: &str) -> String {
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

pub fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." {
        bail!("Type a name first");
    }
    Ok(n.to_string())
}

pub fn list_local(path: &str) -> Result<Vec<Entry>> {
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
                    .map(|t| crate::clock::minute_of(t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)))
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

pub fn copy_local_recursive(src: &Path, dst: &Path, prog: &Progress) -> Result<()> {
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

pub fn copy_into(paths: &[PathBuf], dest: &Path, prog: &Progress) -> Result<()> {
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

pub fn keep_in_downloads(paths: &[PathBuf]) -> Result<PathBuf> {
    let dir = crate::platform::current().map(|p| p.files_dir()).or_else(dirs::download_dir).or_else(dirs::home_dir).ok_or_else(|| anyhow!("No Downloads folder"))?;
    for p in paths {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let to = std::iter::once(name.clone()).chain((1..).map(|n| format!("{n} {name}"))).map(|n| dir.join(n)).find(|t| !t.exists()).unwrap_or_else(|| dir.join(&name));
        std::fs::copy(p, &to).map_err(|e| anyhow!("Could not save {name}: {e}"))?;
    }
    Ok(dir)
}

pub fn local_size(p: &Path) -> u64 {
    if p.is_dir() {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| local_size(&e.path())).sum()).unwrap_or(0)
    } else {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }
}

pub fn run_local(dir: &str, prog: &str, args: &[String]) -> Result<String> {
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

pub fn runs_code(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        ".exe", ".com", ".scr", ".msi", ".msix", ".appx", ".jar", ".lnk", ".pif", ".cpl", ".dll", ".app", ".pkg", ".dmg", ".appimage", ".deb", ".rpm", ".bat", ".cmd", ".ps1", ".psm1", ".vbs", ".vbe", ".js", ".jse", ".wsf",
        ".wsh", ".hta", ".msc", ".reg", ".scf", ".url", ".chm", ".application", ".appref-ms", ".settingcontent-ms", ".command", ".sh", ".desktop",
    ]
    .iter()
    .any(|e| n.ends_with(e))
}

pub fn open_with_system(path: &str) {
    if let Some(p) = crate::platform::current() {
        return p.open_link(path);
    }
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
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

pub async fn remote_sh(conn: &SftpConn, cmd: &str) -> Result<String> {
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

fn archive_base(name: &str) -> &str {
    let low = name.to_lowercase();
    let ends = [".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz", ".tar", ".zip", ".7z", ".rar"];
    let cut = ends.iter().find(|e| low.ends_with(*e)).map_or(0, |e| e.len());
    name.get(..name.len() - cut).filter(|b| !b.is_empty()).unwrap_or("unpacked")
}

pub fn extract_local(dir: &str, name: &str) -> Result<String> {
    let base = archive_base(name);
    let folder = std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base}-{n}"))).find(|f| Path::new(dir).join(f).symlink_metadata().is_err()).unwrap_or_default();
    let full = Path::new(dir).join(&folder);
    std::fs::create_dir(&full)?;
    if let Err(e) = run_local(&full.to_string_lossy(), "tar", &["-xf".into(), format!("../{name}")]) {
        let _ = std::fs::remove_dir_all(&full);
        bail!("Extract failed: {e}");
    }
    Ok(folder)
}

pub fn extract_into_cmd(dir: &str, name: &str) -> String {
    let dir = ssh::shell_quote(dir);
    if name.to_lowercase().ends_with(".gz") && !name.to_lowercase().ends_with(".tar.gz") {
        return format!("cd -- {dir} && {}", extract_cmd(name));
    }
    format!(
        "cd -- {dir} || exit 1; b={}; d=$b; n=2; while [ -e \"$d\" ] || [ -L \"$d\" ]; do d=$b-$n; n=$((n+1)); done; mkdir -- \"$d\" || exit 1; \
         ( cd -- \"$d\" && {} ) >/dev/null; r=$?; if [ $r != 0 ]; then rm -rf -- \"$d\"; exit $r; fi; printf '%s\\n' \"$d\"",
        ssh::operand(archive_base(name)),
        extract_cmd(&format!("../{name}"))
    )
}

pub fn replace_file(path: &str, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let Ok(real) = std::fs::canonicalize(path) else { return std::fs::write(path, data) };
    let name = real.file_name().unwrap_or_default().to_string_lossy().to_string();
    let staged = real.with_file_name(format!(".{name}.burrow-{}", crate::model::new_id()));
    if let Err(e) = std::fs::copy(&real, &staged) {
        let _ = std::fs::remove_file(&staged);
        let full = matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded);
        return if full { Err(e) } else { std::fs::write(&real, data) };
    }
    let made = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(&staged)?;
        f.write_all(data)?;
        f.sync_all()
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    if same_owner(&real, &staged) && swap_file(&staged, &real).is_ok() {
        return Ok(());
    }
    std::fs::write(&real, data).map_err(|e| std::io::Error::new(e.kind(), format!("{e}. The new text is in {}", staged.display())))?;
    std::fs::remove_file(&staged)
}

#[cfg(unix)]
fn same_owner(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if (a.uid(), a.gid()) == (b.uid(), b.gid()))
}

#[cfg(not(unix))]
fn same_owner(_: &Path, _: &Path) -> bool {
    true
}

#[cfg(windows)]
fn swap_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::ReplaceFileW(to.as_ptr(), from.as_ptr(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null()) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn swap_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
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

pub fn swap_ext(name: &str, ext: &str) -> String {
    let base = name.trim_end_matches(".tar.gz").trim_end_matches(".zip");
    format!("{base}{ext}")
}

pub fn perm_to_octal(p: &str) -> String {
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



pub fn local_stamp(path: &str) -> Option<u32> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as u32)
}

pub fn save_local(path: &str, text: &str, original: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    let changed = || std::fs::read(path).map_or_else(|_| conflict(known, local_stamp(path)), |now| now != original.as_bytes());
    if !force && changed() {
        return Err(SaveProblem::Changed);
    }
    replace_file(path, text.as_bytes()).map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(local_stamp(path))
}

pub async fn save_remote(c: &SftpConn, path: &str, text: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    let stamp = || async { c.sftp.metadata(path.to_string()).await.ok().and_then(|m| m.mtime) };
    if !force && conflict(known, stamp().await) {
        return Err(SaveProblem::Changed);
    }
    ssh::write_remote(c, path, text.as_bytes()).await.map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(stamp().await)
}

pub enum SaveProblem {
    Changed,
    Failed(String),
}

pub fn conflict(known: Option<u32>, now: Option<u32>) -> bool {
    matches!((known, now), (Some(k), Some(n)) if k != n)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn unpacking_never_replaces_files() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("config.php", "packed");
        assert_eq!(run(&dir, "tar -czf site.tar.gz config.php").code, 0);
        dir.write("config.php", "mine");
        for folder in ["site", "site-2"] {
            let r = run(&dir, &extract_into_cmd(".", "site.tar.gz"));
            assert_eq!(r.code, 0, "{}", r.err);
            assert_eq!(dir.read("config.php"), "mine");
            assert_eq!(dir.read(&format!("{folder}/config.php")), "packed");
            assert_eq!(r.out.trim(), folder);
        }
        assert_eq!(extract_local(&dir.0.to_string_lossy(), "site.tar.gz").unwrap(), "site-3");
        assert_eq!(dir.read("config.php"), "mine");
        assert_eq!(dir.read("site-3/config.php"), "packed");
    }

    #[test]
    fn a_broken_archive_leaves_no_empty_folder() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("site.tar.gz", "not an archive");
        assert_ne!(run(&dir, &extract_into_cmd(".", "site.tar.gz")).code, 0);
        assert!(extract_local(&dir.0.to_string_lossy(), "site.tar.gz").is_err());
        assert!(!dir.has("site"));
    }

    #[test]
    fn a_failed_local_save_keeps_the_old_file() {
        let dir = crate::test_shell::Folder::new();
        dir.write("a.txt", "old");
        let at = dir.0.join("a.txt").to_string_lossy().to_string();
        assert!(save_local(&at, "new", "old", None, false).is_ok());
        assert_eq!(dir.read("a.txt"), "new");
        let left = std::fs::read_dir(&dir.0).unwrap().count();
        assert_eq!(left, 2);
    }
}
