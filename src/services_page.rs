use crate::a11y::Named;
use crate::app::{App, Page};
use crate::model::{ForwardKind, Host, PortForward};
use crate::services::{human_bytes, Hub, Kind, Listen, Service};
use crate::shared::Shared;
use crate::ui::{self as kit, pal};
use egui::{RichText, Sense, Vec2};
use egui_phosphor::regular as icon;
use std::time::{Duration, Instant};

pub struct ServicesState {
    pub hub: Hub,
    pub kind: Kind,
    pub filter: String,
    pub show_stopped: bool,
    pub follow: bool,
    pub logs_at: Option<Instant>,
    pub confirm: Option<(Host, Kind, String, &'static str)>,
    pub side_open: Option<(Kind, String)>,
    pub forward: Option<ForwardDraft>,
    pub pending: Option<Pending>,
}

impl Default for ServicesState {
    fn default() -> Self {
        ServicesState { hub: Hub::default(), kind: Kind::Pm2, filter: String::new(), show_stopped: false, follow: true, logs_at: None, confirm: None, side_open: None, forward: None, pending: None }
    }
}

#[derive(Clone)]
pub struct ForwardDraft {
    pub host: Host,
    pub kind: Kind,
    pub name: String,
    pub ports: Vec<Listen>,
    pub remote: u16,
    pub local: u16,
    pub auto: bool,
    pub network: bool,
    pub open: bool,
    pub existing: Option<String>,
    pub free: Option<(u16, bool)>,
}

pub struct Pending {
    pub fwd: PortForward,
    pub open: bool,
    pub path: String,
    pub since: Instant,
    pub started: bool,
}

enum FwdClick {
    Open(String),
    Dialog(Service),
    Stop(String),
}

fn rule_name(kind: Kind, name: &str) -> String {
    format!("{name} ({})", kind.label())
}

fn rule_for<'a>(forwards: &'a [PortForward], host: &str, kind: Kind, s: &Service) -> Option<&'a PortForward> {
    let name = rule_name(kind, &s.name);
    let mine = |f: &&PortForward| f.host_id == host && f.kind == ForwardKind::Local;
    forwards.iter().filter(mine).find(|f| f.name == name).or_else(|| forwards.iter().filter(mine).find(|f| s.ports.iter().any(|p| p.port == f.dest_port)))
}

fn own_rule<'a>(forwards: &'a [PortForward], host: &str, kind: Kind, name: &str) -> Option<&'a PortForward> {
    let name = rule_name(kind, name);
    forwards.iter().find(|f| f.host_id == host && f.kind == ForwardKind::Local && f.name == name)
}

fn port_free(p: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()
}

pub fn local_port_for(remote: u16) -> u16 {
    let start = if remote < 1024 { 8000 + remote } else { remote };
    (0..50u16).filter_map(|i| start.checked_add(i)).find(|p| port_free(*p)).unwrap_or(start)
}

fn port_text(p: &Listen) -> String {
    if p.host == "127.0.0.1" {
        p.port.to_string()
    } else {
        format!("{} on {}", p.port, p.host)
    }
}

fn detail_with_ports(s: &Service) -> String {
    if s.ports.is_empty() || !s.running {
        return s.detail.clone();
    }
    let ports = s.ports.iter().map(|p| format!(":{}", p.port)).collect::<Vec<_>>().join(" ");
    if s.detail.is_empty() {
        ports
    } else {
        format!("{} · {ports}", s.detail)
    }
}

fn forward_button(ui: &mut egui::Ui, shared: &Shared, forwards: &[PortForward], pending: Option<&str>, host: &Host, kind: Kind, s: &Service) -> Option<FwdClick> {
    if kind == Kind::Systemd {
        return None;
    }
    let rule = rule_for(forwards, &host.id, kind, s);
    if rule.is_some_and(|r| pending == Some(r.id.as_str())) {
        ui.add_enabled(false, egui::Button::new("Forwarding…"));
        return None;
    }
    if let Some(r) = rule.filter(|r| shared.forward_running(&r.id)) {
        let mut out = None;
        if ui.button(icon::X).on_hover_text("Stop forwarding. The rule stays on the Tunnels page.").clicked() {
            out = Some(FwdClick::Stop(r.id.clone()));
        }
        let text = RichText::new(format!("{}  localhost:{}", icon::GLOBE, r.bind_port)).color(pal::OK());
        if ui.button(text).on_hover_text(format!("Port {} of {} is on this computer. Click to open it in the browser.", r.dest_port, s.name)).clicked() {
            out = Some(FwdClick::Open(format!("http://localhost:{}", r.bind_port)));
        }
        return out;
    }
    if !s.running {
        return None;
    }
    let hint = match s.ports.first() {
        Some(p) => format!("Open port {} of {} on this computer", p.port, s.name),
        None => format!("Open {} on this computer through SSH", s.name),
    };
    ui.button(format!("{}  Forward", icon::ARROWS_LEFT_RIGHT)).on_hover_text(hint).clicked().then(|| FwdClick::Dialog(s.clone()))
}

fn open_dialog(app: &mut App, host: &Host, kind: Kind, s: &Service) {
    let existing = own_rule(&app.vault.forwards, &host.id, kind, &s.name).cloned();
    let remote = existing.as_ref().map(|r| r.dest_port).or_else(|| s.ports.first().map(|p| p.port)).unwrap_or(3000);
    let local = existing.as_ref().map(|r| r.bind_port).unwrap_or_else(|| local_port_for(remote));
    app.pages.services.forward = Some(ForwardDraft {
        host: host.clone(),
        kind,
        name: s.name.clone(),
        ports: s.ports.clone(),
        remote,
        local,
        auto: existing.as_ref().map(|r| r.auto_start).unwrap_or(true),
        network: existing.as_ref().is_some_and(|r| crate::pages::open_to_network(&r.bind_address)),
        open: true,
        existing: existing.map(|r| r.id),
        free: None,
    });
}

fn handle_click(app: &mut App, ctx: &egui::Context, host: &Host, kind: Kind, click: FwdClick) {
    match click {
        FwdClick::Open(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
        FwdClick::Dialog(s) => open_dialog(app, host, kind, &s),
        FwdClick::Stop(id) => app.shared.stop_forward(&id),
    }
}

const ALL: [Kind; 3] = [Kind::Pm2, Kind::Docker, Kind::Systemd];

fn dot(ui: &mut egui::Ui, s: &Service) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let c = if s.failed { pal::DANGER() } else if s.running { pal::OK() } else { pal::MUTED() };
    ui.painter().circle_filled(r.center(), 4.5, c);
}

fn ago(at: Option<Instant>) -> String {
    match at {
        None => "never".into(),
        Some(t) => match t.elapsed().as_secs() {
            s if s < 5 => "just now".into(),
            s if s < 60 => format!("{s}s ago"),
            s => format!("{}m ago", s / 60),
        },
    }
}

pub fn open_for(app: &mut App, host_id: &str, kind: Option<Kind>) {
    app.active = 0;
    app.page = Page::Services;
    app.pages.server = host_id.to_string();
    if let Some(k) = kind {
        app.pages.services.kind = k;
    }
}

fn request(app: &App, host: &Host, kinds: Vec<Kind>) {
    app.pages.services.hub.refresh(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), kinds);
}

fn ask_action(app: &mut App, host: &Host, kind: Kind, name: &str, what: &'static str) {
    if what == "stop" || host.production && what != "start" {
        app.pages.services.confirm = Some((host.clone(), kind, name.to_string(), what));
    } else {
        app.pages.services.hub.act(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), (kind, name.to_string(), what));
    }
}

fn logs_box(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, text: &str, height: f32, fill: bool) {
    egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if fill {
            ui.set_min_height(height);
        }
        let t = if text.trim().is_empty() { "No log lines yet." } else { text };
        let label = egui::Label::new(RichText::new(t).monospace().size(11.5).color(pal::TEXT()));
        if fill {
            egui::ScrollArea::both().id_salt(("svc-logs", id)).max_height(height).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                ui.add(label.extend());
            });
        } else {
            egui::ScrollArea::vertical().id_salt(("svc-logs-side", id)).max_height(height).auto_shrink([false, true]).stick_to_bottom(true).show(ui, |ui| {
                ui.add(label.wrap());
            });
        }
    });
}

pub fn services_page(app: &mut App, ui: &mut egui::Ui) {
    let Some(host) = crate::pages::one_server(app) else {
        crate::pages::head(app, ui, "Add a server first, then see what pm2, Docker and systemd run on it.", |_, _| {});
        return;
    };
    let (listing, loading, error, at, logs, logs_loading, busy, message) = {
        let all = app.pages.services.hub.hosts.lock();
        match all.get(&host.id) {
            Some(s) => (s.listing.clone(), s.loading, s.error.clone(), s.at, s.logs.clone(), s.logs_loading, s.busy.clone(), s.message.clone()),
            None => (None, false, None, None, None, false, None, None),
        }
    };
    let stale = at.is_none_or(|t| t.elapsed() > Duration::from_secs(10));
    if stale && !loading && error.is_none() {
        request(app, &host, ALL.to_vec());
    }
    if let (Some((k, n, _)), true) = (&logs, app.pages.services.follow) {
        if !logs_loading && app.pages.services.logs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            app.pages.services.logs_at = Some(Instant::now());
            app.pages.services.hub.load_logs(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), *k, n.clone());
        }
    }
    ui.ctx().request_repaint_after(Duration::from_secs(1));

    crate::pages::head(app, ui, "What pm2, Docker and systemd run on a server. Nothing is installed on it: Burrow just asks over SSH.", |_, _| {});
    let mut moved = false;
    let mut refresh = false;
    ui.horizontal(|ui| {
        moved = crate::pages::server_bar(app, ui, &host);
        if ui.add_enabled(!loading, egui::Button::new(format!("{}  Refresh", icon::ARROW_CLOCKWISE))).clicked() {
            refresh = true;
        }
        if at.is_some() {
            let text = if loading { "Updating...".to_string() } else { format!("Updated {}", ago(at)) };
            ui.label(RichText::new(text).size(12.0).color(pal::MUTED()));
        }
        if let Some(b) = &busy {
            ui.label(RichText::new(format!("{b}…")).size(12.5).color(pal::ACCENT()));
        } else if let Some((m, ok)) = &message {
            ui.label(RichText::new(m).size(12.5).color(if *ok { pal::OK() } else { pal::DANGER() }));
        }
    });
    if moved {
        return;
    }
    if refresh {
        app.pages.services.hub.hosts.lock().entry(host.id.clone()).or_default().error = None;
        request(app, &host, ALL.to_vec());
    }
    if let Some(e) = &error {
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Could not reach {}: {e}", host.display_name())).color(pal::DANGER()));
        if ui.button("Try again").clicked() {
            app.pages.services.hub.hosts.lock().entry(host.id.clone()).or_default().error = None;
        }
        return;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        for k in ALL {
            let count = listing.as_ref().and_then(|l| l.get(k).as_ref()).and_then(|r| r.as_ref().ok()).map(|v| if k == Kind::Systemd { v.iter().filter(|s| s.running || s.failed).count() } else { v.len() });
            let failed = listing.as_ref().and_then(|l| l.get(k).as_ref()).and_then(|r| r.as_ref().ok()).map(|v| v.iter().filter(|s| s.failed).count()).unwrap_or(0);
            let label = match count {
                Some(n) if failed > 0 => format!("{}  {n}  ·  {failed} failed", k.label()),
                Some(n) => format!("{}  {n}", k.label()),
                None => k.label().to_string(),
            };
            let text = if failed > 0 { RichText::new(label).color(pal::DANGER()) } else { RichText::new(label) };
            ui.selectable_value(&mut app.pages.services.kind, k, text);
        }
    });
    ui.add_space(6.0);
    let kind = app.pages.services.kind;
    if kind == Kind::Docker && listing.as_ref().and_then(|l| l.docker.as_ref()).is_some_and(Result::is_ok) {
        if ui.button(format!("{}  Images, volumes and Compose", icon::CUBE)).clicked() {
            crate::docker::open(app, &host);
        }
        ui.add_space(4.0);
    }
    if kind == Kind::Systemd {
        ui.horizontal(|ui| {
            ui.add(kit::field(&mut app.pages.services.filter).hint_text(format!("{}  Filter services", icon::MAGNIFYING_GLASS)).desired_width(240.0));
            ui.checkbox(&mut app.pages.services.show_stopped, "Show stopped ones");
        });
        ui.add_space(4.0);
    }
    let mut act: Option<(Kind, String, &'static str)> = None;
    let mut show_logs: Option<(Kind, String)> = None;
    let mut shell: Option<String> = None;
    let mut fwd_click: Option<FwdClick> = None;
    let forwards = app.vault.forwards.clone();
    let shared = app.shared.clone();
    let pending_id = app.pages.services.pending.as_ref().map(|p| p.fwd.id.clone());
    let list = listing.as_ref().and_then(|l| l.get(kind).clone());
    let mut close_logs = false;
    if let Some((k, n, text)) = &logs {
        let max_h = (ui.available_height() - 140.0).max(120.0);
        let min_h = 100.0_f32.min(max_h);
        let def_h = (ui.available_height() * 0.42).clamp(min_h, max_h);
        egui::Panel::bottom(egui::Id::unique("services-logs"))
            .resizable(true)
            .min_size(min_h)
            .max_size(max_h)
            .default_size(def_h)
            .frame(egui::Frame::new().fill(pal::BG()).inner_margin(egui::Margin { left: 0, right: 0, top: 12, bottom: 0 }))
            .show(ui, |ui| {
                ui.set_min_height(ui.max_rect().height());
                let top = ui.max_rect().top() - 6.0;
                let grip = egui::Rect::from_center_size(egui::pos2(ui.max_rect().center().x, top), Vec2::new(44.0, 4.0));
                ui.painter().rect_filled(grip, 2.0, pal::MUTED().gamma_multiply(0.6));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}  {} logs: {n}", icon::SCROLL, k.label())).strong().color(pal::TEXT()));
                    if logs_loading {
                        ui.spinner();
                    }
                    ui.label(RichText::new("drag the line above to resize").size(11.0).color(pal::MUTED()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_logs = true;
                        }
                        ui.checkbox(&mut app.pages.services.follow, "Follow");
                    });
                });
                ui.add_space(4.0);
                match text {
                    Ok(t) => logs_box(ui, (&host.id, *k as u8, n), t, (ui.available_height() - 22.0).max(60.0), true),
                    Err(e) => {
                        ui.label(RichText::new(e).color(pal::DANGER()));
                    }
                }
            });
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match list {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Asking the server").color(pal::MUTED()));
            });
        }
        Some(Err(e)) if e == "not installed" => {
            ui.label(RichText::new(format!("{} is not installed on {}.", kind.label(), host.display_name())).color(pal::MUTED()));
        }
        Some(Err(e)) => {
            ui.label(RichText::new(e).color(pal::DANGER()));
        }
        Some(Ok(items)) => {
            let f = app.pages.services.filter.to_lowercase();
            let mut shown: Vec<&Service> = items
                .iter()
                .filter(|s| kind != Kind::Systemd || app.pages.services.show_stopped || s.running || s.failed)
                .filter(|s| kind != Kind::Systemd || f.is_empty() || s.name.to_lowercase().contains(&f) || s.detail.to_lowercase().contains(&f))
                .collect();
            shown.sort_by_key(|s| (!s.failed, !s.running));
            let open_logs = logs.as_ref().filter(|(k, _, _)| *k == kind).map(|(_, n, _)| n.clone());
            if shown.is_empty() {
                ui.label(RichText::new(match kind {
                    Kind::Pm2 => "pm2 is installed but runs nothing.",
                    Kind::Docker => "No containers.",
                    Kind::Systemd => "No services match.",
                }).color(pal::MUTED()));
                return;
            }
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let avail = ui.available_width();
                let usage = kind != Kind::Systemd;
                let narrow = avail < 1000.0;
                let compact_cols = avail < 680.0;
                let mut fixed = if usage { [90.0, 64.0, 90.0, 74.0, 420.0] } else { [90.0, 0.0, 0.0, 0.0, 290.0] };
                if narrow {
                    fixed[4] = match kind {
                        Kind::Pm2 => 240.0,
                        Kind::Docker => 290.0,
                        Kind::Systemd => 140.0,
                    };
                    if avail < 820.0 {
                        fixed[3] = 0.0;
                    }
                    if compact_cols && usage {
                        fixed[1] = 0.0;
                        fixed[2] = 74.0;
                    }
                }
                let label = |ic: &str, text: &str| if narrow { ic.to_string() } else { format!("{ic}  {text}") };
                let name_w = (avail - fixed.iter().sum::<f32>() - 48.0).max(110.0);
                let cell = |ui: &mut egui::Ui, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
                    ui.allocate_ui_with_layout(Vec2::new(w, 36.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(w);
                        add(ui);
                    });
                };
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.allocate_space(Vec2::splat(10.0));
                    ui.add_space(4.0);
                    for (w, h) in [(name_w, "Name"), (fixed[0], "Status"), (fixed[1], "CPU"), (fixed[2], "Memory"), (fixed[3], if kind == Kind::Pm2 { "Restarts" } else { "Up" })].into_iter().filter(|(w, _)| *w > 0.0) {
                        cell(ui, w, &mut |ui| {
                            ui.label(RichText::new(h).size(12.0).color(pal::MUTED()));
                        });
                    }
                });
                for (i, s) in shown.into_iter().enumerate() {
                    let row_top = ui.cursor().top();
                    let row = egui::Rect::from_min_size(egui::pos2(ui.min_rect().left() - 4.0, row_top), Vec2::new(ui.available_width() + 8.0, 44.0));
                    if open_logs.as_deref() == Some(s.name.as_str()) {
                        ui.painter().rect_filled(row, 6.0, pal::ACCENT().gamma_multiply(0.14));
                        ui.painter().rect_stroke(row, 6.0, (1.0, pal::ACCENT().gamma_multiply(0.5)), egui::StrokeKind::Inside);
                    } else if i % 2 == 0 {
                        ui.painter().rect_filled(row, 6.0, pal::PANEL2());
                    }
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 44.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(4.0);
                        dot(ui, s);
                        ui.add_space(4.0);
                        cell(ui, name_w, &mut |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(egui::Label::new(RichText::new(&s.name).strong().color(pal::TEXT())).truncate());
                                let detail = detail_with_ports(s);
                                if !detail.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(detail).size(11.5).color(pal::MUTED())).truncate());
                                }
                            });
                        });
                        let status_color = if s.failed { pal::DANGER() } else if s.running { pal::OK() } else { pal::MUTED() };
                        cell(ui, fixed[0], &mut |ui| {
                            ui.label(RichText::new(&s.status).color(status_color));
                        });
                        if usage {
                            if fixed[1] > 0.0 {
                                cell(ui, fixed[1], &mut |ui| {
                                    ui.label(RichText::new(s.cpu.filter(|_| s.running).map(|c| format!("{c:.1}%")).unwrap_or_else(|| "-".into())).monospace().size(12.5));
                                });
                            }
                            cell(ui, fixed[2], &mut |ui| {
                                ui.label(RichText::new(s.mem.filter(|m| *m > 0).map(human_bytes).unwrap_or_else(|| "-".into())).monospace().size(12.5));
                            });
                            if fixed[3] > 0.0 {
                                cell(ui, fixed[3], &mut |ui| {
                                    let many = s.restarts.is_some_and(|r| r > 10);
                                    let t = if kind == Kind::Pm2 { s.restarts.map(|r| r.to_string()).unwrap_or_else(|| "-".into()) } else if s.uptime.is_empty() { "-".into() } else { s.uptime.clone() };
                                    let label = ui.label(RichText::new(t).monospace().size(12.5).color(if many { pal::WARN() } else { pal::TEXT() }));
                                    if many {
                                        label.on_hover_text("Restarted many times: it may be crashing. Check its logs.");
                                    }
                                });
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if s.running {
                                if ui.add_enabled(busy.is_none(), egui::Button::new(RichText::new(label(icon::STOP_CIRCLE, "Stop")).color(pal::DANGER()))).on_hover_text("Stop").clicked() {
                                    act = Some((kind, s.name.clone(), "stop"));
                                }
                            } else if ui.add_enabled(busy.is_none(), egui::Button::new(label(icon::PLAY, "Start"))).on_hover_text("Start").clicked() {
                                act = Some((kind, s.name.clone(), "start"));
                            }
                            if ui.add_enabled(busy.is_none(), egui::Button::new(label(icon::ARROW_CLOCKWISE, "Restart"))).on_hover_text("Restart").clicked() {
                                act = Some((kind, s.name.clone(), "restart"));
                            }
                            if ui.button(label(icon::SCROLL, "Logs")).on_hover_text("Logs").clicked() {
                                show_logs = Some((kind, s.name.clone()));
                            }
                            if kind == Kind::Docker && s.running && ui.button(icon::TERMINAL_WINDOW).on_hover_text("Open a shell in this container").clicked() {
                                shell = Some(s.name.clone());
                            }
                            if let Some(c) = forward_button(ui, &shared, &forwards, pending_id.as_deref(), &host, kind, s) {
                                fwd_click = Some(c);
                            }
                        });
                    });
                }
            });
        }
    });
    if let Some(c) = shell {
        app.open_terminal(&host, Some(crate::docker::shell_cmd(&c)), None);
    }
    if close_logs {
        app.pages.services.hub.hosts.lock().entry(host.id.clone()).or_default().logs = None;
    }
    if let Some((k, n)) = show_logs {
        app.pages.services.logs_at = Some(Instant::now());
        app.pages.services.hub.load_logs(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), k, n);
    }
    if let Some((k, n, what)) = act {
        ask_action(app, &host, k, &n, what);
    }
    if let Some(c) = fwd_click {
        handle_click(app, ui.ctx(), &host, kind, c);
    }
}

pub fn running_tab(app: &mut App, ui: &mut egui::Ui, s: &crate::ssh::TermSession) {
    let host = app.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone());
    let (listing, loading, error, at, logs, busy, message) = {
        let all = app.pages.services.hub.hosts.lock();
        match all.get(&host.id) {
            Some(st) => (st.listing.clone(), st.loading, st.error.clone(), st.at, st.logs.clone(), st.busy.clone(), st.message.clone()),
            None => (None, false, None, None, None, None, None),
        }
    };
    if at.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) && !loading && error.is_none() {
        request(app, &host, ALL.to_vec());
    }
    if let Some((k, n)) = app.pages.services.side_open.clone() {
        if app.pages.services.logs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
            app.pages.services.logs_at = Some(Instant::now());
            app.pages.services.hub.load_logs(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), k, n);
        }
    }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    ui.horizontal(|ui| {
        ui.label(RichText::new("Running here").strong().size(15.0).color(pal::TEXT()));
        if loading {
            ui.spinner();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::ghost(ui, egui::Button::new(RichText::new(icon::ARROW_SQUARE_OUT).size(14.0)).frame(false)).on_hover_text("Open the Services page").clicked() {
                open_for(app, &host.id, None);
            }
        });
    });
    ui.label(RichText::new(format!("pm2, Docker and failed services · updated {}", ago(at))).size(11.5).color(pal::MUTED()));
    if let Some(b) = &busy {
        ui.label(RichText::new(format!("{b}…")).size(12.0).color(pal::ACCENT()));
    } else if let Some((m, ok)) = &message {
        ui.label(RichText::new(m).size(12.0).color(if *ok { pal::OK() } else { pal::DANGER() }));
    }
    ui.add_space(6.0);
    if let Some(e) = &error {
        ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
        if ui.button("Try again").clicked() {
            app.pages.services.hub.hosts.lock().entry(host.id.clone()).or_default().error = None;
        }
        return;
    }
    let Some(l) = listing else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Looking").color(pal::MUTED()));
        });
        return;
    };
    let mut toggle: Option<(Kind, String)> = None;
    let mut act: Option<(Kind, String, &'static str)> = None;
    let mut open_page: Option<Kind> = None;
    let mut fwd_click: Option<(Kind, FwdClick)> = None;
    let forwards = app.vault.forwards.clone();
    let shared = app.shared.clone();
    let pending_id = app.pages.services.pending.as_ref().map(|p| p.fwd.id.clone());
    let mut any = false;
    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
        for k in [Kind::Pm2, Kind::Docker] {
            let Some(Ok(items)) = l.get(k) else { continue };
            if items.is_empty() {
                continue;
            }
            any = true;
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} · {}", k.label(), items.len())).size(12.0).strong().color(pal::MUTED()));
            for s in items {
                let open = app.pages.services.side_open.as_ref().is_some_and(|(ok, on)| *ok == k && on == &s.name);
                let (row, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
                let resp = resp.choice(egui::accesskit::Role::Button, &format!("{}, {}", s.name, s.status), open);
                ui.painter().rect_filled(row, 7.0, if open || resp.hovered() { pal::CARD_HOVER() } else { pal::CARD() });
                let c = if s.failed { pal::DANGER() } else if s.running { pal::OK() } else { pal::MUTED() };
                ui.painter().circle_filled(row.left_center() + Vec2::new(12.0, 0.0), 4.5, c);
                let clip = egui::Rect::from_min_max(row.min, egui::pos2(row.right() - 90.0, row.bottom())).intersect(ui.clip_rect());
                ui.painter().with_clip_rect(clip).text(row.left_center() + Vec2::new(24.0, -7.0), egui::Align2::LEFT_CENTER, &s.name, egui::FontId::proportional(13.5), pal::TEXT());
                ui.painter().with_clip_rect(clip).text(row.left_center() + Vec2::new(24.0, 8.0), egui::Align2::LEFT_CENTER, &s.status, egui::FontId::proportional(11.0), c);
                let usage = match (s.cpu, s.mem.filter(|m| *m > 0)) {
                    _ if !s.running => String::new(),
                    (Some(cpu), Some(m)) => format!("{cpu:.0}%  {}", human_bytes(m)),
                    (_, Some(m)) => human_bytes(m),
                    _ => String::new(),
                };
                ui.painter().text(row.right_center() - Vec2::new(10.0, 0.0), egui::Align2::RIGHT_CENTER, usage, egui::FontId::monospace(11.0), pal::MUTED());
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    toggle = Some((k, s.name.clone()));
                }
                if open {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(busy.is_none(), egui::Button::new(format!("{}  Restart", icon::ARROW_CLOCKWISE))).clicked() {
                            act = Some((k, s.name.clone(), "restart"));
                        }
                        if s.running {
                            if ui.add_enabled(busy.is_none(), egui::Button::new(format!("{}  Stop", icon::STOP))).clicked() {
                                act = Some((k, s.name.clone(), "stop"));
                            }
                        } else if ui.add_enabled(busy.is_none(), egui::Button::new(format!("{}  Start", icon::PLAY))).clicked() {
                            act = Some((k, s.name.clone(), "start"));
                        }
                    });
                    if !s.ports.is_empty() || rule_for(&forwards, &host.id, k, s).is_some() {
                        ui.horizontal(|ui| {
                            if let Some(c) = forward_button(ui, &shared, &forwards, pending_id.as_deref(), &host, k, s) {
                                fwd_click = Some((k, c));
                            }
                            if s.running && !s.ports.is_empty() {
                                ui.label(RichText::new(s.ports.iter().map(|p| format!(":{}", p.port)).collect::<Vec<_>>().join(" ")).monospace().size(11.5).color(pal::MUTED()));
                            }
                        });
                    }
                    match logs.as_ref().filter(|(lk, ln, _)| *lk == k && ln == &s.name) {
                        Some((_, _, Ok(t))) => {
                            let tail: Vec<&str> = t.lines().collect();
                            let text = tail[tail.len().saturating_sub(60)..].join("\n");
                            logs_box(ui, (&host.id, k as u8, &s.name), &text, 220.0, false);
                        }
                        Some((_, _, Err(e))) => {
                            ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                        }
                        None => {
                            ui.spinner();
                        }
                    }
                    ui.add_space(4.0);
                }
                ui.add_space(2.0);
            }
        }
        if let Some(Ok(units)) = l.get(Kind::Systemd) {
            let failed: Vec<&Service> = units.iter().filter(|u| u.failed).collect();
            if !failed.is_empty() {
                any = true;
                ui.add_space(6.0);
                let text = format!("{}  {} failed service{}", icon::WARNING, failed.len(), if failed.len() == 1 { "" } else { "s" });
                if ui.add(egui::Button::new(RichText::new(text).color(pal::DANGER())).fill(pal::DANGER().gamma_multiply(0.12))).on_hover_text(failed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")).clicked() {
                    open_page = Some(Kind::Systemd);
                }
            }
        }
        if !any {
            ui.label(RichText::new("Nothing runs under pm2 or Docker here, and no service has failed.").size(12.5).color(pal::MUTED()));
        }
    });
    if let Some(t) = toggle {
        if app.pages.services.side_open.as_ref() == Some(&t) {
            app.pages.services.side_open = None;
        } else {
            app.pages.services.side_open = Some(t.clone());
            app.pages.services.logs_at = Some(Instant::now());
            app.pages.services.hub.load_logs(&app.shared.rt, &app.shared.ctx, host.clone(), app.vault.clone(), t.0, t.1);
        }
    }
    if let Some((k, n, what)) = act {
        ask_action(app, &host, k, &n, what);
    }
    if let Some(k) = open_page {
        app.pages.services.show_stopped = false;
        open_for(app, &host.id, Some(k));
    }
    if let Some((k, c)) = fwd_click {
        handle_click(app, ui.ctx(), &host, k, c);
    }
}

pub fn has_running(app: &App, host_id: &str) -> bool {
    let all = app.pages.services.hub.hosts.lock();
    all.get(host_id).and_then(|s| s.listing.as_ref()).is_some_and(|l| [Kind::Pm2, Kind::Docker].iter().any(|k| matches!(l.get(*k), Some(Ok(v)) if !v.is_empty())))
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    confirm_dialog(app, ctx);
    forward_dialog(app, ctx);
    poll_pending(app, ctx);
}

fn forward_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mut d) = app.pages.services.forward.clone() else { return };
    if d.free.is_none_or(|(p, _)| p != d.local) {
        d.free = Some((d.local, port_free(d.local)));
    }
    let mut answer = None;
    crate::changes_page::modal(ctx, "service-forward", |ui| {
        ui.label(RichText::new(format!("Open {} on this computer", d.name)).strong().size(16.0).color(pal::TEXT()));
        ui.add_space(4.0);
        ui.label(RichText::new(format!("Burrow passes a port of {} to your computer through SSH. Nothing changes on the server{}.", d.host.display_name(), if d.network { "" } else { " and only you can reach it" })).color(pal::MUTED()));
        ui.add_space(12.0);
        egui::Grid::new("fwd-grid").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label("Port on the server");
            ui.horizontal(|ui| {
                let before = d.remote;
                if !d.ports.is_empty() {
                    let current = d.ports.iter().find(|p| p.port == d.remote).map(port_text).unwrap_or_else(|| "other".into());
                    egui::ComboBox::from_id_salt("fwd-remote").width(140.0).selected_text(current).show_ui(ui, |ui| {
                        for p in &d.ports {
                            ui.selectable_value(&mut d.remote, p.port, port_text(p));
                        }
                    });
                }
                ui.add(egui::DragValue::new(&mut d.remote).range(1..=65535));
                if d.remote != before {
                    d.local = local_port_for(d.remote);
                }
            });
            ui.end_row();
            ui.label("Port on this computer");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut d.local).range(1..=65535));
                if matches!(d.free, Some((_, true))) {
                    ui.label(RichText::new("free").size(12.0).color(pal::OK()));
                } else {
                    ui.label(RichText::new("used by another program").size(12.0).color(pal::WARN()));
                }
            });
            ui.end_row();
        });
        if d.ports.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("Burrow could not see which port this app listens on, so check the number.").size(12.0).color(pal::MUTED()));
        }
        ui.add_space(8.0);
        ui.checkbox(&mut d.auto, "Forward it automatically whenever Burrow starts");
        ui.checkbox(&mut d.open, "Open it in the browser when it's ready");
        ui.checkbox(&mut d.network, "Other devices on my network can open it too");
        if d.network {
            let place = crate::lan_sync::local_ipv4().map(|ip| format!(" at http://{ip}:{}", d.local)).unwrap_or_default();
            ui.label(RichText::new(format!("{}  Anyone on your network can open it{place}, not only you.", icon::WARNING)).size(12.0).color(pal::WARN()));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(matches!(d.free, Some((_, true))), kit::primary_button("Forward")).clicked() {
                answer = Some(true);
            }
            if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 0.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    match answer {
        Some(true) => {
            app.pages.services.forward = None;
            start_rule(app, d);
        }
        Some(false) => app.pages.services.forward = None,
        None => app.pages.services.forward = Some(d),
    }
}

fn start_rule(app: &mut App, d: ForwardDraft) {
    let dest_host = d.ports.iter().find(|p| p.port == d.remote).map(|p| p.host.clone()).unwrap_or_else(|| "127.0.0.1".into());
    let old = d.existing.as_ref().and_then(|id| app.vault.forwards.iter().find(|f| &f.id == id)).cloned();
    let bind_address = match &old {
        Some(f) if crate::pages::open_to_network(&f.bind_address) == d.network => f.bind_address.clone(),
        _ if d.network => "0.0.0.0".into(),
        _ => "127.0.0.1".into(),
    };
    let fwd = PortForward {
        id: old.as_ref().map(|f| f.id.clone()).unwrap_or_else(crate::model::new_id),
        name: old.as_ref().map(|f| f.name.clone()).unwrap_or_else(|| rule_name(d.kind, &d.name)),
        host_id: d.host.id.clone(),
        kind: ForwardKind::Local,
        bind_address,
        bind_port: d.local,
        dest_host,
        dest_port: d.remote,
        auto_start: d.auto,
    };
    match app.vault.forwards.iter_mut().find(|f| f.id == fwd.id) {
        Some(f) => *f = fwd.clone(),
        None => app.vault.forwards.push(fwd.clone()),
    }
    app.save();
    app.shared.stop_forward(&fwd.id);
    app.pages.services.pending = Some(Pending { fwd, open: d.open, path: String::new(), since: Instant::now(), started: false });
}

fn poll_pending(app: &mut App, ctx: &egui::Context) {
    let Some((fwd, open, since, started, path)) = app.pages.services.pending.as_ref().map(|p| (p.fwd.clone(), p.open, p.since, p.started, p.path.clone())) else { return };
    ctx.request_repaint_after(Duration::from_millis(200));
    if since.elapsed() > Duration::from_secs(45) {
        app.pages.services.pending = None;
        return;
    }
    if !started {
        if app.shared.forward_running(&fwd.id) {
            return;
        }
        if let Some(p) = app.pages.services.pending.as_mut() {
            p.started = true;
        }
        if let Err(e) = app.shared.start_forward(fwd, app.vault.clone(), false) {
            app.pages.services.pending = None;
            app.toast(e.to_string(), false);
        }
        return;
    }
    match app.shared.forward_status(&fwd.id) {
        Some((true, st, _)) if st.starts_with("Active") => {
            app.pages.services.pending = None;
            app.toast(format!("{} is on localhost:{}", fwd.name, fwd.bind_port), true);
            if open {
                ctx.open_url(egui::OpenUrl::new_tab(format!("http://localhost:{}{path}", fwd.bind_port)));
            }
        }
        Some((false, st, _)) => {
            app.pages.services.pending = None;
            app.toast(st, false);
        }
        _ => {}
    }
}

fn confirm_dialog(app: &mut App, ctx: &egui::Context) {
    let Some((host, kind, name, what)) = app.pages.services.confirm.clone() else { return };
    let mut answer = None;
    crate::changes_page::modal(ctx, "service-confirm", |ui| {
        ui.label(RichText::new(format!("{} {name} on {}?", if what == "stop" { "Stop" } else { "Restart" }, host.display_name())).strong().size(16.0).color(pal::TEXT()));
        ui.add_space(4.0);
        let text = match (host.production, what) {
            (true, _) => format!("{} is a production server. {} {name} will be interrupted for its users.", host.display_name(), kind.label()),
            _ => format!("{} {name} stays off until you start it again.", kind.label()),
        };
        ui.label(RichText::new(text).color(pal::MUTED()));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let label = if what == "stop" { "Stop it" } else { "Restart it" };
            if ui.add(egui::Button::new(RichText::new(label).strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER()).min_size(Vec2::new(110.0, 32.0))).clicked() {
                answer = Some(true);
            }
            if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(100.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    if let Some(go) = answer {
        app.pages.services.confirm = None;
        if go {
            app.pages.services.hub.act(&app.shared.rt, &app.shared.ctx, host, app.vault.clone(), (kind, name, what));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_tests::{vault, Screen, SIZES};

    #[test]
    fn stopping_a_service_always_asks() {
        let mut s = Screen::new(SIZES[1], &vault(), App::new);
        s.app.page = Page::Services;
        let (prod, other) = (s.app.vault.hosts[0].clone(), s.app.vault.hosts[1].clone());
        ask_action(&mut s.app, &other, Kind::Pm2, "api", "stop");
        assert!(s.app.pages.services.confirm.is_some());
        s.settle();
        s.need("Stop api on server-1?");
        assert!(s.find("production").is_none());
        s.key(egui::Key::Escape);
        ask_action(&mut s.app, &prod, Kind::Pm2, "api", "restart");
        assert!(s.app.pages.services.confirm.take().is_some());
        ask_action(&mut s.app, &other, Kind::Pm2, "api", "restart");
        assert!(s.app.pages.services.confirm.is_none());
    }
}
