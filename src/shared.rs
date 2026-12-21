//! State shared between the window and the local "app bridge" that lets the MCP
//! server (agents) see and drive the terminals and tunnels open in the window.

use crate::model::{self, Host, Vault};
use crate::ssh::{self, ActiveForward, AppEvent, SessState, TermSession};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};
use parking_lot::Mutex;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub enum UiRequest {
    FocusSession(u64),
    OpenSftp(String),
    Link(crate::links::Link, bool),
}

const LONGEST_REQUEST: usize = 16 * 1024 * 1024;
pub const APPROVAL_WAIT: Duration = Duration::from_secs(180);
pub const REPEAT_MINUTES: u64 = 15;

#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Once,
    Repeat,
    No,
    Late,
}

#[derive(Clone)]
pub struct Approval {
    pub call: String,
    pub id: u64,
    pub tool: String,
    pub summary: String,
    pub details: String,
    pub warning: String,
    pub hosts: String,
    pub production: bool,
    pub repeat: bool,
    pub until: Instant,
    pub reply: mpsc::Sender<Answer>,
}

pub struct Shared {
    pub rt: tokio::runtime::Handle,
    pub sessions: Mutex<Vec<Arc<TermSession>>>,
    pub forwards: Mutex<Vec<ActiveForward>>,
    pub events: mpsc::Sender<AppEvent>,
    pub ctx: egui::Context,
    pub requests: Mutex<Vec<UiRequest>>,
    pub scrollback: AtomicUsize,
    pub bridge_port: Mutex<Option<u16>>,
    pub approvals: Mutex<Vec<Approval>>,
    pub locked: AtomicU8,
}

pub const UNLOCKED: u8 = 0;
pub const LOCKED: u8 = 1;
pub const LOCKED_WITHOUT_AGENTS: u8 = 2;
const LOCKED_TEXT: &str = "Burrow is locked. Ask the user to unlock it.";

impl Shared {
    pub fn open_session(self: &Arc<Self>, host: Host, vault: Vault, by_agent: bool, initial: Option<String>, tmux: Option<String>) -> Arc<TermSession> {
        self.open_session_with(host, vault, by_agent, initial, tmux, None)
    }

    pub fn open_session_with(self: &Arc<Self>, host: Host, vault: Vault, by_agent: bool, initial: Option<String>, tmux: Option<String>, carry: Option<crate::term::Parser>) -> Arc<TermSession> {
        let ctx = self.ctx.clone();
        let sess = ssh::spawn_session(
            &self.rt,
            host,
            vault,
            120,
            32,
            self.scrollback.load(Ordering::Relaxed),
            self.events.clone(),
            move || ctx.request_repaint(),
            by_agent,
            tmux,
            carry,
        );
        if let Some(cmd) = initial {
            sess.send(format!("{cmd}\r"));
        }
        self.sessions.lock().push(sess.clone());
        self.ctx.request_repaint();
        sess
    }

    pub fn open_local(self: &Arc<Self>, spec: crate::local::LocalSpec, carry: Option<crate::term::Parser>) -> Arc<TermSession> {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "burrow".into());
        let ctx = self.ctx.clone();
        let sess = crate::local::spawn(spec, exe, self.scrollback.load(Ordering::Relaxed), carry, move || ctx.request_repaint());
        self.sessions.lock().push(sess.clone());
        self.ctx.request_repaint();
        sess
    }

    pub fn session(&self, id: u64) -> Option<Arc<TermSession>> {
        self.sessions.lock().iter().find(|s| s.id == id).cloned()
    }

    pub fn close_session(&self, id: u64) {
        let removed = {
            let mut v = self.sessions.lock();
            v.iter().position(|s| s.id == id).map(|pos| v.remove(pos))
        };
        if let Some(s) = removed {
            crate::record::stop_async(&s);
            let _ = s.tx.send(ssh::TermCmd::Close);
        }
    }

    pub fn forward_running(&self, id: &str) -> bool {
        self.forwards
            .lock()
            .iter()
            .any(|f| f.forward.id == id && f.running.load(Ordering::Relaxed))
    }

    pub fn start_forward(&self, fwd: model::PortForward, vault: Vault, by_agent: bool) -> Result<()> {
        if self.forward_running(&fwd.id) {
            bail!("“{}” is already running", fwd.name);
        }
        let ctx = self.ctx.clone();
        let af = ssh::start_forward(&self.rt, fwd.clone(), vault, self.events.clone(), move || ctx.request_repaint(), by_agent);
        let mut v = self.forwards.lock();
        v.retain(|f| f.forward.id != fwd.id);
        v.push(af);
        Ok(())
    }

    pub fn stop_forward(&self, id: &str) {
        let mut v = self.forwards.lock();
        for f in v.iter() {
            if f.forward.id == id {
                f.stop.notify_one();
                f.stop.notify_waiters();
            }
        }
        v.retain(|f| f.forward.id != id || f.running.load(Ordering::Relaxed));
    }

    pub fn forward_status(&self, id: &str) -> Option<(bool, String, usize)> {
        self.forwards.lock().iter().find(|f| f.forward.id == id).map(|f| {
            (
                f.running.load(Ordering::Relaxed),
                f.status.lock().clone(),
                f.connections.load(Ordering::Relaxed),
            )
        })
    }
}

// ---------- the bridge ----------

#[derive(serde::Serialize, serde::Deserialize)]
pub struct BridgeInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

pub fn start_bridge(shared: Arc<Shared>) {
    let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(l) => l,
        Err(_) => return,
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let token = uuid::Uuid::new_v4().simple().to_string();
    let info = BridgeInfo { port, token: token.clone(), pid: std::process::id() };
    let _ = crate::secure::write_private_atomic(&model::bridge_path(), serde_json::to_string(&info).unwrap_or_default().as_bytes());
    *shared.bridge_port.lock() = Some(port);
    std::thread::spawn(move || {
        let active = Arc::new(AtomicU64::new(0));
        for stream in listener.incoming().flatten() {
            if active.load(Ordering::Relaxed) >= 64 {
                continue;
            }
            let shared = shared.clone();
            let token = token.clone();
            let active = active.clone();
            active.fetch_add(1, Ordering::Relaxed);
            std::thread::spawn(move || {
                struct Guard(Arc<AtomicU64>);
                impl Drop for Guard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                let _guard = Guard(active);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => return,
                };
                let mut reader = BufReader::new(stream);
                loop {
                    let mut buf = Vec::new();
                    let mut limited = (&mut reader).take(LONGEST_REQUEST as u64 + 1);
                    let Ok(n) = limited.read_until(b'\n', &mut buf) else { break };
                    if n == 0 || buf.len() > LONGEST_REQUEST {
                        break;
                    }
                    let Ok(line) = String::from_utf8(buf) else { break };
                    let resp = match serde_json::from_str::<Value>(line.trim_end()) {
                        Ok(req) if req["token"].as_str() == Some(token.as_str()) => {
                            let method = req["method"].as_str().unwrap_or("").to_string();
                            if method == "console_run" {
                                crate::cli::run_in_window(&shared, &req["params"], reader, writer);
                                return;
                            }
                            match handle(&shared, &method, &req["params"]) {
                                Ok(v) => json!({"ok": true, "result": v}),
                                Err(e) => json!({"ok": false, "error": e.to_string()}),
                            }
                        }
                        Ok(_) => json!({"ok": false, "error": "bad token"}),
                        Err(e) => json!({"ok": false, "error": e.to_string()}),
                    };
                    if writeln!(writer, "{resp}").is_err() {
                        break;
                    }
                }
            });
        }
    });
}

pub fn remove_bridge_file() {
    if let Ok(s) = std::fs::read_to_string(model::bridge_path()) {
        if let Ok(info) = serde_json::from_str::<BridgeInfo>(&s) {
            if info.pid == std::process::id() {
                let _ = std::fs::remove_file(model::bridge_path());
            }
        }
    }
}

fn session_json(s: &TermSession) -> Value {
    let state = match s.state() {
        SessState::Connecting => "connecting".to_string(),
        SessState::Connected => "connected".to_string(),
        SessState::Closed(w) => format!("closed: {w}"),
    };
    json!({
        "session_id": s.id,
        "host": s.host.display_name(),
        "host_id": s.host.id,
        "target": s.host.target(),
        "state": state,
        "opened_by_agent": s.by_agent,
        "started": s.started,
    })
}

fn get_session(shared: &Shared, p: &Value) -> Result<Arc<TermSession>> {
    let id = p["session_id"].as_u64().ok_or_else(|| anyhow!("session_id is required"))?;
    shared.session(id).ok_or_else(|| anyhow!("No open terminal with id {id}. Use app_list_terminals."))
}

fn key_seq(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().as_str() {
        "enter" => "\r",
        "tab" => "\t",
        "escape" | "esc" => "\x1b",
        "backspace" => "\x7f",
        "up" => "\x1b[A",
        "down" => "\x1b[B",
        "right" => "\x1b[C",
        "left" => "\x1b[D",
        "ctrl-c" => "\x03",
        "ctrl-d" => "\x04",
        "ctrl-z" => "\x1a",
        "ctrl-l" => "\x0c",
        "ctrl-a" => "\x01",
        "ctrl-e" => "\x05",
        "ctrl-u" => "\x15",
        "ctrl-r" => "\x12",
        "ctrl-x" => "\x18",
        "ctrl-o" => "\x0f",
        "ctrl-w" => "\x17",
        "q" => "q",
        _ => return None,
    })
}

/// Wait until the terminal has been quiet for `idle` (after some output), or `timeout`.
pub fn wait_idle(s: &TermSession, before: u64, idle: Duration, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let got = s.output_bytes.load(Ordering::Relaxed) > before;
        let quiet = s.last_output.lock().elapsed() >= idle;
        if got && quiet {
            return true;
        }
        if !matches!(s.state(), SessState::Connecting | SessState::Connected) {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
    }
}

fn tell_when_locked(shared: &Shared) {
    if shared.locked.load(Ordering::Relaxed) != UNLOCKED {
        crate::alerts::notify("An AI agent waits for your answer", "Unlock Burrow to allow or deny it.");
    }
}

fn handle(shared: &Arc<Shared>, method: &str, p: &Value) -> Result<Value> {
    let closed = shared.locked.load(Ordering::Relaxed) == LOCKED_WITHOUT_AGENTS;
    match method {
        "locked" => Ok(json!(closed)),
        "open_link" => {
            let link = crate::links::Link::parse(p["link"].as_str().unwrap_or(""))?;
            shared.requests.lock().push(UiRequest::Link(link, p["trusted"].as_bool() == Some(true)));
            shared.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            shared.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            shared.ctx.request_repaint();
            Ok(json!({}))
        }
        _ if closed => Err(anyhow!(LOCKED_TEXT)),
        "agent_call" => Ok(shared.rt.block_on(crate::mcp::call_in_window(p))),
        "agent_left" => {
            crate::mcp::leave_window(p["session"].as_str().unwrap_or(""));
            Ok(json!({}))
        }
        "cancel" => {
            let call = p["call"].as_str().unwrap_or("");
            crate::mcp::mark_cancelled(call);
            shared.approvals.lock().retain(|a| a.call != call);
            shared.ctx.request_repaint();
            Ok(json!({}))
        }
        "confirm_identity" => {
            tell_when_locked(shared);
            let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
            let q = crate::ask::Question::NewServer { server: text("server"), key_type: text("key_type"), fingerprint: text("fingerprint") };
            Ok(json!({"trusted": shared.rt.block_on(crate::ask::ask(q)).is_some()}))
        }
        "console_list" => {
            if shared.locked.load(Ordering::Relaxed) != UNLOCKED {
                bail!("Burrow is locked. Unlock its window first.");
            }
            Ok(json!(Vault::try_load()?.hosts.iter().map(|h| (h.display_name(), h.target())).collect::<Vec<_>>()))
        }
        "status" => Ok(json!({
            "locked": shared.locked.load(Ordering::Relaxed) != UNLOCKED,
            "app": model::APP_NAME,
            "open_terminals": shared.sessions.lock().len(),
            "active_forwards": shared.forwards.lock().iter().filter(|f| f.running.load(Ordering::Relaxed)).count(),
        })),
        "list_sessions" => Ok(Value::Array(shared.sessions.lock().iter().map(|s| session_json(s)).collect())),
        "open_terminal" => {
            let vault = Vault::load();
            let r = p["host"].as_str().unwrap_or("");
            let host = vault.find_host(r).cloned().ok_or_else(|| anyhow!("No saved host matches “{r}”"))?;
            let initial = p["command"].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let s = shared.open_session(host, vault, true, initial, None);
            shared.requests.lock().push(UiRequest::FocusSession(s.id));
            // give it a moment to connect so the agent gets a useful answer
            let start = Instant::now();
            while matches!(s.state(), SessState::Connecting) && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(100));
            }
            if s.state() == SessState::Connected {
                wait_idle(&s, 0, Duration::from_millis(700), Duration::from_secs(5));
            }
            let mut v = session_json(&s);
            v["screen"] = json!(s.screen_text());
            Ok(v)
        }
        "send_input" => {
            let s = get_session(shared, p)?;
            let before = s.output_bytes.load(Ordering::Relaxed);
            if let Some(t) = p["text"].as_str() {
                s.send(t.replace("\r\n", "\r").replace('\n', "\r"));
            }
            if let Some(keys) = p["keys"].as_array() {
                for k in keys.iter().filter_map(|k| k.as_str()) {
                    let seq = key_seq(k).ok_or_else(|| anyhow!("Unknown key “{k}”"))?;
                    s.send(seq);
                }
            }
            if p["enter"].as_bool().unwrap_or(false) {
                s.send("\r");
            }
            let wait = p["wait_ms"].as_u64().unwrap_or(600);
            wait_idle(&s, before, Duration::from_millis(400), Duration::from_millis(wait.max(100)));
            Ok(json!({"screen": s.screen_text()}))
        }
        "read_terminal" => {
            let s = get_session(shared, p)?;
            let lines = p["scrollback_lines"].as_u64().unwrap_or(0) as usize;
            let mut v = session_json(&s);
            v["input_line"] = json!(crate::term::input_line(s.parser.lock().screen()));
            v["text"] = json!(if lines > 0 { s.text_with_scrollback(lines) } else { s.screen_text() });
            Ok(v)
        }
        "run_in_terminal" => {
            let s = get_session(shared, p)?;
            let cmd = p["command"].as_str().ok_or_else(|| anyhow!("command is required"))?;
            let timeout = p["timeout_secs"].as_u64().unwrap_or(30);
            let idle = p["idle_ms"].as_u64().unwrap_or(1200);
            let before = s.output_bytes.load(Ordering::Relaxed);
            s.send(format!("{cmd}\r"));
            let finished = wait_idle(&s, before, Duration::from_millis(idle), Duration::from_secs(timeout));
            Ok(json!({
                "finished": finished,
                "note": if finished { "output went quiet" } else { "still producing output when the wait ended; read again later" },
                "text": s.text_with_scrollback(p["scrollback_lines"].as_u64().unwrap_or(60) as usize),
            }))
        }
        "close_session" => {
            let s = get_session(shared, p)?;
            shared.close_session(s.id);
            Ok(json!({"closed": s.id}))
        }
        "list_forwards" => Ok(Value::Array(
            shared
                .forwards
                .lock()
                .iter()
                .map(|f| {
                    json!({
                        "forward_id": f.forward.id,
                        "name": f.forward.name,
                        "rule": f.forward.describe(),
                        "running": f.running.load(Ordering::Relaxed),
                        "status": f.status.lock().clone(),
                        "open_connections": f.connections.load(Ordering::Relaxed),
                    })
                })
                .collect(),
        )),
        "start_forward" => {
            let vault = Vault::load();
            let r = p["forward"].as_str().unwrap_or("");
            let f = vault.find_forward(r).cloned().ok_or_else(|| anyhow!("No port-forwarding rule matches “{r}”"))?;
            shared.start_forward(f.clone(), vault, true)?;
            let start = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(150));
                let (running, status, _) = shared.forward_status(&f.id).unwrap_or((false, String::new(), 0));
                if !running || status.starts_with("Active") || start.elapsed() > Duration::from_secs(20) {
                    return Ok(json!({"running": running, "status": status}));
                }
            }
        }
        "stop_forward" => {
            let vault = Vault::load();
            let r = p["forward"].as_str().unwrap_or("");
            let f = vault.find_forward(r).cloned().ok_or_else(|| anyhow!("No port-forwarding rule matches “{r}”"))?;
            shared.stop_forward(&f.id);
            Ok(json!({"stopped": f.name}))
        }
        "open_sftp" => {
            let vault = Vault::load();
            let r = p["host"].as_str().unwrap_or("");
            let host = vault.find_host(r).cloned().ok_or_else(|| anyhow!("No saved host matches “{r}”"))?;
            shared.requests.lock().push(UiRequest::OpenSftp(host.id.clone()));
            shared.ctx.request_repaint();
            Ok(json!({"opened": host.display_name()}))
        }
        "approve" => {
            static NEXT_APPROVAL: AtomicU64 = AtomicU64::new(1);
            let id = NEXT_APPROVAL.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel();
            tell_when_locked(shared);
            let call = p["call"].as_str().unwrap_or("").to_string();
            shared.approvals.lock().push(Approval {
                call: call.clone(),
                id,
                tool: p["tool"].as_str().unwrap_or("").to_string(),
                summary: p["summary"].as_str().unwrap_or("").to_string(),
                details: p["details"].as_str().unwrap_or("").to_string(),
                warning: p["warning"].as_str().unwrap_or("").to_string(),
                hosts: p["hosts"].as_str().unwrap_or("").to_string(),
                production: p["production"].as_bool().unwrap_or(false),
                repeat: p["repeat"].as_bool().unwrap_or(false),
                until: Instant::now() + APPROVAL_WAIT,
                reply: tx,
            });
            shared.ctx.request_repaint();
            if crate::mcp::is_cancelled(&call) {
                shared.approvals.lock().retain(|a| a.id != id);
            }
            let answer = rx.recv_timeout(APPROVAL_WAIT).unwrap_or(Answer::Late);
            shared.approvals.lock().retain(|a| a.id != id);
            shared.ctx.request_repaint();
            Ok(json!({"approved": matches!(answer, Answer::Once | Answer::Repeat), "repeat": answer == Answer::Repeat, "late": answer == Answer::Late, "locked": shared.locked.load(Ordering::Relaxed) != UNLOCKED}))
        }
        "notify" => {
            let m = p["message"].as_str().unwrap_or("").to_string();
            let _ = shared.events.send(AppEvent::Toast(format!("\u{EB5A} {m}"), true));
            shared.ctx.request_repaint();
            Ok(json!({"shown": true}))
        }
        _ => Err(anyhow!("unknown method {method}")),
    }
}

pub fn late_text(locked: bool) -> &'static str {
    if locked {
        return "Burrow is locked, so the user could not see the question and nothing was done. Ask them to unlock Burrow and try again.";
    }
    "The user did not answer in time, so nothing was done. Ask them to look at the Burrow window and try again."
}

pub fn refuse_when_locked() -> Result<()> {
    if bridge_call("locked", json!({})).is_ok_and(|v| v.as_bool() == Some(true)) {
        bail!(LOCKED_TEXT);
    }
    Ok(())
}

/// Client side, used by the MCP server process.
pub fn bridge_call(method: &str, params: Value) -> Result<Value> {
    bridge_call_for(method, params, Duration::from_secs(600))
}

pub fn bridge_open(method: &str, params: Value, wait: Option<Duration>) -> Result<std::net::TcpStream> {
    let s = std::fs::read_to_string(model::bridge_path())
        .map_err(|_| anyhow!("The Burrow window is not open. Start the app to use app_* tools (the other tools work without it)."))?;
    let info: BridgeInfo = serde_json::from_str(&s)?;
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", info.port))
        .map_err(|_| anyhow!("The Burrow window is not open (or was closed). Start the app to use app_* tools."))?;
    stream.set_read_timeout(wait)?;
    let req = json!({"token": info.token, "method": method, "params": params});
    let req = req.to_string();
    if req.len() > LONGEST_REQUEST {
        bail!("This is too much at once ({} MB). Send a file with upload instead.", req.len() / (1024 * 1024));
    }
    writeln!(stream, "{req}")?;
    Ok(stream)
}

pub fn bridge_call_for(method: &str, params: Value, wait: Duration) -> Result<Value> {
    let stream = bridge_open(method, params, Some(wait))?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let v: Value = serde_json::from_str(&line)?;
    if v["ok"].as_bool() == Some(true) {
        Ok(v["result"].clone())
    } else {
        Err(anyhow!("{}", v["error"].as_str().unwrap_or("app bridge error")))
    }
}
