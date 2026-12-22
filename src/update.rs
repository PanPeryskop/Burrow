use parking_lot::Mutex;
use std::sync::Arc;

pub const REPO: &str = "PanPeryskop/burrow";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available { version: String, page: String, asset: Option<String>, checksum: Option<String>, signature: Option<String> },
    Downloading { version: String, percent: u8 },
    Ready { version: String, setup: std::path::PathBuf, sha256: String },
    Installing,
    Error(String),
}

#[derive(Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
}

impl Default for Updater {
    fn default() -> Self {
        Updater { state: Arc::new(Mutex::new(State::Idle)) }
    }
}

pub fn newer(remote: &str, local: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> { s.trim().trim_start_matches('v').split('-').next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (r, l) = (parse(remote), parse(local));
    for i in 0..r.len().max(l.len()) {
        let (a, b) = (r.get(i).copied().unwrap_or(0), l.get(i).copied().unwrap_or(0));
        if a != b {
            return a > b;
        }
    }
    false
}

fn asset_suffix() -> &'static str {
    if cfg!(windows) {
        "setup.exe"
    } else if cfg!(target_os = "macos") {
        ".dmg"
    } else {
        ".AppImage"
    }
}

fn from_scoop(exe: &std::path::Path) -> bool {
    let parts: Vec<String> = exe.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
    parts.windows(2).any(|w| w == ["apps", "burrow"]) && cfg!(windows)
}

fn matches_arch(url: &str) -> bool {
    let name = url.rsplit('/').next().unwrap_or(url).to_lowercase();
    let arm = name.contains("arm64") || name.contains("aarch64");
    if !cfg!(windows) && !arm && !name.contains("x64") && !name.contains("x86_64") && !name.contains("amd64") {
        return true;
    }
    arm == (std::env::consts::ARCH == "aarch64")
}

fn names_asset(sums: &str, url: &str, version: &str) -> bool {
    let file = url.rsplit('/').next().unwrap_or("");
    let named = sums.split_whitespace().nth(1).map(|n| n.trim_start_matches('*'));
    named == Some(file) && file.contains(&format!("_{version}_"))
}

fn parse_checksum(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?.to_ascii_lowercase();
    (token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit())).then_some(token)
}

const UPDATE_KEY: &str = include_str!("../assets/update-key.pub");
const SIGNING_ENV: &str = "BURROW_UPDATE_KEY";

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn verify_with(public_key: &str, data: &[u8], signature: &str) -> anyhow::Result<()> {
    use base64::Engine;
    use ed25519_dalek::Verifier;
    let key: [u8; 32] = b64().decode(public_key.trim())?.try_into().map_err(|_| anyhow::anyhow!("the built-in update key is damaged"))?;
    let sig: [u8; 64] = b64().decode(signature.trim())?.try_into().map_err(|_| anyhow::anyhow!("the update signature is damaged"))?;
    ed25519_dalek::VerifyingKey::from_bytes(&key)?
        .verify(data, &ed25519_dalek::Signature::from_bytes(&sig))
        .map_err(|_| anyhow::anyhow!("the update is not signed by the Burrow release key"))
}

fn verify_signature(data: &[u8], signature: &str) -> anyhow::Result<()> {
    verify_with(UPDATE_KEY, data, signature)
}

fn signing_key(seed: &str) -> anyhow::Result<ed25519_dalek::SigningKey> {
    use base64::Engine;
    let seed: [u8; 32] = b64().decode(seed.trim())?.try_into().map_err(|_| anyhow::anyhow!("{SIGNING_ENV} must be the base64 key written by --gen-update-key"))?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&seed))
}

pub fn generate_key(dir: &std::path::Path) -> anyhow::Result<String> {
    use base64::Engine;
    use rand::RngCore;
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    std::fs::create_dir_all(dir)?;
    let path = dir.join("update-signing.key");
    if path.exists() {
        anyhow::bail!("{} already exists; move it away first", path.display());
    }
    crate::secure::write_private(&path, b64().encode(seed).as_bytes())?;
    Ok(b64().encode(key.verifying_key().to_bytes()))
}

pub fn sign_file(path: &std::path::Path) -> anyhow::Result<()> {
    use base64::Engine;
    use ed25519_dalek::Signer;
    let key = signing_key(&std::env::var(SIGNING_ENV).map_err(|_| anyhow::anyhow!("set {SIGNING_ENV} to the signing key"))?)?;
    if b64().encode(key.verifying_key().to_bytes()) != UPDATE_KEY.trim() {
        anyhow::bail!("{SIGNING_ENV} does not match assets/update-key.pub");
    }
    let sig = key.sign(&std::fs::read(path)?);
    let mut out = path.as_os_str().to_owned();
    out.push(".sig");
    std::fs::write(std::path::PathBuf::from(out), b64().encode(sig.to_bytes()))?;
    Ok(())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).user_agent(concat!("Burrow/", env!("CARGO_PKG_VERSION"))).build()
}

fn download_agent() -> ureq::Agent {
    let wait = std::time::Duration::from_secs(30);
    ureq::AgentBuilder::new().timeout_connect(wait).timeout_read(wait).timeout_write(wait).user_agent(concat!("Burrow/", env!("CARGO_PKG_VERSION"))).build()
}

fn file_sha256(path: &std::path::Path) -> anyhow::Result<String> {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

const MAX_INSTALLER: u64 = 300 * 1024 * 1024;

fn save_installer(from: impl std::io::Read, to: &std::path::Path, expected: &str, limit: u64, progress: impl Fn(u64)) -> anyhow::Result<()> {
    let saved = copy_checked(from, std::fs::File::create_new(to)?, expected, limit, progress);
    if saved.is_err() {
        let _ = std::fs::remove_file(to);
    }
    saved
}

fn copy_checked(mut from: impl std::io::Read, mut file: std::fs::File, expected: &str, limit: u64, progress: impl Fn(u64)) -> anyhow::Result<()> {
    use sha2::Digest;
    use std::io::Write;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut hasher = sha2::Sha256::new();
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        if done > limit {
            anyhow::bail!("the download is larger than expected");
        }
        progress(done);
    }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        anyhow::bail!("the download does not match the published checksum");
    }
    Ok(())
}

impl Updater {
    pub fn get(&self) -> State {
        self.state.lock().clone()
    }

    fn set(&self, s: State, ctx: &egui::Context) {
        *self.state.lock() = s;
        ctx.request_repaint();
    }

    pub fn check(&self, ctx: &egui::Context) {
        if matches!(self.get(), State::Checking | State::Downloading { .. } | State::Ready { .. } | State::Installing) {
            return;
        }
        self.set(State::Checking, ctx);
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<State> {
                let v: serde_json::Value = agent().get(&format!("https://api.github.com/repos/{REPO}/releases/latest")).call()?.into_json()?;
                let tag = v["tag_name"].as_str().unwrap_or("").to_string();
                if tag.is_empty() || !newer(&tag, env!("CARGO_PKG_VERSION")) {
                    return Ok(State::UpToDate);
                }
                let urls: Vec<&str> = v["assets"].as_array().into_iter().flatten().filter_map(|a| a["browser_download_url"].as_str()).collect();
                let asset = urls.iter().find(|u| u.ends_with(asset_suffix()) && matches_arch(u)).map(|u| u.to_string());
                let checksum = asset.as_ref().and_then(|a| urls.iter().find(|u| **u == format!("{a}.sha256"))).map(|u| u.to_string());
                let signature = checksum.as_ref().and_then(|c| urls.iter().find(|u| **u == format!("{c}.sig"))).map(|u| u.to_string());
                Ok(State::Available { version: tag.trim_start_matches('v').to_string(), page: v["html_url"].as_str().unwrap_or("").to_string(), asset, checksum, signature })
            })();
            me.set(res.unwrap_or_else(|e| State::Error(format!("Could not check for updates: {e}"))), &ctx);
        });
    }

    pub fn install(&self, ctx: &egui::Context) {
        let State::Available { version, page, asset, checksum, signature } = self.get() else { return };
        if std::env::current_exe().is_ok_and(|p| from_scoop(&p)) {
            self.set(State::Error("Scoop installed this copy. Close Burrow and run: scoop update burrow".into()), ctx);
            return;
        }
        let (Some(url), Some(sum_url), Some(sig_url)) = (asset.filter(|_| cfg!(windows)), checksum, signature) else {
            crate::files::open_with_system(&page);
            return;
        };
        self.set(State::Downloading { version: version.clone(), percent: 0 }, ctx);
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<State> {
                let sums = agent().get(&sum_url).call()?.into_string()?;
                verify_signature(sums.as_bytes(), &agent().get(&sig_url).call()?.into_string()?)?;
                if !names_asset(&sums, &url, &version) {
                    anyhow::bail!("the signed checksum is for a different file than this release");
                }
                let expected = parse_checksum(&sums).ok_or_else(|| anyhow::anyhow!("the release has no valid checksum"))?;
                let resp = download_agent().get(&url).call()?;
                let total: u64 = resp.header("Content-Length").and_then(|s| s.parse().ok()).unwrap_or(0);
                let setup = std::env::temp_dir().join(format!("burrow-{version}-{}-setup.exe", uuid::Uuid::new_v4().simple()));
                save_installer(resp.into_reader(), &setup, &expected, MAX_INSTALLER, |done| {
                    if let Some(percent) = (done * 100).checked_div(total) {
                        me.set(State::Downloading { version: version.clone(), percent: percent as u8 }, &ctx);
                    }
                })?;
                Ok(State::Ready { version, setup, sha256: expected })
            })();
            me.set(res.unwrap_or_else(|e| State::Error(format!("Update failed: {e}"))), &ctx);
        });
    }

    pub fn launch(&self, ctx: &egui::Context) {
        let State::Ready { setup, sha256, .. } = self.get() else { return };
        let started = file_sha256(&setup).and_then(|found| {
            if found != sha256 {
                anyhow::bail!("the downloaded file was changed");
            }
            std::process::Command::new(&setup).args(["/P", "/R", "/NS"]).spawn()?;
            Ok(())
        });
        self.set(started.map_or_else(|e| State::Error(format!("Update failed: {e}")), |()| State::Installing), ctx);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    pub date: String,
    pub body: String,
    pub page: String,
}

#[derive(Default)]
pub struct NotesState {
    pub open: bool,
    pub loading: bool,
    pub releases: Vec<Release>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct Notes {
    pub state: Arc<Mutex<NotesState>>,
}

pub fn pick_releases(list: &serde_json::Value, since: &str, upto: &str) -> Vec<Release> {
    let mut out: Vec<Release> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false) && !r["prerelease"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let version = r["tag_name"].as_str()?.trim_start_matches('v').to_string();
            let fits = (since.is_empty() || newer(&version, since)) && !newer(&version, upto);
            fits.then(|| Release {
                date: r["published_at"].as_str().unwrap_or("").chars().take(10).collect(),
                body: r["body"].as_str().unwrap_or("").replace("\r\n", "\n").trim().to_string(),
                page: r["html_url"].as_str().unwrap_or("").to_string(),
                version,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        if newer(&a.version, &b.version) {
            std::cmp::Ordering::Less
        } else if newer(&b.version, &a.version) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    let mut seen: Vec<String> = vec![];
    out.retain(|r| {
        if r.body.is_empty() {
            return true;
        }
        let dup = seen.iter().any(|b| b.contains(&r.body));
        seen.push(r.body.clone());
        !dup
    });
    out.truncate(8);
    out
}

impl Notes {
    pub fn fetch(&self, ctx: &egui::Context, since: &str) {
        {
            let mut s = self.state.lock();
            *s = NotesState { open: true, loading: true, releases: vec![], error: None };
        }
        let (state, ctx, since) = (self.state.clone(), ctx.clone(), since.to_string());
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<Vec<Release>> {
                let v: serde_json::Value = agent().get(&format!("https://api.github.com/repos/{REPO}/releases?per_page=30")).call()?.into_json()?;
                Ok(pick_releases(&v, &since, env!("CARGO_PKG_VERSION")))
            })();
            let mut s = state.lock();
            s.loading = false;
            match res {
                Ok(r) if !r.is_empty() => s.releases = r,
                Ok(_) => s.open = false,
                Err(e) => s.error = Some(format!("Could not load the release notes: {e}")),
            }
            ctx.request_repaint();
        });
    }

    pub fn show_current(&self, ctx: &egui::Context) {
        let cur = env!("CARGO_PKG_VERSION");
        let parts: Vec<u64> = cur.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        let prev = match parts.as_slice() {
            [a, b, c] if *c > 0 => format!("{a}.{b}.{}", c - 1),
            [a, b, _] if *b > 0 => format!("{a}.{}.999", b - 1),
            [a, _, _] if *a > 0 => format!("{}.999.999", a - 1),
            _ => String::new(),
        };
        self.fetch(ctx, &prev);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_compare() {
        assert!(super::newer("v0.2.0", "0.1.9"));
        assert!(super::newer("0.1.10", "0.1.9"));
        assert!(!super::newer("v0.1.0", "0.1.0"));
        assert!(!super::newer("0.0.9", "0.1.0"));
        assert!(super::newer("1.0", "0.9.9"));
    }

    #[test]
    #[cfg(windows)]
    fn knows_a_copy_from_scoop() {
        let from = |p: &str| super::from_scoop(std::path::Path::new(p));
        assert!(from(r"C:\Users\a\scoop\apps\burrow\current\burrow.exe"));
        assert!(!from(r"C:\Users\a\AppData\Local\Burrow\burrow.exe"));
    }

    struct Broken;

    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::ConnectionReset.into())
        }
    }

    #[test]
    fn a_failed_download_leaves_no_file() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("burrow-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let setup = dir.join("setup.exe");
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(super::save_installer(b"abc".chain(Broken), &setup, sum, 10, |_| ()).is_err());
        assert!(!setup.exists(), "a broken download stayed on the disk");
        assert!(super::save_installer(&b"abc"[..], &setup, sum, 2, |_| ()).is_err());
        assert!(!setup.exists(), "a too large download stayed on the disk");
        assert!(super::save_installer(&b"abd"[..], &setup, sum, 10, |_| ()).is_err());
        assert!(!setup.exists(), "a changed download stayed on the disk");
        super::save_installer(&b"abc"[..], &setup, sum, 10, |_| ()).unwrap();
        assert_eq!(std::fs::read(&setup).unwrap(), b"abc");
        assert!(super::save_installer(&b"abd"[..], &setup, sum, 10, |_| ()).is_err());
        assert!(setup.exists(), "a file that was there before was removed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn signatures_verify() {
        use base64::Engine;
        use ed25519_dalek::Signer;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let public = super::b64().encode(key.verifying_key().to_bytes());
        let data = b"abc  burrow_x64-setup.exe";
        let sig = super::b64().encode(key.sign(data).to_bytes());
        assert!(super::verify_with(&public, data, &sig).is_ok());
        assert!(super::verify_with(&public, b"tampered", &sig).is_err());
        assert!(super::signing_key(&super::b64().encode([7u8; 32])).is_ok());
    }

    #[test]
    fn picks_installer_for_this_cpu() {
        let x64 = "https://x/burrow_0.3.0_x64-setup.exe";
        let arm = "https://x/burrow_0.3.0_arm64-setup.exe";
        let native_arm = std::env::consts::ARCH == "aarch64";
        assert_eq!(super::matches_arch(x64), !native_arm);
        assert_eq!(super::matches_arch(arm), native_arm);
        let renamed = "https://x/burrow_0.3.1_arm64_setup.exe";
        assert!(!renamed.ends_with("-setup.exe"));
        assert_eq!(super::matches_arch(renamed), native_arm);
        if cfg!(windows) {
            assert!(renamed.ends_with(super::asset_suffix()) && x64.ends_with(super::asset_suffix()));
        }
    }

    #[test]
    fn release_notes_cover_skipped_versions() {
        let list = serde_json::json!([
            {"tag_name": "v0.5.0", "body": "future", "published_at": "2026-12-01T00:00:00Z"},
            {"tag_name": "v0.4.0", "body": "big", "published_at": "2026-11-30T00:00:00Z"},
            {"tag_name": "v0.3.4", "body": "small", "published_at": "2026-11-20T00:00:00Z"},
            {"tag_name": "v0.3.3", "body": "old", "published_at": "2026-11-10T00:00:00Z"},
            {"tag_name": "v0.3.9", "body": "draft", "draft": true}
        ]);
        let r = super::pick_releases(&list, "0.3.3", "0.4.0");
        let v: Vec<&str> = r.iter().map(|x| x.version.as_str()).collect();
        assert_eq!(v, ["0.4.0", "0.3.4"]);
        assert_eq!(r[0].date, "2026-11-30");
    }

    #[test]
    fn identical_notes_are_shown_once() {
        let list = serde_json::json!([
            {"tag_name": "v0.4.1", "body": "same"},
            {"tag_name": "v0.4.0", "body": "same"},
            {"tag_name": "v0.3.4", "body": "other"}
        ]);
        let v: Vec<String> = super::pick_releases(&list, "0.3.3", "0.4.1").into_iter().map(|r| r.version).collect();
        assert_eq!(v, ["0.4.1", "0.3.4"]);
    }

    #[test]
    fn notes_repeated_with_fixes_show_once() {
        let list = serde_json::json!([
            {"tag_name": "v0.6.1", "body": "Big features

### Fixes
- small fixes"},
            {"tag_name": "v0.6.0", "body": "Big features"},
            {"tag_name": "v0.5.1", "body": "Older"}
        ]);
        let v: Vec<String> = super::pick_releases(&list, "0.5.0", "0.6.1").into_iter().map(|r| r.version).collect();
        assert_eq!(v, ["0.6.1", "0.5.1"]);
    }

    #[test]
    fn duplicate_release_versions_sort_without_panicking() {
        let list = serde_json::json!([
            {"tag_name": "v1.0.0", "body": "a"},
            {"tag_name": "v1.0.0", "body": "b"},
            {"tag_name": "v1.0.0", "body": "c"},
            {"tag_name": "v1.0.1", "body": "d"},
            {"tag_name": "v1.0.0", "body": "e"}
        ]);
        let r = super::pick_releases(&list, "0.9.0", "1.0.1");
        assert_eq!(r[0].version, "1.0.1");
        assert_eq!(r.len(), 5);
    }

    #[test]
    fn checksum_parse() {
        let h = "a".repeat(64);
        assert_eq!(super::parse_checksum(&format!("{h}  burrow_0.3.0_x64-setup.exe\n")), Some(h.clone()));
        assert_eq!(super::parse_checksum(&h.to_uppercase()), Some(h));
        assert_eq!(super::parse_checksum("not a hash"), None);
        let sums = format!("{}  burrow_0.6.0_x64-setup.exe\n", "a".repeat(64));
        assert!(super::names_asset(&sums, "https://x/download/v0.6.0/burrow_0.6.0_x64-setup.exe", "0.6.0"));
        assert!(!super::names_asset(&sums, "https://x/download/v0.7.0/burrow_0.7.0_x64-setup.exe", "0.7.0"));
        assert!(!super::names_asset(&format!("{}  burrow_0.5.0_x64-setup.exe", "a".repeat(64)), "https://x/burrow_0.5.0_x64-setup.exe", "0.7.0"));
    }
}
