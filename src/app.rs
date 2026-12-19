use crate::files::{FilesCx, FilesTab};
use crate::model::{self, Host, Vault};
use crate::shared::{Shared, UiRequest};
use crate::ssh::{AppEvent, SessState};
use crate::term::{self, TermView};
use crate::ui::{self as kit, pal};
use egui::{Color32, Pos2, Rect, RichText, Sense, Vec2};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Keychain,
    Forwarding,
    Snippets,
    KnownHosts,
    Logs,
    Agents,
    Changes,
    AgentChat,
    Apps,
    Monitor,
    Services,
    Inventory,
    Backups,
    Security,
    Settings,
}

#[allow(clippy::large_enum_variant)]
pub enum Tab {
    Vault,
    Files(Box<FilesTab>),
    /// `split`: a second session on the same server shown side by side.
    Term { sess: u64, view: TermView, was_connected: bool, split: Option<(u64, TermView)> },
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
    let w: SavedWindow = serde_json::from_str(&text).ok()?;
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
    pub before: Host,
}

impl HostEditor {
    pub fn new(host: Host, is_new: bool) -> HostEditor {
        let tags = host.tags.join(", ");
        HostEditor { before: host.clone(), host, is_new, show_pw: false, tags, mac_job: Default::default() }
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
        Toast { id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), text: text.into(), ok, at: Instant::now(), time: chrono::Local::now().format("%H:%M").to_string() }
    }

    fn lasts(&self) -> Duration {
        Duration::from_secs(if self.ok { 5 } else { 20 })
    }
}

pub struct App {
    pub shared: Arc<Shared>,
    pub vault: Vault,
    base: Vault,
    pub dirty: bool,
    last_mtime: Option<std::time::SystemTime>,
    last_check: Instant,
    /// Agent log size now / when the bell was last opened (new activity = dot).
    agent_log_len: u64,
    agent_log_seen: u64,
    bell_entries: Vec<model::AgentLogEntry>,
    events_rx: mpsc::Receiver<AppEvent>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub page: Page,
    pub search: String,
    pub group_filter: String,
    pub list_view: bool,
    pub editor: Option<HostEditor>,
    pub toasts: Vec<Toast>,
    recent: Vec<Toast>,
    unseen_errors: bool,
    pub confirm: Option<crate::confirm::Ask>,
    window: Option<SavedWindow>,
    window_checked: bool,
    scrolled_tab: usize,
    palette: Option<(String, usize)>,
    pub side_panel: bool,
    pub side_tab: u8,
    pub broadcast: bool,
    pub themes: Vec<term::Theme>,
    next_files_id: u64,
    pub pages: crate::pages::PageState,
    drag_icon: Vec<u8>,
    pub updater: crate::update::Updater,
    approval_seen: Option<(u64, Instant)>,
    paste_confirm: Option<(u64, String, bool)>,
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
}

impl App {
    pub fn new(ctx: &egui::Context, rt: tokio::runtime::Handle) -> App {
        kit::apply_style(ctx);
        let (tx, rx) = mpsc::channel();
        crate::job::set_events(tx.clone());
        crate::ask::start(ctx);
        let vault = Vault::load();
        if !model::vault_path().exists() {
            let _ = vault.save();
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
        let mut toasts = vec![];
        if vault.broken {
            toasts.push(Toast::new("Your vault file could not be read. Burrow will not change it until it is fixed or restored (see vault.damaged.json in the data folder).", false));
        }
        let mut app = App {
            shared,
            last_mtime: model::vault_mtime(),
            base: vault.clone(),
            vault,
            dirty: false,
            last_check: Instant::now(),
            events_rx: rx,
            tabs: vec![Tab::Vault],
            active: 0,
            page: Page::Hosts,
            search: String::new(),
            group_filter: String::new(),
            list_view: false,
            editor: None,
            recent: toasts.clone(),
            toasts,
            unseen_errors: false,
            confirm: None,
            window: None,
            window_checked: false,
            scrolled_tab: 0,
            palette: None,
            side_panel: false,
            side_tab: 0,
            broadcast: false,
            themes: term::themes(),
            next_files_id: 1,
            pages: Default::default(),
            drag_icon: make_drag_icon(),
            agent_log_len: agent_log_len(),
            agent_log_seen: agent_log_len(),
            bell_entries: vec![],
            updater,
            approval_seen: None,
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
        };
        if let Some(f) = crate::bundle::OPEN_FILE.get() {
            crate::bundle_page::start_import(&mut app, std::path::PathBuf::from(f));
        }
        if app.vault.settings.last_seen_version != env!("CARGO_PKG_VERSION") && !app.vault.broken {
            app.vault.settings.last_seen_version = env!("CARGO_PKG_VERSION").to_string();
            app.dirty = true;
        }
        app
    }

    fn notes_ui(&mut self, ctx: &egui::Context) {
        let (open, loading, releases, error) = {
            let s = self.notes.state.lock();
            (s.open, s.loading, s.releases.clone(), s.error.clone())
        };
        if !open {
            return;
        }
        let mut close = false;
        egui::Area::new(egui::Id::new("notes-backdrop")).order(egui::Order::Middle).fixed_pos(Pos2::ZERO).show(ctx, |ui| {
            let screen = ctx.screen_rect();
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(130));
            if ui.allocate_rect(screen, Sense::click()).clicked() {
                close = true;
            }
        });
        egui::Window::new("release-notes")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .fixed_size([680.0_f32.min(ctx.screen_rect().width() - 40.0), 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.style()).inner_margin(24.0).corner_radius(12.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(egui_phosphor::regular::GIFT).size(26.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("What's new in Burrow {}", env!("CARGO_PKG_VERSION"))).strong().size(17.0).color(pal::TEXT()));
                        ui.label(RichText::new("Burrow was updated. Here is what changed.").size(12.5).color(pal::MUTED()));
                    });
                });
                ui.add_space(12.0);
                let list_h = (ctx.screen_rect().height() * 0.62).max(240.0);
                egui::ScrollArea::vertical().max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Loading release notes").color(pal::MUTED()));
                        });
                    }
                    if let Some(e) = &error {
                        ui.label(RichText::new(e).color(pal::DANGER()));
                    }
                    for (i, r) in releases.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Burrow {}", r.version)).strong().size(15.0).color(pal::TEXT()));
                            ui.label(RichText::new(&r.date).size(12.0).color(pal::MUTED()));
                        });
                        ui.add_space(4.0);
                        if r.body.is_empty() {
                            ui.label(RichText::new("No notes were written for this version.").color(pal::MUTED()));
                        } else {
                            kit::markdown(ui, &r.body);
                        }
                        if !r.page.is_empty() {
                            ui.add_space(2.0);
                            ui.hyperlink_to(RichText::new("Open on GitHub").size(12.0), &r.page);
                        }
                    }
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.add(kit::primary_button("Got it").min_size(Vec2::new(110.0, 34.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
        if close {
            self.notes.state.lock().open = false;
        }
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

    pub fn tab_index(&self, key: TabKey) -> Option<usize> {
        self.tabs.iter().position(|t| match (t, key) {
            (Tab::Term { sess, .. }, TabKey::Term(id)) => *sess == id,
            (Tab::Files(f), TabKey::Files(id)) => f.id == id,
            _ => false,
        })
    }

    fn broadcast_targets(&self) -> Vec<Arc<crate::ssh::TermSession>> {
        self.shared.sessions.lock().iter().filter(|o| o.state() == SessState::Connected && o.local.is_none()).cloned().collect()
    }

    pub fn set_broadcast(&mut self, on: bool) {
        if !on {
            self.broadcast = false;
            return;
        }
        let items: Vec<(String, bool)> = self.broadcast_targets().iter().map(|s| (s.host.display_name(), self.is_production(s))).collect();
        if items.len() < 2 {
            self.toast("Open terminals to at least two servers first", false);
            return;
        }
        let text = format!("Everything you type in one terminal goes to all {} at the same time:", items.len());
        self.confirm = Some(crate::confirm::Ask::new("Type into all open terminals?", text, "Turn on", crate::confirm::Act::Broadcast).items(items));
    }

    fn request_close(&mut self, i: usize) {
        let (key, text, can_skip) = match self.tabs.get(i) {
            Some(Tab::Files(f)) => match f.unfinished() {
                Some(t) => (TabKey::Files(f.id), t, false),
                None => return self.close_tab(i),
            },
            Some(Tab::Term { sess, .. }) => match self.shared.session(*sess).filter(|s| s.state() == SessState::Connected && s.tmux.is_none()) {
                Some(s) if self.vault.settings.confirm_close => {
                    let text = if s.local.is_some() { "The agent in this tab stops.".to_string() } else { format!("The terminal on {} ends, with anything still running in it.", s.host.display_name()) };
                    (TabKey::Term(*sess), text, true)
                }
                _ => return self.close_tab(i),
            },
            _ => return,
        };
        let mut ask = crate::confirm::Ask::new("Close this tab?", text, "Close tab", crate::confirm::Act::CloseTab(key));
        ask.dont_ask = can_skip.then_some(false);
        self.confirm = Some(ask);
    }

    fn unfinished(&self) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = self.tabs.iter().filter_map(|t| if let Tab::Files(f) = t { f.unfinished() } else { None }).map(|t| (t, false)).collect();
        if self.vault.settings.confirm_close {
            out.extend(self.shared.sessions.lock().iter().filter(|s| s.state() == SessState::Connected && s.tmux.is_none()).map(|s| (format!("Terminal: {}", s.host.display_name()), self.is_production(s))));
        }
        out.extend(crate::apps_page::busy(self).into_iter().map(|t| (t, false)));
        let backups = self.pages.backups.running.lock().len();
        if backups > 0 {
            out.push((format!("{backups} backup(s) are still running"), false));
        }
        if self.editor.as_ref().is_some_and(|e| e.dirty()) {
            out.push(("Server settings that are not saved".into(), false));
        }
        out
    }

    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn fit_window(&mut self, ctx: &egui::Context) {
        let (monitor, inner, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.monitor_size, v.inner_rect.map(|r| r.size()), v.maximized.unwrap_or(false), v.minimized.unwrap_or(false))
        });
        let Some(inner) = inner.filter(|s| s.x > 200.0 && s.y > 200.0 && !minimized) else { return };
        if !self.window_checked {
            let Some(m) = monitor.filter(|m| m.x > 100.0) else { return };
            self.window_checked = true;
            let first = saved_window().is_none();
            if !maximized && ((first && m.x < 1500.0) || inner.x > m.x * 0.97 || inner.y > m.y * 0.94) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                return;
            }
        }
        let size = if maximized { self.window.map_or((1280.0, 800.0), |w| (w.width, w.height)) } else { (inner.x, inner.y) };
        self.window = Some(SavedWindow { width: size.0, height: size.1, maximized });
    }

    pub fn save(&mut self) {
        self.dirty = true;
    }

    pub fn ask_paste(&mut self, session: u64, text: String) {
        self.paste_confirm = Some((session, text, false));
    }

    pub fn save_now(&mut self) {
        self.dirty = false;
        let _lock = model::lock_vault();
        let m = model::vault_mtime();
        if m.is_some() && m != self.last_mtime {
            let disk = Vault::load();
            if !disk.broken {
                let ours = std::mem::take(&mut self.vault);
                self.vault = model::merge3(&self.base, ours, disk);
            }
        }
        match self.vault.save() {
            Ok(()) => self.base = self.vault.clone(),
            Err(e) => self.toast(format!("Could not save: {e}"), false),
        }
        self.alerts_fed = None;
        self.last_mtime = model::vault_mtime();
        self.shared.scrollback.store(self.vault.settings.scrollback, std::sync::atomic::Ordering::Relaxed);
    }

    // ----- opening things -----

    pub fn connect(&mut self, host: &Host) {
        self.connect_with(host, None);
    }

    pub fn connect_with(&mut self, host: &Host, initial: Option<String>) {
        let tmux = self.vault.settings.persistent_terminals.then(crate::persist::new_name);
        self.open_terminal(host, initial, tmux);
    }

    pub fn open_terminal(&mut self, host: &Host, initial: Option<String>, tmux: Option<String>) {
        let s = self.shared.open_session(host.clone(), self.vault.clone(), false, initial, tmux);
        self.tabs.push(Tab::Term { sess: s.id, view: TermView::focused(), was_connected: false, split: None });
        self.active = self.tabs.len() - 1;
    }

    pub fn open_agent(&mut self, spec: crate::local::LocalSpec) {
        let s = self.shared.open_local(spec, None);
        self.tabs.push(Tab::Term { sess: s.id, view: TermView::focused(), was_connected: false, split: None });
        self.active = self.tabs.len() - 1;
        self.side_panel = true;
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
            SnipThen::Hosts => crate::pages::run_on_chosen(self, &sn.for_exec(cmd)),
        }
    }

    fn snippet_ask_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.snippet_ask.take() else { return };
        let mut done = None;
        let mut keep = true;
        egui::Window::new(format!("{}  {}", egui_phosphor::regular::CODE, ask.snippet.name))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -60.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Fill in the values for this snippet.").color(pal::MUTED()));
                ui.add_space(6.0);
                let mut first = true;
                egui::Grid::new("snippet-values").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    for (name, value) in ask.values.iter_mut() {
                        ui.label(name.as_str());
                        let r = ui.add(kit::field(value).desired_width(280.0));
                        if first && !ui.ctx().memory(|m| m.focused().is_some()) {
                            r.request_focus();
                        }
                        first = false;
                        ui.end_row();
                    }
                });
                let preview = model::fill_snippet(&ask.snippet.command, &ask.values);
                ui.add_space(6.0);
                ui.label(RichText::new(preview.lines().take(6).collect::<Vec<_>>().join("\n")).monospace().size(12.0).color(pal::MUTED()));
                ui.add_space(8.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let label = match ask.then {
                        SnipThen::Paste => "Paste",
                        SnipThen::Run => "Run",
                        SnipThen::Hosts => "Run on servers",
                    };
                    if ui.add(kit::primary_button(label)).clicked() || enter {
                        done = Some(preview.clone());
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            });
        if let Some(cmd) = done {
            let (sn, then) = (ask.snippet.clone(), ask.then);
            self.finish_snippet(&sn, &cmd, then);
            return;
        }
        if keep {
            self.snippet_ask = Some(ask);
        }
    }

    pub fn open_sftp(&mut self, host: Option<&Host>) {
        self.open_sftp_at(host, None, vec![]);
    }

    pub fn open_sftp_at(&mut self, host: Option<&Host>, path: Option<String>, uploads: Vec<std::path::PathBuf>) {
        let mut t = FilesTab::new(&self.shared.ctx, &self.shared.rt, self.next_files_id);
        self.next_files_id += 1;
        if let Some(h) = host {
            t.start_path = path;
            t.uploads = uploads;
            t.connect(1, h.clone(), &self.vault, &self.shared.events);
        }
        self.tabs.push(Tab::Files(Box::new(t)));
        self.active = self.tabs.len() - 1;
    }

    fn saved_host(&self, s: &crate::ssh::TermSession) -> Host {
        self.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone())
    }

    pub fn open_link(&mut self, s: &crate::ssh::TermSession, url: &str) {
        match term::local_url(url).filter(|_| s.local.is_none()) {
            Some((port, path)) => {
                let host = self.saved_host(s);
                self.forward_port(&host, port, &path);
            }
            None => self.shared.ctx.open_url(egui::OpenUrl::new_tab(url)),
        }
    }

    pub fn forward_port(&mut self, host: &Host, port: u16, path: &str) {
        let running = self.shared.forwards.lock().iter().find(|f| f.forward.host_id == host.id && f.forward.dest_port == port && f.running.load(std::sync::atomic::Ordering::Relaxed)).map(|f| f.forward.bind_port);
        if let Some(local) = running {
            self.shared.ctx.open_url(egui::OpenUrl::new_tab(format!("http://localhost:{local}{path}")));
            return;
        }
        if self.vault.host_by_id(&host.id).is_none() {
            self.toast("Save this server first to open its ports here", false);
            return;
        }
        let fwd = model::PortForward {
            name: format!("{} port {port}", host.display_name()),
            host_id: host.id.clone(),
            bind_port: crate::services_page::local_port_for(port),
            dest_host: "127.0.0.1".into(),
            dest_port: port,
            ..Default::default()
        };
        self.pages.services.pending = Some(crate::services_page::Pending { fwd, open: true, path: path.to_string(), since: Instant::now(), started: false });
    }

    pub fn open_files_here(&mut self, s: &crate::ssh::TermSession, uploads: Vec<std::path::PathBuf>) {
        let host = self.saved_host(s);
        let cwd = s.cwd();
        if !uploads.is_empty() {
            self.toast(format!("Uploading to {}", cwd.clone().unwrap_or_else(|| "your home folder".into())), true);
        }
        self.open_sftp_at(Some(&host), cwd, uploads);
    }

    pub fn download_from(&mut self, s: &crate::ssh::TermSession, name: &str) {
        let host = self.saved_host(s);
        let remote = remote_path(s.cwd().as_deref(), name);
        let Some(file) = local_name(name) else {
            self.toast(format!("{name} is not a file name Burrow can save"), false);
            return;
        };
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
        let mut local = dir.join(&file);
        let mut n = 1;
        while local.exists() {
            local = dir.join(format!("{n} {file}"));
            n += 1;
        }
        let (vault, events, ctx) = (self.vault.clone(), self.shared.events.clone(), self.shared.ctx.clone());
        self.toast(format!("Downloading {file}"), true);
        self.shared.rt.spawn(async move {
            let r = async {
                let (conn, _) = crate::ssh::open_sftp(&host, &vault).await?;
                crate::ssh::download(&conn.sftp, &remote, &local, &Default::default()).await
            }
            .await;
            let (text, ok) = match r {
                Ok(()) => (format!("Saved {}", local.display()), true),
                Err(e) => (format!("Could not download {file}: {e}"), false),
            };
            let _ = events.send(AppEvent::Toast(text, ok));
            ctx.request_repaint();
        });
    }

    pub fn close_tab(&mut self, i: usize) {
        if i == 0 || i >= self.tabs.len() {
            return;
        }
        if let Tab::Term { sess, split, .. } = &self.tabs[i] {
            self.diag.remove(sess);
            self.shared.close_session(*sess);
            if let Some(agent) = self.side_agents.remove(sess) {
                self.shared.close_session(agent);
                self.side_views.remove(&agent);
            }
            if let Some((s2, _)) = split {
                self.shared.close_session(*s2);
            }
        }
        self.tabs.remove(i);
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
    }

    pub fn active_session(&self) -> Option<Arc<crate::ssh::TermSession>> {
        match self.tabs.get(self.active) {
            Some(Tab::Term { sess, .. }) => self.shared.session(*sess),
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
            if let Some(Tab::Term { view, .. }) = self.tabs.get_mut(self.active) {
                view.focus_next = true;
            }
        } else {
            self.toast("Open a terminal first", false);
        }
    }

    // ----- background bookkeeping -----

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
            self.toast(format!("Certificates need attention: {}. See Monitor.", list.join(", ")), false);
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
        self.commands.tick();
        crate::backup::tick(self);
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
        let reqs: Vec<UiRequest> = std::mem::take(&mut *self.shared.requests.lock());
        for r in reqs {
            match r {
                UiRequest::FocusSession(id) => {
                    self.sync_tabs();
                    if let Some(i) = self.tabs.iter().position(|t| matches!(t, Tab::Term { sess, .. } if *sess == id)) {
                        self.active = i;
                    }
                }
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
        if self.dirty {
            self.save_now();
        }
        if self.last_check.elapsed() > Duration::from_secs(1) {
            self.last_check = Instant::now();
            self.agent_log_len = agent_log_len();
            if self.agent_log_len < self.agent_log_seen {
                self.agent_log_seen = 0; // the log was rotated
            }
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
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        self.toasts.retain(|t| t.at.elapsed() < t.lasts());
    }

    /// Terminals opened by agents get their own tab automatically.
    fn sync_tabs(&mut self) {
        let ids: Vec<u64> = self.shared.sessions.lock().iter().map(|s| s.id).collect();
        let side: std::collections::HashSet<u64> = self.side_agents.values().copied().collect();
        for id in ids.iter().filter(|id| !side.contains(id)) {
            let shown = self.tabs.iter().any(|t| matches!(t, Tab::Term { sess, split, .. } if sess == id || split.as_ref().map(|x| x.0) == Some(*id)));
            if !shown {
                self.tabs.push(Tab::Term { sess: *id, view: TermView::default(), was_connected: false, split: None });
            }
        }
        // split panes whose session was closed elsewhere
        for t in self.tabs.iter_mut() {
            if let Tab::Term { split, .. } = t {
                if split.as_ref().is_some_and(|(s2, _)| !ids.contains(s2)) {
                    *split = None;
                }
            }
        }
        // tabs whose session was closed by an agent
        let mut i = 1;
        while i < self.tabs.len() {
            if let Tab::Term { sess, .. } = &self.tabs[i] {
                if !ids.contains(sess) {
                    self.tabs.remove(i);
                    if self.active >= i && self.active > 0 {
                        self.active -= 1;
                    }
                    continue;
                }
            }
            i += 1;
        }
    }

    // ----- tab bar -----

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        let mut new_menu = false;
        let tight = ui.ctx().screen_rect().width() < 1150.0 || self.tabs.len() > 6;
        let icon_home = egui_phosphor::regular::HOUSE;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(8.0);
                {
                    use crate::update::State;
                    match self.updater.get() {
                        State::Available { version, .. } => {
                            if ui.add(kit::primary_button(&format!("\u{E030}  Update to {version}"))).on_hover_text("Download and install the new version; Burrow restarts by itself").clicked() {
                                self.updater.install(ui.ctx());
                            }
                        }
                        State::Downloading { percent, .. } => {
                            ui.label(RichText::new(format!("Updating {percent}%")).size(12.5).color(pal::ACCENT()));
                        }
                        State::Installing => {
                            self.quitting = true;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        _ => {}
                    }
                }
                let bell = kit::ghost(ui, egui::Button::new(RichText::new("\u{E0CE}").size(15.0)).frame(false)).on_hover_text("Messages and agent activity");
                let bell_popup = egui::Id::new("agent-activity-popup");
                if self.unseen_errors || self.agent_log_len > self.agent_log_seen {
                    ui.painter().circle_filled(bell.rect.right_top() + Vec2::new(-4.0, 5.0), 3.5, if self.unseen_errors { pal::DANGER() } else { pal::ACCENT() });
                }
                if bell.clicked() {
                    self.unseen_errors = false;
                    self.bell_entries = model::read_agent_log(12);
                    self.agent_log_seen = self.agent_log_len.max(agent_log_len());
                    ui.memory_mut(|m| m.toggle_popup(bell_popup));
                }
                let mut see_all = false;
                egui::popup_below_widget(ui, bell_popup, &bell, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                    ui.set_width(400.0);
                    if !self.recent.is_empty() {
                        ui.label(RichText::new("Messages").strong().color(pal::TEXT()));
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical().id_salt("recent-toasts").max_height(170.0).auto_shrink([false, true]).show(ui, |ui| {
                            for t in self.recent.iter().take(20) {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new(&t.time).size(11.5).color(pal::MUTED()));
                                    ui.add(egui::Label::new(RichText::new(&t.text).size(12.0).color(if t.ok { pal::TEXT() } else { pal::DANGER() })).wrap());
                                });
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new("Agent activity").strong().color(pal::TEXT()));
                    ui.add_space(4.0);
                    if self.bell_entries.is_empty() {
                        ui.label(RichText::new("No agent activity yet. Connect an assistant under Agents > Access.").size(12.5).color(pal::MUTED()));
                    }
                    for e in &self.bell_entries {
                        ui.horizontal(|ui| {
                            let (icon, color) = if e.ok { ("\u{E182}", pal::OK()) } else { ("\u{E4F6}", pal::DANGER()) };
                            ui.label(RichText::new(icon).color(color));
                            ui.label(RichText::new(e.at.get(11..16).unwrap_or(&e.at)).size(11.5).color(pal::MUTED()));
                            ui.label(RichText::new(&e.tool).monospace().size(12.0).color(pal::ACCENT()));
                            if e.summary != e.tool {
                                ui.add(egui::Label::new(RichText::new(&e.summary).size(12.0).color(pal::TEXT())).truncate());
                            }
                        });
                    }
                    ui.add_space(4.0);
                    if ui.button("See all agent activity").clicked() {
                        see_all = true;
                    }
                });
                if see_all {
                    ui.memory_mut(|m| m.close_popup());
                    self.active = 0;
                    self.page = Page::Agents;
                }
                if matches!(self.tabs.get(self.active), Some(Tab::Term { .. })) {
                    let size = Vec2::new(30.0, 28.0);
                    let panel_on = self.side_panel && self.side_tab != 3;
                    if kit::icon_toggle(ui, "\u{E2F0}", panel_on, size).on_hover_text("Show or hide the side panel (snippets, info, themes)").clicked() {
                        self.side_panel = !panel_on;
                        if self.side_tab == 3 {
                            self.side_tab = 0;
                        }
                    }
                    if self.active_session().is_some_and(|s| s.local.is_none()) {
                        let agent_on = self.side_panel && self.side_tab == 3;
                        if kit::icon_toggle(ui, egui_phosphor::regular::ROBOT, agent_on, size).on_hover_text("Agent beside this terminal: Claude Code or Codex that sees what you see").clicked() {
                            self.side_panel = !agent_on;
                            self.side_tab = 3;
                        }
                    }
                    let split_on = matches!(self.tabs.get(self.active), Some(Tab::Term { split: Some(_), .. }));
                    if kit::icon_toggle(ui, "\u{E870}", split_on, size).on_hover_text("Split: open a second terminal to the same server side by side (Ctrl+Shift+D)").clicked() {
                        let a = self.active;
                        self.toggle_split(a);
                    }
                }
                let keys = self.search_keys();
                let label = if tight { "\u{E30C}".to_string() } else { format!("\u{E30C}  Search   {keys}") };
                if kit::ghost(ui, egui::Button::new(RichText::new(label).size(if tight { 15.0 } else { 12.0 }).color(pal::MUTED())).frame(false)).on_hover_text(format!("Search everything ({keys})")).clicked() {
                    self.palette = Some((String::new(), 0));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.add_space(6.0);
                    let home = if tight { 40.0 } else { 92.0 };
                    let room = (ui.available_width() - 44.0).max(120.0);
                    let others = self.tabs.len().saturating_sub(1).max(1) as f32;
                    let each = ((room - home) / others - 5.0).clamp(104.0, 190.0);
                    ui.style_mut().always_scroll_the_only_direction = true;
                    let bar = egui::ScrollArea::horizontal().id_salt("tab-scroll").max_width(room).auto_shrink([true, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                    bar.show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                for i in 0..self.tabs.len() {
                    let mut prod = false;
                    let (label, color, closable, connecting) = match &self.tabs[i] {
                        Tab::Vault => (if tight { icon_home.to_string() } else { format!("{icon_home}  Home") }, None, false, false),
                        Tab::Files(f) => (format!("\u{E24A}  {}", f.title()), f.host_color(), true, false),
                        Tab::Term { sess, .. } => match self.shared.session(*sess) {
                            Some(s) => {
                                let st = s.state();
                                let dot = match st {
                                    SessState::Connected => "",
                                    SessState::Connecting => "",
                                    SessState::Closed(_) => "\u{E4E0} ",
                                };
                                let agent = if s.by_agent { "\u{EB5A} " } else if s.tmux.is_some() { "\u{221E} " } else { "" };
                                prod = self.is_production(&s);
                                (format!("{agent}{dot}{}", s.host.display_name()), Some(s.host.color), true, st == SessState::Connecting)
                            }
                            None => ("closed".into(), None, true, false),
                        },
                    };
                    let name = label.clone();
                    let selected = self.active == i;
                    let width = if matches!(self.tabs[i], Tab::Vault) { home } else { each };
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
                    let fill = if connecting {
                        pal::OK().gamma_multiply(0.25)
                    } else if selected {
                        pal::CARD_HOVER()
                    } else if resp.hovered() {
                        pal::CARD()
                    } else {
                        pal::PANEL2()
                    };
                    ui.painter().rect_filled(rect, 7.0, fill);
                    if prod {
                        ui.painter().rect_stroke(rect, 7.0, (1.0, pal::DANGER().gamma_multiply(if selected { 0.9 } else { 0.5 })), egui::StrokeKind::Inside);
                        let bar = Rect::from_min_max(Pos2::new(rect.left() + 8.0, rect.bottom() - 3.0), Pos2::new(rect.right() - 8.0, rect.bottom() - 1.0));
                        ui.painter().rect_filled(bar, 1.0, pal::DANGER());
                    }
                    let mut x = rect.left() + 10.0;
                    if let Some(c) = color {
                        let r = Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0));
                        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                        x += 24.0;
                    }
                    let text_color = if connecting { pal::OK() } else if selected { pal::TEXT() } else { pal::MUTED() };
                    let room = rect.right() - x - if closable && (selected || ui.rect_contains_pointer(rect)) { 24.0 } else { 6.0 };
                    let mut job = egui::text::LayoutJob::simple_singleline(label, egui::FontId::proportional(13.5), text_color);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, text_color);
                    if closable {
                        let cr = Rect::from_center_size(Pos2::new(rect.right() - 14.0, rect.center().y), Vec2::splat(18.0));
                        let cresp = ui.interact(cr, ui.id().with(("close", i)), Sense::click());
                        if cresp.hovered() {
                            ui.painter().rect_filled(cr, 4.0, pal::SELECTED());
                        }
                        if resp.hovered() || selected || cresp.hovered() {
                            ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(11.0), pal::MUTED());
                        }
                        if cresp.clicked() {
                            close = Some(i);
                            continue;
                        }
                    }
                    if selected && self.scrolled_tab != i {
                        self.scrolled_tab = i;
                        resp.scroll_to_me(None);
                    }
                    let resp = if prod { resp.on_hover_text(format!("{name}\nProduction server: Burrow asks before risky commands")) } else if closable { resp.on_hover_text(name) } else { resp };
                    if resp.clicked() {
                        self.active = i;
                    }
                    if resp.middle_clicked() && closable {
                        close = Some(i);
                    }
                }
                        });
                    });
                    let plus = kit::ghost(ui, egui::Button::new(RichText::new("+").size(16.0)).frame(false)).on_hover_text("New connection");
                    if plus.clicked() {
                        new_menu = true;
                    }
                });
        });
        if let Some(i) = close {
            self.request_close(i);
        }
        if new_menu {
            self.palette = Some((String::new(), 0));
        }
    }

    fn search_keys(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "Cmd+K"
        } else if self.palette_on_k() {
            "Ctrl+K"
        } else {
            "Ctrl+Shift+K"
        }
    }

    fn palette_on_k(&self) -> bool {
        cfg!(target_os = "macos") || self.vault.settings.search_key_in_terminal || !matches!(self.tabs.get(self.active), Some(Tab::Term { .. }))
    }

    // ----- terminal tab -----

    fn terminal_tab(&mut self, ui: &mut egui::Ui, idx: usize) {
        let Tab::Term { sess, .. } = &self.tabs[idx] else { return };
        let Some(s) = self.shared.session(*sess) else { return };
        let state = s.state();
        if state == SessState::Connected {
            if let Tab::Term { was_connected, .. } = &mut self.tabs[idx] {
                *was_connected = true;
            }
        }
        let was_connected = matches!(&self.tabs[idx], Tab::Term { was_connected: true, .. });
        if s.local.is_none() {
            let ports = std::mem::take(&mut s.observer.lock().ports);
            if self.vault.settings.offer_forwards {
                for p in ports {
                    if !self.port_offers.iter().any(|o| o.0 == s.id && o.1 == p) {
                        self.port_offers.push((s.id, p, Instant::now()));
                    }
                }
            }
        }
        let shared = self.shared.clone();
        self.port_offers.retain(|o| o.2.elapsed() < Duration::from_secs(120) && shared.session(o.0).is_some());

        if self.side_panel {
            egui::SidePanel::right(egui::Id::new("term-side"))
                .resizable(true)
                .min_width(if self.side_tab == 3 { 340.0 } else { 220.0 })
                .max_width((ui.available_width() * 0.55).max(360.0))
                .default_width(if kit::compact(ui.ctx()) { 250.0 } else { 280.0 })
                .frame(egui::Frame::new().fill(pal::SIDEBAR()).inner_margin(12.0))
                .show_inside(ui, |ui| crate::pages::terminal_side(self, ui, &s));
        }

        let rect = ui.available_rect_before_wrap();
        if !was_connected {
            // connection screen
            ui.painter().rect_filled(rect, 0.0, pal::TOP());
            let w = 400.0f32.min(rect.width() - 40.0);
            let area = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, rect.top() + 90.0), Vec2::new(w, rect.height() - 100.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
            let err = match &state {
                SessState::Closed(e) => Some(e.clone()),
                _ => None,
            };
            let log: Vec<String> = s.screen_text().lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_string()).collect();
            let mut show_log = self.pages.show_conn_log;
            let mut out = kit::CardOut::default();
            let started = s.started.clone();
            let elapsed = chrono::NaiveDateTime::parse_from_str(&started, "%Y-%m-%d %H:%M:%S")
                .map(|t| (chrono::Local::now().naive_local() - t).num_milliseconds() as f32 / 1000.0)
                .unwrap_or(1.0);
            kit::connect_card(&mut child, &s.host, state == SessState::Connecting, err.as_deref(), elapsed, &mut show_log, &log, &mut out);
            let act = match err.as_deref() {
                Some(e) if state != SessState::Connecting => self.diagnosis(&mut child, &s, e),
                _ => {
                    self.diag.remove(&s.id);
                    None
                }
            };
            if let Some(a) = act {
                let host = self.saved_host(&s);
                match a {
                    crate::diagnose::Act::Edit => out.edit = true,
                    crate::diagnose::Act::Wake => crate::wol::wake_ui(self, &host),
                    crate::diagnose::Act::ForgetKnown => {
                        let text = format!("{} shows a different identity than last time. That is normal right after you reinstalled the server or moved the address to a new one.\n\nIf nothing like that happened, press Cancel: someone may be sitting between you and the server and could read your password.", host.display_name());
                        let act = crate::confirm::Act::ForgetKnown { host: host.address.clone(), port: host.port, retry: Some(s.id) };
                        self.confirm = Some(crate::confirm::Ask::new("Trust the new identity?", text, "Trust and connect", act).code(err.clone().unwrap_or_default()));
                    }
                    crate::diagnose::Act::UsePort(p) => match self.vault.hosts.iter_mut().find(|h| h.id == host.id) {
                        Some(h) => {
                            h.port = p;
                            self.save();
                            out.retry = true;
                        }
                        None => {
                            let mut h = host.clone();
                            h.port = p;
                            self.close_tab(idx);
                            self.connect(&h);
                            return;
                        }
                    },
                }
            }
            self.pages.show_conn_log = show_log;
            if state == SessState::Connecting {
                ui.ctx().request_repaint_after(Duration::from_millis(30));
            }
            if out.close {
                self.close_tab(idx);
            } else if out.retry {
                self.reconnect(idx);
            } else if out.edit {
                self.edit_host(&s.host.id);
            }
            return;
        }

        // disconnected banner
        let mut term_rect = rect;
        if let SessState::Closed(why) = &state {
            let banner = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 38.0));
            term_rect.min.y += 38.0;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(banner));
            child.painter().rect_filled(banner, 0.0, pal::DANGER().gamma_multiply(0.2));
            let mut reconnect = false;
            child.horizontal_centered(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("Disconnected: {why}")).color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if ui.add(kit::primary_button("Reconnect")).clicked() {
                        reconnect = true;
                    }
                });
            });
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && !ui.ctx().wants_keyboard_input();
            if reconnect || enter {
                self.reconnect(idx);
                return;
            }
        }
        if let Some(&(_, port, _)) = self.port_offers.iter().find(|o| o.0 == s.id).filter(|_| state == SessState::Connected) {
            let (mut open, mut dismiss) = (false, false);
            egui::Area::new(egui::Id::new(("port-offer", s.id)))
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::RIGHT_TOP)
                .fixed_pos(term_rect.right_top() + Vec2::new(-14.0, 10.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::new().fill(pal::CARD()).stroke((1.0, pal::ACCENT())).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}  Something on this server listens on port {port}.", egui_phosphor::regular::PLUGS)).color(pal::TEXT()));
                            if ui.add(kit::primary_button("Open on this computer")).on_hover_text("Forward it through SSH and open it in your browser").clicked() {
                                open = true;
                            }
                            if ui.button(egui_phosphor::regular::X).on_hover_text("Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                });
            if open || dismiss {
                self.port_offers.retain(|o| !(o.0 == s.id && o.1 == port));
            }
            if open {
                let host = self.saved_host(&s);
                self.forward_port(&host, port, "");
            }
        }
        let everyone = if self.broadcast && s.local.is_none() { self.broadcast_targets() } else { vec![] };
        if !everyone.is_empty() {
            let banner = Rect::from_min_size(term_rect.min, Vec2::new(term_rect.width(), 32.0));
            term_rect.min.y += 32.0;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(banner.shrink2(Vec2::new(12.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
            child.painter().rect_filled(banner, 0.0, pal::WARN().gamma_multiply(0.22));
            if child.button("Stop").clicked() {
                self.broadcast = false;
            }
            if everyone.iter().any(|t| self.is_production(t)) {
                kit::prod_badge(&mut child);
            }
            child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let names: Vec<String> = everyone.iter().map(|t| t.host.display_name()).collect();
                ui.add(egui::Label::new(RichText::new(format!("{}  What you type goes to {} terminals: {}", egui_phosphor::regular::BROADCAST, names.len(), names.join(", "))).color(pal::TEXT())).truncate());
            });
        }
        let theme_idx = self.vault.settings.term_theme.min(self.themes.len() - 1);
        let font = self.vault.settings.font_size;
        let frozen = crate::ask::open() || crate::changes_page::modal_open(ui.ctx()) || self.held.is_some() || self.paste_confirm.is_some() || self.confirm.is_some();
        let guard = if everyone.is_empty() { self.guarded(&s) } else { everyone.iter().any(|t| self.guarded(t)) };
        let opts = term::TermOpts { guard, ai: self.vault.settings.ai.enabled, frozen, ..term::TermOpts::from_settings(&self.vault.settings) };
        let split_sess = match &self.tabs[idx] {
            Tab::Term { split: Some((id, _)), .. } => self.shared.session(*id),
            _ => None,
        };
        let (left, right) = if split_sess.is_some() {
            let mid = term_rect.center().x;
            ui.painter().vline(mid, term_rect.y_range(), (2.0_f32, pal::LINE()));
            (Rect::from_min_max(term_rect.min, Pos2::new(mid - 1.0, term_rect.max.y)), Rect::from_min_max(Pos2::new(mid + 1.0, term_rect.min.y), term_rect.max))
        } else {
            (term_rect, Rect::NOTHING)
        };
        let mut outs = vec![];
        {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(left));
            let Tab::Term { view, .. } = &mut self.tabs[idx] else { return };
            outs.push((s.clone(), term::show(&mut child, &s, view, &self.themes[theme_idx], font, opts)));
        }
        if let Some(s2) = split_sess {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(right));
            if let Tab::Term { split: Some((_, view2)), .. } = &mut self.tabs[idx] {
                outs.push((s2.clone(), term::show(&mut child, &s2, view2, &self.themes[theme_idx], font, opts)));
            }
        }
        for (target, out) in outs {
            if let Some(t) = out.copied {
                ui.ctx().copy_text(t);
                self.toast("Copied", true);
            }
            if let Some(text) = out.paste_to_confirm {
                self.paste_confirm = Some((target.id, text, false));
            }
            let targets: Vec<u64> = if self.broadcast && target.local.is_none() { self.broadcast_targets().iter().map(|t| t.id).collect() } else { vec![target.id] };
            if !out.input.is_empty() {
                for id in &targets {
                    if let Some(o) = self.shared.session(*id) {
                        o.send(out.input.clone());
                    }
                }
            }
            if let Some(h) = out.held {
                let hosts = targets.iter().filter_map(|id| self.shared.session(*id)).map(|t| (t.host.display_name(), self.is_production(&t))).collect();
                self.held = Some(HeldCmd { targets, send: h.send, command: h.command, reasons: h.reasons, hosts });
            }
            if let Some(text) = out.explain {
                self.ask_ai(target.id, crate::ai::Ask::Explain(text));
            }
            if let Some(line) = out.ran.filter(|_| target.local.is_none() && self.vault.settings.remember_commands) {
                self.commands.record(&target.host.id, &line);
            }
            if let Some(link) = out.open_link {
                self.open_link(&target, &link);
            }
            if out.open_files {
                self.open_files_here(&target, vec![]);
            }
            if let Some(name) = out.download {
                self.download_from(&target, &name);
            }
        }
        // files dropped on a terminal: offer to upload through SFTP
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() && s.local.is_some() {
            let paths: Vec<String> = dropped.iter().map(|p| shell_words::quote(&p.to_string_lossy()).into_owned()).collect();
            s.send(format!("{} ", paths.join(" ")));
        } else if !dropped.is_empty() {
            self.open_files_here(&s, dropped);
        }
    }

    /// Open or close the second pane of a terminal tab.
    pub fn toggle_split(&mut self, idx: usize) {
        let Some(Tab::Term { sess, split, .. }) = self.tabs.get(idx) else { return };
        if let Some((s2, _)) = split {
            let s2 = *s2;
            self.shared.close_session(s2);
            if let Some(Tab::Term { split, .. }) = self.tabs.get_mut(idx) {
                *split = None;
            }
            return;
        }
        let Some(s) = self.shared.session(*sess) else { return };
        if s.local.is_some() {
            return;
        }
        let host = self.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone());
        let tmux = s.tmux.as_ref().map(|_| crate::persist::new_name());
        let ns = self.shared.open_session(host, self.vault.clone(), false, None, tmux);
        if let Some(Tab::Term { split, .. }) = self.tabs.get_mut(idx) {
            *split = Some((ns.id, TermView::focused()));
        }
    }

    fn diagnosis(&mut self, ui: &mut egui::Ui, s: &crate::ssh::TermSession, err: &str) -> Option<crate::diagnose::Act> {
        let host = self.saved_host(s);
        let quick = crate::diagnose::from_error(err, &host);
        let job = self.diag.entry(s.id).or_default().clone();
        if quick.is_none() && job.result().is_none() && !job.running() {
            job.start(&self.shared.rt, &self.shared.ctx, async move { Ok(crate::diagnose::probe(host).await) });
        }
        let tips = match quick {
            Some(t) => t,
            None => match job.result() {
                Some(Ok(t)) => t,
                _ => vec![],
            },
        };
        let mut act = None;
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("{}  What may be wrong", egui_phosphor::regular::STETHOSCOPE)).strong().color(pal::TEXT()));
            if job.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking the address, the port and SSH...").size(12.0).color(pal::MUTED()));
                });
            }
            for t in tips {
                ui.add_space(4.0);
                ui.label(RichText::new(&t.text).size(12.5).color(pal::TEXT()));
                if let Some((label, a)) = t.act {
                    if ui.button(label).clicked() {
                        act = Some(a);
                    }
                }
            }
        });
        act
    }

    pub fn reconnect(&mut self, idx: usize) {
        let Tab::Term { sess, .. } = &self.tabs[idx] else { return };
        let old = *sess;
        self.diag.remove(&old);
        let Some(s) = self.shared.session(old) else { return };
        let carry = Some(term::carry_over(&s));
        self.shared.close_session(old);
        let agent = self.side_agents.remove(&old);
        let ns = match s.local.clone() {
            Some(spec) => self.shared.open_local(spec, carry),
            None => {
                let host = self.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone());
                self.shared.open_session_with(host, self.vault.clone(), false, None, s.tmux.clone(), carry)
            }
        };
        if let Some(a) = agent {
            self.side_agents.insert(ns.id, a);
        }
        if let Tab::Term { sess, view, was_connected, .. } = &mut self.tabs[idx] {
            *sess = ns.id;
            *view = TermView::focused();
            *was_connected = false;
        }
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

    // ----- command palette -----

    fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some((mut q, mut sel)) = self.palette.take() else { return };
        enum Item {
            Connect(Host),
            Sftp(Host),
            Snippet(String),
            Saved(model::Snippet),
            Action(&'static str, Page),
            Quick(Host),
            Tool(Host, u8),
            Tunnel(model::PortForward, bool),
            Deploy(model::AppDef),
        }
        let mut items: Vec<(String, String, Item)> = vec![];
        if let Some(h) = Host::parse_quick(&q) {
            if q.contains('@') || q.contains('.') {
                items.push((format!("\u{E2DE} Connect to {}", h.target()), "quick connect".into(), Item::Quick(h)));
            }
        }
        for h in self.vault.hosts.iter().filter(|h| h.matches(&q)) {
            items.push((format!("\u{E3D0} {}", h.display_name()), h.target(), Item::Connect(h.clone())));
            items.push((format!("\u{E24A} Files on {}", h.display_name()), "SFTP".into(), Item::Sftp(h.clone())));
        }
        let ql = q.trim().to_lowercase();
        if ql.len() >= 2 {
            use egui_phosphor::regular as ic;
            for h in &self.vault.hosts {
                let host_hit = h.matches(&q);
                let tools = [
                    (ic::HARD_DRIVES, "Disk usage on", "what fills the disk", 1u8, "disk usage space clean"),
                    (ic::CALENDAR_DOTS, "Scheduled tasks on", "cron", 2, "scheduled tasks cron jobs"),
                    (ic::DATABASE, "Databases on", "psql, mysql, tunnel", 3, "databases psql mysql postgres"),
                    (ic::POWER, "Wake up", "Wake-on-LAN", 4, "wake up wake-on-lan wol"),
                ];
                for (icon, label, sub, n, words) in tools {
                    if n == 4 && crate::wol::parse_mac(&h.mac).is_none() {
                        continue;
                    }
                    if host_hit || words.contains(&ql) || ql.split_whitespace().all(|w| words.contains(w) || label.to_lowercase().contains(w) || h.display_name().to_lowercase().contains(w)) {
                        items.push((format!("{icon}  {label} {}", h.display_name()), sub.into(), Item::Tool(h.clone(), n)));
                    }
                }
            }
        }
        if !ql.is_empty() {
            for f in &self.vault.forwards {
                if f.name.to_lowercase().contains(&ql) || "tunnel".contains(&ql) || ql.contains("tunnel") {
                    let on = self.shared.forward_running(&f.id);
                    let title = format!("{}  {} tunnel {}", egui_phosphor::regular::PLUGS_CONNECTED, if on { "Stop" } else { "Start" }, f.name);
                    items.push((title, format!("localhost:{}", f.bind_port), Item::Tunnel(f.clone(), !on)));
                }
            }
            for a in &self.vault.apps {
                if a.name.to_lowercase().contains(&ql) || ql.contains("deploy") {
                    items.push((format!("{}  Deploy {}", egui_phosphor::regular::ROCKET_LAUNCH, a.name), "app".into(), Item::Deploy(a.clone())));
                }
            }
        }
        for s in self.vault.snippets.iter().filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q.to_lowercase())) {
            items.push((format!("\u{E860}  {}", s.name), "paste snippet into terminal".into(), Item::Saved(s.clone())));
        }
        if let Some(s) = self.active_session().filter(|s| s.local.is_none() && q.trim().len() >= 2) {
            for e in self.commands.find(Some(&s.host.id), q.trim()).into_iter().take(8) {
                items.push((format!("{}  {}", egui_phosphor::regular::CLOCK_COUNTER_CLOCKWISE, e.command), "from history".into(), Item::Snippet(e.command.clone())));
            }
        }
        for (name, page) in [
            ("New server", Page::Hosts),
            ("Keys", Page::Keychain),
            ("Tunnels (port forwarding)", Page::Forwarding),
            ("Snippets", Page::Snippets),
            ("Known servers", Page::KnownHosts),
            ("Connection history", Page::Logs),
            ("Apps", Page::Apps),
            ("Monitoring", Page::Monitor),
            ("Services (pm2, Docker, systemd)", Page::Services),
            ("Server state (what changed)", Page::Inventory),
            ("Backups (databases and folders)", Page::Backups),
            ("Security check and updates", Page::Security),
            ("Agent access (MCP)", Page::Agents),
            ("Agent changes (undo)", Page::Changes),
            ("Agent chat (Claude Code, Codex)", Page::AgentChat),
            ("Settings", Page::Settings),
            ("Move to another computer (export, import)", Page::Settings),
        ] {
            if q.is_empty() || name.to_lowercase().contains(&q.to_lowercase()) {
                items.push((format!("\u{E272} {name}"), "open".into(), Item::Action(name, page)));
            }
        }
        let mut chosen: Option<usize> = None;
        let mut close = false;
        // Dim the app behind the palette; a click on the dimmed part closes it and
        // never reaches the widgets underneath.
        egui::Area::new(egui::Id::new("palette-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(Pos2::ZERO)
            .show(ctx, |ui| {
                let screen = ctx.screen_rect();
                ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(110));
                if ui.allocate_rect(screen, Sense::click()).clicked() {
                    close = true;
                }
            });
        egui::Window::new("palette")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .fixed_size([560.0_f32.min(ctx.screen_rect().width() - 40.0), 420.0_f32.min(ctx.screen_rect().height() - 120.0)])
            .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
            .show(ctx, |ui| {
                let r = ui
                    .horizontal(|ui| {
                        ui.label(RichText::new("\u{E30C}").size(17.0).color(pal::MUTED()));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut q)
                                .hint_text("Search servers, snippets, pages, or type user@address to connect")
                                .frame(false)
                                .desired_width(ui.available_width() - 36.0)
                                .font(egui::FontId::proportional(16.0)),
                        );
                        if kit::ghost(ui, egui::Button::new(RichText::new("\u{E4F6}").size(15.0).color(pal::MUTED())).frame(false))
                            .on_hover_text("Close (Esc)")
                            .clicked()
                        {
                            close = true;
                        }
                        r
                    })
                    .inner;
                r.request_focus();
                ui.input(|i| {
                    if i.key_pressed(egui::Key::ArrowDown) {
                        sel += 1;
                    }
                    if i.key_pressed(egui::Key::ArrowUp) {
                        sel = sel.saturating_sub(1);
                    }
                    if i.key_pressed(egui::Key::Enter) {
                        chosen = Some(sel);
                    }
                    if i.key_pressed(egui::Key::Escape) {
                        close = true;
                    }
                });
                sel = sel.min(items.len().saturating_sub(1));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (k, (title, sub, _)) in items.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                        if k == sel || resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, pal::SELECTED());
                        }
                        ui.painter().text(rect.left_center() + Vec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(14.0), pal::TEXT());
                        ui.painter().text(rect.right_center() - Vec2::new(10.0, 0.0), egui::Align2::RIGHT_CENTER, sub, egui::FontId::proportional(12.0), pal::MUTED());
                        if resp.clicked() {
                            chosen = Some(k);
                        }
                        if k == sel && ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
                            resp.scroll_to_me(None);
                        }
                    }
                    if items.is_empty() {
                        ui.label(RichText::new("Nothing found").color(pal::MUTED()));
                    }
                });
            });
        if let Some(k) = chosen {
            if let Some((_, _, item)) = items.into_iter().nth(k) {
                match item {
                    Item::Connect(h) => self.connect(&h),
                    Item::Quick(h) => self.connect(&h),
                    Item::Sftp(h) => self.open_sftp(Some(&h)),
                    Item::Snippet(cmd) => self.send_to_terminal(&cmd, false),
                    Item::Saved(sn) => self.use_snippet(&sn, SnipThen::Paste),
                    Item::Tool(h, 1) => crate::disk::open(self, &h),
                    Item::Tool(h, 2) => crate::cron::open(self, &h),
                    Item::Tool(h, 3) => crate::dbopen::open(self, &h),
                    Item::Tool(h, _) => crate::wol::wake_ui(self, &h),
                    Item::Tunnel(f, true) => match self.shared.start_forward(f.clone(), self.vault.clone(), false) {
                        Ok(()) => self.toast(format!("{} is on localhost:{}", f.name, f.bind_port), true),
                        Err(e) => self.toast(e.to_string(), false),
                    },
                    Item::Tunnel(f, false) => {
                        self.shared.stop_forward(&f.id);
                        self.toast(format!("Stopped {}", f.name), true);
                    }
                    Item::Deploy(a) => {
                        let rt = self.shared.rt.clone();
                        crate::apps_page::start_deploy(self, &a, &rt);
                        self.active = 0;
                        self.page = Page::Apps;
                    }
                    Item::Action(name, page) => {
                        self.active = 0;
                        self.page = page;
                        if name.starts_with("Move to") {
                            self.pages.settings_tab = 4;
                        }
                        if name == "New server" {
                            self.new_host();
                        }
                    }
                }
            }
            return;
        }
        if !close {
            self.palette = Some((q, sel));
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

    fn paste_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some((sess, text, mut dont_ask)) = self.paste_confirm.take() else { return };
        let lines: Vec<&str> = text.trim_end_matches('\r').split('\r').collect();
        let mut answer = None;
        egui::Window::new("paste-confirm")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .fixed_size([520.0, 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Paste {} lines?", lines.len())).strong().size(16.0).color(pal::TEXT()));
                ui.label(RichText::new("Each line runs as a command as soon as it is pasted.").size(12.5).color(pal::MUTED()));
                ui.add_space(6.0);
                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for l in lines.iter().take(200) {
                            ui.label(RichText::new(*l).monospace().size(12.0).color(pal::TEXT()));
                        }
                    });
                });
                ui.add_space(6.0);
                ui.checkbox(&mut dont_ask, "Don't ask again");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(kit::primary_button("Paste")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            None => self.paste_confirm = Some((sess, text, dont_ask)),
            Some(go) => {
                if go {
                    let targets = match self.shared.session(sess) {
                        Some(s) if self.broadcast && s.local.is_none() => self.broadcast_targets(),
                        s => s.into_iter().collect(),
                    };
                    for s in targets {
                        s.send(text.clone());
                    }
                }
                if dont_ask && go {
                    self.vault.settings.confirm_paste = false;
                    self.dirty = true;
                }
            }
        }
    }

    pub fn show_kept(&mut self, host: &Host) {
        crate::persist::refresh(&self.kept, &self.shared.rt, &self.shared.ctx, host.clone(), self.vault.clone());
    }

    fn kept_ui(&mut self, ctx: &egui::Context) {
        let (host, loading, result, busy) = {
            let m = self.kept.lock();
            (m.host.clone(), m.loading, m.result.clone(), m.busy.clone())
        };
        let Some(host) = host else { return };
        let mut close = false;
        let mut attach: Option<String> = None;
        let mut kill: Option<String> = None;
        let mut new_one = false;
        crate::changes_page::modal(ctx, "kept-terminals", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("\u{221E}  Persistent terminals on {}", host.display_name())).strong().size(16.0).color(pal::TEXT()));
                if loading {
                    ui.spinner();
                }
            });
            ui.label(RichText::new("These keep running on the server in tmux, even when Burrow is closed or the connection drops. Attach to pick one up again.").size(12.0).color(pal::MUTED()));
            ui.add_space(10.0);
            match &result {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("None yet. Open one with the button below.").color(pal::MUTED()));
                }
                Some(Ok(list)) => {
                    for k in list {
                        ui.horizontal(|ui| {
                            let (dot, tip) = if k.attached { (pal::OK(), "open in a terminal right now") } else { (pal::MUTED(), "running in the background") };
                            ui.label(RichText::new("\u{25CF}").color(dot)).on_hover_text(tip);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new(&k.name).strong().color(pal::TEXT()));
                                let what = if k.command.is_empty() { String::new() } else { format!(" · running {}", k.command) };
                                ui.label(RichText::new(format!("since {}{what}", k.created)).size(11.5).color(pal::MUTED()));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(busy.is_none(), egui::Button::new("End")).on_hover_text("Stop it and everything running in it").clicked() {
                                    kill = Some(k.name.clone());
                                }
                                if ui.add(kit::primary_button("Attach")).clicked() {
                                    attach = Some(k.name.clone());
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("\u{221E}  New persistent terminal").clicked() {
                    new_one = true;
                }
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        });
        if let Some(name) = attach {
            self.open_terminal(&host, None, Some(name));
            close = true;
        }
        if new_one {
            self.open_terminal(&host, None, Some(crate::persist::new_name()));
            close = true;
        }
        if let Some(name) = kill {
            crate::persist::kill(&self.kept, &self.shared.rt, &self.shared.ctx, host.clone(), self.vault.clone(), name);
        }
        if close {
            *self.kept.lock() = Default::default();
        }
    }

    fn held_ui(&mut self, ctx: &egui::Context) {
        let Some(h) = self.held.take() else { return };
        let mut answer = None;
        let mut settings = false;
        crate::changes_page::modal(ctx, "held-command", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(egui_phosphor::regular::WARNING_OCTAGON).size(26.0).color(pal::DANGER()));
                ui.vertical(|ui| {
                    ui.label(RichText::new("This command can do damage").strong().size(16.0).color(pal::TEXT()));
                    let names: Vec<&str> = h.hosts.iter().map(|x| x.0.as_str()).collect();
                    let place = if names.len() > 1 { format!("It would run on {} servers: {}", names.len(), names.join(", ")) } else { format!("It would run on {}", names.join("")) };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(place).size(12.5).color(pal::MUTED()));
                        if h.hosts.iter().any(|x| x.1) {
                            kit::prod_badge(ui);
                        }
                    });
                });
            });
            ui.add_space(10.0);
            egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&h.command).monospace().size(12.5).color(pal::TEXT())).wrap());
                });
            });
            ui.add_space(8.0);
            for r in &h.reasons {
                ui.label(RichText::new(format!("{}  {r}", egui_phosphor::regular::WARNING)).color(pal::WARN()));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Run anyway").strong().color(Color32::WHITE)).fill(pal::DANGER()).min_size(Vec2::new(120.0, 34.0))).clicked() {
                    answer = Some(true);
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(100.0, 34.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.link(RichText::new("Warning settings").size(12.0)).clicked() {
                        settings = true;
                        answer = Some(false);
                    }
                });
            });
        });
        if settings {
            self.active = 0;
            self.page = Page::Settings;
            self.pages.settings_tab = 2;
        }
        match answer {
            None => self.held = Some(h),
            Some(go) => {
                if go {
                    for id in &h.targets {
                        if let Some(s) = self.shared.session(*id) {
                            s.send(h.send.clone());
                        }
                    }
                }
                if let Some(Tab::Term { view, .. }) = self.tabs.get_mut(self.active) {
                    view.focus_next = true;
                }
            }
        }
    }

    fn approvals_ui(&mut self, ctx: &egui::Context) {
        let pending = {
            let list = self.shared.approvals.lock();
            list.first().map(|a| (a.clone(), list.len()))
        };
        let Some((ask, count)) = pending else {
            self.approval_seen = None;
            return;
        };
        if self.approval_seen.as_ref().map(|s| s.0) != Some(ask.id) {
            self.approval_seen = Some((ask.id, Instant::now()));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        let settled = self.approval_seen.as_ref().is_some_and(|s| s.1.elapsed() > Duration::from_millis(700));
        let left = ask.until.saturating_duration_since(Instant::now()).as_secs();
        ctx.request_repaint_after(Duration::from_millis(if settled { 1000 } else { 100 }));
        egui::Area::new(egui::Id::new("approval-backdrop")).order(egui::Order::Middle).fixed_pos(Pos2::ZERO).show(ctx, |ui| {
            let screen = ctx.screen_rect();
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(140));
            ui.allocate_rect(screen, Sense::click());
        });
        let mut answer = None;
        let mut settings = false;
        let screen = ctx.screen_rect();
        egui::Window::new("approval")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .fixed_size([600.0_f32.min(screen.width() - 40.0), 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(egui_phosphor::regular::ROBOT).size(22.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.label(RichText::new("An AI agent wants to do something").strong().size(16.0).color(pal::TEXT()));
                        let more = if count > 1 { format!("{count} requests are waiting. ") } else { String::new() };
                        ui.label(RichText::new(format!("{more}No answer in {}:{:02} means no.", left / 60, left % 60)).size(12.0).color(if left < 30 { pal::WARN() } else { pal::MUTED() }));
                    });
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&ask.tool).monospace().size(14.0).color(pal::ACCENT()));
                    if !ask.hosts.is_empty() {
                        ui.label(RichText::new("on").color(pal::MUTED()));
                        ui.label(RichText::new(&ask.hosts).strong().color(pal::TEXT()));
                    }
                    if ask.production {
                        kit::prod_badge(ui);
                    }
                });
                if !ask.summary.is_empty() && ask.summary != ask.tool {
                    ui.add(egui::Label::new(RichText::new(&ask.summary).size(12.5).color(pal::MUTED())).wrap());
                }
                if !ask.warning.is_empty() {
                    ui.add_space(4.0);
                    egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.14)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(format!("{}  {}", egui_phosphor::regular::WARNING, ask.warning)).color(pal::DANGER())).wrap());
                    });
                }
                ui.add_space(6.0);
                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height((screen.height() * 0.4).min(320.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&ask.details).monospace().size(12.0).color(pal::TEXT())).wrap());
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(settled, egui::Button::new(RichText::new("Allow").strong().color(Color32::WHITE)).fill(if ask.production || !ask.warning.is_empty() { pal::DANGER() } else { pal::ACCENT() }).min_size(Vec2::new(110.0, 32.0))).clicked() {
                        answer = Some(crate::shared::Answer::Once);
                    }
                    if ui.add(egui::Button::new("Deny").min_size(Vec2::new(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(crate::shared::Answer::No);
                    }
                    if ask.repeat {
                        let text = format!("Allow for {} min", crate::shared::REPEAT_MINUTES);
                        if ui.add_enabled(settled, egui::Button::new(text).min_size(Vec2::new(0.0, 32.0))).on_hover_text(format!("Burrow will not ask again about {} here for a while. Risky commands are still asked about.", ask.tool)).clicked() {
                            answer = Some(crate::shared::Answer::Repeat);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        settings = ui.link(RichText::new("When to ask").size(12.0)).on_hover_text("Open the settings that decide when Burrow asks").clicked();
                    });
                });
            });
        if settings {
            self.active = 0;
            self.page = Page::Agents;
            answer = Some(crate::shared::Answer::No);
        }
        if let Some(reply) = answer {
            let mut list = self.shared.approvals.lock();
            if let Some(pos) = list.iter().position(|a| a.id == ask.id) {
                let a = list.remove(pos);
                let _ = a.reply.send(reply);
            }
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        let mut y = screen.bottom() - 16.0;
        let mut gone = None;
        let shown: Vec<Toast> = self.toasts.iter().rev().take(4).cloned().collect();
        for t in shown {
            let r = egui::Area::new(egui::Id::new(("toast", t.id))).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(Pos2::new(screen.right() - 16.0, y)).show(ctx, |ui| {
                let g = ui.painter().layout(t.text.clone(), egui::FontId::proportional(13.5), Color32::WHITE, 360.0);
                let (r, resp) = ui.allocate_exact_size(g.size() + Vec2::new(46.0, 20.0), Sense::click());
                ui.painter().rect_filled(r, 8.0, if t.ok { Color32::from_rgb(0x2E, 0x33, 0x4A) } else { Color32::from_rgb(0xB0, 0x32, 0x45) });
                ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(4.0, r.height())), 2.0, if t.ok { pal::ACCENT() } else { Color32::WHITE });
                ui.painter().galley(r.min + Vec2::new(14.0, 10.0), g, Color32::WHITE);
                ui.painter().text(Pos2::new(r.right() - 14.0, r.top() + 16.0), egui::Align2::CENTER_CENTER, egui_phosphor::regular::X, egui::FontId::proportional(11.0), Color32::from_white_alpha(if resp.hovered() { 255 } else { 130 }));
                resp.on_hover_text("Click to dismiss. Older messages are under the bell.")
            });
            if r.inner.clicked() {
                gone = Some(t.id);
            } else if r.inner.hovered() {
                if let Some(x) = self.toasts.iter_mut().find(|x| x.id == t.id) {
                    x.at = Instant::now();
                }
            }
            y = r.response.rect.top() - 8.0;
        }
        if let Some(id) = gone {
            self.toasts.retain(|t| t.id != id);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let split_key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::D));
        if split_key {
            let a = self.active;
            self.toggle_split(a);
        }
        let ai_key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Space));
        if ai_key && self.vault.settings.ai.enabled && self.active_session().is_some_and(|s| s.local.is_none()) {
            self.side_panel = true;
            self.side_tab = 4;
            self.ai.focus = true;
        }
        let on_k = self.palette_on_k();
        let (k, w, tab, shift_tab) = ctx.input_mut(|i| {
            let shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            let search = [egui::Key::K, egui::Key::P, egui::Key::T].into_iter().filter(|key| i.consume_key(shift, *key)).count() > 0;
            let shift_tab = i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab);
            (search || (on_k && i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)), i.consume_key(shift, egui::Key::W), i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab), shift_tab)
        });
        if k {
            self.palette = Some((String::new(), 0));
        }
        if w {
            let a = self.active;
            self.request_close(a);
        }
        if tab && !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
        if shift_tab && !self.tabs.is_empty() {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
    }
}

pub fn local_name(name: &str) -> Option<String> {
    let f = name.trim().rsplit(['/', '\\']).next()?.trim();
    let bad = f.is_empty() || f == "." || f == ".." || f.contains(':') || f.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'));
    (!bad).then(|| f.to_string())
}

pub fn remote_path(cwd: Option<&str>, name: &str) -> String {
    let p = if name.starts_with('/') || name.starts_with('~') {
        name.to_string()
    } else {
        match cwd {
            Some(c) => format!("{}/{}", c.trim_end_matches('/'), name),
            None => name.to_string(),
        }
    };
    if p == "~" {
        ".".into()
    } else if let Some(rest) = p.strip_prefix("~/") {
        rest.to_string()
    } else {
        p
    }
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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let st = &self.vault.settings;
        let look = (st.app_theme, st.accent, st.ui_scale.to_bits());
        if self.look != Some(look) {
            self.look = Some(look);
            kit::apply_theme(ctx, st.app_theme, st.accent, st.ui_scale);
        }
        self.fit_window(ctx);
        self.housekeeping(ctx);
        self.shortcuts(ctx);
        let a = &self.vault.settings.alerts;
        let minimized = ctx.input(|i| i.viewport().minimized);
        let hold = match minimized {
            Some(m) => !m,
            None => !self.close_held,
        };
        let closing = !self.quitting && ctx.input(|i| i.viewport().close_requested());
        let stays = a.enabled && a.keep_running && hold;
        if closing && !stays {
            let left = self.unfinished();
            if !left.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(crate::confirm::Ask::new("Close Burrow?", "These are still open or running:", "Close Burrow", crate::confirm::Act::Quit).items(left));
            }
        }
        if closing && stays {
            self.close_held = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            if !self.hidden_note {
                self.hidden_note = true;
                crate::alerts::notify("Burrow keeps watching your servers", "It stays in the taskbar and tells you when something needs attention. Close it from the taskbar to quit.");
            }
        }

        egui::TopBottomPanel::top("tabs")
            .exact_height(if kit::short(ctx) { 40.0 } else { 46.0 })
            .frame(egui::Frame::new().fill(pal::TOP()))
            .show(ctx, |ui| self.tab_bar(ui));

        let mut open_terminal: Option<(Host, String)> = None;
        let mut edit_host: Option<String> = None;
        let mut toasts: Vec<(String, bool)> = vec![];
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG())).show(ctx, |ui| {
            let idx = self.active.min(self.tabs.len() - 1);
            self.active = idx;
            for t in self.tabs.iter_mut() {
                if let Tab::Files(f) = t {
                    f.poll(&mut FilesCx { vault: &self.vault, events: &self.shared.events, toasts: &mut toasts, open_terminal: &mut open_terminal, edit_host: &mut edit_host });
                }
            }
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
                Tab::Term { .. } => self.terminal_tab(ui, idx),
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

        // drag files out of the window into Explorer
        let mut drag_paths = None;
        for t in self.tabs.iter_mut() {
            if let Tab::Files(f) = t {
                if let Some(p) = f.drag_out_request.take() {
                    drag_paths = Some(p);
                }
            }
        }
        if let Some(paths) = drag_paths {
            // The drag crate needs a native window it understands; on Linux it
            // only supports GTK windows, which egui doesn't use.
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
        self.paste_confirm_ui(ctx);
        self.held_ui(ctx);
        self.kept_ui(ctx);
        crate::confirm::window(self, ctx);
        crate::ask::window(ctx, &mut self.asked);
        crate::lock::change_window(self, ctx);
        crate::lock::agent_question(self, ctx);
        crate::services_page::dialogs(self, ctx);
        crate::bundle_page::dialogs(self, ctx);
        self.notes_ui(ctx);
        self.approvals_ui(ctx);
        self.toasts_ui(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let local: Vec<u64> = self.shared.sessions.lock().iter().filter(|s| s.local.is_some()).map(|s| s.id).collect();
        for id in local {
            self.shared.close_session(id);
        }
        if self.dirty {
            self.save_now();
        }
        self.commands.save();
        if let Some(text) = self.window.filter(|w| saved_window() != Some(*w)).and_then(|w| serde_json::to_string(&w).ok()) {
            let _ = std::fs::write(model::data_dir().join("window.json"), text);
        }
        crate::shared::remove_bridge_file();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_downloads_in_the_folder() {
        assert_eq!(local_name("logs/app.log").as_deref(), Some("app.log"));
        assert_eq!(local_name(r"..\..\AppData\x.exe").as_deref(), Some("x.exe"));
        assert_eq!(local_name("a/.."), None);
        assert_eq!(local_name("C:evil"), None);
        assert_eq!(local_name("dir/"), None);
        assert_eq!(remote_path(Some("/srv/app/"), "logs/a.log"), "/srv/app/logs/a.log");
    }
}
