use crate::links::{Kind, Link, AT_START};
use crate::model::{Host, Vault};
use crate::shared::bridge_call;
use anyhow::{anyhow, bail, Context, Result};
use russh::ChannelMsg;
use serde_json::json;
use base64::engine::{general_purpose::STANDARD as B64, Engine};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

const HELP: &str = "Burrow - SSH terminal, files and tunnels

  burrow                         open the app
  burrow list                    show saved servers
  burrow ssh <server>            open a terminal in the app
  burrow files <server> [folder] open files in the app
  burrow run <server> <command>  run a command and show what it prints here
  burrow --mcp                   run the MCP server for AI agents (stdio)

A server is its name, address or user@address, as saved in Burrow.
burrow run has to be turned on in Settings > Files and safety. It passes on
what you pipe into it and ends with the exit code of the command.
Dangerous commands are refused unless you write: burrow run --yes";

const FROM_CONSOLE: &str = "BURROW_FROM_CONSOLE";
const TURN_ON: &str = "Turn on \"Let the console run commands on servers\" in Burrow, Settings > Files and safety, first.";

#[derive(Debug, PartialEq)]
enum Cmd {
    Help,
    List,
    Open(Link),
    Outside(Link),
    Run { host: String, command: String, yes: bool },
}

fn parse(args: &[String]) -> Option<Result<Cmd>> {
    let first = args.first()?.as_str();
    let rest = &args[1..];
    let host = |what: &str| rest.first().cloned().ok_or_else(|| anyhow!("Which server? For example: burrow {what} web"));
    let only = |n: usize, cmd: Cmd| if rest.len() > n { Err(anyhow!("Too many words. If the name of the server has spaces, put it in quotes.")) } else { Ok(cmd) };
    Some(match first {
        "help" | "--help" | "-h" => Ok(Cmd::Help),
        "list" => only(0, Cmd::List),
        "ssh" => host("ssh").and_then(|host| only(1, Cmd::Open(Link { kind: Kind::Terminal, host, path: None }))),
        "files" => host("files").and_then(|host| only(2, Cmd::Open(Link { kind: Kind::Files, host, path: rest.get(1).cloned() }))),
        "run" => {
            let yes = rest.first().is_some_and(|a| a == "--yes");
            match &rest[yes as usize..] {
                [] => Err(anyhow!("Which server? For example: burrow run web \"uptime\"")),
                [host] => Err(anyhow!("What should it run? For example: burrow run {host} \"uptime\"")),
                [host, command @ ..] => Ok(Cmd::Run { host: host.clone(), command: command.join(" "), yes }),
            }
        }
        l if l.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("burrow://")) => Link::parse(l).map(Cmd::Outside),
        _ => return None,
    })
}

#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out as isize == -1 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

pub fn start(args: &[String]) -> Option<i32> {
    let cmd = parse(args)?;
    attach_console();
    let done = cmd.and_then(|c| match c {
        Cmd::Help => {
            println!("{HELP}");
            Ok(Some(0))
        }
        Cmd::List => list().map(|_| Some(0)),
        Cmd::Open(link) => open_here(&link).map(|_| Some(0)),
        Cmd::Outside(link) => pass_on(link),
        Cmd::Run { host, command, yes } => run(&host, &command, yes).map(Some),
    });
    done.unwrap_or_else(|e| {
        eprintln!("{e:#}");
        Some(255)
    })
}

fn window_open() -> bool {
    bridge_call("locked", json!({})).is_ok()
}

fn pass_on(link: Link) -> Result<Option<i32>> {
    let trusted = std::env::var_os(FROM_CONSOLE).is_some();
    if window_open() {
        bridge_call("open_link", json!({"link": link.text(), "trusted": trusted}))?;
        return Ok(Some(0));
    }
    let _ = AT_START.set((link, trusted));
    Ok(None)
}

pub fn own_path() -> Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(std::env::current_exe()?),
    }
}

fn open_here(link: &Link) -> Result<()> {
    let name = match vault() {
        Ok(v) => find(&v, &link.host)?.display_name(),
        Err(_) => link.host.clone(),
    };
    let link = Link::parse(&link.text())?;
    if window_open() {
        bridge_call("open_link", json!({"link": link.text(), "trusted": true}))?;
        println!("{name} opens in the Burrow window");
        return Ok(());
    }
    let mut c = std::process::Command::new(own_path()?);
    c.arg(link.text()).env(FROM_CONSOLE, "1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().context("Cannot start Burrow")?;
    println!("Burrow starts and opens {name}");
    Ok(())
}

fn vault() -> Result<Vault> {
    crate::shared::refuse_when_locked()?;
    if bridge_call("status", json!({})).is_ok_and(|s| s["locked"] == json!(true)) {
        bail!("Burrow is locked. Unlock its window first.");
    }
    Vault::try_load()
}

fn find<'a>(v: &'a Vault, name: &str) -> Result<&'a Host> {
    v.find_host(name).ok_or_else(|| anyhow!("There is no server \"{name}\" in Burrow. See them with: burrow list"))
}

fn list() -> Result<()> {
    let servers: Vec<(String, String)> = if crate::vault_key::has_master_password() {
        serde_json::from_value(bridge_call("console_list", json!({}))?)?
    } else {
        vault()?.hosts.iter().map(|h| (h.display_name(), h.target())).collect()
    };
    if servers.is_empty() {
        println!("No servers saved yet");
    }
    let width = servers.iter().map(|s| s.0.chars().count()).max().unwrap_or(0);
    for (name, target) in &servers {
        println!("{name:width$}  {target}");
    }
    Ok(())
}

fn allowed(v: &Vault, h: &Host, command: &str, yes: bool) -> Result<()> {
    if !v.settings.console.run {
        bail!(TURN_ON);
    }
    let risks = crate::danger::check(command);
    if !risks.is_empty() && !yes {
        let kind = if h.production { ", a production server" } else { "" };
        bail!("This can do damage on {}{kind}: {}.\nNothing was run. If you are sure, use: burrow run --yes", h.display_name(), risks.join(", "));
    }
    Ok(())
}

fn run(name: &str, command: &str, yes: bool) -> Result<i32> {
    if crate::vault_key::has_master_password() {
        let input: Box<dyn std::io::Read + Send> = if std::io::stdin().is_terminal() { Box::new(std::io::empty()) } else { Box::new(std::io::stdin()) };
        return through_window(name, command, yes, input, print);
    }
    let v = vault()?;
    let h = find(&v, name)?.clone();
    allowed(&v, &h, command, yes)?;
    crate::ssh::quiet_everywhere();
    let rt = tokio::runtime::Runtime::new()?;
    let code = rt.block_on(stream(&h, &v, command));
    rt.shutdown_background();
    code
}

fn print(err: bool, data: &[u8]) -> std::io::Result<()> {
    if err {
        let mut o = std::io::stderr().lock();
        o.write_all(data).and_then(|_| o.flush())
    } else {
        let mut o = std::io::stdout().lock();
        o.write_all(data).and_then(|_| o.flush())
    }
}

pub async fn stream(h: &Host, v: &Vault, command: &str) -> Result<i32> {
    if std::io::stdin().is_terminal() {
        stream_to(h, v, command, tokio::io::empty(), print).await
    } else {
        stream_to(h, v, command, tokio::io::stdin(), print).await
    }
}

async fn stream_to(h: &Host, v: &Vault, command: &str, mut input: impl tokio::io::AsyncRead + Send + Unpin + 'static, mut out: impl FnMut(bool, &[u8]) -> std::io::Result<()>) -> Result<i32> {
    use tokio::io::AsyncWriteExt;
    let conn = crate::ssh::connect(h, v).await?;
    let known = conn.new_known.clone();
    let _ = Vault::change(|v| {
        if let Some(k) = known {
            if !v.known_hosts.iter().any(|x| x.host == k.host && x.port == k.port) {
                v.known_hosts.push(k);
            }
        }
        v.record_history(h, "Console", false);
        Ok(())
    });
    let mut ch = conn.handle.channel_open_session().await?;
    ch.exec(true, command).await?;
    let mut to = ch.make_writer();
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut input, &mut to).await;
        let _ = to.shutdown().await;
    });
    let mut code = None;
    while let Some(msg) = ch.wait().await {
        let written = match msg {
            ChannelMsg::Data { data } => out(false, &data),
            ChannelMsg::ExtendedData { data, .. } => out(true, &data),
            ChannelMsg::ExitStatus { exit_status } => {
                code = Some(exit_status as i32);
                Ok(())
            }
            ChannelMsg::ExitSignal { signal_name, .. } => bail!("The command was stopped on the server ({signal_name:?})"),
            ChannelMsg::Close => break,
            _ => Ok(()),
        };
        if written.is_err() {
            break;
        }
    }
    code.ok_or_else(|| anyhow!("The connection ended before the command did"))
}

pub fn through_window(name: &str, command: &str, yes: bool, mut input: impl std::io::Read + Send + 'static, mut out: impl FnMut(bool, &[u8]) -> std::io::Result<()>) -> Result<i32> {
    let stream = crate::shared::bridge_open("console_run", json!({"host": name, "command": command, "yes": yes}), None)?;
    let mut to = stream.try_clone()?;
    std::thread::spawn(move || {
        let mut buf = vec![0; 32 * 1024];
        while let Ok(n @ 1..) = input.read(&mut buf) {
            if writeln!(to, "{}", json!({"in": B64.encode(&buf[..n])})).is_err() {
                return;
            }
        }
        let _ = writeln!(to, "{}", json!({"end": true}));
    });
    for line in std::io::BufReader::new(stream).lines() {
        let v: serde_json::Value = serde_json::from_str(&line?)?;
        if let Some(e) = v["error"].as_str() {
            bail!("{e}");
        }
        if let Some(code) = v["code"].as_i64() {
            return Ok(code as i32);
        }
        for (key, err) in [("out", false), ("err", true)] {
            if let Some(data) = v[key].as_str() {
                out(err, &B64.decode(data)?)?;
            }
        }
    }
    bail!("The Burrow window was closed before the command ended")
}

fn hang_up(mut reader: std::io::BufReader<std::net::TcpStream>) {
    let wait = std::time::Duration::from_secs(2);
    let _ = reader.get_ref().shutdown(std::net::Shutdown::Write);
    let _ = reader.get_ref().set_read_timeout(Some(wait));
    let start = std::time::Instant::now();
    while start.elapsed() < wait {
        let Ok(n @ 1..) = reader.fill_buf().map(|b| b.len()) else { return };
        reader.consume(n);
    }
}

pub fn run_in_window(shared: &crate::shared::Shared, p: &serde_json::Value, reader: std::io::BufReader<std::net::TcpStream>, writer: std::net::TcpStream) {
    let _ = reader.get_ref().set_read_timeout(None);
    let writer = std::sync::Arc::new(parking_lot::Mutex::new(writer));
    let say = |v: serde_json::Value| writeln!(writer.lock(), "{v}");
    let ready = || {
        if shared.locked.load(std::sync::atomic::Ordering::Relaxed) != crate::shared::UNLOCKED {
            bail!("Burrow is locked. Unlock its window first.");
        }
        let v = Vault::try_load()?;
        let h = find(&v, p["host"].as_str().unwrap_or(""))?.clone();
        let command = p["command"].as_str().unwrap_or("").to_string();
        allowed(&v, &h, &command, p["yes"].as_bool() == Some(true))?;
        Ok((v, h, command))
    };
    let (v, h, command) = match ready() {
        Ok(r) => r,
        Err(e) => {
            let _ = say(json!({"error": format!("{e:#}")}));
            hang_up(reader);
            return;
        }
    };
    let (typed, mut to) = tokio::io::duplex(64 * 1024);
    let (left, gone) = tokio::sync::oneshot::channel::<()>();
    let rt = shared.rt.clone();
    std::thread::spawn(move || {
        use tokio::io::AsyncWriteExt;
        let mut open = true;
        for line in reader.lines().map_while(Result::ok) {
            let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
            if let Some(data) = v["in"].as_str().and_then(|d| B64.decode(d).ok()).filter(|_| open) {
                open = rt.block_on(to.write_all(&data)).is_ok();
            }
            if v["end"].as_bool() == Some(true) {
                let _ = rt.block_on(to.shutdown());
            }
        }
        let _ = left.send(());
    });
    let out = |err: bool, data: &[u8]| say(json!({if err { "err" } else { "out" }: B64.encode(data)}));
    let done = shared.rt.block_on(async {
        tokio::select! {
            r = crate::ssh::quietly(stream_to(&h, &v, &command, typed, out)) => r,
            _ = gone => Err(anyhow!("stopped")),
        }
    });
    let _ = say(match done {
        Ok(code) => json!({"code": code}),
        Err(e) => json!({"error": format!("{e:#}")}),
    });
}

fn folder() -> Option<PathBuf> {
    if cfg!(test) {
        Some(crate::model::data_dir().join("bin"))
    } else if cfg!(windows) {
        dirs::data_local_dir().map(|d| d.join("Microsoft").join("WindowsApps"))
    } else {
        dirs::home_dir().map(|d| d.join(".local").join("bin"))
    }
}

const NAMES: &[&str] = if cfg!(windows) { &["burrow.cmd", "burrow"] } else { &["burrow"] };

pub fn added() -> bool {
    folder().is_some_and(|d| d.join(NAMES[0]).exists())
}

fn in_system() -> bool {
    cfg!(unix) && std::path::Path::new("/usr/bin/burrow").exists()
}

#[cfg(any(windows, test))]
fn batch_path(exe: &str, local: &str) -> Result<String> {
    let path = match exe.get(..local.len()).filter(|s| !local.is_empty() && s.eq_ignore_ascii_case(local)) {
        Some(_) => format!("%LOCALAPPDATA%{}", exe[local.len()..].replace('%', "%%")),
        None => exe.replace('%', "%%"),
    };
    if !path.is_ascii() {
        bail!("The console cannot read the folder Burrow is in: {exe}");
    }
    Ok(path)
}

#[cfg(any(windows, test))]
fn batch(exe: &str, local: &str) -> Result<String> {
    let path = batch_path(exe, local)?;
    Ok(format!("@if not \"%~1\"==\"\" goto run\r\n@start \"\" \"{path}\"\r\n@goto :eof\r\n:run\r\n@\"{path}\" %*\r\n"))
}

#[cfg(any(windows, test))]
fn outdated(text: &str, exe: &str, local: &str) -> bool {
    batch_path(exe, local).is_ok_and(|p| text == format!("@\"{p}\" %*\r\n"))
}

#[cfg(any(windows, test))]
fn script(exe: &str) -> String {
    let exe = crate::ssh::shell_quote(&exe.replace('\\', "/"));
    format!("#!/bin/sh\nexport MSYS_NO_PATHCONV=1\n[ $# -gt 0 ] || {{ {exe} >/dev/null 2>&1 & exit; }}\nexec {exe} \"$@\"\n")
}

#[cfg(windows)]
pub fn refresh_command() {
    let local = dirs::data_local_dir().unwrap_or_default().to_string_lossy().to_string();
    let old = folder().and_then(|d| std::fs::read_to_string(d.join(NAMES[0])).ok());
    if let (Some(old), Ok(exe)) = (old, own_path()) {
        if outdated(&old, &exe.to_string_lossy(), &local) {
            let _ = install();
        }
    }
}

#[cfg(unix)]
pub fn leave_console() -> bool {
    use std::io::IsTerminal;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    if cfg!(debug_assertions) || !std::io::stdin().is_terminal() {
        return false;
    }
    let Ok(exe) = own_path() else { return false };
    Command::new(exe).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().is_ok()
}

#[cfg(windows)]
fn install() -> Result<String> {
    let dir = folder().ok_or_else(|| anyhow!("Cannot find your user folder"))?;
    let exe = own_path()?.to_string_lossy().to_string();
    let local = dirs::data_local_dir().unwrap_or_default().to_string_lossy().to_string();
    let batch = batch(&exe, &local)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("burrow.cmd"), batch)?;
    std::fs::write(dir.join("burrow"), script(&exe))?;
    Ok("Open a new console and try: burrow list".into())
}

#[cfg(not(windows))]
fn install() -> Result<String> {
    let dir = folder().ok_or_else(|| anyhow!("Cannot find your home folder"))?;
    let file = dir.join("burrow");
    std::fs::create_dir_all(&dir)?;
    if let Ok(old) = std::fs::symlink_metadata(&file) {
        if !old.file_type().is_symlink() {
            bail!("{} already exists and is not a link made by Burrow", file.display());
        }
        std::fs::remove_file(&file)?;
    }
    std::os::unix::fs::symlink(own_path()?, &file)?;
    let seen = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|x| x == dir));
    Ok(if seen { "Open a new console and try: burrow list".into() } else { format!("Added. Put {} on your PATH to use it.", dir.display()) })
}

fn remove() -> Result<()> {
    let dir = folder().ok_or_else(|| anyhow!("Cannot find your home folder"))?;
    for n in NAMES {
        let file = dir.join(n);
        if cfg!(windows) || std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = std::fs::remove_file(file);
        }
    }
    Ok(())
}

static CONSOLE_STATUS: std::sync::OnceLock<parking_lot::Mutex<Option<(bool, bool)>>> = std::sync::OnceLock::new();

fn console_status() -> (bool, bool) {
    let mut slot = CONSOLE_STATUS.get_or_init(Default::default).lock();
    *slot.get_or_insert_with(|| (added(), in_system()))
}

fn clear_console_status() {
    if let Some(m) = CONSOLE_STATUS.get() {
        *m.lock() = None;
    }
}

pub fn command_option(app: &mut crate::app::App, ui: &mut egui::Ui) {
    use crate::ui::pal;
    use egui::RichText;
    let (own, sys) = console_status();
    let mut on = own || sys;
    if ui.add_enabled(own || !sys, egui::Checkbox::new(&mut on, "Add the burrow command to PATH")).on_disabled_hover_text("It came with the package you installed").changed() {
        let done = if on { install() } else { remove().map(|_| "Removed from PATH".into()) };
        clear_console_status();
        match done {
            Ok(text) => app.toast(text, true),
            Err(e) => app.toast(e.to_string(), false),
        }
    }
    ui.label(RichText::new("Then burrow opens the app from any console, and burrow ssh web opens a server.").size(12.0).color(pal::MUTED()));
}

pub fn settings(app: &mut crate::app::App, ui: &mut egui::Ui) -> bool {
    use crate::ui::{self as kit, pal};
    use egui::RichText;
    let mut changed = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Console and links");
        ui.add_space(4.0);
        let c = &mut app.vault.settings.console;
        changed |= ui.checkbox(&mut c.run, "Let the console run commands on servers: burrow run web \"uptime\"").changed();
        ui.label(RichText::new("Any program on this computer can use it too, also an AI agent with a console, and the limits you set for agents do not apply there.").size(11.5).color(pal::MUTED()));
        if cfg!(target_os = "macos") {
            return;
        }
        ui.add_space(6.0);
        if ui.checkbox(&mut c.links, "Open burrow:// links from notes and web pages").changed() {
            changed = true;
            let on = c.links;
            let events = app.shared.events.clone();
            let ctx = ui.ctx().clone();
            app.shared.rt.spawn_blocking(move || {
                if let Err(e) = crate::links::register(on) {
                    let _ = events.send(crate::ssh::AppEvent::Toast(e.to_string(), false));
                    ctx.request_repaint();
                }
            });
        }
        ui.label(RichText::new("Burrow asks before it opens one. A link can only open a server you already saved, never run a command. Copy them from a server's menu.").size(11.5).color(pal::MUTED()));
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn read(s: &[&str]) -> Cmd {
        parse(&words(s)).unwrap().unwrap()
    }

    #[test]
    fn words_become_commands() {
        assert!(parse(&[]).is_none());
        assert!(parse(&words(&["backup.burrow"])).is_none());
        assert_eq!(read(&["--help"]), Cmd::Help);
        assert_eq!(read(&["ssh", "web"]), Cmd::Open(Link { kind: Kind::Terminal, host: "web".into(), path: None }));
        assert_eq!(read(&["files", "web", "/srv"]), Cmd::Open(Link { kind: Kind::Files, host: "web".into(), path: Some("/srv".into()) }));
        assert_eq!(read(&["run", "web", "ls", "-la", "--yes"]), Cmd::Run { host: "web".into(), command: "ls -la --yes".into(), yes: false });
        assert!(matches!(read(&["run", "--yes", "web", "reboot"]), Cmd::Run { yes: true, .. }));
        assert!(matches!(read(&["burrow://ssh/web"]), Cmd::Outside(_)));
        for bad in [&["ssh"][..], &["run"], &["run", "web"], &["ssh", "my", "server"], &["list", "x"], &["burrow://run/web"]] {
            assert!(parse(&words(bad)).unwrap().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn running_is_off_until_the_user_allows_it() {
        let h = Host { label: "web".into(), production: true, ..Default::default() };
        let mut v = Vault::default();
        assert!(allowed(&v, &h, "uptime", true).unwrap_err().to_string().contains("Settings"));
        v.settings.console.run = true;
        assert!(allowed(&v, &h, "uptime", false).is_ok());
        assert!(allowed(&v, &h, "rm -rf /var", false).unwrap_err().to_string().contains("production"));
        assert!(allowed(&v, &h, "rm -rf /var", true).is_ok());
    }

    #[test]
    fn the_console_finds_the_program() {
        let local = r"C:\Users\Stanisław\AppData\Local";
        let batch_for = |path: &str| format!("@if not \"%~1\"==\"\" goto run\r\n@start \"\" \"{path}\"\r\n@goto :eof\r\n:run\r\n@\"{path}\" %*\r\n");
        assert_eq!(batch(&format!(r"{local}\Burrow\burrow.exe"), local).unwrap(), batch_for(r"%LOCALAPPDATA%\Burrow\burrow.exe"));
        assert_eq!(batch(r"D:\100% ok\burrow.exe", local).unwrap(), batch_for(r"D:\100%% ok\burrow.exe"));
        assert!(batch(r"D:\Łódź\burrow.exe", local).is_err());
        assert_eq!(script(r"C:\Program Files\burrow.exe"), "#!/bin/sh\nexport MSYS_NO_PATHCONV=1\n[ $# -gt 0 ] || { 'C:/Program Files/burrow.exe' >/dev/null 2>&1 & exit; }\nexec 'C:/Program Files/burrow.exe' \"$@\"\n");
    }

    #[test]
    fn only_the_own_old_command_is_replaced() {
        let (local, exe) = (r"C:\Users\a\AppData\Local", r"C:\Users\a\AppData\Local\Burrow\burrow.exe");
        assert!(outdated("@\"%LOCALAPPDATA%\\Burrow\\burrow.exe\" %*\r\n", exe, local));
        assert!(!outdated("@\"D:\\other\\burrow.exe\" %*\r\n", exe, local));
        assert!(!outdated(&batch(exe, local).unwrap(), exe, local));
    }
}
