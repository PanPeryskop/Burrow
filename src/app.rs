use crate::a11y::Named;
use crate::files::{FilesCx, FilesTab};
use crate::model::{self, Host, Vault};
use crate::pages::SettingsTab;
use crate::panes::Panes;
use crate::shared::{Shared, UiRequest};
use crate::ssh::{AppEvent, SessState};
use crate::term::{self, TermView};
use crate::ui::{self as kit, pal};
use egui::{Color32, Pos2, Rect, RichText, Sense, Vec2};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

mod connect;
mod palette;
mod questions;
mod tabs;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Keychain,
    Forwarding,
    Snippets,
    Scenarios,
    KnownHosts,
    Connections,
    Agents,
    Changes,
    AgentChat,
    Apps,
    Monitor,
    Services,
    Inventory,
    Dates,
    LiveLogs,
    Backups,
    Security,
    Settings,
}

#[allow(clippy::large_enum_variant)]
pub enum Tab {
    Vault,
    Files(Box<FilesTab>),
    Term(Panes),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TabKey {
    Term(u64),
    Files(u64),
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct SavedWindow {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

pub fn saved_window() -> Option<SavedWindow> {
    let text = std::fs::read_to_string(model::data_dir().join("window.json")).ok()?;
    let w: SavedWindow = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let sane = |v: f32, min: f32| v.is_finite() && (min..=16000.0).contains(&v);
    (sane(w.width, 820.0) && sane(w.height, 520.0)).then_some(w)
}

#[derive(Clone, Copy, PartialEq)]
pub enum SnipThen {
    Paste,
    Run,
    Hosts,
}

pub struct SnippetAsk {
    pub snippet: model::Snippet,
    pub values: Vec<(String, String)>,
    pub then: SnipThen,
}

pub struct HostEditor {
    pub host: Host,
    pub is_new: bool,
    pub show_pw: bool,
    pub tags: String,
    pub mac_job: crate::job::Job<String>,
    pub check_job: crate::job::Job<String>,
    pub checked: Option<(Host, Result<String, String>)>,
    pub before: Host,
}

impl HostEditor {
    pub fn new(host: Host, is_new: bool) -> HostEditor {
        let tags = host.tags.join(", ");
        HostEditor { before: host.clone(), host, is_new, show_pw: false, tags, mac_job: Default::default(), check_job: Default::default(), checked: None }
    }

    pub fn cleaned(&self) -> Host {
        let mut h = self.host.clone();
        h.address = h.address.trim().to_string();
        h.username = h.username.trim().to_string();
        if let Some(q) = Host::parse_quick(&h.address).filter(|_| h.address.contains(['@', ':'])) {
            h.address = q.address;
            if h.username.is_empty() {
                h.username = q.username;
            }
            if q.port != 22 {
                h.port = q.port;
            }
        }
        h.tags = self.tags.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if h.label.trim().is_empty() {
            h.label = h.address.clone();
        }
        h
    }

    pub fn dirty(&self) -> bool {
        self.host != self.before || self.tags != self.before.tags.join(", ")
    }
}

pub struct HeldCmd {
    pub targets: Vec<u64>,
    pub send: Vec<u8>,
    pub command: String,
    pub reasons: Vec<&'static str>,
    pub hosts: Vec<(String, bool)>,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub ok: bool,
    pub at: Instant,
    pub time: String,
}

impl Toast {
    fn new(text: impl Into<String>, ok: bool) -> Toast {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Toast { id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), text: text.into(), ok, at: Instant::now(), time: crate::clock::text("%H:%M") }
    }

    fn lasts(&self) -> Duration {
        Duration::from_secs(if self.ok { 5 } else { 20 })
    }
}

const SAVE_AGAIN: Duration = Duration::from_secs(10);

pub struct App {
    pub shared: Arc<Shared>,
    pub vault: Vault,
    base: Vault,
    saving: Vault,
    save_again: Option<Instant>,
    pub dirty: bool,
    save_job: crate::job::Job<(Vault, Option<std::time::SystemTime>)>,
    last_mtime: Option<std::time::SystemTime>,
    last_check: Instant,
    last_used: Instant,
    agent_log_len: u64,
    agent_log_seen: u64,
    bell_entries: Vec<model::AgentLogEntry>,
    events_rx: mpsc::Receiver<AppEvent>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub page: Page,
    pub search: String,
    pub group_filter: String,
    pub editor: Option<HostEditor>,
    pub toasts: Vec<Toast>,
    recent: Vec<Toast>,
    unseen_errors: bool,
    pub confirm: Option<crate::confirm::Ask>,
    window: Option<SavedWindow>,
    initial_window: Option<SavedWindow>,
    window_checked: bool,
    scrolled_tab: usize,
    focus_tab: bool,
    pub in_terminal: bool,
    pub palette: Option<(String, usize)>,
    pub side_panel: bool,
    pub side_tab: u8,
    pub broadcast: bool,
    moved_tab: Option<usize>,
    pub editor_left: f32,
    pub downloads: Vec<crate::files::Transfer>,
    pub themes: Vec<term::Theme>,
    next_files_id: u64,
    pub pages: crate::pages::PageState,
    drag_icon: Vec<u8>,
    pub updater: crate::update::Updater,
    approval_seen: Option<(u64, Instant)>,
    approval_aside: Option<u64>,
    pub paste_confirm: Option<(u64, String, bool)>,
    pub side_agents: std::collections::HashMap<u64, u64>,
    pub side_views: std::collections::HashMap<u64, TermView>,
    pub held: Option<HeldCmd>,
    pub kept: std::sync::Arc<parking_lot::Mutex<crate::persist::Manager>>,
    pub certs: std::sync::Arc<parking_lot::Mutex<crate::certs::Watch>>,
    started: Instant,
    pub sync: crate::lan_sync::Hub,
    pub ai: crate::ai::AiState,
    pub notes: crate::update::Notes,
    look: Option<(usize, [u8; 3], u32)>,
    pub commands: crate::cmd_history::History,
    pub port_offers: Vec<(u64, u16, Instant)>,
    pub snippet_ask: Option<SnippetAsk>,
    pub disk: Option<crate::disk::DiskView>,
    pub cron: Option<crate::cron::CronView>,
    pub dbview: Option<crate::dbopen::DbView>,
    pub diag: std::collections::HashMap<u64, crate::job::Job<Vec<crate::diagnose::Tip>>>,
    pub alerts: crate::alerts::Watcher,
    alerts_fed: Option<Instant>,
    hidden_note: bool,
    close_held: bool,
    quitting: bool,
    asked: crate::ask::Input,
    pub spaces: crate::workspace::State,
    pub done: crate::done::Watch,
    pub lock_now: bool,
    pub link: Option<crate::links::Link>,
    pub close_warned: bool,
}

impl App {
    pub fn new(ctx: &egui::Context, rt: tokio::runtime::Handle) -> App {
        kit::apply_style(ctx);
        let (tx, rx) = mpsc::channel();
        crate::job::set_events(tx.clone());
        crate::ask::start(ctx);
        let vault = Vault::load();
        let mut toasts = vec![];
        if !model::vault_path().exists() {
            if let Err(e) = vault.save() {
                toasts.push(Toast::new(format!("Could not create vault file: {e}"), false));
            }
        }
        let shared = Arc::new(Shared {
            rt,
            sessions: Default::default(),
            forwards: Default::default(),
            events: tx,
            ctx: ctx.clone(),
            requests: Default::default(),
            scrollback: std::sync::atomic::AtomicUsize::new(vault.settings.scrollback),
            bridge_port: Default::default(),
            approvals: Default::default(),
            locked: Default::default(),
        });
        let updater = crate::update::Updater::default();
        if vault.settings.check_updates {
            updater.check(ctx);
        }
        let rt2 = shared.rt.clone();
        crate::shared::start_bridge(shared.clone());
        crate::undo::prune_old(&shared.rt);
        std::thread::spawn(crate::remote_edit::prune_temp);
        let notes = crate::update::Notes::default();
        let last_seen = vault.settings.last_seen_version.clone();
        if vault.settings.check_updates && !last_seen.is_empty() && crate::update::newer(env!("CARGO_PKG_VERSION"), &last_seen) {
            notes.fetch(ctx, &last_seen);
        }
        for f in vault.forwards.iter().filter(|f| f.auto_start) {
            let _ = shared.start_forward(f.clone(), vault.clone(), false);
        }
        if vault.broken {
            toasts.push(Toast::new("Your vault file could not be read. Burrow will not change it until it is fixed or restored (see vault.damaged.json in the data folder).", false));
        }
        let mut app = App {
            shared,
            last_mtime: model::vault_mtime(),
            base: vault.clone(),
            vault,
            dirty: false,
            save_job: crate::job::Job::default(),
            saving: Vault::default(),
            save_again: None,
            last_check: Instant::now(),
            last_used: Instant::now(),
            events_rx: rx,
            tabs: vec![Tab::Vault],
            active: 0,
            page: Page::Hosts,
            search: String::new(),
            group_filter: String::new(),
            editor: None,
            recent: toasts.clone(),
            toasts,
            unseen_errors: false,
            confirm: None,
            window: None,
            initial_window: saved_window(),
            window_checked: false,
            scrolled_tab: 0,
            focus_tab: false,
            in_terminal: false,
            palette: None,
            side_panel: false,
            side_tab: 0,
            broadcast: false,
            moved_tab: None,
            editor_left: f32::INFINITY,
            downloads: vec![],
            themes: term::themes(),
            next_files_id: 1,
            pages: Default::default(),
            drag_icon: make_drag_icon(),
            agent_log_len: agent_log_len(),
            agent_log_seen: agent_log_len(),
            bell_entries: vec![],
            updater,
            approval_seen: None,
            approval_aside: None,
            paste_confirm: None,
            side_agents: Default::default(),
            side_views: Default::default(),
            held: None,
            kept: Default::default(),
            certs: Default::default(),
            started: Instant::now(),
            sync: Default::default(),
            ai: Default::default(),
            notes,
            look: None,
            commands: crate::cmd_history::History::load(),
            port_offers: vec![],
            snippet_ask: None,
            disk: None,
            cron: None,
            dbview: None,
            diag: Default::default(),
            alerts: crate::alerts::start(&rt2, ctx),
            alerts_fed: None,
            hidden_note: false,
            close_held: false,
            quitting: false,
            asked: Default::default(),
            spaces: Default::default(),
            done: Default::default(),
            lock_now: false,
            link: None,
            close_warned: false,
        };
        if let Some(f) = crate::bundle::OPEN_FILE.get() {
            crate::bundle_page::start_import(&mut app, std::path::PathBuf::from(f));
        }
        if let Some((link, trusted)) = crate::links::AT_START.get() {
            app.shared.requests.lock().push(UiRequest::Link(link.clone(), *trusted));
        }
        if app.vault.settings.last_seen_version != env!("CARGO_PKG_VERSION") && !app.vault.broken {
            app.vault.settings.last_seen_version = env!("CARGO_PKG_VERSION").to_string();
            app.dirty = true;
        }
        crate::workspace::start(&mut app);
        app
    }

    pub fn guarded(&self, s: &crate::ssh::TermSession) -> bool {
        if s.local.is_some() {
            return false;
        }
        match self.vault.settings.warn_commands {
            model::WarnLevel::Off => false,
            model::WarnLevel::All => true,
            model::WarnLevel::Production => self.is_production(s),
        }
    }

    pub fn is_production(&self, s: &crate::ssh::TermSession) -> bool {
        s.local.is_none() && self.vault.host_by_id(&s.host.id).map(|h| h.production).unwrap_or(s.host.production)
    }

    pub fn ask_ai(&mut self, session: u64, ask: crate::ai::Ask) {
        self.side_panel = true;
        self.side_tab = 4;
        if !self.vault.settings.ai.notice_seen {
            self.ai.pending = Some((session, ask));
            return;
        }
        let Some(s) = self.shared.session(session) else { return };
        let host = self.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone());
        let screen = s.text_with_scrollback(40);
        let req = crate::ai::Request { settings: self.vault.settings.ai.clone(), host, vault: self.vault.clone(), screen, ask };
        crate::ai::start(&self.ai, &self.shared.rt, &self.shared.ctx, req);
    }

    pub fn toast(&mut self, text: impl Into<String>, ok: bool) {
        let t = Toast::new(text, ok);
        if t.text.trim().is_empty() {
            return;
        }
        self.unseen_errors |= !ok;
        self.recent.insert(0, t.clone());
        self.recent.truncate(40);
        self.toasts.retain(|x| x.text != t.text);
        self.toasts.push(t);
    }

    pub fn must_ask(&self, production: bool) -> bool {
        production || self.vault.settings.confirm_close
    }

    fn unfinished(&self) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = self.tabs.iter().filter_map(|t| if let Tab::Files(f) = t { f.unfinished() } else { None }).map(|t| (t, false)).collect();
        out.extend(self.shared.sessions.lock().iter().filter(|s| s.state() == SessState::Connected && s.tmux.is_none() && self.must_ask(self.is_production(s))).map(|s| (format!("Terminal: {}", s.host.display_name()), self.is_production(s))));
        out.extend(crate::apps_page::busy(self).into_iter().map(|t| (t, false)));
        let backups = self.pages.backups.running.lock().len();
        if backups > 0 {
            out.push((format!("{backups} backup(s) are still running"), false));
        }
        if self.editor.as_ref().is_some_and(|e| e.dirty()) {
            out.push(("Server settings that are not saved".into(), false));
        }
        if self.save_failed() {
            out.push(("Your last changes: Burrow could not save them yet".into(), false));
        }
        out
    }

    pub fn restart_to_update(&mut self, ctx: &egui::Context) {
        let left = self.unfinished();
        if left.is_empty() {
            return self.updater.launch(ctx);
        }
        self.confirm = Some(crate::confirm::Ask::new("Restart Burrow to update?", "These are still open or running and would stop:", "Update now", crate::confirm::Act::Update).items(left));
    }

    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn fit_window(&mut self, ctx: &egui::Context) {
        let want_scale = self.vault.settings.ui_scale.clamp(0.8, 1.4);
        let zoom = ctx.zoom_factor();
        if (zoom - want_scale).abs() > 0.01 {
            return;
        }
        let (monitor, inner, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.monitor_size, v.inner_rect.map(|r| r.size()), v.maximized.unwrap_or(false), v.minimized.unwrap_or(false))
        });
        let Some(inner) = inner.filter(|s| s.x > 200.0 && s.y > 200.0 && !minimized) else { return };
        if !self.window_checked {
            let Some(m) = monitor.filter(|m| m.x > 100.0) else { return };
            self.window_checked = true;
            let min_w = 820.0_f32.min(m.x * 0.9);
            let min_h = 520.0_f32.min(m.y * 0.9);
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(min_w, min_h)));
            let first = self.initial_window.is_none();
            if !maximized && ((first && m.x * zoom < 1500.0) || inner.x > m.x * 0.97 || inner.y > m.y * 0.94) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                return;
            }
        }
        let os_size = (inner.x * zoom, inner.y * zoom);
        let size = if maximized { self.window.map_or((1280.0, 800.0), |w| (w.width, w.height)) } else { os_size };
        self.window = Some(SavedWindow { width: size.0, height: size.1, maximized });
    }

    pub fn save(&mut self) {
        self.dirty = true;
    }

    pub fn save_failed(&self) -> bool {
        self.save_again.is_some()
    }

    pub fn ask_paste(&mut self, session: u64, text: String) {
        self.paste_confirm = Some((session, text, false));
    }

    pub fn saved(&self) -> bool {
        !self.dirty && !self.save_job.running()
    }

    pub fn save_now(&mut self) {
        let lock = model::lock_vault();
        if !lock.acquired() {
            self.dirty = true;
            return;
        }
        self.dirty = false;
        let m = model::vault_mtime();
        if m.is_some() && m != self.last_mtime {
            let disk = Vault::load();
            if !disk.broken {
                let ours = std::mem::take(&mut self.vault);
                self.vault = model::merge3(&self.base, ours, disk);
            }
        }
        match self.vault.save() {
            Ok(()) => {
                self.base = self.vault.clone();
                self.save_again = None;
            }
            Err(e) => {
                self.dirty = true;
                self.save_again = Some(Instant::now() + SAVE_AGAIN);
                self.toast(format!("Could not save: {e}"), false);
            }
        }
        self.alerts_fed = None;
        self.last_mtime = model::vault_mtime();
        self.shared.scrollback.store(self.vault.settings.scrollback, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn use_snippet(&mut self, sn: &model::Snippet, then: SnipThen) {
        let params = model::snippet_params(&sn.command);
        if params.is_empty() {
            self.finish_snippet(sn, &sn.command, then);
        } else {
            self.snippet_ask = Some(SnippetAsk { snippet: sn.clone(), values: params, then });
        }
    }

    fn finish_snippet(&mut self, sn: &model::Snippet, cmd: &str, then: SnipThen) {
        match then {
            SnipThen::Paste => self.send_to_terminal(&sn.for_terminal(cmd), false),
            SnipThen::Run => self.send_to_terminal(&sn.for_terminal(cmd), true),
            SnipThen::Hosts => crate::pages::run_on_chosen(self, &sn.id, &sn.for_exec(cmd)),
        }
    }

    pub fn active_session(&self) -> Option<Arc<crate::ssh::TermSession>> {
        match self.tabs.get(self.active) {
            Some(Tab::Term(p)) => self.shared.session(p.current()?.sess),
            _ => None,
        }
    }

    pub fn active_pane(&mut self) -> Option<&mut crate::panes::Pane> {
        match self.tabs.get_mut(self.active) {
            Some(Tab::Term(p)) => p.current_mut(),
            _ => None,
        }
    }

    pub fn send_to_terminal(&mut self, text: &str, run: bool) {
        if let Some(s) = self.active_session() {
            if run && self.guarded(&s) {
                let reasons = crate::danger::check(text);
                if !reasons.is_empty() {
                    let mut send = text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
                    send.push(b'\r');
                    self.held = Some(HeldCmd { targets: vec![s.id], send, command: text.trim().to_string(), reasons, hosts: vec![(s.host.display_name(), self.is_production(&s))] });
                    return;
                }
            }
            s.send(text.replace("\r\n", "\r").replace('\n', "\r"));
            if run {
                s.send("\r");
            }
            if let Some(p) = self.active_pane() {
                p.view.focus_next = true;
            }
        } else {
            self.toast("Open a terminal first", false);
        }
    }

    fn watch_certs(&mut self, ctx: &egui::Context) {
        let (checking, at, warn) = {
            let w = self.certs.lock();
            (w.checking, w.at, if w.warned || w.checking { vec![] } else { w.results.iter().filter(|r| r.needs_attention()).cloned().collect::<Vec<_>>() })
        };
        if !warn.is_empty() {
            self.certs.lock().warned = true;
            let list: Vec<String> = warn
                .iter()
                .map(|r| match (r.days_left(), &r.error) {
                    (_, Some(_)) => format!("{} (could not check)", r.domain),
                    _ if r.problem.is_some() && r.days_left().is_some_and(|d| d >= 0) => format!("{} ({})", r.domain, r.problem.clone().unwrap_or_default()),
                    (Some(d), _) if d < 0 => format!("{} (expired)", r.domain),
                    (Some(d), _) => format!("{} ({d} days left)", r.domain),
                    _ => r.domain.clone(),
                })
                .collect();
            self.toast(format!("Certificates need attention: {}. See Monitoring.", list.join(", ")), false);
        }
        let due = match at {
            None => self.started.elapsed() > Duration::from_secs(6),
            Some(t) => t.elapsed() > Duration::from_secs(12 * 3600),
        };
        if due && !checking {
            let domains = crate::certs::domains(&self.vault);
            if domains.is_empty() {
                self.certs.lock().at = Some(Instant::now());
            } else {
                crate::certs::run(&self.certs, ctx, domains);
            }
        }
    }

    pub fn started_at(&self) -> Instant {
        self.started
    }

    fn housekeeping(&mut self, ctx: &egui::Context) {
        crate::lan_sync::tick(self);
        crate::folder_sync::tick(self);
        crate::team::tick(self);
        self.commands.tick();
        crate::backup::tick(self);
        crate::timed::tick(self);
        crate::services_page::poll_pending(self, ctx);
        crate::scenarios::tick(self, ctx);
        crate::links::tick(self);
        crate::branches::tick(self);
        if self.alerts_fed.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
            self.alerts_fed = Some(Instant::now());
            *self.alerts.vault.lock() = Some(self.vault.clone());
        }
        self.watch_certs(ctx);
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                AppEvent::Connected { host, known, kind, by_agent } => {
                    if let Some(k) = known {
                        if !self.vault.known_hosts.iter().any(|x| x.host == k.host && x.port == k.port) {
                            self.vault.known_hosts.push(k);
                        }
                    }
                    self.vault.record_history(&host, kind, by_agent);
                    self.dirty = true;
                }
                AppEvent::Toast(t, ok) => self.toast(t, ok),
            }
        }
        for w in crate::instance::wishes() {
            match w {
                crate::instance::Wish::File(f) => crate::bundle_page::start_import(self, f),
                crate::instance::Wish::Link(l, trusted) => crate::links::take(self, l, trusted),
            }
        }
        let reqs: Vec<UiRequest> = std::mem::take(&mut *self.shared.requests.lock());
        for r in reqs {
            match r {
                UiRequest::FocusSession(id) => {
                    self.sync_tabs();
                    if let Some(i) = self.tabs.iter().position(|t| matches!(t, Tab::Term(p) if p.has(id))) {
                        self.active = i;
                    }
                }
                UiRequest::Link(link, trusted) => crate::links::take(self, link, trusted),
                UiRequest::OpenSftp(hid) => {
                    if let Some(h) = self.vault.host_by_id(&hid).cloned() {
                        self.open_sftp(Some(&h));
                    }
                }
            }
        }
        self.sync_tabs();
        if self.broadcast && self.broadcast_targets().len() < 2 {
            self.broadcast = false;
            self.toast("Typing into all terminals is off: only one is left", true);
        }
        if let Some(f) = self.pages.fwd_restart.take() {
            if self.shared.forward_running(&f.id) {
                self.pages.fwd_restart = Some(f);
                ctx.request_repaint_after(Duration::from_millis(150));
            } else if let Err(e) = self.shared.start_forward(f, self.vault.clone(), false) {
                self.toast(e.to_string(), false);
            }
        }
        match self.save_job.take() {
            Some(Ok((saved, mtime))) => {
                self.save_again = None;
                self.vault = if self.dirty { model::merge3(&self.saving, std::mem::take(&mut self.vault), saved.clone()) } else { saved.clone() };
                self.base = saved;
                self.last_mtime = mtime;
                self.alerts_fed = None;
                self.shared.scrollback.store(self.vault.settings.scrollback, std::sync::atomic::Ordering::Relaxed);
            }
            Some(Err(e)) => {
                self.dirty = true;
                if e != "__locked__" {
                    if self.save_again.is_none() {
                        self.toast(format!("Could not save: {e}. Burrow keeps trying."), false);
                    }
                    self.save_again = Some(Instant::now() + SAVE_AGAIN);
                }
            }
            None => {}
        }
        if self.dirty && !self.save_job.running() && self.save_again.is_none_or(|t| Instant::now() >= t) {
            self.dirty = false;
            let base = self.base.clone();
            let mut ours = self.vault.clone();
            self.saving = ours.clone();
            let last_mtime = self.last_mtime;
            self.save_job.start(&self.shared.rt, ctx, async move {
                tokio::task::spawn_blocking(move || {
                    let lock = model::lock_vault();
                    if !lock.acquired() {
                        anyhow::bail!("__locked__");
                    }
                    let m = model::vault_mtime();
                    if m.is_some() && m != last_mtime {
                        let disk = Vault::load();
                        if !disk.broken {
                            ours = model::merge3(&base, ours, disk);
                        }
                    }
                    ours.save()?;
                    Ok((ours, model::vault_mtime()))
                })
                .await?
            });
        }
        if ctx.input(|i| !i.events.is_empty()) {
            self.last_used = Instant::now();
        }
        if self.last_check.elapsed() > Duration::from_secs(1) {
            self.last_check = Instant::now();
            self.agent_log_len = agent_log_len();
            if self.agent_log_len < self.agent_log_seen {
                self.agent_log_seen = 0;
            }
            if !self.save_job.running() && !self.dirty {
                let m = model::vault_mtime();
                if m.is_some() && m != self.last_mtime {
                    let disk = Vault::load();
                    if disk.broken {
                        self.toast("The vault file on disk could not be read; keeping what is shown here.", false);
                    } else {
                        self.base = disk.clone();
                        self.vault = disk;
                    }
                    self.last_mtime = m;
                }
            }
            crate::workspace::remember(self);
            crate::done::tick(self, ctx);
            let busy = self.dirty || self.save_job.running() || self.save_again.is_some() || self.done.waits();
            ctx.request_repaint_after(next_look(busy, self.last_used.elapsed()));
        }
        self.toasts.retain(|t| t.at.elapsed() < t.lasts());
    }

    pub fn edit_host(&mut self, id: &str) {
        let Some(h) = self.vault.host_by_id(id).cloned() else { return };
        self.active = 0;
        self.page = Page::Hosts;
        if self.editor_free(id) {
            self.editor = Some(HostEditor::new(h, false));
        }
    }

    fn editor_free(&mut self, id: &str) -> bool {
        match self.editor.as_ref().filter(|e| e.dirty()) {
            Some(e) if e.host.id == id => false,
            Some(e) => {
                let name = if e.is_new { "the new server".to_string() } else { e.host.display_name() };
                self.toast(format!("Save or close {name} first"), false);
                false
            }
            None => true,
        }
    }

    pub fn new_host(&mut self) {
        self.active = 0;
        self.page = Page::Hosts;
        if !self.editor_free("") {
            return;
        }
        let palette = [[88, 140, 255], [240, 120, 90], [120, 200, 140], [170, 130, 240], [90, 200, 220], [230, 110, 170], [240, 170, 90]];
        let color = palette[self.vault.hosts.len() % palette.len()];
        self.editor = Some(HostEditor::new(Host { color, ..Default::default() }, true));
    }

    pub fn show_kept(&mut self, host: &Host) {
        crate::persist::refresh(&self.kept, &self.shared.rt, &self.shared.ctx, host.clone(), self.vault.clone());
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use crate::keys::{self, Action};
        if self.active != 0 || self.page != Page::Settings || self.pages.settings_tab != SettingsTab::Terminal {
            self.pages.keys.waiting = None;
        }
        if self.pages.keys.waiting.is_some() {
            return;
        }
        let st = self.vault.settings.clone();
        let hit = |a| keys::pressed(ctx, &st, a);
        if hit(Action::Split) {
            self.split_active();
        }
        if hit(Action::AiHelper) && st.ai.enabled && self.active_session().is_some_and(|s| s.local.is_none()) {
            self.side_panel = true;
            self.side_tab = 4;
            self.ai.focus = true;
        }
        let also = !st.shortcuts.contains_key("search") && ["Mod+Shift+P", "Mod+Shift+T"].into_iter().filter_map(keys::parse).any(|c| keys::take(ctx, c));
        let on_k = self.palette_on_k() && keys::parse("Mod+K").is_some_and(|c| keys::take(ctx, c));
        if hit(Action::Search) || also || on_k {
            self.palette = Some((String::new(), 0));
        }
        if hit(Action::CloseTab) {
            match self.tabs.get(self.active) {
                Some(Tab::Term(p)) if p.all.len() > 1 => self.ask_to_close_panes(p.current().map(|p| p.sess).into_iter().collect()),
                _ => self.request_close(self.active),
            }
        }
        if hit(Action::NextTab) && !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
        if hit(Action::PreviousTab) && !self.tabs.is_empty() {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
        if hit(Action::Lock) {
            self.lock();
        }
        if hit(Action::LeaveTerminal) {
            let inside = self.in_terminal;
            match self.active_pane().filter(|_| !inside) {
                Some(p) => p.view.focus_next = true,
                None => self.focus_tab = true,
            }
        }
        self.in_terminal = false;
    }

    pub fn lock(&mut self) {
        if crate::vault_key::has_master_password() {
            self.lock_now = true;
        } else {
            self.active = 0;
            self.page = Page::Settings;
            self.pages.settings_tab = SettingsTab::Safety;
            self.toast("Set a master password first. It is what unlocks Burrow.", false);
        }
    }
}

const TRAY_NOTE: &str = if cfg!(target_os = "macos") { "It is in the menu bar now. Click its icon to open it or quit." } else { "It is beside the clock now. Click its icon to open it, right-click to quit." };

fn next_look(busy: bool, idle: Duration) -> Duration {
    Duration::from_secs(if busy || idle < Duration::from_secs(10) { 1 } else { 5 })
}

fn agent_log_len() -> u64 {
    std::fs::metadata(model::agent_log_path()).map(|m| m.len()).unwrap_or(0)
}

fn make_drag_icon() -> Vec<u8> {
    let (w, h) = (48u32, 48u32);
    let mut img = image::RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let inside = x > 6 && x < 42 && y > 4 && y < 44;
        *p = if inside { image::Rgba([30, 144, 255, 230]) } else { image::Rgba([0, 0, 0, 0]) };
    }
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

impl App {
    fn beside_the_clock(&mut self, ctx: &egui::Context) {
        use crate::tray;
        if self.quitting {
            return;
        }
        let quit = tray::attend(ctx);
        let wanted = tray::hidden() && (!self.shared.approvals.lock().is_empty() || crate::ask::open());
        if quit {
            let left = self.unfinished();
            if left.is_empty() {
                tray::remove();
                return self.quit(ctx);
            }
            self.confirm = Some(crate::confirm::Ask::new("Close Burrow?", "These are still open or running:", "Close Burrow", crate::confirm::Act::Quit).items(left));
        }
        if quit || wanted {
            tray::open_window(ctx);
        }
    }

    pub fn works_in_background(&self) -> bool {
        self.vault.settings.alerts.enabled || self.vault.backups.iter().any(|j| j.every_hours > 0) || self.running_tunnels() > 0
    }

    fn running_tunnels(&self) -> usize {
        self.shared.forwards.lock().iter().filter(|f| f.running.load(std::sync::atomic::Ordering::Relaxed)).count()
    }

    fn closing(&mut self, ctx: &egui::Context, locked: bool) {
        self.beside_the_clock(ctx);
        let keep = self.vault.settings.alerts.keep_running;
        let minimized = ctx.input(|i| i.viewport().minimized);
        let hold = match minimized {
            Some(m) => !m,
            None => !self.close_held,
        };
        let closing = !self.quitting && ctx.input(|i| i.viewport().close_requested());
        let tray = closing && keep && crate::tray::placed();
        let stays = tray || (closing && keep && hold && self.works_in_background());
        if closing && !stays {
            let left = self.unfinished();
            if !left.is_empty() && !(locked && self.close_warned) {
                self.close_warned = locked;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if locked {
                    return;
                }
                self.confirm = Some(crate::confirm::Ask::new("Close Burrow?", "These are still open or running:", "Close Burrow", crate::confirm::Act::Quit).items(left));
            }
        }
        if closing && stays {
            self.close_held = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            if tray {
                crate::tray::hide(ctx);
                self.close_held = false;
            }
            if !std::mem::replace(&mut self.hidden_note, true) {
                let tunnels = match self.running_tunnels() {
                    0 => String::new(),
                    1 => "1 tunnel stays on. ".into(),
                    n => format!("{n} tunnels stay on. "),
                };
                let place = if tray { TRAY_NOTE } else { "It stays in the taskbar. Close it from the taskbar to quit." };
                crate::alerts::notify("Burrow is still running", &format!("{tunnels}{place}"));
            }
        }
    }

    fn poll_files(&mut self) -> Polled {
        let mut p = Polled::default();
        for t in self.tabs.iter_mut() {
            if let Tab::Files(f) = t {
                f.poll(&mut FilesCx { vault: &self.vault, events: &self.shared.events, toasts: &mut p.toasts, open_terminal: &mut p.open_terminal, edit_host: &mut p.edit_host });
            }
        }
        p
    }

    pub fn while_locked(&mut self, ctx: &egui::Context) {
        self.housekeeping(ctx);
        let p = self.poll_files();
        for (t, ok) in p.toasts {
            self.toast(t, ok);
        }
        self.closing(ctx, true);
    }
}

#[derive(Default)]
struct Polled {
    open_terminal: Option<(Host, String)>,
    edit_host: Option<String>,
    toasts: Vec<(String, bool)>,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.housekeeping(ctx);
        self.closing(ctx, false);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        let st = &self.vault.settings;
        let look = (st.app_theme, st.accent, st.ui_scale.to_bits());
        if self.look != Some(look) {
            self.look = Some(look);
            kit::apply_theme(ctx, st.app_theme, st.accent, st.ui_scale);
            self.window_checked = false;
        }
        self.fit_window(ctx);
        self.shortcuts(ctx);

        egui::Panel::top("tabs")
            .exact_size(if kit::short(ctx) { 40.0 } else { 46.0 })
            .frame(egui::Frame::new().fill(pal::TOP()))
            .show(ui, |ui| self.tab_bar(ui));

        let Polled { mut open_terminal, mut edit_host, mut toasts } = self.poll_files();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG())).show(ui, |ui| {
            let idx = self.active.min(self.tabs.len() - 1);
            self.active = idx;
            match &mut self.tabs[idx] {
                Tab::Vault => crate::pages::vault(self, ui),
                Tab::Files(f) => {
                    let mut cx = FilesCx {
                        vault: &self.vault,
                        events: &self.shared.events,
                        toasts: &mut toasts,
                        open_terminal: &mut open_terminal,
                        edit_host: &mut edit_host,
                    };
                    f.ui(ui, &mut cx);
                }
                Tab::Term(_) => {
                    crate::files::settle(&mut self.downloads);
                    if !self.downloads.is_empty() {
                        egui::Panel::bottom("terminal-downloads").exact_size(crate::files::transfers_height(&self.downloads, ui.available_height())).frame(egui::Frame::NONE).show(ui, |ui| {
                            crate::files::transfer_list(ui, 0, &mut self.downloads);
                        });
                    }
                    self.terminal_tab(ui, idx)
                }
            }
        });
        for (t, ok) in toasts {
            self.toast(t, ok);
        }
        if let Some((h, path)) = open_terminal {
            self.connect_with(&h, Some(format!("cd {}", crate::ssh::shell_quote(&path))));
        }
        if let Some(id) = edit_host {
            self.edit_host(&id);
        }

        let mut drag_paths = None;
        for t in self.tabs.iter_mut() {
            if let Tab::Files(f) = t {
                if let Some(p) = f.drag_out_request.take() {
                    drag_paths = Some(p);
                }
            }
        }
        if let Some(paths) = drag_paths {
            #[cfg(any(windows, target_os = "macos"))]
            {
                let r = drag::start_drag(frame, drag::DragItem::Files(paths), drag::Image::Raw(self.drag_icon.clone()), |_, _| {}, drag::Options::default());
                if let Err(e) = r {
                    self.toast(format!("Drag out failed: {e}"), false);
                }
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                let _ = (paths, &frame, &self.drag_icon);
                self.toast("Dragging files out of the window isn't supported on Linux yet. Use Download instead.", false);
            }
        }

        self.palette_ui(ctx);
        self.snippet_ask_ui(ctx);
        crate::disk::window(self, ctx);
        crate::cron::window(self, ctx);
        crate::dbopen::window(self, ctx);
        crate::dbbrowse::window(self, ctx);
        crate::docker::window(self, ctx);
        crate::access::window(self, ctx);
        crate::history::window(self, ctx);
        crate::record::window(self, ctx);
        crate::scenarios::window(self, ctx);
        crate::timed::window(self, ctx);
        crate::imports::window(self, ctx);
        self.paste_confirm_ui(ctx);
        self.held_ui(ctx);
        self.kept_ui(ctx);
        crate::confirm::window(self, ctx);
        crate::ask::window(ctx, &mut self.asked);
        crate::lock::change_window(self, ctx);
        crate::lock::agent_question(self, ctx);
        crate::workspace::window(self, ctx);
        crate::services_page::dialogs(self, ctx);
        crate::bundle_page::dialogs(self, ctx);
        self.notes_ui(ctx);
        self.approvals_ui(ctx);
        self.toasts_ui(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for s in self.shared.sessions.lock().iter() {
            crate::record::stop(s);
        }
        let local: Vec<u64> = self.shared.sessions.lock().iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
        for id in local {
            self.shared.close_session(id);
        }
        if self.dirty || self.save_job.running() {
            self.save_now();
        }
        self.commands.save();
        crate::workspace::remember_now(self);
        if let Some(text) = self.window.filter(|w| self.initial_window != Some(*w)).and_then(|w| serde_json::to_string(&w).ok()) {
            let _ = std::fs::write(model::data_dir().join("window.json"), text);
        }
        crate::shared::remove_bridge_file();
    }
}

#[cfg(test)]
mod tests {
    use super::connect::{local_name, remote_path};

    #[test]
    fn keeps_downloads_in_the_folder() {
        assert_eq!(local_name("logs/app.log").as_deref(), Some("app.log"));
        assert_eq!(local_name(r"..\..\AppData\x.exe").as_deref(), Some("x.exe"));
        assert_eq!(local_name("a/.."), None);
        assert_eq!(local_name("C:evil"), None);
        assert_eq!(local_name("dir/"), None);
        assert_eq!(remote_path(Some("/srv/app/"), "logs/a.log"), "/srv/app/logs/a.log");
    }

    #[test]
    fn a_quiet_window_rests() {
        use super::{next_look, Duration};
        let s = Duration::from_secs;
        assert_eq!(next_look(true, s(600)), s(1));
        assert_eq!(next_look(false, s(2)), s(1));
        assert!(next_look(false, s(60)) >= s(5));
    }
}
