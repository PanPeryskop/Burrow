use crate::model::{self, now, AppDef, AppKind, Host, Vault};
use crate::ssh::{self, shell_quote as q, SshHandle};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Job {
    pub id: String,
    pub title: String,
    pub started: String,
    log: Mutex<Vec<String>>,
    done: AtomicBool,
    stop: AtomicBool,
    committed: AtomicBool,
    result: Mutex<Option<std::result::Result<Value, String>>>,
}

impl Job {
    fn new(title: &str) -> Arc<Job> {
        Arc::new(Job {
            id: uuid::Uuid::new_v4().simple().to_string()[..10].to_string(),
            title: title.to_string(),
            started: now(),
            log: Mutex::new(vec![]),
            done: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            committed: AtomicBool::new(false),
            result: Mutex::new(None),
        })
    }
    pub fn log(&self, line: impl Into<String>) {
        let mut l = self.log.lock();
        for part in line.into().lines() {
            l.push(part.to_string());
        }
        let n = l.len();
        if n > 3000 {
            l.drain(..n - 3000);
        }
    }
    pub fn lines(&self) -> Vec<String> {
        self.log.lock().clone()
    }
    pub fn tail(&self, n: usize) -> String {
        let l = self.log.lock();
        l[l.len().saturating_sub(n)..].join("\n")
    }
    pub fn can_stop(&self) -> bool {
        !self.is_done() && !self.committed.load(Ordering::SeqCst) && !self.stop.load(Ordering::SeqCst)
    }
    pub fn stop(&self) {
        if self.can_stop() {
            self.stop.store(true, Ordering::SeqCst);
            self.log("Stopping...");
        }
    }
    async fn stopped(&self) {
        while self.committed.load(Ordering::SeqCst) || !self.stop.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
    pub fn result(&self) -> Option<std::result::Result<Value, String>> {
        self.result.lock().clone()
    }
    pub fn summary(&self, lines: usize) -> Value {
        let mut v = json!({"job_id": self.id, "title": self.title, "started": self.started, "done": self.is_done(), "log": self.tail(lines)});
        match self.result() {
            Some(Ok(r)) => v["result"] = r,
            Some(Err(e)) => v["error"] = json!(e),
            None => v["hint"] = json!("Still running. Call job_status with this job_id to follow it."),
        }
        v
    }
}

pub fn spawn<F, Fut>(rt: &tokio::runtime::Handle, title: &str, work: F) -> Arc<Job>
where
    F: FnOnce(Arc<Job>) -> Fut,
    Fut: std::future::Future<Output = Result<Value>> + Send + 'static,
{
    let job = Job::new(title);
    let fut = work(job.clone());
    let j = job.clone();
    rt.spawn(async move {
        let r = fut.await;
        if let Err(e) = &r {
            j.log(format!("FAILED: {e}"));
        }
        *j.result.lock() = Some(r.map_err(|e| format!("{e:#}")));
        j.done.store(true, Ordering::SeqCst);
    });
    job
}

pub async fn run(h: &SshHandle, cmd: &str, secs: u64) -> Result<ssh::ExecResult> {
    ssh::exec(h, &format!("bash -lc {}", q(cmd)), Duration::from_secs(secs), None).await
}

async fn step(h: &SshHandle, job: &Job, label: &str, cmd: &str, secs: u64) -> Result<String> {
    job.log(format!("> {label}"));
    let r = tokio::select! {
        r = run(h, cmd, secs) => r?,
        _ = job.stopped() => bail!("Stopped before anything changed on the running app"),
    };
    let out = format!("{}{}", r.stdout, r.stderr);
    let tail: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
    for l in &tail[tail.len().saturating_sub(15)..] {
        job.log(format!("  {l}"));
    }
    if r.timed_out {
        bail!("{label}: timed out after {secs} s");
    }
    if r.exit_code != Some(0) {
        let last: Vec<&str> = tail[tail.len().saturating_sub(12)..].to_vec();
        bail!("{label} failed (exit {}):\n{}", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into()), last.join("\n"));
    }
    Ok(r.stdout)
}

const SUDO: &str = "S=$([ \"$(id -u)\" = 0 ] || echo 'sudo -n');";

async fn sftp_on(h: &SshHandle) -> Result<russh_sftp::client::SftpSession> {
    let ch = h.channel_open_session().await?;
    ch.request_subsystem(true, "sftp").await?;
    russh_sftp::client::SftpSession::new(ch.into_stream()).await.context("the server does not offer SFTP")
}

async fn write_remote(sftp: &russh_sftp::client::SftpSession, path: &str, data: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut f = sftp.create(path.to_string()).await.map_err(|e| anyhow!("cannot write {path}: {e}"))?;
    f.write_all(data).await?;
    f.shutdown().await?;
    Ok(())
}

async fn write_secret(h: &SshHandle, sftp: &russh_sftp::client::SftpSession, path: &str, data: &[u8]) -> Result<()> {
    let p = q(path);
    let r = run(h, &format!("umask 077; touch -- {p} && chmod 600 -- {p}"), 20).await?;
    if r.exit_code != Some(0) {
        bail!("cannot write {path}: {}", r.stderr.trim());
    }
    write_remote(sftp, path, data).await
}

pub struct Session {
    pub h: SshHandle,
    pub sftp: russh_sftp::client::SftpSession,
    pub home: String,
    pub new_known: Option<model::KnownHost>,
}

pub async fn open(host: &Host, vault: &Vault) -> Result<Session> {
    let c = ssh::connect(host, vault).await?;
    let sftp = sftp_on(&c.handle).await?;
    let home = run(&c.handle, "cd ~ && pwd", 20).await?.stdout.trim().to_string();
    if home.is_empty() {
        bail!("could not read the home folder on the server");
    }
    Ok(Session { h: c.handle, sftp, home, new_known: c.new_known })
}

pub fn check_domain(d: &str) -> Result<()> {
    let d = d.trim();
    if d.is_empty() {
        return Ok(());
    }
    let labels: Vec<&str> = d.split('.').collect();
    let ok = d.len() <= 253
        && labels.len() >= 2
        && labels.iter().enumerate().all(|(i, l)| {
            (i == 0 && *l == "*") || (!l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        });
    if !ok {
        bail!("“{d}” is not a valid domain name (letters, digits, dashes and dots, e.g. app.example.com)");
    }
    Ok(())
}

pub fn check_remote_dir(d: &str) -> Result<()> {
    if d.chars().any(|c| c.is_control() || matches!(c, '"' | '\\' | '{' | '}' | '`' | '$')) {
        bail!("The server folder can't contain quotes, backslashes, braces, $ or ` (got “{}”)", d.trim());
    }
    Ok(())
}

pub fn check_env(env: &[(String, String)]) -> Result<()> {
    for (k, _) in env {
        let valid = !k.is_empty() && !k.starts_with(|c: char| c.is_ascii_digit()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            bail!("“{k}” is not a valid environment variable name (letters, digits and _, not starting with a digit)");
        }
    }
    Ok(())
}

fn risky_dir(path: &str, home: &str) -> bool {
    let p = path.trim_end_matches('/');
    p.is_empty() || p == home.trim_end_matches('/') || p.matches('/').count() < 2 || p.split('/').any(|c| c == "..")
}

pub fn base_dir(app: &AppDef, home: &str) -> String {
    let d = app.remote_dir.trim();
    if d.is_empty() {
        format!("{home}/apps/{}", app.slug())
    } else if let Some(rest) = d.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        d.trim_end_matches('/').to_string()
    }
}

const DEFAULT_IGNORES: &[&str] = &[
    ".git", "node_modules", ".venv", "venv", "__pycache__", "*.pyc", "target", ".env", ".env.*", "!.env.example", "!.env.sample", "*.pem", "*.key", "*.p12", "*.pfx", "id_rsa", "id_ed25519", "id_ecdsa", ".aws", ".ssh", ".DS_Store", "Thumbs.db", ".burrow", ".idea", ".vscode",
];

struct Rule {
    pat: String,
    dir_only: bool,
    anchored: bool,
    negate: bool,
}

pub struct Ignore(Vec<Rule>);

impl Ignore {
    pub fn load(root: &Path) -> Ignore {
        let mut lines: Vec<String> = DEFAULT_IGNORES.iter().map(|s| s.to_string()).collect();
        for f in [".gitignore", ".burrowignore"] {
            if let Ok(t) = std::fs::read_to_string(root.join(f)) {
                lines.extend(t.lines().map(|l| l.to_string()));
            }
        }
        let mut rules = vec![];
        for l in lines {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let (negate, l) = match l.strip_prefix('!') {
                Some(r) => (true, r),
                None => (false, l),
            };
            let dir_only = l.ends_with('/');
            let l = l.trim_end_matches('/');
            let anchored = l.starts_with('/') || l.trim_start_matches('/').contains('/');
            rules.push(Rule { pat: l.trim_start_matches('/').to_string(), dir_only, anchored, negate });
        }
        Ignore(rules)
    }

    pub fn ignored_path(&self, rel: &str) -> bool {
        rel.match_indices('/').any(|(i, _)| self.ignored(&rel[..i], true)) || self.ignored(rel, false)
    }

    pub fn ignored(&self, rel: &str, is_dir: bool) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let mut out = false;
        for r in &self.0 {
            if r.dir_only && !is_dir {
                continue;
            }
            let hit = if r.anchored { wildcard(&r.pat, rel) || wildcard(&format!("{}/**", r.pat), rel) } else { wildcard(&r.pat, name) };
            if hit {
                out = !r.negate;
            }
        }
        out
    }
}

fn wildcard(p: &str, t: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (p.chars().collect(), t.chars().collect());
    fn m(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        if p.len() >= 2 && p[0] == '*' && p[1] == '*' {
            let rest = if p.len() > 2 && p[2] == '/' { &p[3..] } else { &p[2..] };
            return (0..=t.len()).any(|i| m(rest, &t[i..]));
        }
        match p[0] {
            '*' => (0..=t.len()).take_while(|&i| i == 0 || t[i - 1] != '/').any(|i| m(&p[1..], &t[i..])),
            '?' => !t.is_empty() && t[0] != '/' && m(&p[1..], &t[1..]),
            c => !t.is_empty() && t[0] == c && m(&p[1..], &t[1..]),
        }
    }
    m(&p, &t)
}

pub fn collect_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    if !root.is_dir() {
        bail!("{} is not a folder on this computer", root.display());
    }
    let ig = Ignore::load(root);
    let mut out = vec![];
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if ft.is_symlink() || ig.ignored(&rel, ft.is_dir()) {
                continue;
            }
            if ft.is_dir() {
                stack.push((e.path(), rel));
            } else if !holds_login(&rel, &e.path()) {
                out.push((rel, e.path()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn holds_login(rel: &str, path: &Path) -> bool {
    rel.rsplit('/').next() == Some(".npmrc") && std::fs::read_to_string(path).is_ok_and(|t| t.contains("_auth") || t.contains("_password"))
}

fn left_out(root: &Path) -> Vec<String> {
    let secret = |n: &str| (n.starts_with(".env") && !n.ends_with(".example") && !n.ends_with(".sample")) || [".pem", ".key", ".p12", ".pfx"].iter().any(|e| n.ends_with(e)) || n == ".npmrc";
    let ig = Ignore::load(root);
    let mut v: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .filter(|(n, p)| secret(n) && (ig.ignored(n, false) || holds_login(n, p)))
        .map(|(n, _)| n)
        .collect();
    v.sort();
    v
}

fn has(files: &[(String, PathBuf)], rel: &str) -> bool {
    files.iter().any(|(r, _)| r == rel)
}

fn read_local(files: &[(String, PathBuf)], rel: &str) -> String {
    files.iter().find(|(r, _)| r == rel).and_then(|(_, p)| std::fs::read_to_string(p).ok()).unwrap_or_default()
}

const COMPOSE_FILES: [&str; 4] = ["docker-compose.yml", "docker-compose.yaml", "compose.yml", "compose.yaml"];

pub fn detect_kind(files: &[(String, PathBuf)]) -> Result<AppKind> {
    if COMPOSE_FILES.iter().any(|f| has(files, f)) || has(files, "Dockerfile") {
        return Ok(AppKind::Compose);
    }
    if has(files, "package.json") {
        return Ok(AppKind::Node);
    }
    if has(files, "requirements.txt") || has(files, "pyproject.toml") {
        return Ok(AppKind::Python);
    }
    if has(files, "index.html") || has(files, "dist/index.html") || has(files, "build/index.html") {
        return Ok(AppKind::Static);
    }
    bail!("Can't tell what kind of project this is (no package.json, requirements.txt, Dockerfile, compose file or index.html). Pass kind explicitly.")
}

const MAX_ARCHIVE: usize = 300 * 1024 * 1024;

struct Capped(Vec<u8>);

impl std::io::Write for Capped {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + b.len() > MAX_ARCHIVE {
            return Err(std::io::Error::other(format!("the project is over {} even compressed. Add large folders to .burrowignore.", human(MAX_ARCHIVE as u64))));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn pack(files: Vec<(String, PathBuf)>) -> Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let enc = flate2::write::GzEncoder::new(Capped(Vec::new()), flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        tar.mode(tar::HeaderMode::Deterministic);
        for (rel, abs) in &files {
            tar.append_path_with_name(abs, rel).map_err(|e| anyhow!("packing {rel}: {}", e.into_inner().map(|i| i.to_string()).unwrap_or_else(|| "cannot read the file".into())))?;
        }
        Ok(tar.into_inner()?.finish()?.0)
    })
    .await?
}

fn human(n: u64) -> String {
    crate::files::human_size(n)
}

struct Plan {
    kind: AppKind,
    install: Option<String>,
    build: Option<String>,
    start: Option<String>,
    static_root: String,
    compose_file: Option<String>,
}

fn plan_for(app: &AppDef, files: &[(String, PathBuf)]) -> Result<Plan> {
    let kind = if app.kind == AppKind::Auto { detect_kind(files)? } else { app.kind };
    let custom = |s: &str| if s.trim().is_empty() { None } else { Some(s.trim().to_string()) };
    let mut p = Plan { kind, install: custom(&app.install_command), build: custom(&app.build_command), start: custom(&app.start_command), static_root: String::new(), compose_file: None };
    match kind {
        AppKind::Node => {
            let pkg: Value = serde_json::from_str(&read_local(files, "package.json")).unwrap_or(json!({}));
            let scripts = &pkg["scripts"];
            if p.install.is_none() {
                p.install = Some(
                    if has(files, "pnpm-lock.yaml") {
                        "corepack enable >/dev/null 2>&1; pnpm install --frozen-lockfile"
                    } else if has(files, "yarn.lock") {
                        "corepack enable >/dev/null 2>&1; yarn install --frozen-lockfile"
                    } else if has(files, "package-lock.json") {
                        "npm ci"
                    } else {
                        "npm install"
                    }
                    .into(),
                );
            }
            if p.build.is_none() && scripts["build"].is_string() {
                p.build = Some("npm run build".into());
            }
            if p.start.is_none() {
                p.start = if scripts["start"].is_string() {
                    Some("npm start".into())
                } else if let Some(m) = pkg["main"].as_str() {
                    Some(format!("node {m}"))
                } else if let Some(f) = ["server.js", "index.js", "app.js", "main.js"].iter().find(|f| has(files, f)) {
                    Some(format!("node {f}"))
                } else {
                    bail!("package.json has no \"start\" script and no server.js/index.js. Pass start_command.")
                };
            }
        }
        AppKind::Python => {
            if p.install.is_none() {
                p.install = Some(if has(files, "requirements.txt") { "pip install -q -r requirements.txt" } else { "pip install -q ." }.into());
            }
            if p.start.is_none() {
                let listen = if app.listen_everywhere { "0.0.0.0" } else { "127.0.0.1" };
                let reqs = format!("{}\n{}", read_local(files, "requirements.txt"), read_local(files, "pyproject.toml")).to_lowercase();
                p.start = Some(if reqs.contains("uvicorn") && has(files, "main.py") {
                    format!("uvicorn main:app --host {listen} --port $PORT")
                } else if reqs.contains("gunicorn") && has(files, "app.py") {
                    format!("gunicorn -b {listen}:$PORT app:app")
                } else if has(files, "main.py") {
                    "python main.py".into()
                } else if has(files, "app.py") {
                    "python app.py".into()
                } else {
                    bail!("Can't tell how to start this Python app. Pass start_command (it gets $PORT).")
                });
            }
        }
        AppKind::Static => {
            p.static_root = if has(files, "index.html") {
                String::new()
            } else if has(files, "dist/index.html") {
                "dist".into()
            } else if has(files, "build/index.html") {
                "build".into()
            } else {
                String::new()
            };
        }
        AppKind::Compose => {
            p.compose_file = COMPOSE_FILES.iter().find(|f| has(files, f)).map(|f| f.to_string());
        }
        AppKind::Auto => unreachable!(),
    }
    Ok(p)
}

fn env_script(app: &AppDef) -> String {
    let mut s = format!("export PORT={}\n", app.port);
    for (k, v) in app.env.iter().filter(|(k, _)| k != "PORT") {
        s.push_str(&format!("export {k}={}\n", q(v)));
    }
    s
}

fn hook(kind: AppKind, base: &str, rel_dir: &str, cmd: &str) -> String {
    let venv = if kind == AppKind::Python { format!("export PATH={}:\"$PATH\"; ", qp(base, "/shared/venv/bin")) } else { String::new() };
    format!("{venv}cd {} && . {} && {{ {}\n}}", q(rel_dir), q(&format!("{rel_dir}/.burrow/env.sh")), cmd.trim())
}

async fn free_port(s: &Session, host: &Host, vault: &Vault) -> Result<u16> {
    let listening = run(&s.h, "(ss -Hltn 2>/dev/null || netstat -ltn 2>/dev/null) | awk '{print $4}'", 20).await?.stdout;
    let taken: Vec<u16> = vault.apps.iter().filter(|a| a.host_id == host.id).map(|a| a.port).collect();
    crate::branches::free_port(&listening, &taken).ok_or_else(|| anyhow!("There is no free port between 4100 and 4399 on this server"))
}

fn env_file(app: &AppDef) -> String {
    let mut s = format!("PORT={}\n", app.port);
    for (k, v) in &app.env {
        if k != "PORT" {
            s.push_str(&format!("{k}={}\n", serde_json::to_string(v).unwrap_or_default()));
        }
    }
    s
}

fn node_entry(start: &str) -> Option<String> {
    let parts: Vec<&str> = start.split_whitespace().collect();
    match parts.as_slice() {
        ["node", file] if [".js", ".mjs", ".cjs"].iter().any(|e| file.ends_with(e)) && file.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c)) && !file.starts_with('-') => Some(file.to_string()),
        _ => None,
    }
}

pub fn check_health_path(p: &str) -> Result<()> {
    let p = p.trim();
    if p.is_empty() {
        return Ok(());
    }
    if !p.starts_with('/') || p.len() > 200 || !p.chars().all(|c| c.is_ascii_alphanumeric() || "/-._~?=&%+".contains(c)) {
        bail!("“{p}” is not a valid health check path (it starts with / and has no spaces, e.g. /healthz)");
    }
    Ok(())
}

fn health_path(app: &AppDef) -> &str {
    match app.health_path.trim() {
        "" => "/",
        p => p,
    }
}

fn ecosystem(app: &AppDef, base: &str, start: &str, python: bool) -> String {
    let mut env = serde_json::Map::new();
    env.insert("PORT".into(), json!(app.port.to_string()));
    if !python {
        env.insert("NODE_ENV".into(), json!("production"));
    }
    for (k, v) in &app.env {
        env.insert(k.clone(), json!(v));
    }
    let cfg = match node_entry(start).filter(|_| !python) {
        Some(file) => json!({"apps": [{
            "name": app.slug(), "cwd": format!("{base}/current"), "script": file, "exec_mode": "cluster", "instances": 1,
            "env": env, "autorestart": true, "max_restarts": 10, "restart_delay": 2000, "kill_timeout": 8000,
            "burrow_start": start,
        }]}),
        None => {
            let cmd = if python { format!("export PATH={}:\"$PATH\"; exec {start}", q(&format!("{base}/shared/venv/bin"))) } else { format!("exec {start}") };
            json!({"apps": [{
                "name": app.slug(), "cwd": format!("{base}/current"), "script": "/bin/sh", "args": ["-c", cmd],
                "interpreter": "none", "env": env, "autorestart": true, "max_restarts": 10, "restart_delay": 2000,
                "burrow_start": start,
            }]})
        }
    };
    format!("module.exports = {};\n", serde_json::to_string_pretty(&cfg).unwrap_or_default())
}

const CADDY_DIR: &str = "/etc/caddy/burrow";

fn caddy_site(app: &AppDef, kind: AppKind, base: &str, static_root: &str) -> String {
    let addr = if app.domain.trim().is_empty() { format!(":{}", app.port) } else { app.domain.trim().to_string() };
    if kind == AppKind::Static {
        let root = if static_root.is_empty() { format!("{base}/current") } else { format!("{base}/current/{static_root}") };
        let root = root.replace('\\', "\\\\").replace('"', "\\\"");
        format!("{addr} {{\n\troot * \"{root}\"\n\t@hidden {{\n\t\tpath */.*\n\t\tnot path /.well-known/*\n\t}}\n\trespond @hidden 404\n\tencode gzip\n\ttry_files {{path}} /index.html\n\tfile_server\n}}\n")
    } else {
        format!("{addr} {{\n\tencode gzip\n\treverse_proxy 127.0.0.1:{}\n}}\n", app.port)
    }
}

async fn write_caddy_site(s: &Session, job: &Job, app: &AppDef, site: &str) -> Result<()> {
    let path = format!("{CADDY_DIR}/{}.caddy", app.slug());
    let cmd = format!(
        "{SUDO} set -e; $S mkdir -p {CADDY_DIR}; P={path}; \
         if [ -f \"$P\" ]; then $S cp \"$P\" \"$P.prev\"; fi; \
         printf '%s' {} | $S tee \"$P\" >/dev/null; \
         grep -qF 'import {CADDY_DIR}/*.caddy' /etc/caddy/Caddyfile || echo 'import {CADDY_DIR}/*.caddy' | $S tee -a /etc/caddy/Caddyfile >/dev/null; \
         if ! OUT=$($S caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile 2>&1); then \
           if [ -f \"$P.prev\" ]; then $S mv \"$P.prev\" \"$P\"; else $S rm -f \"$P\"; fi; echo \"$OUT\" | tail -n 5 >&2; exit 1; \
         fi; \
         $S rm -f \"$P.prev\"; $S systemctl reload caddy",
        q(site)
    );
    step(&s.h, job, "Configure Caddy", &cmd, 60).await.map_err(|e| anyhow!("{e}\n(Caddy changes need root or passwordless sudo.)"))?;
    Ok(())
}

async fn let_caddy_read(s: &Session, job: &Job, root: &str) -> Result<()> {
    let cmd = format!(
        "{SUDO} R=$(readlink -f -- {}); id caddy >/dev/null 2>&1 || exit 0; as() {{ $S runuser -u caddy -- \"$@\"; }}; p=''; IFS=/; \
         for c in $R; do unset IFS; [ -n \"$c\" ] || continue; p=\"$p/$c\"; as test -x \"$p\" && continue; \
           $S setfacl -m u:caddy:x \"$p\" 2>/dev/null; as test -x \"$p\" || $S chmod o+x \"$p\"; done; \
         as test -r \"$R/index.html\" || {{ echo \"The web server can't read $R/index.html. Check that the file exists and its folders allow reading.\" >&2; exit 1; }}",
        q(root)
    );
    step(&s.h, job, "Let the web server read the site", &cmd, 60).await?;
    Ok(())
}

fn answers(code: u16, strict: bool) -> bool {
    code >= 100 && code < if strict { 400 } else { 500 }
}

async fn health(s: &Session, port: u16, path: &str, secs: u64, strict: bool) -> (bool, String) {
    let url = q(&format!("http://127.0.0.1:{port}{path}"));
    let cmd = format!(
        "if command -v curl >/dev/null; then curl -s -o /dev/null -w '%{{http_code}}' --max-time 3 {url} || true; \
         else (exec 3<>/dev/tcp/127.0.0.1/{port}) 2>/dev/null && echo 200 || echo 000; fi"
    );
    let start = Instant::now();
    let mut last = "000".to_string();
    loop {
        if let Ok(r) = run(&s.h, &cmd, 10).await {
            last = r.stdout.trim().to_string();
            if let Ok(code) = last.parse::<u16>() {
                if answers(code, strict) {
                    return (true, last);
                }
            }
        }
        if start.elapsed() >= Duration::from_secs(secs) {
            return (false, last);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn qp(base: &str, rest: &str) -> String {
    q(&format!("{base}{rest}"))
}

fn leftovers_cmd(slug: &str, base: &str) -> String {
    format!(
        "for s in TERM KILL; do n=0; \
         for p in $(grep -lsxzF -e {} /proc/[0-9]*/environ 2>/dev/null | cut -d/ -f3); do \
         grep -qsxzF -e name={slug} /proc/$p/environ && ! grep -qs '^PM2' /proc/$p/comm && kill -$s $p 2>/dev/null && n=1; done; \
         [ $n = 1 ] || break; sleep 1; done",
        q(&format!("pm_cwd={base}/current"))
    )
}

fn start_cmd(app: &AppDef, kind: AppKind, base: &str, compose_file: Option<&str>) -> String {
    let slug = app.slug();
    match kind {
        AppKind::Node | AppKind::Python => format!(
            "E={}; if grep -q '\"exec_mode\": \"cluster\"' \"$E\" 2>/dev/null && pm2 describe {slug} 2>/dev/null | grep -q cluster_mode; then pm2 reload \"$E\" --update-env; else pm2 delete {slug} >/dev/null 2>&1; {}; pm2 start \"$E\"; fi && pm2 save >/dev/null",
            qp(base, "/shared/ecosystem.config.cjs"),
            leftovers_cmd(&slug, base)
        ),
        AppKind::Compose => {
            let f = q(compose_file.unwrap_or("burrow.compose.yml"));
            format!("cd {} && docker compose -p {slug} -f {f} --env-file .env up -d --build --remove-orphans", qp(base, "/current"))
        }
        AppKind::Static | AppKind::Auto => format!("{SUDO} $S systemctl reload caddy"),
    }
}

fn snapshot_config_cmd(base: &str, rel_dir: &str) -> String {
    let snap = q(&format!("{rel_dir}/.burrow"));
    let eco = qp(base, "/shared/ecosystem.config.cjs");
    format!(
        "mkdir -p {snap} && chmod 700 {snap} && cp {} {snap}/env && if [ -f {eco} ]; then cp {eco} {snap}/ecosystem.config.cjs; fi",
        qp(base, "/shared/.env")
    )
}

fn restore_config_cmd(base: &str, release_dir: &str) -> String {
    let snap = format!("{release_dir}/.burrow");
    let (env, eco) = (q(&format!("{snap}/env")), q(&format!("{snap}/ecosystem.config.cjs")));
    format!(
        "if [ -f {env} ]; then cp {env} {}; fi; if [ -f {eco} ]; then cp {eco} {}; fi; true",
        qp(base, "/shared/.env"),
        qp(base, "/shared/ecosystem.config.cjs")
    )
}

fn switch_cmd(base: &str, target: &str) -> String {
    format!("ln -sfn {} {tmp} && mv -Tf {tmp} {}", q(target), qp(base, "/current"), tmp = qp(base, "/current.tmp"))
}

async fn compose_file_in_current(s: &Session, base: &str) -> Option<String> {
    let files = run(&s.h, &format!("ls {} 2>/dev/null", qp(base, "/current")), 20).await.ok()?.stdout;
    COMPOSE_FILES.iter().find(|f| files.lines().any(|l| l == **f)).map(|f| f.to_string())
}

async fn app_logs_raw(s: &Session, app: &AppDef, kind: AppKind, lines: u32) -> String {
    let slug = app.slug();
    let cmd = match kind {
        AppKind::Node | AppKind::Python => format!("pm2 logs {slug} --lines {lines} --nostream --raw 2>&1 | tail -n {lines}"),
        AppKind::Compose => format!("docker compose -p {slug} logs --tail {lines} 2>&1"),
        _ => format!("{SUDO} $S journalctl -u caddy -n {lines} --no-pager 2>&1"),
    };
    run(&s.h, &cmd, 30).await.map(|r| r.stdout + &r.stderr).unwrap_or_default()
}

pub fn plan(app: &AppDef) -> Result<Value> {
    check_domain(&app.domain)?;
    check_remote_dir(&app.remote_dir)?;
    check_health_path(&app.health_path)?;
    check_env(&app.env)?;
    let files = collect_files(Path::new(&app.local_path))?;
    let skipped = left_out(Path::new(&app.local_path));
    let p = plan_for(app, &files)?;
    let bytes: u64 = files.iter().filter_map(|(_, a)| std::fs::metadata(a).ok()).map(|m| m.len()).sum();
    let mut steps = vec![
        format!("Pack {} files ({}) from {}, skipping .git, node_modules, .env and anything in .gitignore/.burrowignore", files.len(), human(bytes), app.local_path),
        format!("Upload to ~/apps/{}/releases/<timestamp> and write shared/.env (PORT plus {} variable(s))", app.slug(), app.env.len()),
    ];
    if !skipped.is_empty() {
        steps.push(left_out_text(&skipped));
    }
    if let Some(i) = &p.install {
        steps.push(format!("Install: {i}"));
    }
    if let Some(b) = &p.build {
        steps.push(format!("Build: {b}"));
    }
    match p.kind {
        AppKind::Node | AppKind::Python => {
            let start = p.start.clone().unwrap_or_default();
            let how = if p.kind == AppKind::Node && node_entry(&start).is_some() { " (cluster mode: later deploys reload without downtime)" } else { "" };
            steps.push(format!("Run with pm2 as \"{}\": {start}{how}", app.slug()))
        }
        AppKind::Static => steps.push("Serve with Caddy".into()),
        AppKind::Compose => steps.push(format!("docker compose up -d --build ({})", p.compose_file.clone().unwrap_or_else(|| "generated from the Dockerfile".into()))),
        AppKind::Auto => {}
    }
    steps.push(format!("Check http://127.0.0.1:{}{} answers; roll back to the previous release if not", app.port, health_path(app)));
    let check = steps.len() - 1;
    if !app.before_command.trim().is_empty() {
        steps.insert(check, format!("Run before the new version starts: {}. If it fails, the old version stays", app.before_command.trim()));
    }
    if !app.backup_first.is_empty() {
        steps.insert(check, "Make the chosen backup first. If it fails, nothing is deployed".into());
    }
    if !app.after_command.trim().is_empty() {
        steps.push(format!("Run when the new version answers: {}", app.after_command.trim()));
    }
    if !app.domain.trim().is_empty() {
        steps.push(format!("Serve https://{} through Caddy (automatic certificate)", app.domain.trim()));
    }
    Ok(json!({"app": app.name, "kind": p.kind.label(), "files": files.len(), "size": human(bytes), "steps": steps}))
}

async fn build_release(job: &Job, s: &Session, app: &AppDef, p: &Plan, base: &str, release: &str, archive: &[u8]) -> Result<()> {
    let rel_dir = format!("{base}/releases/{release}");
    let qrel = q(&rel_dir);
    step(&s.h, job, "Create release folder", &format!("mkdir -p {qrel} {}", qp(base, "/shared")), 30).await?;
    let upload = format!("{base}/.incoming-{release}.tgz");
    job.log("> Upload");
    write_remote(&s.sftp, &upload, archive).await?;
    step(&s.h, job, "Unpack", &format!("tar -xzf {u} -C {qrel} && rm -f {u}", u = q(&upload)), 120).await?;

    job.log("> Write environment (.env)");
    write_secret(&s.h, &s.sftp, &format!("{base}/shared/.env"), env_file(app).as_bytes()).await?;
    run(&s.h, &format!("ln -sfn {env} {}", q(&format!("{rel_dir}/.env")), env = qp(base, "/shared/.env")), 20).await?;

    let in_rel = |c: &str| format!("cd {qrel} && {c}");
    let venv_path = format!("export PATH={}:\"$PATH\"", qp(base, "/shared/venv/bin"));
    match p.kind {
        AppKind::Python => {
            step(&s.h, job, "Python environment", &format!("[ -x {} ] || python3 -m venv {}", qp(base, "/shared/venv/bin/python"), qp(base, "/shared/venv")), 300).await?;
            if let Some(i) = &p.install {
                step(&s.h, job, "Install dependencies", &in_rel(&format!("{venv_path} && {i}")), 900).await?;
            }
            if let Some(b) = &p.build {
                step(&s.h, job, "Build", &in_rel(&format!("{venv_path} && {b}")), 900).await?;
            }
        }
        AppKind::Compose => {
            if p.compose_file.is_none() {
                let gen = format!(
                    "services:\n  app:\n    build: .\n    restart: unless-stopped\n    env_file: .env\n    ports:\n      - \"127.0.0.1:{0}:{0}\"\n",
                    app.port
                );
                write_remote(&s.sftp, &format!("{rel_dir}/burrow.compose.yml"), gen.as_bytes()).await?;
                job.log("Generated burrow.compose.yml from the Dockerfile (the container must listen on $PORT)");
            }
        }
        _ => {
            if let Some(i) = &p.install {
                step(&s.h, job, "Install dependencies", &in_rel(i), 900).await?;
            }
            if let Some(b) = &p.build {
                step(&s.h, job, "Build", &in_rel(b), 900).await?;
            }
        }
    }

    if matches!(p.kind, AppKind::Node | AppKind::Python) {
        let eco = ecosystem(app, base, p.start.as_deref().unwrap_or("npm start"), p.kind == AppKind::Python);
        write_secret(&s.h, &s.sftp, &format!("{base}/shared/ecosystem.config.cjs"), eco.as_bytes()).await?;
    }
    run(&s.h, &snapshot_config_cmd(base, &rel_dir), 20).await?;
    if p.kind == AppKind::Static {
        run(&s.h, &format!("rm -f -- {}", q(&format!("{rel_dir}/.env"))), 20).await?;
        let root = if p.static_root.is_empty() { rel_dir.clone() } else { format!("{rel_dir}/{}", p.static_root) };
        let_caddy_read(s, job, &root).await?;
    }
    Ok(())
}

fn releases_cmd(base: &str) -> String {
    format!("LC_ALL=C ls -1r {} 2>/dev/null", qp(base, "/releases"))
}

fn left_out_text(names: &[String]) -> String {
    format!("Not sent, because they may hold secrets: {}. If the app needs one, add a line like !{} to .burrowignore", names.join(", "), names[0])
}

fn strict(app: &AppDef, kind: AppKind) -> bool {
    kind == AppKind::Static || !app.health_path.trim().is_empty()
}

pub async fn deploy(job: Arc<Job>, host: Host, vault: Vault, mut app: AppDef) -> Result<Value> {
    check_domain(&app.domain)?;
    check_remote_dir(&app.remote_dir)?;
    check_health_path(&app.health_path)?;
    check_env(&app.env)?;
    let source = crate::branches::source(&app).await?;
    let files = collect_files(source.path())?;
    let p = plan_for(&app, &files)?;
    job.log(format!("{} as {} on {}", app.name, p.kind.label(), host.display_name()));
    let skipped = left_out(source.path());
    if !skipped.is_empty() {
        job.log(left_out_text(&skipped));
    }
    if p.kind == AppKind::Python && app.listen_everywhere && app.start_command.trim().is_empty() {
        job.log("The app answers on every address of the server. To reach it only through a domain or a tunnel, turn off \"Reachable without a domain\" in its settings.");
    }
    let count = files.len();
    let listed = files.clone();
    let sent = tokio::task::spawn_blocking(move || crate::release_diff::sums(&listed)).await??;
    let archive = pack(files).await?;
    drop(source);
    job.log(format!("Packed {count} files into {}", human(archive.len() as u64)));

    let s = open(&host, &vault).await?;
    let base = base_dir(&app, &s.home);
    if app.port == 0 {
        app.port = free_port(&s, &host, &vault).await?;
        let (id, port) = (app.id.clone(), app.port);
        Vault::change(|v| {
            if let Some(a) = v.apps.iter_mut().find(|a| a.id == id) {
                a.port = port;
            }
            Ok(())
        })?;
        job.log(format!("Using the free port {port}"));
    }

    let mut need: Vec<&str> = match p.kind {
        AppKind::Node => vec!["node", "npm", "pm2"],
        AppKind::Python => vec!["python3", "pm2"],
        AppKind::Static => vec!["caddy"],
        AppKind::Compose => vec!["docker"],
        AppKind::Auto => vec![],
    };
    if !app.domain.trim().is_empty() && !need.contains(&"caddy") {
        need.push("caddy");
    }
    let check = need.iter().map(|t| format!("command -v {t} >/dev/null || echo {t}")).collect::<Vec<_>>().join("; ");
    let missing = run(&s.h, &check, 20).await?.stdout.split_whitespace().map(String::from).collect::<Vec<_>>();
    if !missing.is_empty() {
        bail!("Missing on the server: {}. Run prepare_server first (Apps page: Prepare server).", missing.join(", "));
    }

    let release = crate::clock::text("%Y%m%d-%H%M%S");
    let rel_dir = format!("{base}/releases/{release}");
    let qrel = q(&rel_dir);
    let previous = run(&s.h, &format!("readlink {} 2>/dev/null || true", qp(&base, "/current")), 20).await?.stdout.trim().to_string();

    let built: Result<()> = async {
        build_release(&job, &s, &app, &p, &base, &release, &archive).await?;
        write_remote(&s.sftp, &format!("{rel_dir}/.burrow/files"), crate::release_diff::to_text(&sent).as_bytes()).await?;
        if !app.backup_first.is_empty() {
            job.log("> Backup before the deploy");
            let note = tokio::select! {
                r = tokio::time::timeout(Duration::from_secs(2 * 3600), crate::backup::before_deploy(&app.backup_first, &vault)) => r.map_err(|_| anyhow!("The backup took longer than 2 hours"))?.map_err(|e| anyhow!("Nothing was deployed, because the backup failed: {e}"))?,
                _ = job.stopped() => bail!("Stopped before anything changed on the running app"),
            };
            job.log(format!("  {note}"));
        }
        if !app.before_command.trim().is_empty() || !app.after_command.trim().is_empty() {
            write_secret(&s.h, &s.sftp, &format!("{rel_dir}/.burrow/env.sh"), env_script(&app).as_bytes()).await?;
        }
        if !app.before_command.trim().is_empty() {
            job.committed.store(true, Ordering::SeqCst);
            step(&s.h, &job, "Command before start", &hook(p.kind, &base, &rel_dir, &app.before_command), 1800).await.map_err(|e| anyhow!("The old version keeps running. {e}"))?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = built {
        let _ = run(&s.h, &format!("rm -rf -- {qrel} {}", q(&format!("{base}/.incoming-{release}.tgz"))), 120).await;
        if !previous.is_empty() {
            let _ = run(&s.h, &restore_config_cmd(&base, &previous), 20).await;
        }
        save_status(&host, &app, p.kind, None, &format!("failed {}", now()), s.new_known.clone()).await;
        return Err(e);
    }
    job.committed.store(true, Ordering::SeqCst);

    let started: Result<()> = async {
        step(&s.h, &job, "Switch to the new release", &switch_cmd(&base, &rel_dir), 30).await?;
        if p.kind == AppKind::Static || !app.domain.trim().is_empty() {
            write_caddy_site(&s, &job, &app, &caddy_site(&app, p.kind, &base, &p.static_root)).await?;
        }
        step(&s.h, &job, "Start", &start_cmd(&app, p.kind, &base, p.compose_file.as_deref()), 900).await?;
        Ok(())
    }
    .await;
    let check_port = !(p.kind == AppKind::Static && !app.domain.trim().is_empty());
    let (ok, code) = if started.is_err() {
        (false, "start failed".to_string())
    } else if check_port {
        job.log(format!("> Health check http://127.0.0.1:{}{}", app.port, health_path(&app)));
        health(&s, app.port, health_path(&app), 45, strict(&app, p.kind)).await
    } else {
        (true, "skipped".into())
    };

    if !ok {
        let logs = app_logs_raw(&s, &app, p.kind, 40).await;
        job.log("App logs:");
        job.log(logs.clone());
        let mut msg = if started.is_err() { "The app did not start.".to_string() } else { format!("The app did not come up on port {} (last answer: {code}).", app.port) };
        if !previous.is_empty() && previous != rel_dir {
            job.log("> Rolling back to the previous release");
            let sw = run(&s.h, &format!("{} && rm -rf {qrel}; {}", switch_cmd(&base, &previous), restore_config_cmd(&base, &previous)), 60).await;
            let sw_ok = sw.as_ref().is_ok_and(|r| r.exit_code == Some(0));
            let caddy_ok = if p.kind == AppKind::Static || !app.domain.trim().is_empty() {
                write_caddy_site(&s, &job, &app, &caddy_site(&app, p.kind, &base, &p.static_root)).await.is_ok()
            } else {
                true
            };
            let back = start_cmd(&app, p.kind, &base, compose_file_in_current(&s, &base).await.as_deref());
            let back_res = run(&s.h, &back, 600).await;
            let back_ok = back_res.as_ref().is_ok_and(|r| r.exit_code == Some(0));
            let prev_name = previous.rsplit('/').next().unwrap_or(&previous);
            if sw_ok && caddy_ok && back_ok {
                msg.push_str(&format!(" Rolled back to {prev_name}."));
            } else {
                msg.push_str(&format!(" Rollback to {prev_name} also failed; check the server."));
            }
        }
        if let Err(e) = started {
            msg.push_str(&format!("\n{e}"));
        }
        save_status(&host, &app, p.kind, None, &format!("failed {}", now()), s.new_known.clone()).await;
        let last: Vec<&str> = logs.lines().collect();
        bail!("{msg}\nLast log lines:\n{}", last[last.len().saturating_sub(25)..].join("\n"));
    }

    let mut after = "";
    if !app.after_command.trim().is_empty() {
        after = match step(&s.h, &job, "Command after start", &hook(p.kind, &base, &rel_dir, &app.after_command), 1800).await {
            Ok(_) => "ok",
            Err(e) => {
                job.log(format!("FAILED, but the new version keeps running: {e}"));
                "failed, see the log"
            }
        };
    }

    let keep = app.keep_releases.max(2);
    let _ = run(&s.h, &format!("cd {} && ls -1t | tail -n +{} | xargs -r rm -rf --", qp(&base, "/releases"), keep + 1), 60).await;
    save_status(&host, &app, p.kind, Some(&release), "ok", s.new_known.clone()).await;

    let mut urls = vec![format!("http://{}:{}", host.address.trim(), app.port)];
    if !app.domain.trim().is_empty() {
        urls.insert(0, format!("https://{}", app.domain.trim()));
    }
    job.log(format!("Deployed release {release}"));
    let mut v = json!({"app": app.name, "kind": p.kind.label(), "release": release, "folder": base, "urls": urls, "health": code,
        "note": "The port URL only works if the firewall allows it (expose_app with open_port), or use a domain."});
    if !after.is_empty() {
        v["after_command"] = json!(after);
    }
    Ok(v)
}

async fn save_status(host: &Host, app: &AppDef, kind: AppKind, release: Option<&str>, status: &str, known: Option<model::KnownHost>) {
    let host = host.clone();
    let app_id = app.id.clone();
    let release = release.map(str::to_string);
    let status = status.to_string();
    let _ = tokio::task::spawn_blocking(move || {
        let _ = Vault::change(|v| {
            if let Some(k) = known {
                if !v.known_hosts.iter().any(|x| x.host == k.host && x.port == k.port) {
                    v.known_hosts.push(k);
                }
            }
            if let Some(a) = v.apps.iter_mut().find(|a| a.id == app_id) {
                a.detected_kind = kind;
                a.last_deploy = now();
                a.last_status = status;
                if let Some(r) = release {
                    a.current_release = r;
                }
            }
            v.record_history(&host, "Deploy", true);
            Ok(())
        });
    }).await;
}

fn kind_of(app: &AppDef) -> AppKind {
    if app.kind != AppKind::Auto {
        app.kind
    } else {
        app.detected_kind
    }
}

pub async fn status(host: &Host, vault: &Vault, app: &AppDef) -> Result<Value> {
    let s = open(host, vault).await?;
    let base = base_dir(app, &s.home);
    let kind = kind_of(app);
    let slug = app.slug();
    let releases: Vec<String> = run(&s.h, &releases_cmd(&base), 20).await?.stdout.lines().map(String::from).collect();
    let current = run(&s.h, &format!("readlink {} 2>/dev/null", qp(&base, "/current")), 20).await?.stdout.trim().rsplit('/').next().unwrap_or("").to_string();
    let process = match kind {
        AppKind::Node | AppKind::Python => {
            let r = run(&s.h, "pm2 jlist 2>/dev/null", 30).await?;
            let list: Value = serde_json::from_str(r.stdout.trim()).unwrap_or(json!([]));
            list.as_array()
                .and_then(|a| a.iter().find(|p| p["name"] == json!(slug)))
                .map(|p| json!({"status": p["pm2_env"]["status"], "restarts": p["pm2_env"]["restart_time"], "memory_mb": p["monit"]["memory"].as_u64().map(|m| m / 1_048_576), "cpu": p["monit"]["cpu"],
                    "running_secs": p["pm2_env"]["pm_uptime"].as_i64().map(|ms| (crate::clock::unix() - ms / 1000).max(0))}))
                .unwrap_or(json!({"status": "not running"}))
        }
        AppKind::Compose => json!({"containers": run(&s.h, &format!("docker compose -p {slug} ps 2>&1"), 30).await?.stdout}),
        _ => json!({"server": "caddy"}),
    };
    let (up, code) = health(&s, app.port, health_path(app), 4, strict(app, kind)).await;
    Ok(json!({"app": app.name, "kind": kind.label(), "host": host.display_name(), "folder": base, "current_release": current, "releases": releases,
        "process": process, "port": app.port, "responding": up, "http_status": code, "domain": app.domain, "last_deploy": app.last_deploy, "last_status": app.last_status}))
}

pub async fn logs(host: &Host, vault: &Vault, app: &AppDef, lines: u32) -> Result<String> {
    let s = open(host, vault).await?;
    Ok(app_logs_raw(&s, app, kind_of(app), lines.clamp(10, 2000)).await)
}

fn how_long(secs: u64) -> String {
    let (n, unit) = match secs {
        0..=119 => return "about a minute".into(),
        120..=7_199 => (secs / 60, "minutes"),
        7_200..=172_799 => (secs / 3_600, "hours"),
        _ => (secs / 86_400, "days"),
    };
    format!("{n} {unit}")
}

pub fn tell(v: &Value) -> Vec<String> {
    let text = |k: &str| v[k].as_str().unwrap_or_default();
    let p = &v["process"];
    let mut out = vec![];
    match (v["restarted"].as_str(), p["status"].as_str()) {
        (Some(name), _) => out.push(format!("{name} was restarted")),
        (_, Some("online")) => {
            let since = p["running_secs"].as_u64().map(|s| format!(" for {}", how_long(s))).unwrap_or_default();
            out.push(format!("{} is running on {}{since}", text("app"), text("host")));
        }
        (_, Some(status)) => out.push(format!("{} is not running on {} ({status})", text("app"), text("host"))),
        _ => out.push(format!("{} on {}", text("app"), text("host"))),
    }
    let code = v["http_status"].as_str().map(String::from).or_else(|| v["http_status"].as_u64().map(|c| c.to_string())).filter(|c| !c.is_empty()).map(|c| format!(" (HTTP {c})")).unwrap_or_default();
    out.push(format!("It {} on port {}{code}", if v["responding"] == json!(true) { "answers" } else { "does not answer" }, v["port"]));
    if !text("current_release").is_empty() {
        let older = v["releases"].as_array().map_or(0, |r| r.iter().skip_while(|r| r.as_str() != Some(text("current_release"))).count().saturating_sub(1));
        let back = match older {
            0 => "no older one to go back to".to_string(),
            1 => "1 older one to go back to".to_string(),
            n => format!("{n} older ones to go back to"),
        };
        out.push(format!("Release {}, {back}", text("current_release")));
    }
    if let (Some(mb), Some(cpu)) = (p["memory_mb"].as_u64(), p["cpu"].as_f64()) {
        out.push(format!("{mb} MB of memory, {cpu:.0}% of the processor, restarted {} times", p["restarts"].as_u64().unwrap_or(0)));
    }
    if let Some(list) = p["containers"].as_str() {
        out.extend(list.lines().map(String::from));
    }
    if !text("domain").is_empty() {
        out.push(format!("Address: https://{}", text("domain")));
    }
    out
}

pub async fn restart(host: &Host, vault: &Vault, app: &AppDef) -> Result<Value> {
    let s = open(host, vault).await?;
    let base = base_dir(app, &s.home);
    let kind = kind_of(app);
    let cmd = match kind {
        AppKind::Node | AppKind::Python => format!("pm2 reload {} --update-env", app.slug()),
        AppKind::Compose => format!("docker compose -p {} restart", app.slug()),
        _ => start_cmd(app, kind, &base, None),
    };
    let r = run(&s.h, &cmd, 300).await?;
    if r.exit_code != Some(0) {
        bail!("restart failed: {}", r.stderr.trim());
    }
    let (up, code) = health(&s, app.port, health_path(app), 30, strict(app, kind)).await;
    Ok(json!({"restarted": app.name, "port": app.port, "responding": up, "http_status": code}))
}

pub async fn rollback(job: Arc<Job>, host: Host, vault: Vault, app: AppDef, to: Option<String>) -> Result<Value> {
    let s = open(&host, &vault).await?;
    let base = base_dir(&app, &s.home);
    let kind = kind_of(&app);
    let releases: Vec<String> = run(&s.h, &releases_cmd(&base), 20).await?.stdout.lines().map(String::from).collect();
    let current = run(&s.h, &format!("readlink {} 2>/dev/null", qp(&base, "/current")), 20).await?.stdout.trim().rsplit('/').next().unwrap_or("").to_string();
    let target = match to.filter(|t| !t.trim().is_empty()) {
        Some(t) => releases.iter().find(|r| **r == t).cloned().ok_or_else(|| anyhow!("No release {t}. Releases: {}", releases.join(", ")))?,
        None => releases.iter().skip_while(|r| **r != current).nth(1).cloned().ok_or_else(|| anyhow!("There is no older release to roll back to"))?,
    };
    let target_dir = format!("{base}/releases/{target}");
    step(&s.h, &job, &format!("Switch to {target}"), &format!("{} && {}", switch_cmd(&base, &target_dir), restore_config_cmd(&base, &target_dir)), 30).await?;
    let compose = if kind == AppKind::Compose { compose_file_in_current(&s, &base).await } else { None };
    step(&s.h, &job, "Restart", &start_cmd(&app, kind, &base, compose.as_deref()), 600).await?;
    let (up, code) = health(&s, app.port, health_path(&app), 30, strict(&app, kind)).await;
    save_status(&host, &app, kind, Some(&target), if up { "ok (rolled back)" } else { "rolled back, not responding" }, None).await;
    Ok(json!({"app": app.name, "now_running": target, "responding": up, "http_status": code}))
}

pub async fn remove(host: &Host, vault: &Vault, app: &AppDef, delete_files: bool) -> Result<Value> {
    let s = open(host, vault).await?;
    let base = base_dir(app, &s.home);
    if delete_files && risky_dir(&base, &s.home) {
        bail!("Refusing to delete {base}: it is not an app folder. Remove the files by hand if you really mean it.");
    }
    let slug = app.slug();
    let mut cmds = vec![
        format!("pm2 delete {slug} >/dev/null 2>&1 && pm2 save >/dev/null 2>&1"),
        leftovers_cmd(&slug, &base),
        format!("[ -d {cur} ] && cd {cur} && docker compose -p {slug} down >/dev/null 2>&1", cur = qp(&base, "/current")),
        format!("{SUDO} [ -f {CADDY_DIR}/{slug}.caddy ] && $S rm -f {CADDY_DIR}/{slug}.caddy && $S systemctl reload caddy"),
    ];
    if delete_files {
        cmds.push(format!("rm -rf -- {}", q(&base)));
    }
    for c in &cmds {
        let _ = run(&s.h, &format!("{c}; true"), 120).await;
    }
    Ok(json!({"removed": app.name, "files_deleted": delete_files, "folder": base}))
}

pub async fn apply_env(host: &Host, vault: &Vault, app: &AppDef) -> Result<Value> {
    check_env(&app.env)?;
    let s = open(host, vault).await?;
    let base = base_dir(app, &s.home);
    let kind = kind_of(app);
    if run(&s.h, &format!("[ -d {} ]", qp(&base, "/current")), 20).await?.exit_code != Some(0) {
        return Ok(json!({"saved": true, "note": "Not deployed yet; the variables are used on the next deploy."}));
    }
    write_secret(&s.h, &s.sftp, &format!("{base}/shared/.env"), env_file(app).as_bytes()).await?;
    let cmd = match kind {
        AppKind::Node | AppKind::Python => {
            let eco_path = format!("{base}/shared/ecosystem.config.cjs");
            let old = run(&s.h, &format!("cat {}", q(&eco_path)), 20).await?.stdout;
            let start = old
                .split("module.exports = ")
                .nth(1)
                .and_then(|j| serde_json::from_str::<Value>(j.trim().trim_end_matches(';')).ok())
                .and_then(|v| v["apps"][0]["burrow_start"].as_str().map(String::from))
                .unwrap_or_else(|| "npm start".into());
            write_secret(&s.h, &s.sftp, &eco_path, ecosystem(app, &base, &start, kind == AppKind::Python).as_bytes()).await?;
            start_cmd(app, kind, &base, None)
        }
        AppKind::Compose => {
            let file = compose_file_in_current(&s, &base).await.unwrap_or_else(|| "burrow.compose.yml".into());
            format!("cd {} && docker compose -p {} -f {} --env-file .env up -d", qp(&base, "/current"), app.slug(), q(&file))
        }
        _ => "true".into(),
    };
    let current = run(&s.h, &format!("readlink {}", qp(&base, "/current")), 20).await?.stdout.trim().to_string();
    if !current.is_empty() {
        run(&s.h, &snapshot_config_cmd(&base, &current), 20).await?;
    }
    let r = run(&s.h, &cmd, 600).await?;
    if r.exit_code != Some(0) {
        let err = if r.stderr.trim().is_empty() { r.stdout } else { r.stderr };
        let last: Vec<&str> = err.trim().lines().collect();
        bail!("The variables are saved on the server, but the app did not restart: {}", last[last.len().saturating_sub(6)..].join("\n"));
    }
    let (up, code) = health(&s, app.port, health_path(app), 30, strict(app, kind)).await;
    Ok(json!({"saved": true, "restarted": app.name, "responding": up, "http_status": code}))
}

pub async fn expose(job: Arc<Job>, host: Host, vault: Vault, app: AppDef, open_port: bool) -> Result<Value> {
    check_domain(&app.domain)?;
    check_remote_dir(&app.remote_dir)?;
    let s = open(&host, &vault).await?;
    let base = base_dir(&app, &s.home);
    let kind = kind_of(&app);
    let mut done = vec![];
    if !app.domain.trim().is_empty() {
        let has_caddy = run(&s.h, "command -v caddy >/dev/null && echo yes", 20).await?.stdout.contains("yes");
        if !has_caddy {
            bail!("Caddy is not installed. Run prepare_server with caddy first.");
        }
        let root = if kind == AppKind::Static {
            let files = run(&s.h, &format!("ls {}", qp(&base, "/current")), 20).await?.stdout;
            if files.lines().any(|l| l == "index.html") {
                ""
            } else if files.lines().any(|l| l == "dist") {
                "dist"
            } else {
                ""
            }
            .to_string()
        } else {
            String::new()
        };
        write_caddy_site(&s, &job, &app, &caddy_site(&app, kind, &base, &root)).await?;
        done.push(format!("https://{} now points at the app (the certificate is issued on the first visit; the domain's DNS must point at this server)", app.domain.trim()));
    }
    if open_port && app.domain.trim().is_empty() && !app.listen_everywhere && app.start_command.trim().is_empty() && (app.kind == AppKind::Python || app.detected_kind == AppKind::Python) {
        done.push("Python apps listen only on the server itself. To open the port to others, turn on \"Reachable without a domain\" in the app's settings and deploy again.".into());
    }
    if open_port || !app.domain.trim().is_empty() {
        let ports = if app.domain.trim().is_empty() { app.port.to_string() } else { "80,443".to_string() };
        let fw = format!("{SUDO} if command -v ufw >/dev/null && $S ufw status | grep -q 'Status: active'; then for p in $(echo {ports} | tr ',' ' '); do $S ufw allow $p/tcp >/dev/null; done; echo opened; else echo no-ufw; fi");
        let r = step(&s.h, &job, "Firewall", &fw, 60).await?;
        done.push(if r.contains("opened") { format!("Opened port(s) {ports} in ufw") } else { "No active ufw firewall, nothing to open (a cloud provider firewall may still block it)".into() });
    }
    if done.is_empty() {
        bail!("Nothing to do: set a domain on the app, or pass open_port");
    }
    Ok(json!({"app": app.name, "done": done}))
}

pub const COMPONENTS: [&str; 4] = ["node", "pm2", "caddy", "docker"];

pub fn components_for(kind: AppKind, domain: bool) -> Vec<&'static str> {
    let mut v = match kind {
        AppKind::Static => vec!["caddy"],
        AppKind::Compose => vec!["docker"],
        _ => vec!["node", "pm2"],
    };
    if domain && !v.contains(&"caddy") {
        v.push("caddy");
    }
    v
}

pub async fn prepare_server(job: Arc<Job>, host: Host, vault: Vault, components: Vec<String>, check_only: bool) -> Result<Value> {
    let s = open(&host, &vault).await?;
    let probe = "for t in node npm pm2 caddy docker python3 git curl; do if command -v $t >/dev/null; then echo \"$t yes\"; else echo \"$t no\"; fi; done; \
                 . /etc/os-release 2>/dev/null; echo \"os $ID $ID_LIKE\"; if [ \"$(id -u)\" = 0 ]; then echo 'root yes'; elif sudo -n true 2>/dev/null; then echo 'root sudo'; else echo 'root no'; fi";
    let out = run(&s.h, probe, 30).await?.stdout;
    let mut have = serde_json::Map::new();
    let (mut os, mut root) = (String::new(), String::new());
    for l in out.lines() {
        let mut it = l.splitn(2, ' ');
        let (k, v) = (it.next().unwrap_or(""), it.next().unwrap_or("").trim());
        match k {
            "os" => os = v.to_string(),
            "root" => root = v.to_string(),
            "" => {}
            _ => {
                have.insert(k.to_string(), json!(v == "yes"));
            }
        }
    }
    let wanted: Vec<String> = if components.is_empty() { vec!["node".into(), "pm2".into()] } else { components };
    let missing: Vec<String> = wanted.iter().filter(|c| have.get(c.as_str()).and_then(|v| v.as_bool()) != Some(true)).cloned().collect();
    job.log(format!("Server: {os}; admin rights: {root}; missing: {}", if missing.is_empty() { "nothing".into() } else { missing.join(", ") }));
    if check_only || missing.is_empty() {
        return Ok(json!({"installed": have, "os": os, "admin": root, "missing": missing}));
    }
    if root == "no" {
        bail!("Installing needs root or passwordless sudo on the server. Missing: {}", missing.join(", "));
    }
    if !(os.contains("debian") || os.contains("ubuntu")) {
        bail!("Automatic setup supports Debian and Ubuntu. On {os}, install these yourself: {}", missing.join(", "));
    }
    let pre = format!("{SUDO} export DEBIAN_FRONTEND=noninteractive; set -e;");
    let mut order: Vec<String> = missing.clone();
    order.sort_by_key(|c| COMPONENTS.iter().position(|x| x == c).unwrap_or(9));
    for c in &order {
        let cmd = match c.as_str() {
            "node" => format!("{pre} $S apt-get update -qq; $S apt-get install -y -qq curl ca-certificates >/dev/null; curl -fsSL https://deb.nodesource.com/setup_lts.x | $S bash - >/dev/null; $S apt-get install -y -qq nodejs >/dev/null; node -v"),
            "pm2" => format!("{pre} command -v npm >/dev/null || {{ echo 'install node first'; exit 1; }}; $S npm install -g pm2 >/dev/null 2>&1; $S env PATH=$PATH:/usr/bin pm2 startup systemd -u $(whoami) --hp $HOME >/dev/null; pm2 -v"),
            "caddy" => format!(
                "{pre} $S apt-get update -qq; $S apt-get install -y -qq debian-keyring debian-archive-keyring apt-transport-https curl gnupg >/dev/null; \
                 curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/gpg.key | $S gpg --dearmor --yes -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg; \
                 curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt | $S tee /etc/apt/sources.list.d/caddy-stable.list >/dev/null; \
                 $S apt-get update -qq; $S apt-get install -y -qq caddy >/dev/null; caddy version"
            ),
            "docker" => format!("{pre} curl -fsSL https://get.docker.com | $S sh >/dev/null 2>&1; $S usermod -aG docker $(whoami) || true; docker --version"),
            other => bail!("Unknown component {other}. Use: {}", COMPONENTS.join(", ")),
        };
        step(&s.h, &job, &format!("Install {c}"), &cmd, 900).await?;
    }
    Ok(json!({"installed_now": order, "os": os}))
}

fn listing_cmd(folder: &str) -> String {
    format!("cd {} && {{ if stat -c %s . >/dev/null 2>&1; then find . -type f -exec stat -c '%n\t%s\t%Y' {{}} +; else find . -type f -exec stat -f '%N%t%z%t%m' {{}} +; fi; }} | sed 's|^\\./||'", q(folder))
}

pub async fn sync_folder(host: &Host, vault: &Vault, local: &Path, remote: &str, delete: bool) -> Result<Value> {
    let files = collect_files(local)?;
    let count = files.len();
    let s = open(host, vault).await?;
    let remote = remote.trim();
    let remote = if remote == "~" {
        s.home.clone()
    } else if let Some(r) = remote.strip_prefix("~/") {
        format!("{}/{r}", s.home)
    } else {
        remote.to_string()
    };
    let remote = match remote.trim_end_matches('/') {
        "" => "/".to_string(),
        r => r.to_string(),
    };
    if delete && risky_dir(&remote, &s.home) {
        bail!("Refusing to delete files in {remote}: sync into the project's own folder (e.g. ~/site) when delete is on.");
    }
    run(&s.h, &format!("mkdir -p -- {}", q(&remote)), 20).await?;
    let listing = run(&s.h, &listing_cmd(&remote), 120).await?.stdout;
    let mut remote_files = std::collections::HashMap::new();
    for l in listing.lines() {
        let mut it = l.split('\t');
        if let (Some(p), Some(sz), Some(t)) = (it.next(), it.next(), it.next()) {
            remote_files.insert(p.to_string(), (sz.parse::<u64>().unwrap_or(0), t.split('.').next().unwrap_or("0").parse::<i64>().unwrap_or(0)));
        }
    }
    let mut changed = vec![];
    for (rel, abs) in &files {
        let md = std::fs::metadata(abs)?;
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        match remote_files.get(rel) {
            Some((sz, t)) if *sz == md.len() && *t >= mtime => {}
            _ => changed.push((rel.clone(), abs.clone())),
        }
    }
    let mut bytes = 0u64;
    if !changed.is_empty() {
        let archive = pack(changed.clone()).await?;
        bytes = archive.len() as u64;
        write_remote(&s.sftp, &format!("{remote}/.burrow-sync.tgz"), &archive).await?;
        let r = run(&s.h, &format!("cd {} && tar -xzmf .burrow-sync.tgz; C=$?; rm -f .burrow-sync.tgz; exit $C", q(&remote)), 300).await?;
        if r.exit_code != Some(0) {
            bail!("unpacking failed: {}", r.stderr.trim());
        }
    }
    let mut deleted = vec![];
    let trash = format!("{}/.burrow-trash/{}", s.home, crate::clock::text("%Y%m%d-%H%M%S"));
    if delete {
        let local_set: std::collections::HashSet<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
        let ig = Ignore::load(local);
        for p in remote_files.keys() {
            if !local_set.contains(p.as_str()) && !ig.ignored_path(p) && !p.starts_with(".burrow") {
                deleted.push(p.clone());
            }
        }
        deleted.sort();
        for chunk in deleted.chunks(200) {
            let args: Vec<String> = chunk.iter().map(|p| q(p)).collect();
            let cmd = format!("cd {} && T={} && for f in {}; do mkdir -p -- \"$T/$(dirname -- \"$f\")\" && mv -- \"./$f\" \"$T/$f\" || exit 1; done", q(&remote), q(&trash), args.join(" "));
            let r = run(&s.h, &cmd, 120).await?;
            if r.exit_code != Some(0) {
                bail!("Uploaded {} file(s), but could not move the old ones to {trash}: {}", changed.len(), r.stderr.trim());
            }
        }
        let _ = run(&s.h, "find ~/.burrow-trash -mindepth 1 -maxdepth 1 -mtime +14 -exec rm -rf {} +", 60).await;
    }
    let mut out = json!({"remote": remote, "files_checked": count, "uploaded": changed.len(), "upload_size": human(bytes), "deleted": deleted.len(),
        "uploaded_files": changed.iter().take(50).map(|(r, _)| r.clone()).collect::<Vec<_>>()});
    if !deleted.is_empty() {
        out["deleted_files"] = json!(deleted.iter().take(200).collect::<Vec<_>>());
        out["moved_to"] = json!(trash);
        out["note"] = json!("Deleted files were moved to moved_to on the server and are removed for good after 14 days.");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard("*.log", "app.log"));
        assert!(!wildcard("*.log", "logs/app.txt"));
        assert!(wildcard("dist/**", "dist/a/b.js"));
        assert!(wildcard("**/cache", "a/b/cache"));
        assert!(wildcard("file?.txt", "file1.txt"));
    }

    #[test]
    fn ignore_rules() {
        let ig = Ignore(vec![
            Rule { pat: "node_modules".into(), dir_only: false, anchored: false, negate: false },
            Rule { pat: "*.log".into(), dir_only: false, anchored: false, negate: false },
            Rule { pat: "keep.log".into(), dir_only: false, anchored: false, negate: true },
            Rule { pat: "build".into(), dir_only: true, anchored: true, negate: false },
        ]);
        assert!(ig.ignored("node_modules", true));
        assert!(ig.ignored("a/b/x.log", false));
        assert!(!ig.ignored("keep.log", false));
        assert!(ig.ignored("build", true));
        assert!(!ig.ignored("src/build", true));
        assert!(!ig.ignored("src/main.rs", false));
    }

    #[test]
    fn files_in_ignored_folders_are_left_alone() {
        let dir = std::env::temp_dir().join(format!("burrow-ignore-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".gitignore"), "/uploads/\n*.log\n").unwrap();
        let ig = Ignore::load(&dir);
        for p in ["uploads/2024/cat.jpg", "node_modules/x/index.js", ".git/config", "a/b/app.log", ".env.production", "certs/site.pem"] {
            assert!(ig.ignored_path(p), "{p}");
        }
        for p in ["index.html", "src/uploads.js", ".env.example"] {
            assert!(!ig.ignored_path(p), "{p}");
        }
        std::fs::write(dir.join(".env.production"), "A=1").unwrap();
        std::fs::write(dir.join(".npmrc"), "//registry.npmjs.org/:_authToken=x").unwrap();
        std::fs::write(dir.join("index.html"), "x").unwrap();
        let names = || collect_files(&dir).unwrap().into_iter().map(|f| f.0).collect::<Vec<_>>();
        assert_eq!(names(), [".gitignore", "index.html"]);
        assert_eq!(left_out(&dir), [".env.production", ".npmrc"]);
        std::fs::write(dir.join(".burrowignore"), "!.env.production\n").unwrap();
        std::fs::write(dir.join(".npmrc"), "legacy-peer-deps=true").unwrap();
        assert!(names().contains(&".env.production".to_string()) && names().contains(&".npmrc".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn static_sites_hide_dotfiles_and_need_a_real_answer() {
        let site = caddy_site(&AppDef { domain: "a.example.com".into(), ..Default::default() }, AppKind::Static, "/srv/a", "");
        assert!(site.contains("path */.*") && site.contains("respond @hidden 404") && site.matches('{').count() == site.matches('}').count());
        assert!(answers(404, false) && !answers(404, true) && !answers(403, true) && answers(301, true) && !answers(500, false) && !answers(0, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nothing_of_a_stopped_app_keeps_running() {
        let start = |name: &str, cwd: &str| std::process::Command::new("sleep").arg("30").env("name", name).env("pm_cwd", cwd).spawn().unwrap();
        let base = format!("/tmp/it's {}", crate::model::new_id());
        let current = format!("{base}/current");
        let (mut left, mut other, mut elsewhere) = (start("shop", &current), start("shop-2", &current), start("shop", "/srv/shop/current"));
        assert!(std::process::Command::new("bash").arg("-c").arg(leftovers_cmd("shop", &base)).status().unwrap().success());
        assert!(left.try_wait().unwrap().is_some());
        for p in [&mut other, &mut elsewhere] {
            assert!(p.try_wait().unwrap().is_none());
            p.kill().unwrap();
            p.wait().unwrap();
        }
    }

    #[test]
    fn ecosystem_quotes_values() {
        let app = AppDef { name: "My App".into(), port: 4000, env: vec![("TOKEN".into(), "a\"b".into())], ..Default::default() };
        let e = ecosystem(&app, "/home/u/apps/my-app", "npm start", false);
        assert!(e.contains("\"name\": \"my-app\""));
        assert!(e.contains("a\\\"b"));
        assert!(e.contains("\"PORT\": \"4000\""));
    }

    #[test]
    fn hooks_get_the_variables_of_the_app() {
        let app = AppDef { name: "x".into(), port: 4000, env: vec![("TOKEN".into(), "a'$b".into()), ("PORT".into(), "1".into())], ..Default::default() };
        let words = shell_words::split(&env_script(&app)).unwrap();
        assert_eq!(words, ["export", "PORT=4000", "export", "TOKEN=a'$b"]);
        let h = hook(AppKind::Python, "/b", "/b/releases/1", " python manage.py migrate ");
        assert_eq!(h, "export PATH='/b/shared/venv/bin':\"$PATH\"; cd '/b/releases/1' && . '/b/releases/1/.burrow/env.sh' && { python manage.py migrate\n}");
    }

    #[test]
    fn server_folders_cannot_break_the_caddy_config() {
        assert!(check_remote_dir("~/apps/my-api").is_ok());
        assert!(check_remote_dir("/srv/my app").is_ok());
        for bad in ["/srv/x\"\n}\nevil.com {", "/srv/{x}", "/srv/$HOME", "/srv/a\\b", "/srv/`id`"] {
            assert!(check_remote_dir(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn domains_are_validated() {
        for ok in ["", "app.example.com", "*.example.com", "a-b.example.co.uk"] {
            assert!(check_domain(ok).is_ok(), "{ok}");
        }
        for bad in ["localhost", "a b.com", "x.com {\n}", "-a.com", "a..com", "a.*.com"] {
            assert!(check_domain(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn env_names_are_validated() {
        assert!(check_env(&[("DATABASE_URL".into(), "x\ny".into())]).is_ok());
        assert!(check_env(&[("A\nB".into(), String::new())]).is_err());
        assert!(check_env(&[("1A".into(), String::new())]).is_err());
    }

    #[test]
    fn risky_dirs() {
        assert!(risky_dir("/", "/home/u"));
        assert!(risky_dir("/home/u/", "/home/u"));
        assert!(risky_dir("/srv", "/home/u"));
        assert!(risky_dir("/home/u/apps/../..", "/home/u"));
        assert!(!risky_dir("/home/u/apps/site", "/home/u"));
        assert!(!risky_dir("/var/www", "/home/u"));
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        let app = AppDef { name: "x".into(), ..Default::default() };
        assert!(start_cmd(&app, AppKind::Node, "/home/a b/apps/x", None).contains("'/home/a b/apps/x/shared/ecosystem.config.cjs'"));
        assert_eq!(switch_cmd("/b", "/b/releases/1"), "ln -sfn '/b/releases/1' '/b/current.tmp' && mv -Tf '/b/current.tmp' '/b/current'");
    }

    #[test]
    fn detects_kinds() {
        let f = |names: &[&str]| names.iter().map(|n| (n.to_string(), PathBuf::from(n))).collect::<Vec<_>>();
        assert_eq!(detect_kind(&f(&["package.json", "src/index.ts"])).unwrap(), AppKind::Node);
        assert_eq!(detect_kind(&f(&["requirements.txt", "main.py"])).unwrap(), AppKind::Python);
        assert_eq!(detect_kind(&f(&["Dockerfile", "package.json"])).unwrap(), AppKind::Compose);
        assert_eq!(detect_kind(&f(&["dist/index.html"])).unwrap(), AppKind::Static);
        assert!(detect_kind(&f(&["notes.txt"])).is_err());
    }

    #[test]
    fn apps_saved_before_the_choice_existed_stay_reachable() {
        let old: AppDef = serde_json::from_str(r#"{"name": "api", "kind": "Python"}"#).unwrap();
        assert!(old.listen_everywhere);
        assert!(!AppDef::default().listen_everywhere);
        let saved: AppDef = serde_json::from_value(serde_json::to_value(AppDef::default()).unwrap()).unwrap();
        assert!(!saved.listen_everywhere);
    }

    #[test]
    fn going_back_picks_an_older_release_even_when_the_app_writes_into_it() {
        let dir = crate::test_shell::Folder::new();
        let script = format!("for r in 20260103-1 20260101-1 20260102-1; do mkdir -p app/releases/$r; sleep 0.1; touch app/releases/$r; done; {}", releases_cmd("app"));
        let out = crate::test_shell::run(&dir, &script).out;
        assert_eq!(out.lines().collect::<Vec<_>>(), ["20260103-1", "20260102-1", "20260101-1"]);
    }

    #[test]
    fn python_apps_listen_only_on_the_server_itself() {
        let dir = crate::test_shell::Folder::new();
        dir.write("main.py", "app = 1");
        dir.write("requirements.txt", "uvicorn");
        let steps = plan(&AppDef { name: "api".into(), local_path: dir.0.to_string_lossy().into(), ..Default::default() }).unwrap().to_string();
        assert!(steps.contains("--host 127.0.0.1") && !steps.contains("0.0.0.0"), "{steps}");
    }

    #[test]
    fn files_are_listed_with_basic_tools() {
        let f = crate::test_shell::Folder::new();
        f.write("in/sub/a b.txt", "hello");
        let r = crate::test_shell::run(&f, &format!("find() {{ for a in \"$@\"; do [ \"$a\" != -printf ] || return 9; done; command find \"$@\"; }}; {}", listing_cmd("in")));
        let line: Vec<&str> = r.out.trim_end().split('\t').collect();
        assert_eq!(line[..2], ["sub/a b.txt", "5"], "{} {}", r.out, r.err);
        assert!(line[2].parse::<f64>().unwrap() > 1.0e9);
    }

    #[test]
    fn the_state_of_an_app_is_told_in_sentences() {
        let v = json!({"app": "shop", "host": "web", "kind": "Node.js", "port": 3000, "current_release": "20261201-1", "releases": ["20261201-1", "20261101-1"], "process": {"status": "online", "restarts": 2, "memory_mb": 80, "cpu": 1.0, "running_secs": 3 * 86_400 + 60}, "responding": true, "http_status": "200", "domain": "shop.example"});
        assert_eq!(tell(&v), ["shop is running on web for 3 days", "It answers on port 3000 (HTTP 200)", "Release 20261201-1, 1 older one to go back to", "80 MB of memory, 1% of the processor, restarted 2 times", "Address: https://shop.example"]);
        let v = json!({"app": "shop", "host": "web", "port": 3000, "current_release": "", "releases": [], "process": {"status": "errored"}, "responding": false, "http_status": ""});
        assert_eq!(tell(&v), ["shop is not running on web (errored)", "It does not answer on port 3000"]);
        assert_eq!(tell(&json!({"restarted": "shop", "port": 3000, "responding": true, "http_status": "200"})), ["shop was restarted", "It answers on port 3000 (HTTP 200)"]);
    }
}
