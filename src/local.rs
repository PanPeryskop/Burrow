use crate::model::{self, AgentKind, Host};
use crate::ssh::{SessState, TermCmd, TermSession};
use anyhow::{anyhow, bail, Result};
use portable_pty::{CommandBuilder, PtySize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct LocalSpec {
    pub kind: AgentKind,
    pub cwd: PathBuf,
    pub prompt: String,
    pub custom: String,
}

impl LocalSpec {
    pub fn title(&self) -> String {
        match self.kind {
            AgentKind::Custom => self.custom.split_whitespace().next().unwrap_or("Command").to_string(),
            k => k.label().to_string(),
        }
    }
}

struct Launch {
    program: PathBuf,
    args: Vec<String>,
    type_prompt: Option<String>,
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
        dirs.push(home.join(".npm-global").join("bin"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let mut exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()).split(';').filter(|e| !e.is_empty()).map(|e| e.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    if exts.iter().any(|e| !e.is_empty() && name.to_lowercase().ends_with(e.as_str())) {
        exts.insert(0, String::new());
    }
    for dir in search_dirs() {
        for ext in &exts {
            let p = dir.join(format!("{name}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn npm_script(shim: &Path, package: &str, files: &[&str]) -> Option<PathBuf> {
    let base = shim.parent()?.join("node_modules").join(package);
    files.iter().map(|f| base.join(f)).find(|p| p.is_file())
}

fn resolve(name: &str, package: Option<(&str, &[&str])>, mut args: Vec<String>, prompt: &str, prompt_flag: Option<&str>) -> Result<Launch> {
    let prompt_args: Vec<String> = match (prompt.is_empty(), prompt_flag) {
        (true, _) => vec![],
        (false, Some(flag)) => vec![flag.to_string(), prompt.to_string()],
        (false, None) => vec![prompt.to_string()],
    };
    let found = find_program(name).ok_or_else(|| anyhow!("“{name}” was not found on this computer"))?;
    let ext = found.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let shim = cfg!(windows) && (ext == "cmd" || ext == "bat" || ext == "ps1");
    if !shim {
        args.splice(0..0, prompt_args);
        return Ok(Launch { program: found, args, type_prompt: None });
    }
    if let (Some((pkg, files)), Some(node)) = (package, find_program("node")) {
        if let Some(script) = npm_script(&found, pkg, files) {
            let mut all = vec![script.to_string_lossy().to_string()];
            all.extend(prompt_args);
            all.extend(args);
            return Ok(Launch { program: node, args: all, type_prompt: None });
        }
    }
    let mut all = vec!["/C".to_string(), found.to_string_lossy().to_string()];
    all.extend(args);
    Ok(Launch { program: PathBuf::from("cmd.exe"), args: all, type_prompt: (!prompt.is_empty()).then(|| prompt.to_string()) })
}

fn claude_mcp_config(exe: &str) -> Result<Vec<String>> {
    if crate::integrations::claude_has_burrow(exe) {
        return Ok(vec![]);
    }
    let path = model::data_dir().join("agent-mcp.json");
    let cfg = serde_json::json!({"mcpServers": {"burrow": {"command": exe, "args": ["--mcp"]}}});
    std::fs::write(&path, serde_json::to_string_pretty(&cfg)?)?;
    Ok(vec!["--mcp-config".into(), path.to_string_lossy().to_string()])
}

fn codex_mcp_config(exe: &str) -> Vec<String> {
    if crate::integrations::codex_has_burrow(exe) {
        return vec![];
    }
    let command = serde_json::to_string(exe).unwrap_or_default();
    vec!["-c".into(), format!("mcp_servers.burrow.command={command}"), "-c".into(), "mcp_servers.burrow.args=[\"--mcp\"]".into()]
}

pub fn valid_model(name: &str) -> bool {
    name.trim().chars().all(|c| c.is_ascii_alphanumeric() || "-._:/@[]".contains(c))
}

pub fn headless(kind: AgentKind, model_name: &str, answer_file: &Path) -> Result<(PathBuf, Vec<String>)> {
    if !valid_model(model_name) {
        bail!("The AI model name can only use letters, digits and - . _ : / @ (got “{}”)", model_name.trim());
    }
    let model_args = |flag: &str| -> Vec<String> {
        if model_name.trim().is_empty() {
            vec![]
        } else {
            vec![flag.to_string(), model_name.trim().to_string()]
        }
    };
    let l = match kind {
        AgentKind::ClaudeCode => {
            let mut args: Vec<String> = ["-p", "--output-format", "text", "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"].iter().map(|s| s.to_string()).collect();
            args.extend(model_args("--model"));
            resolve("claude", Some(("@anthropic-ai/claude-code", &["cli.js"])), args, "", None)?
        }
        AgentKind::Codex => {
            let mut args: Vec<String> = ["exec", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "--color", "never"].iter().map(|s| s.to_string()).collect();
            for name in crate::integrations::codex_mcp_names(&crate::integrations::codex_config_text()) {
                let key = if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { name } else { format!("\"{}\"", name.replace('"', "")) };
                args.push("-c".into());
                args.push(format!("mcp_servers.{key}.enabled=false"));
            }
            args.extend(model_args("--model"));
            args.push("-o".into());
            args.push(answer_file.to_string_lossy().to_string());
            args.push("-".into());
            resolve("codex", Some(("@openai/codex", &["bin/codex.js", "bin/codex"])), args, "", None)?
        }
        _ => bail!("Pick Claude Code or Codex for the AI helper in Settings"),
    };
    Ok((l.program, l.args))
}

fn launch(spec: &LocalSpec, exe: &str) -> Result<Launch> {
    let prompt = spec.prompt.trim();
    match spec.kind {
        AgentKind::ClaudeCode => resolve("claude", Some(("@anthropic-ai/claude-code", &["cli.js"])), claude_mcp_config(exe)?, prompt, None),
        AgentKind::Codex => resolve("codex", Some(("@openai/codex", &["bin/codex.js", "bin/codex"])), codex_mcp_config(exe), prompt, None),
        AgentKind::Antigravity => resolve("agy", None, vec![], prompt, Some("-i")),
        AgentKind::Custom => {
            let words = shell_words::split(&spec.custom).map_err(|e| anyhow!("Could not read the command: {e}"))?;
            let Some((program, args)) = words.split_first() else { bail!("Type the command to run") };
            let mut l = resolve(program, None, args.to_vec(), "", None)?;
            if !prompt.is_empty() {
                l.type_prompt = Some(prompt.to_string());
            }
            Ok(l)
        }
    }
}

pub fn spawn(spec: LocalSpec, exe: String, scrollback: usize, carry: Option<crate::term::Parser>, repaint: impl Fn() + Send + Sync + 'static) -> Arc<TermSession> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let host = Host {
        id: format!("local-{}", uuid::Uuid::new_v4().simple()),
        label: spec.title(),
        address: "this computer".into(),
        color: [217, 119, 87],
        agent_access: false,
        ..Default::default()
    };
    let sess = Arc::new(TermSession {
        id: crate::ssh::next_session_id(),
        host,
        parser: Mutex::new(carry.unwrap_or_else(|| crate::term::parser(32, 120, scrollback))),
        tx,
        state: Mutex::new(SessState::Connecting),
        by_agent: false,
        output_bytes: AtomicU64::new(0),
        last_output: Mutex::new(Instant::now()),
        started: model::now(),
        local: Some(spec.clone()),
        tmux: None,
        observer: Default::default(),
        recorder: Default::default(),
    });
    let s = sess.clone();
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(repaint);
    std::thread::spawn(move || {
        if let Err(e) = run(&s, &spec, &exe, rx, repaint.clone()) {
            s.feed(format!("\x1b[31m{e}\x1b[0m\r\n").as_bytes());
            *s.state.lock() = SessState::Closed(e.to_string());
            repaint();
        }
    });
    sess
}

fn run(s: &Arc<TermSession>, spec: &LocalSpec, exe: &str, mut rx: tokio::sync::mpsc::UnboundedReceiver<TermCmd>, repaint: Arc<dyn Fn() + Send + Sync>) -> Result<()> {
    if !spec.cwd.is_dir() {
        bail!("The folder {} does not exist", spec.cwd.display());
    }
    let l = launch(spec, exe)?;
    let (rows, cols) = s.parser.lock().screen().size();
    let pair = portable_pty::native_pty_system().openpty(PtySize { rows: rows.get(), cols: cols.get(), pixel_width: 0, pixel_height: 0 }).map_err(|e| anyhow!("Could not open a terminal: {e}"))?;
    let mut cmd = CommandBuilder::new(&l.program);
    cmd.args(&l.args);
    cmd.cwd(&spec.cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("BURROW_AGENT", "1");
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| anyhow!("Could not start {}: {e}", l.program.display()))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| anyhow!("{e}"))?;
    let mut writer = pair.master.take_writer().map_err(|e| anyhow!("{e}"))?;
    let master = Arc::new(Mutex::new(Some(pair.master)));
    let mut killer = child.clone_killer();
    *s.state.lock() = SessState::Connected;
    repaint();

    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s2, m2, r2, title, stopped2) = (s.clone(), master.clone(), repaint.clone(), spec.title(), stopped.clone());
    std::thread::spawn(move || {
        let status = child.wait();
        std::thread::sleep(Duration::from_millis(300));
        m2.lock().take();
        let why = match status {
            _ if stopped2.load(Ordering::Relaxed) => format!("{title} stopped"),
            Ok(st) if st.success() => format!("{title} finished"),
            Ok(st) => format!("{title} exited with code {}", st.exit_code()),
            Err(e) => format!("{title} stopped: {e}"),
        };
        s2.feed(format!("\r\n\x1b[90m[{why}. Press Enter or click Reconnect to start it again]\x1b[0m\r\n").as_bytes());
        *s2.state.lock() = SessState::Closed(why);
        r2();
    });

    let m3 = master.clone();
    std::thread::spawn(move || {
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                TermCmd::Data(b) => {
                    if writer.write_all(&b).and_then(|_| writer.flush()).is_err() {
                        break;
                    }
                }
                TermCmd::Resize(c, r) => {
                    if let Some(m) = m3.lock().as_ref() {
                        let _ = m.resize(PtySize { rows: r, cols: c, pixel_width: 0, pixel_height: 0 });
                    }
                }
                TermCmd::Close => break,
            }
        }
        stopped.store(true, Ordering::Relaxed);
        let _ = killer.kill();
    });

    if let Some(text) = l.type_prompt {
        let s3 = s.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(100));
                let got = s3.output_bytes.load(Ordering::Relaxed) > 0;
                if got && s3.last_output.lock().elapsed() > Duration::from_millis(1500) {
                    break;
                }
            }
            s3.send(text.replace('\n', " "));
            std::thread::sleep(Duration::from_millis(150));
            s3.send("\r");
        });
    }

    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let reply = s.feed(&buf[..n]);
        if !reply.is_empty() {
            s.send(reply);
        }
        s.output_bytes.fetch_add(n as u64, Ordering::Relaxed);
        *s.last_output.lock() = Instant::now();
        repaint();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_names_cannot_carry_commands() {
        for ok in ["", "sonnet", "claude-sonnet-4-5", "gpt-5.1", "openai/gpt-oss:20b", "model@v2"] {
            assert!(super::valid_model(ok), "{ok}");
        }
        for bad in ["sonnet & calc", "x|y", "a\"b", "%PATH%", "x^y", "m;rm"] {
            assert!(!super::valid_model(bad), "{bad}");
        }
    }

    use super::*;

    #[test]
    fn titles() {
        let mut spec = LocalSpec { kind: AgentKind::ClaudeCode, cwd: PathBuf::from("."), prompt: String::new(), custom: String::new() };
        assert_eq!(spec.title(), "Claude Code");
        spec.kind = AgentKind::Custom;
        spec.custom = "aider --model sonnet".into();
        assert_eq!(spec.title(), "aider");
    }

    #[test]
    fn runs_a_program_in_a_pty() {
        let custom = if cfg!(windows) { "cmd /C echo burrow-pty-ok" } else { "sh -c 'echo burrow-pty-ok'" };
        let spec = LocalSpec { kind: AgentKind::Custom, cwd: std::env::temp_dir(), prompt: String::new(), custom: custom.into() };
        let s = spawn(spec, "burrow".into(), 100, None, || {});
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) && !matches!(s.state(), SessState::Closed(_)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(matches!(s.state(), SessState::Closed(_)), "process did not finish");
        assert!(s.screen_text().contains("burrow-pty-ok"), "{}", s.screen_text());
    }

    #[test]
    fn missing_programs_are_reported() {
        assert!(find_program("burrow-surely-not-installed-xyz").is_none());
        let spec = LocalSpec { kind: AgentKind::Custom, cwd: std::env::temp_dir(), prompt: String::new(), custom: "burrow-surely-not-installed-xyz".into() };
        assert!(launch(&spec, "burrow").is_err());
    }
}
