use super::*;

pub(super) fn next_round() -> u64 {
    static ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    ROUND.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn file_manager() -> &'static str {
    if cfg!(windows) {
        "Explorer"
    } else if cfg!(target_os = "macos") {
        "Finder"
    } else {
        "the file manager"
    }
}

pub(super) fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

pub(super) fn check_trash(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        bail!("Nothing to delete");
    }
    match paths.iter().find(|p| !p.is_absolute() || p.parent().is_none() || p.file_name().is_none()) {
        Some(p) => bail!("{} can't be deleted", p.display()),
        None => Ok(()),
    }
}

#[cfg(windows)]
pub(super) fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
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
pub(super) fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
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
pub(super) fn move_to_trash(paths: &[PathBuf]) -> Result<()> {
    check_trash(paths)?;
    let out = std::process::Command::new("gio").arg("trash").arg("--").args(paths).output().map_err(|_| anyhow!("Could not use the Trash: the gio command is missing. Nothing was deleted."))?;
    if !out.status.success() {
        bail!("Could not move to the Trash: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub(super) fn rename_local(from: &str, to: &str) -> Result<()> {
    if Path::new(to).symlink_metadata().is_ok() && from.to_lowercase() != to.to_lowercase() {
        bail!("{to} already exists");
    }
    std::fs::rename(from, to).map_err(|e| anyhow!("{from}: {e}"))
}

pub(super) fn free_name(taken: &HashSet<String>, name: &str) -> String {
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

pub(super) fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." {
        bail!("Type a name first");
    }
    Ok(n.to_string())
}

pub(super) fn list_local(path: &str) -> Result<Vec<Entry>> {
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

pub(super) fn copy_local_recursive(src: &Path, dst: &Path, prog: &Progress) -> Result<()> {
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

pub(super) fn copy_into(paths: &[PathBuf], dest: &Path, prog: &Progress) -> Result<()> {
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

pub(super) fn keep_in_downloads(paths: &[PathBuf]) -> Result<PathBuf> {
    let dir = dirs::download_dir().or_else(dirs::home_dir).ok_or_else(|| anyhow!("No Downloads folder"))?;
    for p in paths {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let to = std::iter::once(name.clone()).chain((1..).map(|n| format!("{n} {name}"))).map(|n| dir.join(n)).find(|t| !t.exists()).unwrap_or_else(|| dir.join(&name));
        std::fs::copy(p, &to).map_err(|e| anyhow!("Could not save {name}: {e}"))?;
    }
    Ok(dir)
}

pub(super) fn local_size(p: &Path) -> u64 {
    if p.is_dir() {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| local_size(&e.path())).sum()).unwrap_or(0)
    } else {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }
}

pub(super) fn run_local(dir: &str, prog: &str, args: &[String]) -> Result<String> {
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

pub(super) fn runs_code(name: &str) -> bool {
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

pub(super) async fn remote_sh(conn: &SftpConn, cmd: &str) -> Result<String> {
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

pub(super) fn swap_ext(name: &str, ext: &str) -> String {
    let base = name.trim_end_matches(".tar.gz").trim_end_matches(".zip");
    format!("{base}{ext}")
}

pub(super) fn perm_to_octal(p: &str) -> String {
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
