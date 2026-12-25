use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const APP_NAME: &str = "Burrow";

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

pub fn now() -> String {
    crate::clock::text("%Y-%m-%d %H:%M:%S")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Host {
    pub id: String,
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub key_id: String,
    pub use_agent: bool,
    pub forward_agent: bool,
    pub group: String,
    pub tags: Vec<String>,
    pub color: [u8; 3],
    pub notes: String,
    pub startup_snippet: String,
    pub favorite: bool,
    #[serde(default = "yes")]
    pub agent_access: bool,
    pub agent_read_only: bool,
    pub agent_full_until: i64,
    pub agent_confirm: Option<ConfirmLevel>,
    pub keepalive_secs: u32,
    pub jump_host: String,
    pub last_connected: String,
    pub connect_count: u32,
    pub production: bool,
    pub mac: String,
}

fn yes() -> bool {
    true
}

impl Default for Host {
    fn default() -> Self {
        Host {
            id: new_id(),
            label: String::new(),
            address: String::new(),
            port: 22,
            username: String::new(),
            password: String::new(),
            key_id: String::new(),
            use_agent: false,
            forward_agent: false,
            group: String::new(),
            tags: vec![],
            color: [88, 140, 255],
            notes: String::new(),
            startup_snippet: String::new(),
            favorite: false,
            agent_access: false,
            agent_read_only: false,
            agent_full_until: 0,
            agent_confirm: None,
            keepalive_secs: 30,
            jump_host: String::new(),
            last_connected: String::new(),
            connect_count: 0,
            production: false,
            mac: String::new(),
        }
    }
}

impl Host {
    pub fn display_name(&self) -> String {
        if self.label.trim().is_empty() {
            self.address.clone()
        } else {
            self.label.clone()
        }
    }
    pub fn target(&self) -> String {
        let user = if self.username.is_empty() { "" } else { &self.username };
        let at = if user.is_empty() { "" } else { "@" };
        if self.port == 22 {
            format!("{user}{at}{}", self.address)
        } else {
            format!("{user}{at}{}:{}", self.address, self.port)
        }
    }
    pub fn initials(&self) -> String {
        let name = self.display_name();
        let mut s: String = name
            .split(|c: char| c.is_whitespace() || c == '-' || c == '.' || c == '_')
            .filter(|w| !w.is_empty())
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect();
        if s.is_empty() {
            s = "?".into();
        }
        s.to_uppercase()
    }
    pub fn parse_quick(s: &str) -> Option<Host> {
        let s = s.trim().trim_start_matches("ssh ").trim();
        if s.is_empty() || s.contains(' ') {
            return None;
        }
        let (user, rest) = match s.rsplit_once('@') {
            Some((u, r)) => (u.to_string(), r),
            None => (String::new(), s),
        };
        let (addr, port) = if let Some((inside, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().ok()?,
                None if after.is_empty() => 22,
                None => return None,
            };
            (inside.to_string(), port)
        } else if rest.parse::<std::net::Ipv6Addr>().is_ok() {
            (rest.to_string(), 22)
        } else {
            match rest.split_once(':') {
                Some((a, p)) => (a.to_string(), p.parse::<u16>().ok().filter(|p| *p > 0)?),
                None => (rest.to_string(), 22),
            }
        };
        if addr.is_empty() {
            return None;
        }
        Some(Host {
            label: addr.clone(),
            address: addr,
            port,
            username: user,
            ..Default::default()
        })
    }
    pub fn matches(&self, q: &str) -> bool {
        let q = q.to_lowercase();
        if q.is_empty() {
            return true;
        }
        [&self.label, &self.address, &self.username, &self.group, &self.notes]
            .iter()
            .any(|f| f.to_lowercase().contains(&q))
            || self.tags.iter().any(|t| t.to_lowercase().contains(&q))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SshKey {
    pub id: String,
    pub name: String,
    pub private_key: String,
    pub passphrase: String,
    pub public_key: String,
    pub fingerprint: String,
    pub created: String,
    pub certificate: String,
}

impl Default for SshKey {
    fn default() -> Self {
        SshKey {
            id: new_id(),
            name: String::new(),
            private_key: String::new(),
            passphrase: String::new(),
            public_key: String::new(),
            certificate: String::new(),
            fingerprint: String::new(),
            created: now(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub command: String,
    pub description: String,
    pub tags: Vec<String>,
    pub stop_on_error: bool,
    pub timer: crate::timed::Timer,
}

pub fn snippet_params(cmd: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut rest = cmd;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        let inner = &after[..j];
        let (name, default) = match inner.split_once(':') {
            Some((n, d)) => (n.trim(), d.trim()),
            None => (inner.trim(), ""),
        };
        let template = inner.starts_with('-') || inner.ends_with('-') || matches!(name, "end" | "else" | "break" | "continue");
        let ok = !template && name.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_') && name.len() <= 40 && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ');
        if ok && !out.iter().any(|(n, _)| n == name) {
            out.push((name.to_string(), default.to_string()));
        }
        rest = &after[j + 2..];
    }
    out
}

pub fn fill_snippet(cmd: &str, values: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut rest = cmd;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        let inner = &after[..j];
        let name = inner.split_once(':').map(|(n, _)| n).unwrap_or(inner).trim();
        out.push_str(&rest[..i]);
        match values.iter().find(|(n, _)| n == name) {
            Some((_, v)) => out.push_str(v),
            None => out.push_str(&rest[i..i + 2 + j + 2]),
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    out
}

impl Snippet {
    pub fn for_terminal(&self, cmd: &str) -> String {
        if self.stop_on_error && cmd.trim().contains('\n') {
            format!("(\nset -e\n{}\n)", cmd.trim_end())
        } else {
            cmd.to_string()
        }
    }

    pub fn for_exec(&self, cmd: &str) -> String {
        if self.stop_on_error {
            format!("set -e\n{cmd}")
        } else {
            cmd.to_string()
        }
    }
}

impl Default for Snippet {
    fn default() -> Self {
        Snippet {
            id: new_id(),
            name: String::new(),
            command: String::new(),
            description: String::new(),
            tags: vec![],
            stop_on_error: false,
            timer: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ForwardKind {
    Local,
    Dynamic,
    Remote,
}

impl ForwardKind {
    pub fn label(&self) -> &'static str {
        match self {
            ForwardKind::Local => "Local",
            ForwardKind::Dynamic => "Dynamic (SOCKS)",
            ForwardKind::Remote => "Remote",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PortForward {
    pub id: String,
    pub name: String,
    pub host_id: String,
    pub kind: ForwardKind,
    pub bind_address: String,
    pub bind_port: u16,
    pub dest_host: String,
    pub dest_port: u16,
    pub auto_start: bool,
}

impl Default for PortForward {
    fn default() -> Self {
        PortForward {
            id: new_id(),
            name: String::new(),
            host_id: String::new(),
            kind: ForwardKind::Local,
            bind_address: "127.0.0.1".into(),
            bind_port: 8080,
            dest_host: "127.0.0.1".into(),
            dest_port: 80,
            auto_start: false,
        }
    }
}

impl PortForward {
    pub fn auto_name(&self) -> String {
        match self.kind {
            ForwardKind::Dynamic => format!("SOCKS proxy {}", self.bind_port),
            _ => format!("Port {}", self.dest_port),
        }
    }

    pub fn describe(&self) -> String {
        match self.kind {
            ForwardKind::Local => format!(
                "{}:{} → {}:{}",
                self.bind_address, self.bind_port, self.dest_host, self.dest_port
            ),
            ForwardKind::Dynamic => format!("SOCKS5 on {}:{}", self.bind_address, self.bind_port),
            ForwardKind::Remote => format!("server {}:{} → this computer {}:{}", self.bind_address, self.bind_port, self.dest_host, self.dest_port),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub added: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct HistoryEntry {
    pub host_id: String,
    pub label: String,
    pub target: String,
    pub kind: String,
    pub at: String,
    pub by_agent: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ConfirmLevel {
    #[default]
    Off,
    Risky,
    Changes,
}

impl ConfirmLevel {
    pub fn label(self) -> &'static str {
        match self {
            ConfirmLevel::Off => "Never ask",
            ConfirmLevel::Risky => "Ask before deleting, deploying and other risky actions",
            ConfirmLevel::Changes => "Ask before anything that changes something",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum AgentKind {
    #[default]
    ClaudeCode,
    Codex,
    Antigravity,
    Custom,
}

impl AgentKind {
    pub fn label(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Antigravity => "Antigravity",
            AgentKind::Custom => "Other command",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AgentChatSettings {
    pub kind: AgentKind,
    pub folder: String,
    pub custom_command: String,
    pub recent_folders: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentSettings {
    pub enabled: bool,
    pub confirm: ConfirmLevel,
    pub confirm_chosen: bool,
    pub allow_exec: bool,
    pub allow_file_write: bool,
    pub allow_vault_edit: bool,
    pub allow_secrets: bool,
    pub allow_app_control: bool,
    pub allow_deploy: bool,
    pub folders: Vec<String>,
    pub blocked_folders: Vec<String>,
    pub per_server: bool,
    pub dry_run: bool,
    pub on_production: ConfirmLevel,
    pub ask_secret_files: bool,
}

impl AgentSettings {
    pub fn asks_about_secret_files(&self) -> bool {
        self.ask_secret_files && !self.allow_secrets
    }

    pub fn still_asks(&self) -> Vec<&'static str> {
        let production = match self.on_production {
            ConfirmLevel::Off => None,
            ConfirmLevel::Risky => Some("before risky actions on production servers"),
            ConfirmLevel::Changes => Some("before any change on production servers"),
        };
        production.into_iter().chain(self.asks_about_secret_files().then_some("before using files with passwords (such as .env)")).chain(["before using folders on this computer that are not on the list below"]).collect()
    }
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            enabled: true,
            confirm: ConfirmLevel::Risky,
            confirm_chosen: false,
            allow_exec: true,
            allow_file_write: true,
            allow_vault_edit: true,
            allow_secrets: false,
            allow_app_control: true,
            allow_deploy: true,
            folders: vec![],
            blocked_folders: vec![],
            per_server: false,
            dry_run: false,
            on_production: ConfirmLevel::Changes,
            ask_secret_files: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum WarnLevel {
    Off,
    #[default]
    Production,
    All,
}

impl WarnLevel {
    pub fn label(self) -> &'static str {
        match self {
            WarnLevel::Off => "Never",
            WarnLevel::Production => "On production servers",
            WarnLevel::All => "On every server",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum CursorStyle {
    #[default]
    Block,
    Bar,
    Underline,
}

impl CursorStyle {
    pub fn label(self) -> &'static str {
        match self {
            CursorStyle::Block => "Block",
            CursorStyle::Bar => "Bar",
            CursorStyle::Underline => "Underline",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub kind: AgentKind,
    pub model: String,
    pub notice_seen: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings { enabled: true, kind: AgentKind::ClaudeCode, model: String::new(), notice_seen: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub font_size: f32,
    pub term_theme: usize,
    pub scrollback: usize,
    pub confirm_close: bool,
    pub list_view: bool,
    pub hidden_pages: Vec<String>,
    pub search_key_in_terminal: bool,
    pub copy_on_select: bool,
    pub check_updates: bool,
    pub confirm_paste: bool,
    pub agent: AgentSettings,
    pub agent_chat: AgentChatSettings,
    pub warn_commands: WarnLevel,
    pub ai: AiSettings,
    pub last_seen_version: String,
    pub app_theme: usize,
    pub accent: [u8; 3],
    pub ui_scale: f32,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub line_height: f32,
    pub persistent_terminals: bool,
    pub external_editor: String,
    pub watched_domains: Vec<String>,
    pub sync: SyncSettings,
    pub remember_commands: bool,
    pub offer_forwards: bool,
    pub alerts: AlertSettings,
    pub backup_dir: String,
    pub check_domain_dates: bool,
    pub status_page: StatusPage,
    pub log_sources: Vec<LogSource>,
    pub lock: LockSettings,
    pub shortcuts: std::collections::BTreeMap<String, String>,
    pub start_tabs: StartTabs,
    pub workspaces: Vec<crate::workspace::Workspace>,
    pub tell_when_done: bool,
    pub done_after_secs: u32,
    pub suggest_commands: bool,
    pub command_blocks: bool,
    pub record_terminals: bool,
    pub record_production: bool,
    pub console: ConsoleSettings,
    pub team: TeamSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct TeamMember {
    pub id: String,
    pub name: String,
    pub to: String,
    pub verify: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct TeamSettings {
    pub on: bool,
    pub folder: String,
    pub name: String,
    pub id: String,
    pub open_key: String,
    pub sign_key: String,
    pub members: Vec<TeamMember>,
    pub removed: Vec<String>,
    pub groups: Vec<String>,
    pub passwords: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ConsoleSettings {
    pub run: bool,
    pub links: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct LockSettings {
    pub after_mins: u32,
    pub hello: bool,
    pub agents_continue: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum StartTabs {
    #[default]
    Offer,
    Reopen,
    Nothing,
}

impl StartTabs {
    pub fn label(self) -> &'static str {
        match self {
            StartTabs::Offer => "Offer to reopen the last tabs",
            StartTabs::Reopen => "Reopen the last tabs",
            StartTabs::Nothing => "Start empty",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum LogKind {
    #[default]
    File,
    Systemd,
    Docker,
    Pm2,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct LogSource {
    pub id: String,
    pub host_id: String,
    pub kind: LogKind,
    pub name: String,
    pub on: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StatusPage {
    pub title: String,
    pub items: Vec<String>,
    pub app_id: String,
}

impl Default for StatusPage {
    fn default() -> Self {
        StatusPage { title: "Status".into(), items: vec![], app_id: String::new() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AlertSettings {
    pub enabled: bool,
    pub every_mins: u32,
    pub disk_percent: u32,
    pub down: bool,
    pub disk: bool,
    pub services: bool,
    pub certs: bool,
    pub apps: bool,
    pub keep_running: bool,
    pub skip_hosts: Vec<String>,
    pub ignore: Vec<String>,
}

impl Default for AlertSettings {
    fn default() -> Self {
        AlertSettings { enabled: false, every_mins: 5, disk_percent: 90, down: true, disk: true, services: true, certs: true, apps: true, keep_running: true, skip_hosts: vec![], ignore: vec![] }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SyncMode {
    #[default]
    TwoWay,
    Receive,
    Send,
}

impl SyncMode {
    pub const ALL: [SyncMode; 3] = [SyncMode::TwoWay, SyncMode::Receive, SyncMode::Send];

    pub fn label(self) -> &'static str {
        match self {
            SyncMode::TwoWay => "Both ways",
            SyncMode::Receive => "Only receive newer data",
            SyncMode::Send => "Only send my data",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            SyncMode::TwoWay => "both ways",
            SyncMode::Receive => "only receives",
            SyncMode::Send => "only sends",
        }
    }

    pub fn serves(self) -> bool {
        matches!(self, SyncMode::TwoWay | SyncMode::Send)
    }

    pub fn accepts(self) -> bool {
        matches!(self, SyncMode::TwoWay | SyncMode::Receive)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SyncSettings {
    pub enabled: bool,
    pub mode: SyncMode,
    pub password: String,
    pub auto: bool,
    pub addresses: Vec<String>,
    pub folder_on: bool,
    pub folder: String,
    pub folder_id: String,
    pub folder_password: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dark: true,
            font_size: 14.0,
            term_theme: 0,
            scrollback: 5000,
            confirm_close: true,
            list_view: false,
            hidden_pages: vec![],
            search_key_in_terminal: false,
            copy_on_select: false,
            check_updates: true,
            confirm_paste: true,
            agent: AgentSettings::default(),
            agent_chat: AgentChatSettings::default(),
            warn_commands: WarnLevel::default(),
            ai: AiSettings::default(),
            last_seen_version: String::new(),
            app_theme: 0,
            accent: [0x1E, 0x90, 0xFF],
            ui_scale: 1.0,
            cursor_style: CursorStyle::Block,
            cursor_blink: false,
            line_height: 1.0,
            persistent_terminals: false,
            external_editor: String::new(),
            watched_domains: vec![],
            sync: SyncSettings::default(),
            remember_commands: true,
            suggest_commands: true,
            command_blocks: false,
            record_terminals: false,
            record_production: false,
            console: ConsoleSettings::default(),
            team: TeamSettings::default(),
            offer_forwards: true,
            alerts: AlertSettings::default(),
            backup_dir: String::new(),
            check_domain_dates: false,
            status_page: StatusPage::default(),
            log_sources: vec![],
            lock: LockSettings::default(),
            shortcuts: Default::default(),
            start_tabs: StartTabs::default(),
            workspaces: vec![],
            tell_when_done: true,
            done_after_secs: 30,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Vault {
    pub hosts: Vec<Host>,
    pub keys: Vec<SshKey>,
    pub snippets: Vec<Snippet>,
    pub scenarios: Vec<crate::scenarios::Scenario>,
    pub forwards: Vec<PortForward>,
    pub known_hosts: Vec<KnownHost>,
    pub history: Vec<HistoryEntry>,
    pub apps: Vec<AppDef>,
    pub settings: Settings,
    pub backups: Vec<BackupJob>,
    pub backup_lock: BackupLock,
    #[serde(skip)]
    pub broken: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupLock {
    pub on: bool,
    pub keys: Vec<String>,
}

impl BackupLock {
    pub fn current(&self) -> Option<&str> {
        self.keys.first().map(|k| k.as_str()).filter(|_| self.on)
    }

    pub fn add(&mut self, key: String) {
        self.keys.retain(|k| *k != key);
        self.keys.insert(0, key);
    }

    pub fn merged(base: &BackupLock, ours: BackupLock, theirs: BackupLock) -> BackupLock {
        let (mut first, second) = if ours == *base { (theirs, ours) } else { (ours, theirs) };
        for k in second.keys {
            if !first.keys.contains(&k) {
                first.keys.push(k);
            }
        }
        first
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BackupKind {
    #[default]
    Postgres,
    Mysql,
    Folder,
}

impl BackupKind {
    pub fn label(self) -> &'static str {
        match self {
            BackupKind::Postgres => "PostgreSQL database",
            BackupKind::Mysql => "MySQL or MariaDB database",
            BackupKind::Folder => "Folder",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupJob {
    pub id: String,
    pub name: String,
    pub host_id: String,
    pub kind: BackupKind,
    pub target: String,
    pub container: String,
    pub every_hours: u32,
    pub keep: u32,
    pub last_at: String,
    pub last_ok: bool,
    pub last_note: String,
}

impl Default for BackupJob {
    fn default() -> Self {
        BackupJob { id: new_id(), name: String::new(), host_id: String::new(), kind: BackupKind::Postgres, target: String::new(), container: String::new(), every_hours: 24, keep: 7, last_at: String::new(), last_ok: false, last_note: String::new() }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum AppKind {
    #[default]
    Auto,
    Node,
    Python,
    Static,
    Compose,
}

impl AppKind {
    pub fn label(&self) -> &'static str {
        match self {
            AppKind::Auto => "Detect automatically",
            AppKind::Node => "Node.js",
            AppKind::Python => "Python",
            AppKind::Static => "Static site",
            AppKind::Compose => "Docker Compose",
        }
    }
    pub fn parse(s: &str) -> AppKind {
        match s.trim().to_lowercase().as_str() {
            "node" | "nodejs" | "node.js" | "js" => AppKind::Node,
            "python" | "py" => AppKind::Python,
            "static" | "html" | "site" => AppKind::Static,
            "compose" | "docker" | "docker-compose" => AppKind::Compose,
            _ => AppKind::Auto,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppDef {
    pub id: String,
    pub name: String,
    pub host_id: String,
    pub kind: AppKind,
    pub local_path: String,
    pub remote_dir: String,
    pub port: u16,
    pub health_path: String,
    pub install_command: String,
    pub build_command: String,
    pub start_command: String,
    pub domain: String,
    pub env: Vec<(String, String)>,
    pub keep_releases: u32,
    pub detected_kind: AppKind,
    pub current_release: String,
    pub last_deploy: String,
    pub last_status: String,
    pub before_command: String,
    pub after_command: String,
    pub backup_first: String,
    pub branch: String,
    pub preview_of: String,
    pub remove_at: i64,
    #[serde(default = "yes")]
    pub listen_everywhere: bool,
}

impl Default for AppDef {
    fn default() -> Self {
        AppDef {
            id: new_id(),
            name: String::new(),
            host_id: String::new(),
            kind: AppKind::Auto,
            local_path: String::new(),
            remote_dir: String::new(),
            port: 3000,
            health_path: "/".into(),
            install_command: String::new(),
            build_command: String::new(),
            start_command: String::new(),
            domain: String::new(),
            env: vec![],
            keep_releases: 5,
            detected_kind: AppKind::Auto,
            current_release: String::new(),
            last_deploy: String::new(),
            last_status: String::new(),
            before_command: String::new(),
            after_command: String::new(),
            backup_first: String::new(),
            branch: String::new(),
            preview_of: String::new(),
            remove_at: 0,
            listen_everywhere: false,
        }
    }
}

impl AppDef {
    pub fn slug(&self) -> String {
        let s: String = self.name.trim().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let s = s.trim_matches('-').to_string();
        if s.is_empty() { "app".into() } else { s }
    }
}

pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(custom) = std::env::var_os("BURROW_DATA_DIR").filter(|v| !v.is_empty()) {
            let d = PathBuf::from(custom);
            let _ = std::fs::create_dir_all(&d);
            crate::secure::restrict_dir(&d);
            return d;
        }
        if cfg!(any(test, feature = "testing")) {
            let d = std::env::temp_dir().join(format!("burrow-tests-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&d);
            return d;
        }
        if let Some(p) = crate::platform::current() {
            let d = p.data_dir();
            let _ = std::fs::create_dir_all(&d);
            crate::secure::restrict_dir(&d);
            return d;
        }
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        let d = base.join(APP_NAME);
        migrate_old_data(&base.join("Shellport"), &d);
        let _ = std::fs::create_dir_all(&d);
        crate::secure::restrict_dir(&d);
        d
    })
    .clone()
}

fn migrate_old_data(old: &std::path::Path, new: &std::path::Path) {
    if new.join("vault.json").exists() || !old.join("vault.json").exists() {
        return;
    }
    if std::fs::create_dir_all(new).is_err() {
        return;
    }
    for name in ["vault.json", "agent-activity.jsonl"] {
        let _ = std::fs::copy(old.join(name), new.join(name));
    }
}

pub fn vault_path() -> PathBuf {
    data_dir().join("vault.json")
}

pub fn agent_log_path() -> PathBuf {
    data_dir().join("agent-activity.jsonl")
}

pub fn bridge_path() -> PathBuf {
    data_dir().join("bridge.json")
}

pub fn keep_vault_copy(why: &str) -> Result<()> {
    let data = match std::fs::read(vault_path()) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let dir = data_dir().join("vault-copies");
    std::fs::create_dir_all(&dir)?;
    crate::secure::restrict_dir(&dir);
    crate::secure::write_private(&dir.join(format!("vault-{why}-{}.json", crate::clock::text("%Y%m%d-%H%M%S"))), &data)?;
    let start = format!("vault-{why}-");
    let mut old: Vec<PathBuf> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&start))).collect();
    old.sort();
    for p in old.iter().rev().skip(10) {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

pub fn same_address(a: &Host, b: &Host) -> bool {
    let clean = |h: &Host| h.address.trim().trim_matches(['[', ']']).trim_end_matches('.').to_lowercase();
    a.port == b.port && clean(a) == clean(b)
}

pub fn limit_like(others: &[Host], h: &mut Host) {
    let alike: Vec<&Host> = others.iter().filter(|o| o.id != h.id && same_address(o, h)).collect();
    for o in alike {
        h.agent_access &= o.agent_access;
        h.agent_read_only |= o.agent_read_only;
        h.production |= o.production;
    }
}

pub fn agent_view(v: &Vault, h: &Host) -> Host {
    let now = crate::clock::unix();
    let timed = |h: &Host| {
        let mut h = h.clone();
        if v.settings.agent.per_server && h.agent_full_until > now {
            h.agent_read_only = false;
        }
        h
    };
    let mut out = timed(h);
    limit_like(&v.hosts.iter().map(timed).collect::<Vec<_>>(), &mut out);
    out
}

pub fn confirm_level(v: &Vault, h: &Host) -> ConfirmLevel {
    let all = v.settings.agent.confirm;
    if !v.settings.agent.per_server {
        return all;
    }
    v.hosts.iter().filter(|o| o.id != h.id && same_address(o, h)).chain([h]).map(|o| o.agent_confirm.unwrap_or(all)).max().unwrap_or(all)
}

pub struct VaultLock(#[allow(dead_code)] Option<std::fs::File>);

impl VaultLock {
    pub fn acquired(&self) -> bool {
        self.0.is_some()
    }
}

pub fn lock_vault() -> VaultLock {
    lock_vault_in(&data_dir())
}

pub fn lock_vault_in(dir: &std::path::Path) -> VaultLock {
    let Ok(f) = crate::secure::private_options().create(true).truncate(false).write(true).open(dir.join("vault.lock")) else { return VaultLock(None) };
    for _ in 0..60 {
        if f.try_lock().is_ok() {
            return VaultLock(Some(f));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    VaultLock(None)
}

pub fn vault_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(vault_path()).and_then(|m| m.modified()).ok()
}

fn keep_damaged_copy(p: &std::path::Path) {
    let Ok(data) = std::fs::read(p) else { return };
    let first = p.with_extension("damaged.json");
    let target = match std::fs::read(&first) {
        Ok(old) if old == data => return,
        Ok(_) => p.with_extension(format!("damaged-{}.json", crate::clock::text("%Y%m%d-%H%M%S"))),
        Err(_) => first,
    };
    if !target.exists() {
        let _ = crate::secure::write_private(&target, &data);
    }
}

impl Vault {
    pub fn try_load() -> Result<Vault> {
        let p = vault_path();
        let mut last = None;
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            let text = match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vault::starter()),
                Err(e) => {
                    last = Some(anyhow::Error::from(e));
                    continue;
                }
            };
            let text = text.trim_start_matches('\u{feff}');
            match crate::secure::open(text).and_then(|s| Ok(serde_json::from_str::<Vault>(s.trim_start_matches('\u{feff}'))?)) {
                Ok(v) => return Ok(v),
                Err(e) if e.is::<crate::vault_key::Locked>() => return Err(e),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| anyhow!("unknown error")).context(format!("{} could not be read", p.display())))
    }

    pub fn load() -> Vault {
        match Vault::try_load() {
            Ok(v) => v,
            Err(e) => {
                if !e.is::<crate::vault_key::Locked>() {
                    keep_damaged_copy(&vault_path());
                }
                eprintln!("{e:#}");
                Vault { broken: true, ..Vault::starter() }
            }
        }
    }

    pub fn starter() -> Vault {
        let mut v = Vault::default();
        for (name, cmd, desc) in [
            ("System overview", "uname -a && uptime && df -h / && free -h", "Kernel, load, disk and memory at a glance"),
            ("Top processes", "ps aux --sort=-%cpu | head -n 15", "The 15 busiest processes"),
            ("Disk usage here", "du -sh * 2>/dev/null | sort -h | tail -n 20", "Biggest items in the current folder"),
            ("Listening ports", "ss -tulpn 2>/dev/null || netstat -tulpn", "Which services listen on which ports"),
            ("Update packages (Debian/Ubuntu)", "sudo apt update && sudo apt upgrade -y", "Refresh and upgrade packages"),
        ] {
            v.snippets.push(Snippet {
                name: name.into(),
                command: cmd.into(),
                description: desc.into(),
                ..Default::default()
            });
        }
        v
    }

    pub fn change<T>(f: impl FnOnce(&mut Vault) -> Result<T>) -> Result<T> {
        let lock = lock_vault();
        if !lock.acquired() {
            return Err(anyhow!("Could not lock the vault file: another operation is still saving it"));
        }
        let mut v = Vault::try_load()?;
        let out = f(&mut v)?;
        v.save()?;
        Ok(out)
    }

    pub fn save_over(&mut self, base: &Vault) -> Result<()> {
        let lock = lock_vault();
        if !lock.acquired() {
            return Err(anyhow!("Could not lock the vault file: another operation is still saving it"));
        }
        let disk = Vault::try_load()?;
        if disk != *base {
            *self = merge3(base, std::mem::take(self), disk);
        }
        self.save()
    }

    pub fn save(&self) -> Result<()> {
        if self.broken {
            return Err(anyhow!(
                "The vault file could not be read, so Burrow will not overwrite it. A copy is kept next to it (vault.damaged.json). Restore a backup or fix the file, then restart Burrow."
            ));
        }
        let p = vault_path();
        let tmp = p.with_extension(format!("{}.{}.tmp", std::process::id(), new_id()));
        let data = crate::secure::seal_vault(&serde_json::to_string_pretty(self)?)?;
        crate::secure::write_private(&tmp, data.as_bytes()).context("saving vault")?;
        let mut res = std::fs::rename(&tmp, &p);
        for _ in 0..4 {
            if res.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            res = std::fs::rename(&tmp, &p);
        }
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow::Error::from(e).context("saving vault"));
        }
        Ok(())
    }

    pub fn find_host(&self, r: &str) -> Option<&Host> {
        let r = r.trim();
        let rl = r.to_lowercase();
        self.hosts
            .iter()
            .find(|h| h.id == r)
            .or_else(|| self.hosts.iter().find(|h| h.label.to_lowercase() == rl))
            .or_else(|| self.hosts.iter().find(|h| h.address.to_lowercase() == rl))
            .or_else(|| self.hosts.iter().find(|h| h.target().to_lowercase() == rl))
    }

    pub fn host_by_id(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn find_snippet(&self, r: &str) -> Option<&Snippet> {
        let rl = r.trim().to_lowercase();
        self.snippets
            .iter()
            .find(|s| s.id == r)
            .or_else(|| self.snippets.iter().find(|s| s.name.to_lowercase() == rl))
    }

    pub fn find_key(&self, r: &str) -> Option<&SshKey> {
        let rl = r.trim().to_lowercase();
        self.keys
            .iter()
            .find(|k| k.id == r)
            .or_else(|| self.keys.iter().find(|k| k.name.to_lowercase() == rl))
    }

    pub fn find_app(&self, r: &str) -> Option<&AppDef> {
        let rl = r.trim().to_lowercase();
        self.apps.iter().find(|a| a.id == r).or_else(|| self.apps.iter().find(|a| a.name.to_lowercase() == rl || a.slug() == rl))
    }

    pub fn find_forward(&self, r: &str) -> Option<&PortForward> {
        let rl = r.trim().to_lowercase();
        self.forwards
            .iter()
            .find(|k| k.id == r)
            .or_else(|| self.forwards.iter().find(|k| k.name.to_lowercase() == rl))
    }

    pub fn remove_host(&mut self, id: &str) {
        self.hosts.retain(|h| h.id != id);
        self.forwards.retain(|f| f.host_id != id);
        self.backups.retain(|b| b.host_id != id);
        self.apps.retain(|a| a.host_id != id);
        self.settings.alerts.skip_hosts.retain(|h| h != id);
        crate::inventory::forget(id);
    }

    pub fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self
            .hosts
            .iter()
            .map(|h| h.group.clone())
            .filter(|g| !g.is_empty())
            .collect();
        g.sort();
        g.dedup();
        g
    }

    pub fn record_history(&mut self, host: &Host, kind: &str, by_agent: bool) {
        self.history.insert(
            0,
            HistoryEntry {
                host_id: host.id.clone(),
                label: host.display_name(),
                target: host.target(),
                kind: kind.into(),
                at: now(),
                by_agent,
            },
        );
        self.history.truncate(300);
        if let Some(h) = self.hosts.iter_mut().find(|h| h.id == host.id) {
            h.last_connected = now();
            h.connect_count += 1;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Backup {
    format: String,
    salt: String,
    nonce: String,
    data: String,
}

pub fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| anyhow!("key derivation failed: {e}"))?;
    Ok(key)
}

#[cfg(any(test, feature = "testing"))]
pub fn export_encrypted(v: &Vault, password: &str) -> Result<String> {
    use base64::Engine;
    use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
    use rand::RngCore;
    if password.len() < 6 {
        return Err(anyhow!("Use a password of at least 6 characters"));
    }
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);
    let key = derive_key(password, &salt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let plain = serde_json::to_vec(v)?;
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), plain.as_ref())
        .map_err(|_| anyhow!("encryption failed"))?;
    let b = base64::engine::general_purpose::STANDARD;
    Ok(serde_json::to_string_pretty(&Backup {
        format: "shellport-backup-v1".into(),
        salt: b.encode(salt),
        nonce: b.encode(nonce),
        data: b.encode(ct),
    })?)
}

pub fn import_encrypted(text: &str, password: &str) -> Result<Vault> {
    use base64::Engine;
    use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
    let bk: Backup = serde_json::from_str(text).context("not a backup file")?;
    let b = base64::engine::general_purpose::STANDARD;
    let salt = b.decode(bk.salt)?;
    let nonce = b.decode(bk.nonce)?;
    let data = b.decode(bk.data)?;
    if nonce.len() != 24 {
        return Err(anyhow!("The file is damaged"));
    }
    let key = derive_key(password, &salt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let plain = cipher
        .decrypt(XNonce::from_slice(&nonce), data.as_ref())
        .map_err(|_| anyhow!("Wrong password or damaged file"))?;
    Ok(serde_json::from_slice(&plain)?)
}

pub fn merge(into: &mut Vault, other: Vault) -> usize {
    let mut n = 0;
    for h in other.hosts {
        if !into.hosts.iter().any(|x| x.id == h.id) {
            into.hosts.push(h);
            n += 1;
        }
    }
    for k in other.keys {
        if !into.keys.iter().any(|x| x.id == k.id) {
            into.keys.push(k);
            n += 1;
        }
    }
    for s in other.snippets {
        if !into.snippets.iter().any(|x| x.id == s.id || x.name == s.name) {
            into.snippets.push(s);
            n += 1;
        }
    }
    for s in other.scenarios {
        if !into.scenarios.iter().any(|x| x.id == s.id || x.name == s.name) {
            into.scenarios.push(s);
            n += 1;
        }
    }
    for f in other.forwards {
        if !into.forwards.iter().any(|x| x.id == f.id) {
            into.forwards.push(f);
            n += 1;
        }
    }
    for a in other.apps {
        if !into.apps.iter().any(|x| x.id == a.id) {
            into.apps.push(a);
            n += 1;
        }
    }
    for k in other.known_hosts {
        if !into.known_hosts.iter().any(|x| x.host.eq_ignore_ascii_case(&k.host) && x.port == k.port && x.fingerprint == k.fingerprint) {
            into.known_hosts.push(k);
        }
    }
    n
}

pub fn parse_known_hosts(text: &str) -> Vec<KnownHost> {
    use base64::Engine;
    use sha2::Digest;
    let mut out: Vec<KnownHost> = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hosts), Some(key_type), Some(blob)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if hosts.starts_with('|') {
            continue;
        }
        let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(blob) else { continue };
        let fingerprint = format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(&raw)));
        for h in hosts.split(',') {
            if h.contains(['*', '?', '!']) {
                continue;
            }
            let (host, port) = match h.strip_prefix('[').and_then(|r| r.split_once("]:")) {
                Some((host, port)) => match port.parse::<u16>() {
                    Ok(p) => (host.to_string(), p),
                    Err(_) => continue,
                },
                None => (h.to_string(), 22),
            };
            if host.is_empty() || out.iter().any(|k| k.host.eq_ignore_ascii_case(&host) && k.port == port && k.fingerprint == fingerprint) {
                continue;
            }
            out.push(KnownHost { host, port, key_type: key_type.to_string(), fingerprint: fingerprint.clone(), added: now() });
        }
    }
    out
}

fn merge_fields<T: Serialize + serde::de::DeserializeOwned>(base: &T, ours: &T, theirs: &T) -> Option<T> {
    use serde_json::Value;
    let (Value::Object(b), Value::Object(o), Value::Object(mut out)) = (serde_json::to_value(base).ok()?, serde_json::to_value(ours).ok()?, serde_json::to_value(theirs).ok()?) else { return None };
    for (k, v) in o {
        if b.get(&k) != Some(&v) {
            out.insert(k, v);
        }
    }
    serde_json::from_value(Value::Object(out)).ok()
}

fn merge_list<T: Clone + PartialEq + Serialize + serde::de::DeserializeOwned, K: PartialEq>(base: &[T], ours: Vec<T>, theirs: Vec<T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let find = |list: &[T], k: &K| list.iter().position(|x| key(x) == *k);
    let mut out = Vec::with_capacity(theirs.len().max(ours.len()));
    for t in &theirs {
        let k = key(t);
        match (find(base, &k), find(&ours, &k)) {
            (Some(_), None) => {}
            (Some(b), Some(o)) => out.push(if ours[o] == base[b] { t.clone() } else { merge_fields(&base[b], &ours[o], t).unwrap_or_else(|| ours[o].clone()) }),
            (None, Some(o)) => out.push(ours[o].clone()),
            (None, None) => out.push(t.clone()),
        }
    }
    for o in &ours {
        let k = key(o);
        if find(&theirs, &k).is_some() {
            continue;
        }
        match find(base, &k) {
            Some(b) if base[b] == *o => {}
            _ => out.push(o.clone()),
        }
    }
    out
}

fn merge_settings(base: &Settings, ours: Settings, theirs: Settings) -> Settings {
    if ours == *base {
        return theirs;
    }
    merge_fields(base, &ours, &theirs).unwrap_or(ours)
}

pub fn merge3(base: &Vault, ours: Vault, theirs: Vault) -> Vault {
    let mut history: Vec<HistoryEntry> = ours.history.iter().filter(|h| !base.history.contains(h)).cloned().collect();
    history.extend(theirs.history);
    history.truncate(300);
    Vault {
        hosts: merge_list(&base.hosts, ours.hosts, theirs.hosts, |x| x.id.clone()),
        keys: merge_list(&base.keys, ours.keys, theirs.keys, |x| x.id.clone()),
        snippets: merge_list(&base.snippets, ours.snippets, theirs.snippets, |x| x.id.clone()),
        scenarios: merge_list(&base.scenarios, ours.scenarios, theirs.scenarios, |x| x.id.clone()),
        forwards: merge_list(&base.forwards, ours.forwards, theirs.forwards, |x| x.id.clone()),
        known_hosts: merge_list(&base.known_hosts, ours.known_hosts, theirs.known_hosts, |x| (x.host.to_lowercase(), x.port, x.fingerprint.clone())),
        apps: merge_list(&base.apps, ours.apps, theirs.apps, |x| x.id.clone()),
        backups: merge_list(&base.backups, ours.backups, theirs.backups, |x| x.id.clone()),
        backup_lock: BackupLock::merged(&base.backup_lock, ours.backup_lock, theirs.backup_lock),
        settings: merge_settings(&base.settings, ours.settings, theirs.settings),
        history,
        broken: false,
    }
}

pub fn resolve_path(p: &std::path::Path) -> Option<PathBuf> {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().ok()?.join(p) };
    let mut rest = vec![];
    let mut cur = abs.as_path();
    loop {
        if let Ok(c) = cur.canonicalize() {
            let mut out = c;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        rest.push(cur.file_name()?.to_os_string());
        cur = cur.parent()?;
    }
}

fn comparable(p: PathBuf) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(p.to_string_lossy().to_lowercase())
    } else {
        p
    }
}

pub fn touches_data_dir(p: &std::path::Path) -> bool {
    let dir = data_dir();
    let dir = comparable(dir.canonicalize().unwrap_or(dir));
    match resolve_path(p) {
        Some(full) => {
            let full = comparable(full);
            full.starts_with(&dir) || dir.starts_with(&full)
        }
        None => true,
    }
}

#[derive(Debug, PartialEq)]
pub enum LocalAccess {
    Allowed,
    Ask(String),
    Never(String),
}

const PRIVATE_NAMES: [&str; 26] = [".npmrc", ".pypirc", ".gitconfig", ".vault-token", ".mozilla", ".bashrc", ".bash_profile", ".bash_login", ".profile", ".zshrc", ".zprofile", ".zshenv", ".zlogin", ".ssh", ".aws", ".gnupg", ".kube", ".azure", ".password-store", "gcloud", "keychains", "keyrings", ".netrc", "_netrc", ".git-credentials", ".pgpass"];
const PRIVATE_PATHS: [&str; 22] = ["/.config/gh/", "/.config/git/", "/.config/fish/", "/.config/rclone/", "/.config/powershell/", "/documents/powershell/", "/documents/windowspowershell/", "/.cargo/credentials", "/google/chrome/", "/google-chrome", "/chromium/", "/bravesoftware/", "/microsoft/edge/", "/mozilla/firefox/", "/application support/firefox/", "/opera software/", "/start menu/programs/startup", "/.config/autostart", "/library/launchagents", "/microsoft/credentials", "/microsoft/protect", "/.docker/config.json"];

pub fn agent_downloads() -> PathBuf {
    dirs::download_dir().unwrap_or_else(std::env::temp_dir)
}

pub fn agent_folders(v: &Vault) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = v.settings.agent.folders.iter().chain(&v.settings.agent_chat.recent_folders).chain([&v.settings.agent_chat.folder]).chain(v.apps.iter().map(|a| &a.local_path)).filter(|p| !p.trim().is_empty()).map(PathBuf::from).collect();
    out.push(agent_downloads());
    out.push(std::env::temp_dir());
    out.retain(|p| !blocked_for_agents(v, p) || v.settings.agent.folders.iter().any(|f| std::path::Path::new(f) == p));
    out
}

pub fn agent_local_access(v: &Vault, p: &std::path::Path, folder: Option<&std::path::Path>, home: Option<&std::path::Path>) -> LocalAccess {
    let mut folders = agent_folders(v);
    let system = std::env::var_os("SystemRoot").map(|w| comparable(PathBuf::from(w)));
    folders.extend(folder.map(PathBuf::from).filter(|d| !blocked_for_agents(v, d) && !system.as_ref().is_some_and(|w| comparable(d.clone()).starts_with(w))));
    let access = local_access(p, &folders, home);
    if access != LocalAccess::Allowed {
        return access;
    }
    let full = resolve_path(p).map(comparable).unwrap_or_default();
    let nearest = |all: &[PathBuf]| all.iter().filter_map(|f| resolve_path(f)).map(comparable).filter(|f| full.starts_with(f)).map(|f| f.components().count()).max();
    let blocked: Vec<PathBuf> = v.settings.agent.blocked_folders.iter().map(PathBuf::from).collect();
    if nearest(&blocked) > nearest(&folders) {
        return LocalAccess::Ask(format!("Uses {}, in a folder you took away from agents", p.display()));
    }
    access
}

fn blocked_for_agents(v: &Vault, p: &std::path::Path) -> bool {
    v.settings.agent.blocked_folders.iter().any(|b| comparable(PathBuf::from(b)) == comparable(p.to_path_buf()))
}

pub fn clean_remote(p: &str) -> String {
    let p = p.trim();
    let mut rooted = p.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for part in p.split('/') {
        match (part, parts.last().copied()) {
            ("" | ".", _) => {}
            ("..", Some("~")) => {
                rooted = true;
                parts = vec!["home"];
            }
            ("..", None) if rooted => {}
            ("..", None | Some("..")) => parts.push(".."),
            ("..", Some(_)) => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    match (rooted, parts.is_empty()) {
        (true, _) => format!("/{}", parts.join("/")),
        (false, true) => ".".into(),
        (false, false) => parts.join("/"),
    }
}

pub fn holds_secrets(p: &str) -> bool {
    let clean = clean_remote(p).to_lowercase();
    let someones_home = |root: &str| clean.strip_prefix(root).is_some_and(|r| !r.contains('/'));
    remote_private(&clean)
        || matches!(clean.as_str(), "." | "~" | "/" | "/root" | "/home" | "/users" | "/etc" | "/etc/ssl" | "/etc/ssh")
        || ["/home/", "/users/", "../"].iter().any(|r| someones_home(r))
        || matches!(clean.rsplit('/').next(), Some(".." | ".config" | ".docker"))
}

pub fn remote_private(p: &str) -> bool {
    let p = clean_remote(p).to_lowercase();
    let parts: Vec<&str> = p.split('/').collect();
    let name = parts.last().copied().unwrap_or_default();
    let open = |ends: &[&str]| ends.iter().any(|e| name.ends_with(e));
    if parts.iter().any(|c| matches!(*c, ".aws" | ".gnupg" | ".kube" | ".azure" | ".password-store" | "gcloud")) || p.contains(".config/rclone") || p.contains(".config/gh") || p.contains(".docker/config.json") || p.contains("/etc/ssl/private") {
        return true;
    }
    if parts.contains(&".ssh") {
        return !(matches!(name, "authorized_keys" | "config" | "known_hosts") || open(&[".pub"]));
    }
    if matches!(name, ".netrc" | ".pgpass" | ".git-credentials" | ".npmrc" | ".pypirc" | ".my.cnf" | ".vault-token" | ".bash_history" | ".zsh_history") {
        return true;
    }
    if p.contains("etc/") && matches!(name, "shadow" | "gshadow" | "shadow-" | "gshadow-") || p.contains("/proc/") && name == "environ" {
        return true;
    }
    if name == ".env" || name.starts_with(".env.") {
        return !open(&[".example", ".sample", ".template", ".dist"]);
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "ssh_host_"].iter().any(|k| name.starts_with(k)) || open(&[".key", ".p12", ".pfx"]) {
        return !open(&[".pub"]);
    }
    name.ends_with(".pem") && !p.contains("certs/") && !name.contains("cert") && !name.contains("chain")
}

pub fn local_access(p: &std::path::Path, folders: &[PathBuf], home: Option<&std::path::Path>) -> LocalAccess {
    let Some(full) = resolve_path(p).map(comparable) else { return LocalAccess::Never(format!("{} is not a usable path", p.display())) };
    if touches_data_dir(p) {
        return LocalAccess::Never("Agents may not read or write Burrow's own data folder, or a folder that contains it.".into());
    }
    let home = home.and_then(resolve_path).map(comparable);
    if home.as_ref().is_some_and(|h| h.starts_with(&full)) {
        return LocalAccess::Never(format!("{} holds the whole home folder. Pick a single project folder.", p.display()));
    }
    let flat = full.to_string_lossy().to_lowercase().replace('\\', "/");
    if flat.split('/').any(|c| PRIVATE_NAMES.contains(&c)) || PRIVATE_PATHS.iter().any(|p| flat.contains(p)) {
        return LocalAccess::Never(format!("{} is a place for keys, passwords or startup programs. Agents may not use it.", p.display()));
    }
    let inside = folders.iter().filter_map(|f| resolve_path(f)).map(comparable).any(|f| full.starts_with(&f) && !home.as_ref().is_some_and(|h| h.starts_with(&f)));
    if inside {
        LocalAccess::Allowed
    } else {
        LocalAccess::Ask(format!("Uses {} on this computer, which is outside the folders agents may use", p.display()))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AgentLogEntry {
    pub at: String,
    pub tool: String,
    pub summary: String,
    pub ok: bool,
}

pub fn agent_log(tool: &str, summary: &str, ok: bool) {
    use std::io::Write;
    let e = AgentLogEntry {
        at: now(),
        tool: tool.into(),
        summary: crate::ai::redact(summary).chars().take(300).collect(),
        ok,
    };
    let path = agent_log_path();
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("old.jsonl"));
    }
    if let Ok(mut f) = crate::secure::private_options().create(true).append(true).open(agent_log_path()) {
        let _ = writeln!(f, "{}", serde_json::to_string(&e).unwrap_or_default());
    }
}

pub fn read_agent_log(max: usize) -> Vec<AgentLogEntry> {
    let s = std::fs::read_to_string(agent_log_path()).unwrap_or_default();
    let mut v: Vec<AgentLogEntry> = s
        .lines()
        .rev()
        .take(max)
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    v.shrink_to_fit();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str, label: &str) -> Host {
        Host { id: id.into(), label: label.into(), address: format!("{id}.example.com"), ..Default::default() }
    }

    #[test]
    fn quick_connect_reads_every_kind_of_address() {
        let q = |s: &str| Host::parse_quick(s).map(|h| (h.username, h.address, h.port));
        let want = |u: &str, a: &str, p: u16| Some((u.to_string(), a.to_string(), p));
        assert_eq!(q("root@web.example.com:2222"), want("root", "web.example.com", 2222));
        assert_eq!(q("ssh web"), want("", "web", 22));
        assert_eq!(q("root@2001:db8::1"), want("root", "2001:db8::1", 22));
        assert_eq!(q("root@[2001:db8::1]:2200"), want("root", "2001:db8::1", 2200));
        assert_eq!(q("[::1]"), want("", "::1", 22));
        assert_eq!(q("web:99999"), None);
        assert_eq!(q("web:abc"), None);
    }

    #[test]
    fn agents_stay_in_their_folders() {
        let base = std::env::temp_dir().join(format!("burrow-folders-{}", new_id()));
        for d in ["project/src", "other", "home/user/.ssh", "home/user/work"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let home = base.join("home/user");
        let folders = [base.join("project"), home.clone()];
        let ask = |p: &str| local_access(&base.join(p), &folders, Some(&home));
        assert_eq!(ask("project/src/new.txt"), LocalAccess::Allowed);
        assert!(matches!(ask("other/x.txt"), LocalAccess::Ask(_)));
        assert!(matches!(ask("project/../other/x.txt"), LocalAccess::Ask(_)));
        assert!(matches!(ask("home/user/.ssh/id_ed25519"), LocalAccess::Never(_)));
        assert!(matches!(ask("home/user"), LocalAccess::Never(_)));
        assert!(matches!(ask("home/user/work/a.txt"), LocalAccess::Ask(_)));
        assert!(matches!(local_access(&data_dir().join("vault.json"), &folders, Some(&home)), LocalAccess::Never(_)));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn both_sides_keep_their_own_settings() {
        let base = Vault::default();
        let mut ours = base.clone();
        ours.settings.font_size = 20.0;
        let mut theirs = base.clone();
        theirs.settings.dark = !base.settings.dark;
        let m = merge3(&base, ours, theirs);
        assert_eq!((m.settings.font_size, m.settings.dark), (20.0, !base.settings.dark));
    }

    #[test]
    fn a_blocked_server_stays_blocked_under_another_name() {
        let blocked = Host { address: "Web.Example.com".into(), agent_access: false, production: true, ..Default::default() };
        let mut copy = Host { address: "web.example.com.".into(), ..Default::default() };
        limit_like(std::slice::from_ref(&blocked), &mut copy);
        assert!(!copy.agent_access && copy.production);
        let mut other_port = Host { address: "web.example.com".into(), port: 2222, agent_access: true, ..Default::default() };
        limit_like(&[blocked], &mut other_port);
        assert!(other_port.agent_access);
    }

    #[test]
    fn snippets_take_values() {
        let cmd = "cd {{folder:/srv/app}} && git checkout {{branch}} && echo {{branch}} {{ not a param! }}";
        assert_eq!(snippet_params(cmd), [("folder".to_string(), "/srv/app".to_string()), ("branch".to_string(), String::new())]);
        let filled = fill_snippet(cmd, &[("folder".into(), "/var/www".into()), ("branch".into(), "main".into())]);
        assert_eq!(filled, "cd /var/www && git checkout main && echo main {{ not a param! }}");
        let docker = "docker inspect -f '{{range .Networks}}{{.IPAddress}}{{end}}' {{- if x -}} {{else}} {{name}}";
        assert_eq!(snippet_params(docker), [("name".to_string(), String::new())]);
        assert_eq!(fill_snippet(docker, &[("name".into(), "web".into())]), "docker inspect -f '{{range .Networks}}{{.IPAddress}}{{end}}' {{- if x -}} {{else}} web");
        let s = Snippet { stop_on_error: true, ..Default::default() };
        assert_eq!(s.for_exec("a\nb"), "set -e\na\nb");
        assert_eq!(s.for_terminal("a\nb"), "(\nset -e\na\nb\n)");
        assert_eq!(s.for_terminal("a"), "a");
    }

    #[test]
    fn merge3_keeps_changes_from_both_sides() {
        let base = Vault { hosts: vec![host("a", "A"), host("b", "B"), host("c", "C")], ..Default::default() };
        let mut ours = base.clone();
        ours.hosts.retain(|h| h.id != "b");
        ours.hosts.push(host("d", "D"));
        let mut theirs = base.clone();
        theirs.hosts.retain(|h| h.id != "c");
        theirs.hosts[0].label = "A renamed".into();
        theirs.hosts.push(host("e", "E"));
        let m = merge3(&base, ours, theirs);
        let ids: Vec<&str> = m.hosts.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["a", "e", "d"]);
        assert_eq!(m.hosts[0].label, "A renamed");
    }

    #[test]
    fn merge3_prefers_ours_on_conflict() {
        let base = Vault { hosts: vec![host("a", "A")], ..Default::default() };
        let mut ours = base.clone();
        ours.hosts[0].label = "mine".into();
        let mut theirs = base.clone();
        theirs.hosts[0].label = "theirs".into();
        theirs.settings.font_size = 20.0;
        let m = merge3(&base, ours, theirs);
        assert_eq!(m.hosts[0].label, "mine");
        assert_eq!(m.settings.font_size, 20.0);
    }

    #[test]
    fn backup_merge_includes_apps() {
        let mut into = Vault::default();
        let other = Vault { apps: vec![AppDef { name: "api".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(merge(&mut into, other), 1);
        assert_eq!(into.apps.len(), 1);
    }

    #[test]
    fn agent_limits_per_server() {
        let soon = crate::clock::unix() + 600;
        let mut v = Vault { hosts: vec![host("a", "A"), host("b", "B")], ..Default::default() };
        v.hosts[0].address = "10.0.0.1".into();
        v.hosts[1].address = "10.0.0.2".into();
        v.hosts[0].agent_read_only = true;
        v.hosts[0].agent_full_until = soon;
        v.hosts[0].agent_confirm = Some(ConfirmLevel::Off);
        v.settings.agent.confirm = ConfirmLevel::Risky;
        assert!(agent_view(&v, &v.hosts[0]).agent_read_only);
        assert_eq!(confirm_level(&v, &v.hosts[0]), ConfirmLevel::Risky);
        v.settings.agent.per_server = true;
        assert!(!agent_view(&v, &v.hosts[0]).agent_read_only);
        assert_eq!(confirm_level(&v, &v.hosts[0]), ConfirmLevel::Off);
        assert_eq!(confirm_level(&v, &v.hosts[1]), ConfirmLevel::Risky);
        v.hosts[1].address = "10.0.0.1".into();
        assert_eq!(confirm_level(&v, &v.hosts[0]), ConfirmLevel::Risky);
        assert!(!agent_view(&v, &v.hosts[1]).agent_read_only);
        v.hosts[0].agent_full_until = soon - 1200;
        assert!(agent_view(&v, &v.hosts[0]).agent_read_only && agent_view(&v, &v.hosts[1]).agent_read_only);
    }

    #[test]
    fn broken_vault_is_never_saved() {
        let v = Vault { broken: true, ..Default::default() };
        assert!(v.save().is_err());
    }

    #[test]
    fn bom_prefixed_vault_json_parses() {
        let raw = format!("\u{FEFF}{}", serde_json::to_string(&Vault::starter()).unwrap());
        let parsed: Vault = serde_json::from_str(raw.trim_start_matches('\u{FEFF}')).unwrap();
        assert_eq!(parsed.snippets.len(), Vault::starter().snippets.len());
    }

    #[test]
    fn data_dir_guard_covers_parents_and_children() {
        let dir = data_dir();
        assert!(touches_data_dir(&dir));
        assert!(touches_data_dir(&dir.join("vault.json")));
        assert!(touches_data_dir(&dir.join("new-folder").join("x.txt")));
        assert!(touches_data_dir(dir.parent().unwrap()));
        assert!(touches_data_dir(&dir.join("..").join("..")));
        assert!(!touches_data_dir(&std::env::temp_dir().join("burrow-guard-test")));
    }

    #[test]
    fn new_servers_start_closed_to_agents() {
        assert!(!Host::default().agent_access);
        let old: Host = serde_json::from_str(r#"{"id":"a","address":"web"}"#).unwrap();
        assert!(old.agent_access);
    }

    #[test]
    fn agents_stay_out_of_profiles_tokens_and_browsers() {
        let dir = std::env::temp_dir().join(format!("burrow-private-{}", new_id()));
        for p in [".npmrc", ".config/gh/hosts.yml", "Documents/PowerShell/profile.ps1", ".bashrc", ".gitconfig", "AppData/Local/Google/Chrome/User Data/Default/Login Data", ".mozilla/firefox/x/logins.json"] {
            assert!(matches!(local_access(&dir.join(p), std::slice::from_ref(&dir), None), LocalAccess::Never(_)), "{p}");
        }
        for p in ["src/main.rs", "powershell-notes.txt", "firefox.md"] {
            assert_eq!(local_access(&dir.join(p), std::slice::from_ref(&dir), None), LocalAccess::Allowed, "{p}");
        }
    }

    #[test]
    fn folders_can_be_taken_away_from_agents() {
        let root = std::env::temp_dir().join("burrow-folders");
        let at = |p: &str| root.join(p);
        let mut v = Vault { apps: vec![AppDef { local_path: at("shop").to_string_lossy().into(), ..Default::default() }], ..Default::default() };
        let ok = |v: &Vault, p: &str| agent_local_access(v, &at(p), None, None) == LocalAccess::Allowed;
        assert!(ok(&v, "shop/index.html"));
        v.settings.agent.blocked_folders = vec![at("shop").to_string_lossy().into()];
        assert!(!ok(&v, "shop/index.html"));
        assert!(ok(&v, "other/index.html"));
        v.settings.agent.folders = vec![at("shop/public").to_string_lossy().into()];
        assert!(ok(&v, "shop/public/index.html"));
        assert!(!ok(&v, "shop/private/index.html"));
    }

    #[test]
    fn different_fields_of_one_server_are_both_kept() {
        let base = Vault { hosts: vec![host("a", "A")], ..Default::default() };
        let (mut ours, mut theirs) = (base.clone(), base.clone());
        ours.hosts[0].label = "mine".into();
        theirs.hosts[0].password = "new".into();
        let m = merge3(&base, ours, theirs);
        assert_eq!((m.hosts[0].label.as_str(), m.hosts[0].password.as_str()), ("mine", "new"));
    }
}
