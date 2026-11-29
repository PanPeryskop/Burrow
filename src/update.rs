//! Checking GitHub Releases for a newer Burrow and installing it.
//!
//! Windows: download the setup .exe and run it in passive mode with restart
//! (`/P /R`); the installer closes this window, upgrades in place and starts the
//! new version. macOS and Linux: open the release page to download.

use std::sync::{Arc, Mutex};

pub const REPO: &str = "PanPeryskop/burrow";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available { version: String, page: String, asset: Option<String>, checksum: Option<String> },
    Downloading { version: String, percent: u8 },
    /// The installer is running; the window should close.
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

/// "1.2.10" > "1.2.9"; ignores a leading "v" and anything after "-".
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
        "-setup.exe"
    } else if cfg!(target_os = "macos") {
        ".dmg"
    } else {
        ".AppImage"
    }
}

fn parse_checksum(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?.to_ascii_lowercase();
    (token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit())).then_some(token)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).user_agent(concat!("Burrow/", env!("CARGO_PKG_VERSION"))).build()
}

impl Updater {
    pub fn get(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn set(&self, s: State, ctx: &egui::Context) {
        *self.state.lock().unwrap() = s;
        ctx.request_repaint();
    }

    /// Ask GitHub for the latest release in the background.
    pub fn check(&self, ctx: &egui::Context) {
        if matches!(self.get(), State::Checking | State::Downloading { .. } | State::Installing) {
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
                let asset = urls.iter().find(|u| u.ends_with(asset_suffix())).map(|u| u.to_string());
                let checksum = asset.as_ref().and_then(|a| urls.iter().find(|u| **u == format!("{a}.sha256"))).map(|u| u.to_string());
                Ok(State::Available { version: tag.trim_start_matches('v').to_string(), page: v["html_url"].as_str().unwrap_or("").to_string(), asset, checksum })
            })();
            me.set(res.unwrap_or_else(|e| State::Error(format!("Could not check for updates: {e}"))), &ctx);
        });
    }

    /// Download and start the installer (Windows), or open the release page.
    pub fn install(&self, ctx: &egui::Context) {
        let State::Available { version, page, asset, checksum } = self.get() else { return };
        let (Some(url), Some(sum_url)) = (asset.filter(|_| cfg!(windows)), checksum) else {
            crate::files::open_with_system(&page);
            return;
        };
        self.set(State::Downloading { version: version.clone(), percent: 0 }, ctx);
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let res = (|| -> anyhow::Result<()> {
                use sha2::Digest;
                use std::io::{Read, Write};
                let expected = parse_checksum(&agent().get(&sum_url).call()?.into_string()?).ok_or_else(|| anyhow::anyhow!("the release has no valid checksum"))?;
                let resp = agent().get(&url).call()?;
                let total: u64 = resp.header("Content-Length").and_then(|s| s.parse().ok()).unwrap_or(0);
                let path = std::env::temp_dir().join(format!("burrow-{version}-setup.exe"));
                let mut file = std::fs::File::create(&path)?;
                let mut reader = resp.into_reader();
                let mut buf = vec![0u8; 64 * 1024];
                let mut done = 0u64;
                let mut hasher = sha2::Sha256::new();
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    file.write_all(&buf[..n])?;
                    done += n as u64;
                    if total > 0 {
                        me.set(State::Downloading { version: version.clone(), percent: (done * 100 / total) as u8 }, &ctx);
                    }
                }
                drop(file);
                let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
                if actual != expected {
                    let _ = std::fs::remove_file(&path);
                    anyhow::bail!("the download does not match the published checksum");
                }
                // /P: passive (progress only, closes the running app), /R: start Burrow afterwards
                std::process::Command::new(&path).args(["/P", "/R"]).spawn()?;
                Ok(())
            })();
            match res {
                Ok(()) => me.set(State::Installing, &ctx),
                Err(e) => me.set(State::Error(format!("Update failed: {e}")), &ctx),
            }
        });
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
    fn checksum_parse() {
        let h = "a".repeat(64);
        assert_eq!(super::parse_checksum(&format!("{h}  burrow_0.3.0_x64-setup.exe\n")), Some(h.clone()));
        assert_eq!(super::parse_checksum(&h.to_uppercase()), Some(h));
        assert_eq!(super::parse_checksum("not a hash"), None);
    }
}
