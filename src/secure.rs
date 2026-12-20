use anyhow::{bail, Result};
use base64::Engine;

const FORMAT: &str = "burrow-dpapi-v1";

pub fn by_system(json: &str) -> Result<String> {
    #[cfg(windows)]
    {
        let data = dpapi(json.as_bytes(), true)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(data);
        Ok(serde_json::json!({"format": FORMAT, "data": b64}).to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = json;
        bail!("not used on this system")
    }
}

fn seal_as(json: &str, vault: bool) -> Result<String> {
    if crate::vault_key::in_use() {
        crate::vault_key::seal(json, vault)
    } else {
        by_system(json)
    }
}

pub fn seal(json: &str) -> Result<String> {
    seal_as(json, false)
}

pub fn seal_vault(json: &str) -> Result<String> {
    seal_as(json, true)
}

pub fn open(text: &str) -> Result<String> {
    if crate::vault_key::is_sealed(text) {
        return crate::vault_key::open(text);
    }
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') || !trimmed.contains(FORMAT) {
        return Ok(text.to_string());
    }
    let v: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return Ok(text.to_string()),
    };
    if v["format"].as_str() != Some(FORMAT) {
        return Ok(text.to_string());
    }
    let data = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or(""))?;
    #[cfg(windows)]
    {
        Ok(String::from_utf8(dpapi(&data, false)?)?)
    }
    #[cfg(not(windows))]
    {
        let _ = data;
        bail!("this vault was encrypted with Windows DPAPI and can only be opened by the same Windows user")
    }
}

/// Owner-only permissions on Unix; no-op elsewhere.
pub fn restrict_permissions(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub fn restrict_dir(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub fn private_options() -> std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut o = std::fs::OpenOptions::new();
        o.mode(0o600);
        o
    }
    #[cfg(not(unix))]
    std::fs::OpenOptions::new()
}

pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = private_options().write(true).create(true).truncate(true).open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    restrict_permissions(path);
    Ok(())
}

pub fn write_private_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), crate::model::new_id()));
    if let Err(e) = write_private(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let mut res = std::fs::rename(&tmp, path);
    for _ in 0..4 {
        if res.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        res = std::fs::rename(&tmp, path);
    }
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(windows)]
fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: input points at `data` for the duration of the call; on success the
    // OS allocates `out`, which we copy and then release with LocalFree.
    let ok = unsafe {
        if encrypt {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    if ok == 0 {
        bail!("Windows could not {} the vault (DPAPI error {})", if encrypt { "encrypt" } else { "decrypt" }, std::io::Error::last_os_error());
    }
    // SAFETY: on success out.pbData points at out.cbData bytes owned by us.
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trip() {
        let json = r#"{"hosts":[{"password":"secret"}]}"#;
        let sealed = super::seal(json).unwrap();
        if cfg!(windows) {
            assert!(!sealed.contains("secret"));
        }
        assert_eq!(super::open(&sealed).unwrap(), json);
        // plain vaults from older versions still open
        assert_eq!(super::open(json).unwrap(), json);
    }
}
