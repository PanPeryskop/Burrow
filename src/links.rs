use crate::app::App;
use anyhow::{anyhow, bail, Result};
use std::sync::OnceLock;

pub static AT_START: OnceLock<(Link, bool)> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Terminal,
    Files,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub kind: Kind,
    pub host: String,
    pub path: Option<String>,
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(s: &str) -> Result<String> {
    let mut out = vec![];
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b != b'%' {
            out.push(b);
            continue;
        }
        let code = tail.get(..2).and_then(|h| std::str::from_utf8(h).ok()).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.ok_or_else(|| anyhow!("The link is not written correctly"))?);
        rest = &tail[2..];
    }
    Ok(String::from_utf8(out)?)
}

impl Link {
    pub fn parse(text: &str) -> Result<Link> {
        let start = "burrow://";
        if text.len() > 2048 || !text.get(..start.len()).is_some_and(|s| s.eq_ignore_ascii_case(start)) {
            bail!("This is not a burrow:// link");
        }
        let (place, query) = text[start.len()..].split_once('?').unwrap_or((&text[start.len()..], ""));
        let (kind, host) = place.split_once('/').unwrap_or((place, ""));
        let kind = match kind.to_lowercase().as_str() {
            "ssh" => Kind::Terminal,
            "files" => Kind::Files,
            other => bail!("Burrow does not know links that start with burrow://{}", other.chars().take(20).collect::<String>()),
        };
        let host = decode(host.trim_end_matches('/'))?;
        if host.trim().is_empty() || host.chars().count() > 200 || host.chars().any(char::is_control) {
            bail!("The link does not name a server");
        }
        let path = query.split('&').find_map(|p| p.strip_prefix("path=")).map(decode).transpose()?;
        if let Some(p) = &path {
            if !(p.starts_with('/') || p == "~" || p.starts_with("~/")) || p.chars().any(char::is_control) {
                bail!("The folder has to start with / or ~");
            }
        }
        Ok(Link { kind, host, path: path.filter(|_| kind == Kind::Files) })
    }

    pub fn text(&self) -> String {
        let kind = match self.kind {
            Kind::Terminal => "ssh",
            Kind::Files => "files",
        };
        let path = self.path.as_ref().map(|p| format!("?path={}", encode(p))).unwrap_or_default();
        format!("burrow://{kind}/{}{path}", encode(&self.host).replace('/', "%2F"))
    }
}

pub fn open(app: &mut App, link: &Link) {
    let Some(h) = app.vault.find_host(&link.host).cloned() else {
        app.toast(format!("There is no server \"{}\" in Burrow", link.host), false);
        return;
    };
    match link.kind {
        Kind::Terminal => app.connect(&h),
        Kind::Files => app.open_sftp_at(Some(&h), link.path.clone(), vec![]),
    }
}

pub fn take(app: &mut App, link: Link, trusted: bool) {
    if trusted {
        open(app, &link);
    } else if app.vault.settings.console.links {
        app.link = Some(link);
    } else {
        app.toast("A burrow:// link was clicked, but links are off. Turn them on in Settings > Files and safety.", false);
    }
}

pub fn tick(app: &mut App) {
    if app.confirm.is_some() {
        return;
    }
    let Some(link) = app.link.take() else { return };
    let Some(h) = app.vault.find_host(&link.host).cloned() else { return open(app, &link) };
    let title = match (link.kind, &link.path) {
        (Kind::Terminal, _) => format!("Open a terminal on {}?", h.display_name()),
        (Kind::Files, Some(p)) => format!("Open {p} on {}?", h.display_name()),
        (Kind::Files, None) => format!("Open the files of {}?", h.display_name()),
    };
    let text = "A link outside Burrow asks for this. If you did not click it, say no.";
    app.confirm = Some(crate::confirm::Ask::new(title, text, "Open", crate::confirm::Act::OpenLink(link)).items(crate::confirm::with_prod(std::slice::from_ref(&h))).calm());
}

#[cfg(any(windows, test))]
fn registry(exe: &str) -> Vec<Vec<String>> {
    let root = r"HKCU\Software\Classes\burrow";
    let add = |key: String, rest: &[&str]| -> Vec<String> { ["add".to_string(), key].into_iter().chain(rest.iter().map(|s| s.to_string())).chain(["/f".to_string()]).collect() };
    vec![
        add(root.into(), &["/ve", "/d", "URL:Burrow link"]),
        add(root.into(), &["/v", "URL Protocol", "/d", ""]),
        add(format!(r"{root}\shell\open\command"), &["/ve", "/d", &format!("\"{exe}\" \"%1\"")]),
    ]
}

#[cfg(windows)]
pub fn register(on: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?.to_string_lossy().to_string();
    let all = if on { registry(&exe) } else { vec![["delete", r"HKCU\Software\Classes\burrow", "/f"].map(String::from).to_vec()] };
    for args in all {
        let out = std::process::Command::new("reg").args(&args).creation_flags(0x0800_0000).output()?;
        if on && !out.status.success() {
            bail!("Windows did not accept the link: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
    }
    Ok(())
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry(exe: &str) -> String {
    let exe = exe.replace('%', "%%");
    format!("[Desktop Entry]\nType=Application\nName=Burrow links\nNoDisplay=true\nExec=\"{exe}\" %u\nMimeType=x-scheme-handler/burrow;\n")
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn register(on: bool) -> Result<()> {
    let dir = dirs::data_dir().ok_or_else(|| anyhow!("Cannot find your home folder"))?.join("applications");
    let file = dir.join("burrow-link.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return Ok(());
    }
    let exe = crate::cli::own_path()?.to_string_lossy().to_string();
    if exe.contains(['"', '\\', '`', '$', '\n']) {
        bail!("Links do not work from the folder Burrow is in: {exe}");
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&file, desktop_entry(&exe))?;
    let ok = std::process::Command::new("xdg-mime").args(["default", "burrow-link.desktop", "x-scheme-handler/burrow"]).status().is_ok_and(|s| s.success());
    if !ok {
        bail!("xdg-mime did not work. Install xdg-utils and try again.");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn register(_on: bool) -> Result<()> {
    bail!("Links do not work on macOS yet");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_survive_a_round_trip() {
        for link in [
            Link { kind: Kind::Terminal, host: "web-1".into(), path: None },
            Link { kind: Kind::Terminal, host: "Serwer główny / 100%".into(), path: None },
            Link { kind: Kind::Files, host: "deploy@10.0.0.5:2222".into(), path: Some("/var/www/my site&co".into()) },
        ] {
            assert_eq!(Link::parse(&link.text()).unwrap(), link, "{}", link.text());
        }
        assert_eq!(Link::parse("BURROW://ssh/web/").unwrap().host, "web");
    }

    #[test]
    fn strange_links_are_refused() {
        for bad in [
            "http://ssh/web",
            "burrow://",
            "burrow://ssh/",
            "burrow://run/web?command=id",
            "burrow://ssh/%0aweb",
            "burrow://ssh/%zz",
            "burrow://ssh/%",
            "burrow://ssh/%+1",
            "burrow://ssh/%ff",
            "burrow://files/web?path=etc",
            "burrow://files/web?path=/a%0Ab",
        ] {
            assert!(Link::parse(bad).is_err(), "{bad}");
        }
        assert!(Link::parse(&format!("burrow://ssh/{}", "a".repeat(3000))).is_err());
        assert_eq!(Link::parse("burrow://ssh/web?path=/etc&command=id").unwrap(), Link { kind: Kind::Terminal, host: "web".into(), path: None });
    }

    #[test]
    fn a_link_from_outside_asks_first() {
        let mut v = crate::model::Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.hosts.push(crate::model::Host { id: "web".into(), label: "web".into(), address: "127.0.0.1".into(), port: 0, ..Default::default() });
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[0], &v, App::new);
        let send = |s: &mut crate::ui_tests::Screen<App>, text: &str, trusted: bool| {
            s.app.shared.requests.lock().push(crate::shared::UiRequest::Link(Link::parse(text).unwrap(), trusted));
            s.settle();
        };
        send(&mut s, "burrow://ssh/web", false);
        assert!(s.app.confirm.is_none() && s.app.tabs.len() == 1);
        s.app.vault.settings.console.links = true;
        send(&mut s, "burrow://ssh/unknown", false);
        assert!(s.app.confirm.is_none() && s.app.tabs.len() == 1);
        send(&mut s, "burrow://ssh/web", false);
        s.need("Open a terminal on web?");
        assert_eq!(s.app.tabs.len(), 1);
        let at = s.seen.iter().find(|x| x.text == "Open").unwrap().rect.center();
        s.click(at);
        assert_eq!(s.app.tabs.len(), 2);
        send(&mut s, "burrow://ssh/web", true);
        assert_eq!(s.app.tabs.len(), 3);
    }

    #[test]
    fn systems_get_a_quoted_program_path() {
        let last = registry(r"C:\Users\Jan K\burrow.exe").pop().unwrap();
        assert!(last.contains(&"\"C:\\Users\\Jan K\\burrow.exe\" \"%1\"".to_string()), "{last:?}");
        assert!(desktop_entry("/opt/my apps/burrow").contains("Exec=\"/opt/my apps/burrow\" %u\n"));
    }
}
