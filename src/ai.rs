use crate::model::{AgentKind, AiSettings, Host, Vault};
use anyhow::{anyhow, bail, Result};
use std::io::{Read, Write};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const KINDS: [AgentKind; 2] = [AgentKind::ClaudeCode, AgentKind::Codex];

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Explain(String),
    Command(String),
}

impl Ask {
    pub fn title(&self) -> String {
        match self {
            Ask::Explain(t) => {
                let first = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                format!("Explain: {}", first.chars().take(80).collect::<String>())
            }
            Ask::Command(q) => q.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub text: String,
    pub command: Option<String>,
}

#[derive(Default)]
pub struct Job {
    pub ask: Option<Ask>,
    pub started: Option<Instant>,
    pub result: Option<std::result::Result<Answer, String>>,
}

#[derive(Default)]
pub struct AiState {
    pub input: String,
    pub focus: bool,
    pub pending: Option<(u64, Ask)>,
    pub job: Arc<Mutex<Job>>,
    pub os: Arc<Mutex<std::collections::HashMap<String, String>>>,
}

impl AiState {
    pub fn busy(&self) -> bool {
        let j = self.job.lock();
        j.started.is_some() && j.result.is_none()
    }
}

const SECRET_RULES: &[&str] = &[
    r#"(?i)((?:[a-z0-9_.\-]*(?:password|passwd|passphrase|passwort|haslo|pwd|secret|token|credential|api[_-]?key|access[_-]?key|private[_-]?key|encryption[_-]?key|auth[_-]?key)[a-z0-9_\-]*|[a-z0-9_]*(?:_pass|_pw|requirepass|masterauth))["']?\s*(?:=>|[:=])\s*)("(?:[^"\\]|\\.)*"|'[^']*'|[^\s"',;&|]+)"#,
    r#"(?i)(\bauthorization["']?\s*[:=]?\s*["']?(?:(?:bearer|basic|token|digest)\s+)?)([^\s"']+)"#,
    r#"(?i)(\bbearer\s+)([a-z0-9._~+/=\-]{6,})"#,
    r#"([a-zA-Z][a-zA-Z0-9+.\-]*://[^\s/:@"']*:)([^\s@/"']+)(@)"#,
    r#"(?i)(\s--?(?:password|passwd|pass|passphrase|secret|token|api-?key|auth|access-token|secret-key|requirepass)[=\s]\s*)("(?:[^"\\]|\\.)*"|'[^']*'|[^\s"';&|]+)"#,
    r#"(\bsshpass\s+-p\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:mysql|mysqldump|mysqladmin|mysqlimport|mariadb|mariadb-dump|mariadb-admin)\b[^|;&]*?\s-p)("[^"]*"|'[^']*'|[^\s"'][^\s]*)"#,
    r#"(\bredis-cli\b[^|;&]*?\s-a\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:curl|http|https|wget)\b[^|;&]*?\s(?:-u|--user|-a|--auth|--proxy-user)[=\s]\s*["']?[^\s:"']+:)([^\s"']+)"#,
    r#"(\bhtpasswd\s+(?:-\S+\s+)*-\w*b\w*\s+(?:-\S+\s+)*(?:\S+\s+)?\S+\s+)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:echo|printf)\s+(?:-\w+\s+)*)("[^"]*"|'[^']*'|[^\s|]+)(\s*\|\s*(?:sudo\s+)?(?:chpasswd|passwd|sudo\s+-S|docker\s+login|podman\s+login|gh\s+auth|cryptsetup))"#,
    r#"(?i)(\bidentified\s+(?:with\s+\S+\s+)?by\s+)("[^"]*"|'[^']*')"#,
    r#"(?i)(\b(?:with\s+)?password\s+)("[^"]+"|'[^']+')"#,
    r#"(\b(?:docker|podman)\s+login\b[^|;&]*?\s-p\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\bpass:)([^\s"']+)"#,
    r#"(?i)([?&](?:key|sig|signature|code|auth|sv|token)=)([^\s&"']+)"#,
];

fn secret_rules() -> &'static [regex_lite::Regex] {
    static RULES: std::sync::OnceLock<Vec<regex_lite::Regex>> = std::sync::OnceLock::new();
    RULES.get_or_init(|| SECRET_RULES.iter().filter_map(|r| regex_lite::Regex::new(r).ok()).collect())
}

const SECRET_PREFIXES: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "sk-", "sk_live_", "sk_test_", "rk_live_", "xoxb-", "xoxp-", "xoxa-", "AKIA", "ASIA", "AIza", "eyJ"];

fn looks_secret_word(w: &str) -> bool {
    let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
    core.len() >= 16 && SECRET_PREFIXES.iter().any(|p| core.starts_with(p))
}

fn redact_line(line: &str) -> String {
    let mut text = line.to_string();
    for rule in secret_rules() {
        text = rule
            .replace_all(&text, |c: &regex_lite::Captures| {
                let after = c.get(3).map_or("", |m| m.as_str());
                format!("{}[hidden]{after}", &c[1])
            })
            .into_owned();
    }
    let mut out = String::new();
    let mut piece = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() || matches!(ch, '/' | '@' | ':' | '=' | '?' | '&' | ',' | ';' | '"' | '\'' | '(' | ')') {
            out.push_str(if looks_secret_word(&piece) { "[hidden]" } else { &piece });
            piece.clear();
            out.push(ch);
        } else {
            piece.push(ch);
        }
    }
    out.push_str(if looks_secret_word(&piece) { "[hidden]" } else { &piece });
    out
}

pub fn redact(text: &str) -> String {
    let mut out = vec![];
    let mut in_key = false;
    for line in text.lines() {
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            in_key = true;
            out.push("[private key hidden]".to_string());
            continue;
        }
        if in_key {
            if line.contains("-----END") {
                in_key = false;
            }
            continue;
        }
        out.push(redact_line(line));
    }
    out.join("\n")
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let mut v: Vec<&str> = all[all.len().saturating_sub(lines)..].to_vec();
    while v.first().is_some_and(|l| l.trim().is_empty()) {
        v.remove(0);
    }
    v.join("\n").trim_end().to_string()
}

pub fn prompt(ask: &Ask, host: &str, os: &str, screen: &str) -> String {
    let place = if os.is_empty() { format!("the server \"{host}\"") } else { format!("the server \"{host}\" ({os})") };
    match ask {
        Ask::Explain(text) => format!(
            "You help someone who is working in an SSH terminal on {place}.\n\
             Explain the terminal text below in plain, simple language, in at most six short sentences. If it shows an error, say what caused it and how to fix it.\n\
             If one shell command would fix it or is the obvious next step, end your reply with a separate line of the form:\n\
             COMMAND: <the command>\n\
             Answer in the language the person most likely uses. No Markdown headings. Do not run anything yourself.\n\n\
             Terminal text:\n<<<\n{}\n>>>\n",
            redact(&tail(text, 120))
        ),
        Ask::Command(request) => format!(
            "You help someone who is working in an SSH terminal on {place}.\n\
             Write one shell command for this request: {}\n\n\
             The last lines of their terminal, for context:\n<<<\n{}\n>>>\n\n\
             Reply with exactly two lines and nothing else:\n\
             COMMAND: <the command on one line>\n\
             WHY: <one short sentence on what it does, and anything risky about it>\n\
             Do not run anything yourself.",
            redact(request.trim()),
            redact(&tail(screen, 30))
        ),
    }
}

fn clean_command(c: &str) -> String {
    let c = c.trim();
    let c = c.strip_prefix("```bash").or_else(|| c.strip_prefix("```sh")).or_else(|| c.strip_prefix("```")).unwrap_or(c);
    let c = c.strip_suffix("```").unwrap_or(c).trim();
    let c = if c.len() >= 2 && c.starts_with('`') && c.ends_with('`') { &c[1..c.len() - 1] } else { c };
    c.trim().to_string()
}

pub fn parse(reply: &str) -> Answer {
    let mut command = None;
    let mut text = vec![];
    let mut fence: Option<Vec<String>> = None;
    let mut fenced = vec![];
    for line in reply.lines() {
        let t = line.trim();
        if let Some(f) = fence.as_mut() {
            if t.starts_with("```") {
                fenced.push(f.join("\n"));
                fence = None;
            } else {
                f.push(line.to_string());
            }
            continue;
        }
        if t.starts_with("```") {
            fence = Some(vec![]);
            continue;
        }
        let up = t.to_uppercase();
        if up.starts_with("COMMAND:") {
            let c = clean_command(&t[8..]);
            if !c.is_empty() {
                command = Some(c);
            }
        } else if up.starts_with("WHY:") {
            text.push(t[4..].trim().to_string());
        } else {
            text.push(line.trim_end().to_string());
        }
    }
    if command.is_none() {
        command = fenced.into_iter().map(|f| clean_command(&f)).find(|f| !f.is_empty() && !f.contains('\n'));
    }
    let text = text.join("\n").trim().replace("**", "");
    Answer { text, command }
}

pub fn check_kind(kind: AgentKind) -> Option<&'static str> {
    if !KINDS.contains(&kind) {
        return Some("Pick Claude Code or Codex for the AI helper in Settings.");
    }
    let name = if kind == AgentKind::ClaudeCode { "claude" } else { "codex" };
    if crate::local::find_program(name).is_none() {
        return Some(if kind == AgentKind::ClaudeCode { "Claude Code is not installed: npm install -g @anthropic-ai/claude-code" } else { "Codex is not installed: npm install -g @openai/codex" });
    }
    None
}

pub fn run(settings: &AiSettings, prompt: &str) -> Result<String> {
    if let Some(problem) = check_kind(settings.kind) {
        bail!("{problem}");
    }
    let dir = std::env::temp_dir().join("burrow-ai");
    std::fs::create_dir_all(&dir)?;
    let answer_file = dir.join(format!("answer-{}.txt", uuid::Uuid::new_v4().simple()));
    let (program, args) = crate::local::headless(settings.kind, &settings.model, &answer_file)?;
    let mut cmd = std::process::Command::new(&program);
    cmd.args(&args).current_dir(&dir).env("BURROW_AI_HELPER", "1").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| anyhow!("Could not start {}: {e}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes())?;
    }
    let mut stdout = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let mut stderr = child.stderr.take().ok_or_else(|| anyhow!("no output"))?;
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = std::fs::remove_file(&answer_file);
            bail!("The AI took longer than two minutes to answer");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = out_t.join().unwrap_or_default();
    let err = err_t.join().unwrap_or_default();
    let from_file = std::fs::read_to_string(&answer_file).ok();
    let _ = std::fs::remove_file(&answer_file);
    let reply = from_file.filter(|s| !s.trim().is_empty()).unwrap_or(out);
    if !status.success() || reply.trim().is_empty() {
        let msg = err.lines().chain(reply.lines()).map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no answer").to_string();
        bail!("{}: {msg}", settings.kind.label());
    }
    Ok(reply)
}

fn detect_os(rt: &tokio::runtime::Handle, host: &Host, vault: &Vault) -> String {
    let fut = async {
        let c = crate::ssh::connect(host, vault).await?;
        let r = crate::ssh::exec(&c.handle, "(. /etc/os-release 2>/dev/null && printf '%s' \"$PRETTY_NAME\") || uname -sr", Duration::from_secs(8), None).await?;
        Ok::<String, anyhow::Error>(r.stdout.trim().to_string())
    };
    rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), fut).await }).ok().and_then(|r| r.ok()).unwrap_or_default()
}

pub struct Request {
    pub settings: AiSettings,
    pub host: Host,
    pub vault: Vault,
    pub screen: String,
    pub ask: Ask,
}

pub fn start(state: &AiState, rt: &tokio::runtime::Handle, ctx: &egui::Context, req: Request) {
    let Request { settings, host, vault, screen, ask } = req;
    {
        let mut j = state.job.lock();
        *j = Job { ask: Some(ask.clone()), started: Some(Instant::now()), result: None };
    }
    let (job, os_cache, rt, ctx) = (state.job.clone(), state.os.clone(), rt.clone(), ctx.clone());
    std::thread::spawn(move || {
        let os = {
            let known = os_cache.lock().get(&host.id).cloned();
            match known {
                Some(o) => o,
                None => {
                    let o = detect_os(&rt, &host, &vault);
                    if !o.is_empty() {
                        os_cache.lock().insert(host.id.clone(), o.clone());
                    }
                    o
                }
            }
        };
        let p = prompt(&ask, &host.display_name(), &os, &screen);
        let res = run(&settings, &p).map(|r| parse(&r)).map_err(|e| e.to_string());
        let mut j = job.lock();
        if j.ask.as_ref() == Some(&ask) {
            j.result = Some(res);
        }
        ctx.request_repaint();
    });
}

pub fn panel(app: &mut crate::app::App, ui: &mut egui::Ui, s: &Arc<crate::ssh::TermSession>) {
    use crate::ui::{self as kit, pal};
    use egui::RichText;
    let settings = app.vault.settings.ai.clone();
    ui.horizontal(|ui| {
        ui.label(RichText::new(egui_phosphor::regular::SPARKLE).size(17.0).color(pal::ACCENT()));
        ui.label(RichText::new("AI helper").strong().size(15.0).color(pal::TEXT()));
    });
    let model = if settings.model.trim().is_empty() { String::new() } else { format!(" · {}", settings.model.trim()) };
    ui.label(RichText::new(format!("{}{model}", settings.kind.label())).size(11.5).color(pal::MUTED()));
    ui.add_space(8.0);
    if let Some(problem) = check_kind(settings.kind) {
        ui.label(RichText::new(problem).size(12.0).color(pal::WARN()));
        if ui.button("Open settings").clicked() {
            app.active = 0;
            app.page = crate::app::Page::Settings;
            app.pages.settings_tab = crate::pages::SettingsTab::Ai;
        }
        return;
    }
    if !settings.notice_seen {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Before you start").strong().color(pal::TEXT()));
            ui.add_space(4.0);
            ui.label(RichText::new(format!("The helper sends what you ask about and the last lines of this terminal to {} on this computer, which passes them to its AI service. Passwords, tokens and private keys are hidden first, but keep an eye on what is on screen.", settings.kind.label())).size(12.0).color(pal::MUTED()));
            ui.add_space(8.0);
            if ui.add(kit::primary_button("Got it")).clicked() {
                app.vault.settings.ai.notice_seen = true;
                app.dirty = true;
                if let Some((sid, ask)) = app.ai.pending.take() {
                    app.ask_ai(sid, ask);
                }
            }
        });
        return;
    }
    let busy = app.ai.busy();
    let mut ask: Option<Ask> = None;
    let w = ui.available_width();
    let resp = ui.add(egui::TextEdit::multiline(&mut app.ai.input).hint_text("Describe a command, e.g. \"find files over 1 GB in /var\"").desired_rows(2).desired_width(w).return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter)));
    if std::mem::take(&mut app.ai.focus) {
        resp.request_focus();
    }
    let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
    if enter {
        app.ai.input = app.ai.input.trim_end_matches('\n').to_string();
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let can = !busy && !app.ai.input.trim().is_empty();
        if ui.add_enabled(can, kit::primary_button("Write command")).clicked() || (enter && can) {
            ask = Some(Ask::Command(app.ai.input.trim().to_string()));
        }
        if ui.add_enabled(!busy, egui::Button::new("Explain screen")).on_hover_text("Explain what the terminal shows right now. Tip: select text and right-click to explain only that.").clicked() {
            ask = Some(Ask::Explain(s.text_with_scrollback(60)));
        }
    });
    ui.label(RichText::new("Enter to send · Shift+Enter for a new line").size(11.0).color(pal::MUTED()));
    ui.add_space(10.0);
    let (title, started, result) = {
        let j = app.ai.job.lock();
        (j.ask.as_ref().map(|a| a.title()), j.started, j.result.clone())
    };
    let mut insert: Option<String> = None;
    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
        let Some(title) = title else {
            ui.label(RichText::new("Try").size(12.0).color(pal::MUTED()));
            for ex in ["Show what uses the most disk space", "Follow the nginx error log", "List services that failed to start", "Which process listens on port 8080?"] {
                if ui.add(egui::Button::new(RichText::new(ex).size(12.5)).wrap()).clicked() && !busy {
                    app.ai.input = ex.to_string();
                    ask = Some(Ask::Command(ex.to_string()));
                }
            }
            return;
        };
        ui.add(egui::Label::new(RichText::new(title).size(12.0).italics().color(pal::MUTED())).wrap());
        ui.add_space(6.0);
        match result {
            None => {
                let secs = started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("Thinking… {secs}s")).color(pal::MUTED()));
                });
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            Some(Err(e)) => {
                ui.add(egui::Label::new(RichText::new(e).color(pal::DANGER())).wrap());
            }
            Some(Ok(a)) => {
                if !a.text.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&a.text).color(pal::TEXT())).wrap().selectable(true));
                }
                if let Some(cmd) = &a.command {
                    ui.add_space(8.0);
                    egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(cmd).monospace().size(12.5).color(pal::TEXT())).wrap().selectable(true));
                    });
                    let risk = crate::danger::check(cmd);
                    if !risk.is_empty() {
                        ui.label(RichText::new(format!("{}  {}", egui_phosphor::regular::WARNING, risk.join(" · "))).size(12.0).color(pal::WARN()));
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add(kit::primary_button("Insert")).on_hover_text("Type it into the terminal without pressing Enter").clicked() {
                            insert = Some(cmd.clone());
                        }
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(cmd.clone());
                        }
                    });
                }
            }
        }
    });
    if let Some(cmd) = insert {
        app.send_to_terminal(&cmd, false);
    }
    if let Some(a) = ask {
        app.ask_ai(s.id, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets() {
        let r = redact("export DB_PASSWORD=hunter2 && echo ok");
        assert!(!r.contains("hunter2") && r.contains("echo ok"), "{r}");
        let r = redact("Authorization: Bearer abc.def.ghi");
        assert!(!r.contains("abc.def.ghi"), "{r}");
        let r = redact("token: \"s3cr3t-value\"");
        assert!(!r.contains("s3cr3t-value"), "{r}");
        let r = redact("git clone https://ghp_abcdefghijklmnopqrstuvwxyz0123@github.com/x");
        assert!(!r.contains("ghp_abcdefghijklmnop"), "{r}");
        let r = redact("a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb");
        assert_eq!(r, "a\n[private key hidden]\nb");
        assert_eq!(redact("ls -la /var/www"), "ls -la /var/www");
        assert_eq!(redact("password reset done"), "password reset done");
    }

    #[test]
    fn hides_every_kind_of_secret() {
        assert_eq!(secret_rules().len(), SECRET_RULES.len());
        for line in [
            "DB_PASS=hunter2 node app.js",
            "mysql -u root -phunter2 shop",
            "mysqldump --password=hunter2 shop",
            "psql postgres://app:hunter2@db.local/shop",
            "curl -u admin:hunter2 https://x.example",
            "myapp --password hunter2",
            "sshpass -p hunter2 ssh root@web",
            "sshpass -p 'hunter2' ssh root@web",
            "API_TOKEN=first SECRET_KEY=hunter2",
            "redis-cli -h db -a hunter2 ping",
            "export PASSWORD=\"my hunter2 phrase\"",
            "echo 'bob:hunter2' | sudo chpasswd",
            "echo hunter2 | sudo -S id",
            "htpasswd -cb /etc/x bob hunter2",
            "CREATE USER 'bob' IDENTIFIED BY 'hunter2'",
            "ALTER USER app WITH PASSWORD 'hunter2'",
            "docker login -u bob -p hunter2 ghcr.io",
            "requirepass: hunter2",
            "{\"client_secret\": \"hunter2\"}",
        ] {
            let r = redact(line);
            assert!(!r.contains("hunter2"), "{line} -> {r}");
        }
        for line in ["ls -la /var/www", "ssh -p 2222 root@web", "mkdir -p /srv/app", "docker run -p 80:80 nginx", "curl https://example.com:8443/a", "tar -xzf a.tar.gz && echo done", "mysql -u root -p shop"] {
            assert_eq!(redact(line), line);
        }
    }

    #[test]
    fn reads_answers() {
        let a = parse("COMMAND: du -ah /var | sort -rh | head -n 10\nWHY: Lists the biggest files.");
        assert_eq!(a.command.as_deref(), Some("du -ah /var | sort -rh | head -n 10"));
        assert_eq!(a.text, "Lists the biggest files.");
        let a = parse("The service is not running.\n\nCOMMAND: `sudo systemctl start nginx`");
        assert_eq!(a.command.as_deref(), Some("sudo systemctl start nginx"));
        assert_eq!(a.text, "The service is not running.");
        let a = parse("Try this:\n```bash\nls -la\n```");
        assert_eq!(a.command.as_deref(), Some("ls -la"));
        let a = parse("Just an explanation.");
        assert_eq!(a.command, None);
    }

    #[test]
    fn prompt_includes_context() {
        let p = prompt(&Ask::Command("find big files".into()), "web-1", "Ubuntu 24.04", "$ ls\nfoo");
        assert!(p.contains("web-1") && p.contains("Ubuntu 24.04") && p.contains("find big files") && p.contains("foo"));
    }
}
