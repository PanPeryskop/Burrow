use crate::app::{App, Page};
use crate::integrations::{self, Client, Status};
use crate::model::{self, ForwardKind, Host, PortForward, Snippet};
use crate::ssh::{self, AppEvent, TermSession};
use crate::ui::{self as kit, pal};
use egui::{Color32, RichText, Sense, Vec2};
use std::collections::HashSet;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct PageState {
    pub master: crate::lock::Change,
    pub show_conn_log: bool,
    pub key_name: String,
    pub key_type: usize,
    pub import_pass: String,
    pub fwd_edit: Option<(PortForward, bool)>,
    pub snip_edit: Option<(Snippet, bool)>,
    pub run_hosts: HashSet<String>,
    pub run_results: Arc<Mutex<Vec<(String, String, bool)>>>,
    pub agent_log: Vec<model::AgentLogEntry>,
    pub agent_log_at: Option<Instant>,
    pub settings_tab: u8,
    pub fwd_restart: Option<PortForward>,
    pub key_job: crate::job::Job<model::SshKey>,
    pub ai_check: Option<(model::AgentKind, Instant, Option<&'static str>)>,
    pub side_snip_filter: String,
    pub side_hist_filter: String,
    pub notes_edit: Option<String>,
    pub settings_saved_at: Option<Instant>,
    pub mcp: Arc<Mutex<McpUi>>,
    pub apps: crate::apps_page::AppsState,
    pub monitor: crate::apps_page::MonitorState,
    pub agent_chat: crate::agent_page::AgentChatState,
    pub changes: crate::changes_page::ChangesState,
    pub services: crate::services_page::ServicesState,
    pub inventory: crate::inventory_page::InventoryState,
    pub editors: Option<Vec<crate::remote_edit::Editor>>,
    pub cert_input: String,
    pub bundle: crate::bundle_page::BundleState,
    pub sync_ui: crate::lan_sync_page::SyncUi,
    pub backups: crate::backup::BackupState,
    pub security: crate::security::SecurityState,
    pub custom_editor: bool,
}

/// One-click MCP setup state, filled in by a background thread.
#[derive(Default)]
pub struct McpUi {
    pub statuses: Option<Vec<(Client, Status)>>,
    pub busy: bool,
    pub message: Option<(String, bool)>,
}

/// Check every client (and optionally add/remove one first) off the UI thread:
/// the Claude Code CLI can take a second or two to answer.
fn mcp_refresh(state: &Arc<Mutex<McpUi>>, exe: &str, ctx: &egui::Context, action: Option<(Client, bool)>) {
    state.lock().busy = true;
    let (state, exe, ctx) = (state.clone(), exe.to_string(), ctx.clone());
    std::thread::spawn(move || {
        let message = action.map(|(c, add)| match if add { c.add(&exe) } else { c.remove() } {
            Ok(()) if add => (format!("{} connected. Restart it to load Burrow.", c.name()), true),
            Ok(()) => (format!("{} disconnected.", c.name()), true),
            Err(e) => (format!("{}: {e}", c.name()), false),
        });
        let statuses: Vec<(Client, Status)> = integrations::ALL.iter().map(|c| (*c, c.status(&exe))).collect();
        let mut s = state.lock();
        s.statuses = Some(statuses);
        s.busy = false;
        if message.is_some() {
            s.message = message;
        }
        ctx.request_repaint();
    });
}

fn mcp_clients_ui(app: &mut App, ui: &mut egui::Ui, exe: &str) {
    let state = app.pages.mcp.clone();
    let (statuses, busy, message) = {
        let s = state.lock();
        (s.statuses.clone(), s.busy, s.message.clone())
    };
    if statuses.is_none() && !busy {
        mcp_refresh(&state, exe, ui.ctx(), None);
    }
    let mut action = None;
    match &statuses {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Looking for AI apps on this computer").color(pal::MUTED()));
            });
        }
        Some(list) => {
            for (client, status) in list {
                let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(Vec2::new(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                child.allocate_ui_with_layout(Vec2::new(150.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(RichText::new(client.name()).strong().color(pal::TEXT())));
                let (text, color) = match status {
                    Status::Missing => ("Not installed", pal::MUTED()),
                    Status::NotAdded => ("Not connected", pal::MUTED()),
                    Status::Added => ("\u{E182}  Connected", pal::OK()),
                    Status::Outdated => ("Uses another copy of Burrow", pal::WARN()),
                };
                child.label(RichText::new(text).size(13.0).color(color));
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(!busy, |ui| match status {
                        Status::Added => {
                            if ui.button("Disconnect").clicked() {
                                action = Some((*client, false));
                            }
                        }
                        Status::NotAdded => {
                            if ui.add(kit::primary_button("Connect")).clicked() {
                                action = Some((*client, true));
                            }
                        }
                        Status::Outdated => {
                            if ui.add(kit::primary_button("Update")).clicked() {
                                action = Some((*client, true));
                            }
                        }
                        Status::Missing => {}
                    });
                });
                ui.painter().hline(row.x_range(), row.bottom(), (1.0_f32, pal::LINE()));
            }
        }
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new("\u{E036}  Check again")).clicked() {
            mcp_refresh(&state, exe, ui.ctx(), None);
        }
        if busy && statuses.is_some() {
            ui.spinner();
        }
        if let Some((m, ok)) = &message {
            ui.label(RichText::new(m).size(12.5).color(if *ok { pal::OK() } else { pal::DANGER() }));
        }
    });
    if let Some(a) = action {
        mcp_refresh(&state, exe, ui.ctx(), Some(a));
    }
}

pub fn vault(app: &mut App, ui: &mut egui::Ui) {
    let compact = kit::compact(ui.ctx());
    egui::SidePanel::left("vault-nav")
        .exact_width(if compact { 80.0 } else { 172.0 })
        .resizable(false)
        .frame(egui::Frame::new().fill(pal::SIDEBAR()).inner_margin(egui::Margin::symmetric(if compact { 6 } else { 10 }, 10)))
        .show_inside(ui, |ui| sidebar(app, ui, compact));

    if app.page == Page::Hosts && app.editor.is_some() {
        egui::SidePanel::right("host-editor")
            .exact_width(if compact { 330.0 } else { 360.0 })
            .resizable(false)
            .frame(egui::Frame::new().fill(pal::PANEL()).inner_margin(14.0))
            .show_inside(ui, |ui| host_editor(app, ui));
    }

    egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG()).inner_margin(egui::Margin::symmetric(18, 12))).show_inside(ui, |ui| {
        if kit::short(ui.ctx()) {
            let s = ui.spacing_mut();
            s.interact_size.y = 26.0;
            s.item_spacing.y = 6.0;
        }
        match app.page {
            Page::Hosts => hosts_page(app, ui),
            Page::Keychain => keychain_page(app, ui),
            Page::Forwarding => forwarding_page(app, ui),
            Page::Snippets => snippets_page(app, ui),
            Page::KnownHosts => known_hosts_page(app, ui),
            Page::Logs => logs_page(app, ui),
            Page::Apps => crate::apps_page::apps_page(app, ui),
            Page::Monitor => crate::apps_page::monitor_page(app, ui),
            Page::Services => crate::services_page::services_page(app, ui),
            Page::Inventory => crate::inventory_page::inventory_page(app, ui),
            Page::Backups => crate::backup::page(app, ui),
            Page::Security => crate::security::page(app, ui),
            Page::Agents => agents_page(app, ui),
            Page::Changes => crate::changes_page::changes_page(app, ui),
            Page::AgentChat => crate::agent_page::agent_page(app, ui),
            Page::Settings => settings_page(app, ui),
        }
    });
}

pub type Group = (&'static str, &'static str, &'static [(Page, &'static str)]);

pub const MENU: [Group; 7] = {
    use egui_phosphor::regular as icon;
    [
        (icon::HARD_DRIVES, "Servers", &[(Page::Hosts, "Servers"), (Page::Forwarding, "Tunnels"), (Page::Snippets, "Snippets"), (Page::Logs, "History")]),
        (icon::ROCKET_LAUNCH, "Apps", &[(Page::Apps, "Apps")]),
        (icon::PULSE, "Monitoring", &[(Page::Monitor, "Overview"), (Page::Services, "Services"), (Page::Inventory, "Server state")]),
        (icon::SHIELD_CHECK, "Security", &[(Page::Security, "Checkup"), (Page::Keychain, "Keys"), (Page::KnownHosts, "Known servers")]),
        (icon::ARCHIVE, "Backups", &[(Page::Backups, "Backups")]),
        (icon::ROBOT, "Agents", &[(Page::AgentChat, "Chat"), (Page::Agents, "Access"), (Page::Changes, "Changes")]),
        (icon::GEAR, "Settings", &[(Page::Settings, "Settings")]),
    ]
};

fn group_of(page: Page) -> usize {
    MENU.iter().position(|g| g.2.iter().any(|(p, _)| *p == page)).unwrap_or(0)
}

pub fn head(app: &mut App, ui: &mut egui::Ui, sub: &str, right: impl FnOnce(&mut App, &mut egui::Ui)) {
    let tabs = MENU[group_of(app.page)].2;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        for (page, name) in tabs {
            let here = app.page == *page;
            if tabs.len() == 1 {
                ui.label(RichText::new(*name).size(if kit::compact(ui.ctx()) { 18.0 } else { 20.0 }).color(pal::TEXT()));
            } else if kit::title_tab(ui, name, here).clicked() && !here {
                app.page = *page;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            right(app, ui);
        });
    });
    if !sub.is_empty() {
        ui.add(egui::Label::new(RichText::new(sub).size(13.0).color(pal::MUTED())).wrap());
    }
    ui.add_space(if kit::short(ui.ctx()) { 6.0 } else { 10.0 });
}

fn nav_item(app: &mut App, ui: &mut egui::Ui, index: usize, compact: bool) {
    let (icon, name, pages) = MENU[index];
    let here = group_of(app.page) == index;
    let height = if compact { 50.0 } else { 36.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    if here {
        ui.painter().rect_filled(rect, 8.0, pal::SELECTED());
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, pal::CARD());
    }
    let icon_color = if here { pal::ACCENT() } else { pal::MUTED() };
    let text_color = if here { pal::TEXT() } else { pal::TEXT().gamma_multiply(0.85) };
    if compact {
        ui.painter().text(rect.center_top() + Vec2::new(0.0, 17.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(19.0), icon_color);
        ui.painter().text(rect.center_bottom() - Vec2::new(0.0, 11.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(11.0), text_color);
    } else {
        ui.painter().text(rect.left_center() + Vec2::new(17.0, 0.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(17.0), icon_color);
        ui.painter().text(rect.left_center() + Vec2::new(36.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), text_color);
    }
    let resp = if pages.len() > 1 { resp.on_hover_text(pages.iter().map(|p| p.1).collect::<Vec<_>>().join(", ")) } else { resp };
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !here {
        app.page = pages[0].0;
    }
}

fn sidebar(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let last = MENU.len() - 1;
    egui::TopBottomPanel::bottom("nav-bottom").frame(egui::Frame::NONE).show_separator_line(false).show_inside(ui, |ui| {
        nav_item(app, ui, last, compact);
        ui.add_space(4.0);
        let terminals = app.shared.sessions.lock().len();
        let tunnels = app.shared.forwards.lock().iter().filter(|f| f.running.load(std::sync::atomic::Ordering::Relaxed)).count();
        let on = app.shared.bridge_port.lock().is_some();
        let (dot, color) = if on { ("●", pal::OK()) } else { ("○", pal::MUTED()) };
        let tip = if on { "AI agents on this computer can reach this window" } else { "AI agents can't reach this window" };
        let status = format!("Open now: {terminals} terminals, {tunnels} tunnels");
        if compact {
            ui.vertical_centered(|ui| ui.label(RichText::new(format!("{dot} Agents")).size(10.5).color(color)).on_hover_text(format!("{tip}\n{status}")));
        } else {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new(format!("{dot} {}", if on { "Agents can connect" } else { "Agents are off" })).size(11.5).color(color)).on_hover_text(format!("{tip}\n{status}"));
            });
        }
    });
    egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("nav").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for i in 0..last {
                nav_item(app, ui, i, compact);
            }
        });
    });
}

fn search_order(app: &App, q: &str) -> Vec<Host> {
    let quick = Host::parse_quick(q).filter(|_| q.contains('@') || q.contains('.'));
    let mut v: Vec<Host> = app
        .vault
        .hosts
        .iter()
        .filter(|h| h.matches(q) || quick.as_ref().is_some_and(|x| x.address.eq_ignore_ascii_case(&h.address)))
        .filter(|h| app.group_filter.is_empty() || h.group == app.group_filter)
        .cloned()
        .collect();
    v.sort_by(|a, b| a.group.cmp(&b.group));
    v
}

fn enter_target(q: &str, shown: &[Host]) -> Option<Host> {
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    if q.contains('@') {
        let typed = Host::parse_quick(q)?;
        let user = |h: &Host| if h.username.is_empty() { "root".to_string() } else { h.username.clone() };
        let same = |h: &&Host| h.address.eq_ignore_ascii_case(&typed.address) && h.port == typed.port && user(h) == user(&typed);
        return Some(shown.iter().find(same).cloned().unwrap_or(typed));
    }
    shown.iter().find(|h| h.display_name().eq_ignore_ascii_case(q)).or(shown.first()).cloned().or_else(|| Host::parse_quick(q))
}

fn hosts_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "", |app, ui| {
        if app.editor.is_some() && ui.ctx().screen_rect().width() < 1100.0 {
            return;
        }
        if ui.add(kit::primary_button("+ New server")).clicked() {
            app.new_host();
        }
        if ui.button(format!("{}  Files", egui_phosphor::regular::FOLDER)).on_hover_text("Open the file browser").clicked() {
            app.open_sftp(None);
        }
    });
    // search / quick connect bar
    let mut go = false;
    // The bar's hover/focus look uses last frame's rect (a Frame paints before its content).
    let bar_id = ui.id().with("search-bar");
    let (prev_rect, focused): (Option<egui::Rect>, bool) = ui.ctx().data(|d| (d.get_temp(bar_id), d.get_temp(bar_id.with("f")).unwrap_or(false)));
    let hovered = prev_rect.is_some_and(|r| ui.rect_contains_pointer(r));
    let bar_stroke = if focused { egui::Stroke::new(1.0_f32, pal::ACCENT()) } else if hovered { egui::Stroke::new(1.0_f32, pal::SELECTED()) } else { egui::Stroke::new(1.0_f32, pal::PANEL()) };
    let bar = egui::Frame::new().fill(if hovered || focused { pal::CARD() } else { pal::PANEL() }).stroke(bar_stroke).corner_radius(8.0).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("\u{E30C}").size(15.0).color(pal::MUTED()));
            let w = ui.available_width() - 90.0;
            let r = ui.add(
                egui::TextEdit::singleline(&mut app.search)
                    .hint_text("Find a server, or type user@address to connect")
                    .frame(false)
                    .desired_width(w)
                    .font(egui::FontId::proportional(14.5))
                    .margin(Vec2::new(4.0, 6.0)),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui.add_enabled(!app.search.trim().is_empty(), egui::Button::new("Connect")).clicked() {
                go = true;
            }
            r.has_focus()
        })
        .inner
    });
    let (bar_rect, bar_focus) = (bar.response.rect, bar.inner);
    ui.ctx().data_mut(|d| {
        d.insert_temp(bar_id, bar_rect);
        d.insert_temp(bar_id.with("f"), bar_focus);
    });
    if hovered != ui.rect_contains_pointer(bar_rect) {
        ui.ctx().request_repaint();
    }
    let q = app.search.clone();
    let hosts = search_order(app, &q);
    let target = enter_target(&q, &hosts);
    if let (true, Some(h)) = (go, &target) {
        app.connect(h);
    }
    let picked = target.map(|h| h.id).filter(|_| !q.trim().is_empty());
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.menu_button("Import  \u{E136}", |ui| {
            if ui.button("Import from ~/.ssh/config").clicked() {
                let path = dirs::home_dir().unwrap_or_default().join(".ssh").join("config");
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        let n = app.vault.import_ssh_config(&text);
                        app.save();
                        app.toast(format!("Imported {n} server(s) from {}", path.display()), true);
                    }
                    Err(_) => app.toast(format!("No SSH config found at {}", path.display()), false),
                }
                ui.close_menu();
            }
            if ui.button("Import encrypted backup…").clicked() {
                app.page = Page::Settings;
                app.pages.settings_tab = 4;
                ui.close_menu();
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::ghost(ui, egui::Button::new(if app.list_view { "\u{E560}" } else { "\u{E2F0}" }).frame(false)).on_hover_text("Grid or list").clicked() {
                app.list_view = !app.list_view;
            }
            let groups = app.vault.groups();
            if !groups.is_empty() {
                egui::ComboBox::from_id_salt("group-filter")
                    .selected_text(if app.group_filter.is_empty() { "All groups".to_string() } else { app.group_filter.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.group_filter, String::new(), "All groups");
                        for g in groups {
                            ui.selectable_value(&mut app.group_filter, g.clone(), g);
                        }
                    });
            }
        });
    });
    ui.add_space(8.0);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if let Some(ed) = app.editor.as_ref().filter(|e| e.is_new) {
            ui.label(RichText::new("New").strong().size(14.0).color(pal::TEXT()));
            ui.add_space(6.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(300.0f32.min(ui.available_width()), 60.0), Sense::hover());
            ui.painter().rect_filled(rect, 8.0, pal::CARD());
            ui.painter().rect_stroke(rect, 8.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
            let icon = egui::Rect::from_min_size(rect.min + Vec2::new(12.0, 10.0), Vec2::splat(40.0));
            ui.painter().rect_filled(icon, 9.0, kit::host_color(&ed.host));
            ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, "\u{E560}", egui::FontId::proportional(16.0), Color32::WHITE);
            let (name, color) = if ed.host.address.is_empty() { ("New server".to_string(), pal::MUTED()) } else { (if ed.host.label.is_empty() { ed.host.address.clone() } else { ed.host.label.clone() }, pal::TEXT()) };
            ui.painter().text(icon.right_center() + Vec2::new(12.0, -9.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), color);
            ui.painter().text(icon.right_center() + Vec2::new(12.0, 10.0), egui::Align2::LEFT_CENTER, "ssh", egui::FontId::proportional(11.5), pal::MUTED());
            ui.add_space(16.0);
        }
        if app.vault.hosts.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, "\u{E560}");
                ui.add_space(10.0);
                ui.label(RichText::new("Add your first server").size(18.0).strong().color(pal::TEXT()));
                ui.label(RichText::new("Save a server once, then open terminals, files and tunnels with one click.").color(pal::MUTED()));
                ui.add_space(10.0);
                if ui.add(kit::primary_button("+ New server")).clicked() {
                    app.new_host();
                }
                ui.add_space(4.0);
                ui.label(RichText::new("or type user@address in the bar above and press Enter").size(12.0).color(pal::MUTED()));
            });
            return;
        }
        let favs: Vec<Host> = hosts.iter().filter(|h| h.favorite).cloned().collect();
        let mut sections: Vec<(String, Vec<Host>)> = vec![];
        if !favs.is_empty() && q.is_empty() && app.group_filter.is_empty() {
            sections.push(("\u{E46A} Favorites".into(), favs));
        }
        let mut groups: Vec<String> = hosts.iter().map(|h| h.group.clone()).collect();
        groups.sort();
        groups.dedup();
        let only = groups.len() == 1 && sections.is_empty();
        for g in groups {
            let list: Vec<Host> = hosts.iter().filter(|h| h.group == g).cloned().collect();
            let title = match (g.is_empty(), only) {
                (true, true) => String::new(),
                (true, false) => "Without a group".into(),
                _ => g,
            };
            sections.push((title, list));
        }
        for (title, list) in sections {
            if !title.is_empty() {
                ui.label(RichText::new(title).strong().size(13.5).color(pal::MUTED()));
                ui.add_space(4.0);
            }
            if app.list_view {
                for h in &list {
                    host_row(app, ui, h, picked.as_deref() == Some(h.id.as_str()));
                }
            } else {
                let w = ui.available_width();
                let cols = ((w + 10.0) / 280.0).floor().max(1.0);
                let card_w = ((w - 10.0 * (cols - 1.0)) / cols).floor() - 1.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    for h in &list {
                        let card = kit::host_card(ui, h, card_w, picked.as_deref() == Some(h.id.as_str()));
                        host_menu(app, &card.open, h);
                        more_menu(app, ui, &card.more, h);
                        if card.files {
                            app.open_sftp(Some(h));
                        } else if card.open.clicked() {
                            app.connect(h);
                        }
                    }
                });
            }
            ui.add_space(16.0);
        }
        if hosts.is_empty() {
            ui.label(RichText::new("No saved server matches. Press Enter to connect to it directly.").color(pal::MUTED()));
        }
    });
}

fn host_row(app: &mut App, ui: &mut egui::Ui, h: &Host, picked: bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal::CARD());
    }
    if picked {
        ui.painter().rect_stroke(rect, 6.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
    }
    let icon = egui::Rect::from_min_size(rect.min + Vec2::new(8.0, 6.0), Vec2::splat(28.0));
    ui.painter().rect_filled(icon, 7.0, kit::host_color(h));
    ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, h.initials(), egui::FontId::proportional(12.0), Color32::WHITE);
    ui.painter().text(icon.right_center() + Vec2::new(12.0, -8.0), egui::Align2::LEFT_CENTER, h.display_name(), egui::FontId::proportional(14.0), pal::TEXT());
    ui.painter().text(icon.right_center() + Vec2::new(12.0, 9.0), egui::Align2::LEFT_CENTER, h.target(), egui::FontId::proportional(11.5), pal::MUTED());
    let last = if h.last_connected.is_empty() { "never".to_string() } else { h.last_connected.clone() };
    ui.painter().text(rect.right_center() - Vec2::new(74.0, 0.0), egui::Align2::RIGHT_CENTER, format!("last: {last}"), egui::FontId::proportional(11.5), pal::MUTED());
    let mut buttons = ui.new_child(egui::UiBuilder::new().id_salt(("row-buttons", &h.id)).max_rect(egui::Rect::from_min_max(egui::pos2(rect.right() - 66.0, rect.top()), rect.max)).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let more = kit::icon_toggle(&mut buttons, egui_phosphor::regular::DOTS_THREE_VERTICAL, false, Vec2::splat(26.0)).on_hover_text("More actions");
    let files = kit::icon_toggle(&mut buttons, egui_phosphor::regular::FOLDER, false, Vec2::splat(26.0)).on_hover_text("Browse files").clicked();
    more_menu(app, ui, &more, h);
    if h.production {
        let tag = egui::Rect::from_center_size(egui::pos2(icon.center().x, icon.bottom()), Vec2::new(30.0, 12.0));
        ui.painter().rect_filled(tag, 4.0, pal::DANGER());
        ui.painter().text(tag.center(), egui::Align2::CENTER_CENTER, "PROD", egui::FontId::proportional(8.0), Color32::WHITE);
    }
    host_menu(app, &resp, h);
    if files {
        app.open_sftp(Some(h));
    } else if resp.clicked() {
        app.connect(h);
    }
}

fn more_menu(app: &mut App, ui: &egui::Ui, more: &egui::Response, h: &Host) {
    let id = more.id.with("menu");
    if more.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup_below_widget(ui, id, more, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(240.0);
        ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            let room = (ui.ctx().screen_rect().bottom() - more.rect.bottom()).max(more.rect.top()) - 30.0;
            egui::ScrollArea::vertical().max_height(room.max(200.0)).show(ui, |ui| host_actions(app, ui, h));
        });
    });
}

fn host_menu(app: &mut App, resp: &egui::Response, h: &Host) {
    resp.context_menu(|ui| host_actions(app, ui, h));
}

fn host_actions(app: &mut App, ui: &mut egui::Ui, h: &Host) {
    {
        if ui.button(">_  Connect (terminal)").clicked() {
            app.connect(h);
            ui.close_menu();
        }
        let persistent_default = app.vault.settings.persistent_terminals;
        let other = if persistent_default { ">_  Open a normal terminal" } else { "\u{221E}  Open a persistent terminal (tmux)" };
        if ui.button(other).on_hover_text("A persistent terminal keeps running on the server when the connection drops or Burrow closes").clicked() {
            app.open_terminal(h, None, (!persistent_default).then(crate::persist::new_name));
            ui.close_menu();
        }
        if ui.button("\u{221E}  Persistent terminals…").clicked() {
            app.show_kept(h);
            ui.close_menu();
        }
        if ui.button("\u{E24A}  Browse files (SFTP)").clicked() {
            app.open_sftp(Some(h));
            ui.close_menu();
        }
        if ui.button(format!("{}  Services (pm2, Docker, systemd)", egui_phosphor::regular::STACK)).clicked() {
            crate::services_page::open_for(app, &h.id, None);
            ui.close_menu();
        }
        if ui.button(format!("{}  Server state (what changed)", egui_phosphor::regular::CLIPBOARD_TEXT)).clicked() {
            crate::inventory_page::open_for(app, &h.id);
            ui.close_menu();
        }
        if ui.button(format!("{}  Disk usage", egui_phosphor::regular::HARD_DRIVES)).clicked() {
            crate::disk::open(app, h);
            ui.close_menu();
        }
        if ui.button(format!("{}  Scheduled tasks (cron)", egui_phosphor::regular::CALENDAR_DOTS)).clicked() {
            crate::cron::open(app, h);
            ui.close_menu();
        }
        if ui.button(format!("{}  Open database", egui_phosphor::regular::DATABASE)).clicked() {
            crate::dbopen::open(app, h);
            ui.close_menu();
        }
        if crate::wol::parse_mac(&h.mac).is_some() && ui.button(format!("{}  Wake up", egui_phosphor::regular::POWER)).on_hover_text("Send a Wake-on-LAN signal on your network").clicked() {
            crate::wol::wake_ui(app, h);
            ui.close_menu();
        }
        ui.separator();
        if ui.button("\u{E3B4}  Edit").clicked() {
            app.edit_host(&h.id);
            ui.close_menu();
        }
        if ui.button(if h.favorite { "\u{E46A}  Remove from favorites" } else { "\u{E46A}  Add to favorites" }).clicked() {
            if let Some(x) = app.vault.hosts.iter_mut().find(|x| x.id == h.id) {
                x.favorite = !x.favorite;
            }
            app.save();
            ui.close_menu();
        }
        if ui.button("\u{E1CA}  Duplicate").clicked() {
            let mut c = h.clone();
            c.id = Host::default().id;
            c.label = format!("{} copy", h.display_name());
            app.vault.hosts.push(c);
            app.save();
            ui.close_menu();
        }
        if ui.button("\u{E198}  Copy address").clicked() {
            ui.ctx().copy_text(h.target());
            ui.close_menu();
        }
        ui.separator();
        if ui.button(RichText::new("\u{E4A6}  Delete").color(pal::DANGER())).clicked() {
            app.confirm = crate::confirm::delete_host(app, &h.id);
            ui.close_menu();
        }
    }
}

fn field(ui: &mut egui::Ui, label: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(label).size(12.0).color(pal::MUTED()));
}

/// A rounded card with an optional bold title, like the original's editor groups.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(pal::PANEL2()).corner_radius(10.0).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !title.is_empty() {
            ui.label(RichText::new(title).strong().color(pal::TEXT()));
            ui.add_space(4.0);
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        add(ui);
    });
    ui.add_space(12.0);
}

/// A bordered input with a small icon and the hint inside it.
fn boxed(ui: &mut egui::Ui, icon: &str, hint: &str, value: &mut String, password: bool, accent: bool) -> egui::Response {
    let id = ui.next_auto_id();
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused || accent { pal::ACCENT() } else { pal::LINE() };
    egui::Frame::new()
        .fill(pal::INSET())
        .stroke((1.0, stroke))
        .corner_radius(7.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if !icon.is_empty() {
                    ui.label(RichText::new(icon).size(12.5).color(pal::MUTED()));
                }
                ui.add(
                    egui::TextEdit::singleline(value)
                        .id(id)
                        .hint_text(RichText::new(hint).color(pal::MUTED()))
                        .password(password)
                        .frame(false)
                        .desired_width(ui.available_width())
                        .margin(Vec2::new(0.0, 3.0)),
                )
            })
            .inner
        })
        .inner
}

fn toggle_row(ui: &mut egui::Ui, icon: &str, label: &str, on: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).color(pal::MUTED()));
        ui.label(RichText::new(label).color(pal::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
            let t = ui.ctx().animate_bool(resp.id, *on);
            ui.painter().rect_filled(r, 10.0, pal::CARD_HOVER().lerp_to_gamma(pal::ACCENT(), t));
            let x = egui::lerp(r.left() + 10.0..=r.right() - 10.0, t);
            ui.painter().circle_filled(egui::pos2(x, r.center().y), 7.0, Color32::WHITE);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *on = !*on;
            }
        });
    });
}

fn host_editor(app: &mut App, ui: &mut egui::Ui) {
    let keys: Vec<(String, String)> = app.vault.keys.iter().map(|k| (k.id.clone(), k.name.clone())).collect();
    let snippets: Vec<String> = app.vault.snippets.iter().map(|s| s.name.clone()).collect();
    let groups = app.vault.groups();
    let all_hosts: Vec<(String, String)> = app.vault.hosts.iter().map(|h| (h.id.clone(), h.display_name())).collect();
    let Some(ed) = app.editor.as_mut() else { return };
    let mut save = false;
    let mut close = false;
    let mut connect = false;
    let mut delete = false;
    let mut find_mac = false;
    // header: title, \u{E1FE} menu, close
    ui.horizontal(|ui| {
        ui.label(RichText::new(if ed.is_new { "New server" } else { "Edit server" }).strong().size(16.0).color(pal::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::ghost(ui, egui::Button::new(RichText::new("×").size(18.0)).frame(false)).on_hover_text("Close").clicked() {
                close = true;
            }
            ui.menu_button(RichText::new("\u{E2F0}").size(15.0), |ui| {
                if ui.button("\u{E248}  Save without connecting").clicked() {
                    save = true;
                    ui.close_menu();
                }
                if !ed.is_new && ui.button(RichText::new("\u{E4A6}  Delete server").color(pal::DANGER())).clicked() {
                    delete = true;
                    ui.close_menu();
                }
            });
        });
    });
    ui.add_space(10.0);
    let can_save = !ed.host.address.trim().is_empty();
    // the big button stays pinned to the bottom, like the original
    egui::TopBottomPanel::bottom("host-editor-bottom")
        .frame(egui::Frame::new().fill(pal::PANEL()).inner_margin(egui::Margin { left: 0, right: 0, top: 10, bottom: 0 }))
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                let w = ui.available_width();
                if ui.add_enabled(can_save, egui::Button::new(RichText::new("Save").strong()).min_size(Vec2::new(w * 0.3, 38.0))).clicked() {
                    save = true;
                }
                let label = RichText::new("Connect").strong().size(14.5).color(if can_save { Color32::WHITE } else { pal::MUTED() });
                let fill = if can_save { pal::ACCENT() } else { pal::CARD() };
                if ui.add_enabled(can_save, egui::Button::new(label).fill(fill).min_size(Vec2::new(ui.available_width(), 38.0))).on_hover_text("Save and open a terminal").clicked() {
                    save = true;
                    connect = true;
                }
            });
        });
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let h = &mut ed.host;
        section(ui, "Address", |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                ui.painter().rect_filled(r, 7.0, Color32::from_rgb(h.color[0], h.color[1], h.color[2]));
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "\u{E560}", egui::FontId::proportional(15.0), Color32::WHITE);
                boxed(ui, "", "IP address or name", &mut h.address, false, true);
            });
        });
        section(ui, "General", |ui| {
            boxed(ui, "", "Label", &mut h.label, false, false);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                ui.allocate_ui(Vec2::new(w - 48.0, 36.0), |ui| boxed(ui, "\u{E24A}", "Group", &mut h.group, false, false));
                ui.menu_button("\u{E136}", |ui| {
                    if groups.is_empty() {
                        ui.label(RichText::new("No groups yet. Type a name.").color(pal::MUTED()));
                    }
                    for g in &groups {
                        if ui.button(g).clicked() {
                            h.group = g.clone();
                            ui.close_menu();
                        }
                    }
                });
            });
            boxed(ui, "\u{E478}", "Tags (comma separated)", &mut ed.tags, false, false);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Color").size(12.5).color(pal::MUTED()));
                for c in [[88, 140, 255], [240, 120, 90], [240, 170, 90], [120, 200, 140], [90, 200, 220], [170, 130, 240], [230, 110, 170], [140, 145, 170]] {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                    ui.painter().rect_filled(r, 5.0, Color32::from_rgb(c[0], c[1], c[2]));
                    if h.color == c {
                        ui.painter().rect_stroke(r.expand(2.0), 6.0, (2.0, Color32::WHITE), egui::StrokeKind::Outside);
                    }
                    if resp.clicked() {
                        h.color = c;
                    }
                }
            });
        });
        section(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SSH on").strong().color(pal::TEXT()));
                ui.add(egui::DragValue::new(&mut h.port).range(1..=65535));
                ui.label(RichText::new("port").strong().color(pal::TEXT()));
            });
            ui.add_space(4.0);
            ui.separator();
            ui.label(RichText::new("Credentials").strong().color(pal::TEXT()));
            ui.add_space(2.0);
            boxed(ui, "\u{E4C2}", "Username (root)", &mut h.username, false, false);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                ui.allocate_ui(Vec2::new(w - 36.0, 36.0), |ui| boxed(ui, "\u{E2FA}", "Password", &mut h.password, !ed.show_pw, false));
                if kit::ghost(ui, egui::Button::new(if ed.show_pw { "\u{E224}" } else { "\u{E220}" }).frame(false)).on_hover_text("Show or hide").clicked() {
                    ed.show_pw = !ed.show_pw;
                }
            });
            let current = keys.iter().find(|(id, _)| *id == h.key_id).map(|(_, n)| format!("\u{E2D6}  {n}")).unwrap_or_else(|| "+  SSH key".into());
            egui::ComboBox::from_id_salt("key").width(ui.available_width()).selected_text(RichText::new(current).color(pal::TEXT())).show_ui(ui, |ui| {
                ui.selectable_value(&mut h.key_id, String::new(), "No key");
                for (id, name) in &keys {
                    ui.selectable_value(&mut h.key_id, id.clone(), name);
                }
                if keys.is_empty() {
                    ui.label(RichText::new("Make or import one under Security > Keys").color(pal::MUTED()));
                }
            });
            let others: Vec<&(String, String)> = all_hosts.iter().filter(|(id, _)| *id != h.id).collect();
            if !others.is_empty() {
                let cur = others.iter().find(|(id, _)| *id == h.jump_host).map(|(_, n)| format!("\u{E0A0}  Through {n}")).unwrap_or_else(|| "\u{E0A0}  Direct connection".into());
                egui::ComboBox::from_id_salt("jump").width(ui.available_width()).selected_text(RichText::new(cur).color(pal::TEXT())).show_ui(ui, |ui| {
                    ui.selectable_value(&mut h.jump_host, String::new(), "Direct connection");
                    for (id, n) in &others {
                        ui.selectable_value(&mut h.jump_host, id.clone(), format!("Through {n}"));
                    }
                })
                .response
                .on_hover_text("Reach this server through another saved server (a jump host, like ssh -J)");
            }
            ui.add_space(4.0);
            ui.separator();
            toggle_row(ui, "\u{E40C}", "Also try my SSH agent", &mut h.use_agent);
            ui.horizontal(|ui| {
                ui.label(RichText::new("\u{E860}").color(pal::MUTED()));
                egui::ComboBox::from_id_salt("startup")
                    .width(ui.available_width())
                    .selected_text(if h.startup_snippet.is_empty() { RichText::new("Startup snippet").color(pal::MUTED()) } else { RichText::new(h.startup_snippet.clone()).color(pal::TEXT()) })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut h.startup_snippet, String::new(), "Nothing");
                        for s in &snippets {
                            ui.selectable_value(&mut h.startup_snippet, s.clone(), s);
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("\u{E492}").color(pal::MUTED()));
                ui.label(RichText::new("Keep-alive").color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new("sec").color(pal::MUTED()));
                    ui.add(egui::DragValue::new(&mut h.keepalive_secs).range(0..=600));
                });
            });
            if let Some(r) = ed.mac_job.result() {
                match r {
                    Ok(m) if crate::wol::parse_mac(&m).is_some() => h.mac = m,
                    _ => {}
                }
                ed.mac_job.reset();
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(egui_phosphor::regular::POWER).color(pal::MUTED()));
                let w = ui.available_width();
                ui.add(kit::field(&mut h.mac).hint_text("MAC address, to wake it up").desired_width(w - 60.0));
                if ed.mac_job.running() {
                    ui.spinner();
                } else if ui.small_button("Find").on_hover_text("Ask the server for its network card address. Wake-on-LAN works for computers on your own network.").clicked() {
                    find_mac = true;
                }
            });
            if !h.mac.trim().is_empty() && crate::wol::parse_mac(&h.mac).is_none() {
                ui.label(RichText::new("Write it like 1c:2b:3a:4d:5e:6f").size(11.5).color(pal::DANGER()));
            }
        });
        section(ui, "More", |ui| {
            toggle_row(ui, egui_phosphor::regular::SHIELD_WARNING, "Production server", &mut h.production);
            ui.label(RichText::new("Burrow marks its tabs in red and asks before risky commands like rm -rf or shutdown.").size(11.5).color(pal::MUTED()));
            toggle_row(ui, "\u{E46A}", "Favorite", &mut h.favorite);
            toggle_row(ui, "\u{EB5A}", "AI agents may use this server", &mut h.agent_access);
            if h.agent_access {
                toggle_row(ui, "\u{E220}", "Read only for agents", &mut h.agent_read_only);
            }
            ui.add_space(4.0);
            ui.add(egui::TextEdit::multiline(&mut h.notes).hint_text("Notes").desired_rows(3).desired_width(f32::INFINITY));
        });
    });
    if find_mac {
        let vault = app.vault.clone();
        if let Some(ed) = app.editor.as_ref() {
            let h = ed.host.clone();
            ed.mac_job.start(&app.shared.rt, &app.shared.ctx, async move {
                let out = crate::job::sh_ok(&h, &vault, crate::wol::MAC_CMD, 20).await?;
                let m = out.trim().to_string();
                if crate::wol::parse_mac(&m).is_none() {
                    anyhow::bail!("no address");
                }
                Ok(m)
            });
        }
    }
    let Some(ed) = app.editor.as_mut() else { return };
    if save {
        let mut h = ed.host.clone();
        h.address = h.address.trim().to_string();
        h.username = h.username.trim().to_string();
        if let Some(q) = Host::parse_quick(&h.address) {
            // allow pasting user@host:port straight into the address box
            if h.address.contains('@') || h.address.contains(':') {
                h.address = q.address;
                if h.username.is_empty() {
                    h.username = q.username;
                }
                if q.port != 22 {
                    h.port = q.port;
                }
            }
        }
        h.tags = ed.tags.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if h.label.trim().is_empty() {
            h.label = h.address.clone();
        }
        match app.vault.hosts.iter_mut().find(|x| x.id == h.id) {
            Some(x) => *x = h.clone(),
            None => app.vault.hosts.push(h.clone()),
        }
        app.save();
        app.editor = None;
        app.toast(format!("Saved {}", h.display_name()), true);
        if connect {
            app.connect(&h);
        }
    } else if close && ed.dirty() {
        app.confirm = Some(crate::confirm::Ask::new("Close without saving?", "Your changes to this server are lost.", "Discard changes", crate::confirm::Act::DiscardHostEdit));
    } else if close {
        app.editor = None;
    } else if delete {
        let id = ed.host.id.clone();
        app.confirm = crate::confirm::delete_host(app, &id);
    }
}

fn keychain_page(app: &mut App, ui: &mut egui::Ui) {
    if let Some(r) = app.pages.key_job.result() {
        app.pages.key_job.reset();
        match r {
            Ok(k) => {
                let name = k.name.clone();
                app.vault.keys.push(k);
                app.save();
                app.pages.key_name.clear();
                app.toast(format!("Created key {name}"), true);
            }
            Err(e) => app.toast(e, false),
        }
    }
    head(app, ui, "SSH keys let you log in without a password. Private keys stay in your vault on this computer.", |_, _| {});
    ui.columns(2, |cols| {
        kit::card_frame().show(&mut cols[0], |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(140.0);
            kit::heading(ui, "Create a new key");
            ui.label(RichText::new("A fresh key pair, kept in your vault.").size(12.0).color(pal::MUTED()));
            ui.add_space(8.0);
            egui::Grid::new("key-new").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                ui.add(kit::field(&mut app.pages.key_name).hint_text("laptop-2026").desired_width(220.0));
                ui.end_row();
                ui.label("Type");
                let types = ["Ed25519 (recommended)", "RSA 4096", "ECDSA P-256"];
                egui::ComboBox::from_id_salt("keytype").width(220.0).selected_text(types[app.pages.key_type]).show_ui(ui, |ui| {
                    for (i, t) in types.iter().enumerate() {
                        ui.selectable_value(&mut app.pages.key_type, i, *t);
                    }
                });
                ui.end_row();
            });
            ui.add_space(8.0);
            let making = app.pages.key_job.running();
            ui.horizontal(|ui| {
                if ui.add_enabled(!making, kit::primary_button(&format!("{}  Generate key", egui_phosphor::regular::KEY))).clicked() {
                    let name = if app.pages.key_name.trim().is_empty() { format!("key-{}", app.vault.keys.len() + 1) } else { app.pages.key_name.trim().to_string() };
                    let kind = ["ed25519", "rsa", "ecdsa"][app.pages.key_type];
                    app.pages.key_job.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || ssh::generate_key(&name, kind)).await? });
                }
                if making {
                    ui.spinner();
                    ui.label(RichText::new("Making the key...").color(pal::MUTED()));
                }
            });
        });
        kit::card_frame().show(&mut cols[1], |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(140.0);
            kit::heading(ui, "Import a key");
            ui.label(RichText::new("Use a private key file you already have, e.g. ~/.ssh/id_ed25519.").size(12.0).color(pal::MUTED()));
            ui.add_space(8.0);
            egui::Grid::new("key-import").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Passphrase");
                ui.add(kit::field(&mut app.pages.import_pass).password(true).hint_text("only if the file has one").desired_width(220.0));
                ui.end_row();
            });
            ui.add_space(8.0);
            if ui.horizontal(|ui| ui.button(format!("{}  Choose key file", egui_phosphor::regular::FOLDER_OPEN)).clicked()).inner {
                let start = dirs::home_dir().unwrap_or_default().join(".ssh");
                if let Some(p) = rfd::FileDialog::new().set_directory(start).pick_file() {
                    let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    match std::fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|pem| ssh::key_from_pem(&name, &pem, &app.pages.import_pass)) {
                        Ok(k) => {
                            app.vault.keys.push(k);
                            app.save();
                            app.pages.import_pass.clear();
                            app.toast(format!("Imported {name}"), true);
                        }
                        Err(e) => app.toast(e.to_string(), false),
                    }
                }
            }
        });
    });
    ui.add_space(12.0);
    let hosts: Vec<(String, String)> = app.vault.hosts.iter().map(|h| (h.id.clone(), h.display_name())).collect();
    let mut remove = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if app.vault.keys.is_empty() {
            ui.label(RichText::new("No keys yet. Generate one above, then use \"Install on server\" so you can log in without a password.").color(pal::MUTED()));
        }
        for k in app.vault.keys.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E2D6}", pal::WARN(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 440.0).max(140.0));
                        ui.label(RichText::new(&k.name).strong().color(pal::TEXT()));
                        let kind = k.public_key.split_whitespace().next().unwrap_or("").to_string();
                        ui.label(RichText::new(format!("{kind} · {} · added {}", k.fingerprint, k.created)).size(11.5).color(pal::MUTED()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(RichText::new("\u{E4A6}").color(pal::DANGER())).on_hover_text("Delete key").clicked() {
                            remove = Some(k.id.clone());
                        }
                        ui.menu_button("Install on server...", |ui| {
                            ui.label(RichText::new("Adds the public key to ~/.ssh/authorized_keys").size(11.5).color(pal::MUTED()));
                            for (hid, name) in &hosts {
                                if ui.button(name).clicked() {
                                    install_key(app, hid, &k.id);
                                    ui.close_menu();
                                }
                            }
                        });
                        if ui.button("Copy public key").clicked() {
                            ui.ctx().copy_text(k.public_key.clone());
                            app.toast("Public key copied", true);
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    });
    if let Some(id) = remove {
        app.confirm = crate::confirm::delete_key(app, &id);
    }
}

fn install_key(app: &mut App, host_id: &str, key_id: &str) {
    let Some(host) = app.vault.host_by_id(host_id).cloned() else { return };
    let Some(key) = app.vault.keys.iter().find(|k| k.id == key_id).cloned() else { return };
    let vault = app.vault.clone();
    let events = app.shared.events.clone();
    let ctx = app.shared.ctx.clone();
    app.toast(format!("Installing key on {}…", host.display_name()), true);
    app.shared.rt.spawn(async move {
        let r = async {
            let c = crate::job::connect(&host, &vault).await?;
            let r = ssh::install_public_key(&c.handle, &key.public_key).await?;
            if r.exit_code != Some(0) {
                anyhow::bail!("{}", r.stderr.trim());
            }
            anyhow::Ok(())
        }
        .await;
        let (msg, ok) = match r {
            Ok(()) => (format!("Key \"{}\" installed on {}. You can now pick it in the server's settings.", key.name, host.display_name()), true),
            Err(e) => (format!("Could not install the key: {e}"), false),
        };
        let _ = events.send(AppEvent::Toast(msg, ok));
        ctx.request_repaint();
    });
}

fn forwarding_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Tunnels (port forwarding) let you reach services on or behind a server as if they ran on this computer.", |app, ui| {
        if ui.add(kit::primary_button("+ New tunnel")).clicked() {
            let host_id = app.vault.hosts.first().map(|h| h.id.clone()).unwrap_or_default();
            app.pages.fwd_edit = Some((PortForward { host_id, name: "Web admin".into(), ..Default::default() }, true));
        }
    });
    if let Some((mut f, is_new)) = app.pages.fwd_edit.take() {
        let mut keep = true;
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("fwd").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                ui.add(kit::field(&mut f.name).desired_width(280.0));
                ui.end_row();
                ui.label("Through server");
                let cur = app.vault.host_by_id(&f.host_id).map(|h| h.display_name()).unwrap_or_else(|| "Pick a server".into());
                egui::ComboBox::from_id_salt("fwdhost").selected_text(cur).show_ui(ui, |ui| {
                    for h in &app.vault.hosts {
                        ui.selectable_value(&mut f.host_id, h.id.clone(), h.display_name());
                    }
                });
                ui.end_row();
                ui.label("Type");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut f.kind, ForwardKind::Local, "Local (one port)");
                    ui.radio_value(&mut f.kind, ForwardKind::Dynamic, "Dynamic (SOCKS proxy)");
                });
                ui.end_row();
                ui.label("Listen on this computer");
                ui.horizontal(|ui| {
                    ui.add(kit::field(&mut f.bind_address).desired_width(120.0));
                    ui.label(":");
                    ui.add(egui::DragValue::new(&mut f.bind_port).range(1..=65535));
                });
                ui.end_row();
                if f.kind == ForwardKind::Local {
                    ui.label("Destination (seen from server)");
                    ui.horizontal(|ui| {
                        ui.add(kit::field(&mut f.dest_host).desired_width(120.0));
                        ui.label(":");
                        ui.add(egui::DragValue::new(&mut f.dest_port).range(1..=65535));
                    });
                    ui.end_row();
                }
                ui.label("");
                ui.checkbox(&mut f.auto_start, "Start automatically when the app opens");
                ui.end_row();
            });
            let here = if matches!(f.bind_address.trim(), "0.0.0.0" | "::" | "[::]") { "localhost" } else { f.bind_address.trim() };
            ui.label(RichText::new(match f.kind {
                ForwardKind::Local => format!("Open http://{}:{} on this computer to reach {}:{} from the server.", here, f.bind_port, f.dest_host, f.dest_port),
                ForwardKind::Dynamic => format!("Set your browser's SOCKS5 proxy to {}:{} to browse through the server.", here, f.bind_port),
            }).size(12.0).color(pal::MUTED()));
            if open_to_network(&f.bind_address) {
                ui.label(RichText::new(format!("{}  Anyone on your network can use this tunnel, not only you. Use 127.0.0.1 to keep it to this computer.", egui_phosphor::regular::WARNING)).color(pal::DANGER()));
            }
            let running = app.shared.forward_running(&f.id);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button(if running { "Save and restart" } else { "Save" })).clicked() {
                    if running {
                        app.shared.stop_forward(&f.id);
                        app.pages.fwd_restart = Some(f.clone());
                    }
                    match app.vault.forwards.iter_mut().find(|x| x.id == f.id) {
                        Some(x) => *x = f.clone(),
                        None => app.vault.forwards.push(f.clone()),
                    }
                    app.save();
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
                let _ = is_new;
            });
        });
        if keep {
            app.pages.fwd_edit = Some((f, is_new));
        }
        ui.add_space(10.0);
    }
    let mut remove = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if app.vault.forwards.is_empty() {
            ui.label(RichText::new("No tunnels yet. Example: listen on 127.0.0.1:5433 → 127.0.0.1:5432 through your database server.").color(pal::MUTED()));
        }
        for f in app.vault.forwards.clone() {
            let status = app.shared.forward_status(&f.id);
            let running = status.as_ref().map(|s| s.0).unwrap_or(false);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E0A0}", if running { pal::OK() } else { pal::CARD_HOVER() }, 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 230.0).max(140.0));
                        let host = app.vault.host_by_id(&f.host_id).map(|h| h.display_name()).unwrap_or_else(|| "(no server)".into());
                        ui.label(RichText::new(format!("{} · {}", f.name, f.kind.label())).strong().color(pal::TEXT()));
                        ui.label(RichText::new(format!("{} via {host}", f.describe())).size(12.0).color(pal::MUTED()));
                        if open_to_network(&f.bind_address) {
                            ui.label(RichText::new("Open to your whole network").size(12.0).color(pal::WARN()));
                        }
                        if let Some((_, st, n)) = &status {
                            let c = if st.starts_with("Failed") { pal::DANGER() } else if running { pal::OK() } else { pal::MUTED() };
                            ui.label(RichText::new(format!("{st}{}", if running { format!(" · {n} open connection(s)") } else { String::new() })).size(12.0).color(c));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(RichText::new("\u{E4A6}").color(pal::DANGER())).on_hover_text("Delete").clicked() {
                            remove = Some((f.id.clone(), f.name.clone()));
                        }
                        if ui.button("\u{E3B4}").on_hover_text("Edit").clicked() {
                            app.pages.fwd_edit = Some((f.clone(), false));
                        }
                        if running {
                            if ui.button("\u{E46C} Stop").clicked() {
                                app.shared.stop_forward(&f.id);
                            }
                        } else if ui.add(kit::primary_button("\u{E3D0} Start")).clicked() {
                            if let Err(e) = app.shared.start_forward(f.clone(), app.vault.clone(), false) {
                                app.toast(e.to_string(), false);
                            }
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    });
    if let Some((id, name)) = remove {
        app.confirm = Some(crate::confirm::Ask::new(format!("Delete the tunnel \"{name}\"?"), "It stops now and is removed from your list.", "Delete", crate::confirm::Act::DeleteTunnel(id)));
    }
    ui.ctx().request_repaint_after(Duration::from_millis(500));
}

fn open_to_network(address: &str) -> bool {
    let a = address.trim().trim_matches(['[', ']']);
    match a.parse::<std::net::IpAddr>() {
        Ok(ip) => !ip.is_loopback(),
        Err(_) => !a.is_empty() && !a.eq_ignore_ascii_case("localhost"),
    }
}

fn snippets_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Saved commands. Paste them into a terminal or run them on many servers at once.", |app, ui| {
        if ui.add(kit::primary_button("+ New snippet")).clicked() {
            app.pages.snip_edit = Some((Snippet { name: "New snippet".into(), ..Default::default() }, true));
        }
    });
    if let Some((mut s, is_new)) = app.pages.snip_edit.take() {
        let mut keep = true;
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            field(ui, "Name");
            ui.add(kit::field(&mut s.name).desired_width(f32::INFINITY));
            field(ui, "Commands (one per line)");
            ui.add(egui::TextEdit::multiline(&mut s.command).code_editor().desired_rows(4).desired_width(f32::INFINITY));
            ui.label(RichText::new("Write {{name}} or {{name:default}} where a value goes, like git checkout {{branch:main}}. Burrow asks for it before running.").size(11.5).color(pal::MUTED()));
            ui.checkbox(&mut s.stop_on_error, "Stop at the first command that fails");
            field(ui, "Description");
            ui.add(kit::field(&mut s.description).desired_width(f32::INFINITY));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Save")).clicked() {
                    match app.vault.snippets.iter_mut().find(|x| x.id == s.id) {
                        Some(x) => *x = s.clone(),
                        None => app.vault.snippets.push(s.clone()),
                    }
                    app.save();
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
                if !is_new && ui.add(egui::Button::new(RichText::new("Delete").color(pal::DANGER()))).clicked() {
                    app.confirm = Some(crate::confirm::Ask::new(format!("Delete the snippet \"{}\"?", s.name), "", "Delete", crate::confirm::Act::DeleteSnippet(s.id.clone())).code(s.command.clone()));
                }
            });
        });
        if keep {
            app.pages.snip_edit = Some((s, is_new));
        }
        ui.add_space(10.0);
    }

    let hosts: Vec<Host> = app.vault.hosts.clone();
    egui::ScrollArea::vertical().show(ui, |ui| {
        for s in app.vault.snippets.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E860}", pal::ACCENT(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 390.0).max(140.0));
                        ui.label(RichText::new(&s.name).strong().color(pal::TEXT()));
                        ui.add(egui::Label::new(RichText::new(s.command.lines().next().unwrap_or("")).monospace().size(12.0).color(pal::MUTED())).truncate());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("\u{E3B4}").on_hover_text("Edit").clicked() {
                            app.pages.snip_edit = Some((s.clone(), false));
                        }
                        ui.menu_button("\u{E3D0} Run on servers…", |ui| {
                            ui.label(RichText::new("Runs in the background and shows each server's output below").size(11.5).color(pal::MUTED()));
                            for h in &hosts {
                                let mut on = app.pages.run_hosts.contains(&h.id);
                                let row = ui.horizontal(|ui| {
                                    let r = ui.checkbox(&mut on, h.display_name());
                                    if h.production {
                                        kit::prod_badge(ui);
                                    }
                                    r
                                });
                                if row.inner.changed() {
                                    if on {
                                        app.pages.run_hosts.insert(h.id.clone());
                                    } else {
                                        app.pages.run_hosts.remove(&h.id);
                                    }
                                }
                            }
                            if ui.add_enabled(!app.pages.run_hosts.is_empty(), kit::primary_button("Run")).clicked() {
                                app.use_snippet(&s, crate::app::SnipThen::Hosts);
                                ui.close_menu();
                            }
                        });
                        if ui.button("Paste into terminal").clicked() {
                            app.use_snippet(&s, crate::app::SnipThen::Paste);
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
        let results = app.pages.run_results.lock().clone();
        if !results.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                kit::heading(ui, "Results");
                if ui.button("Clear").clicked() {
                    app.pages.run_results.lock().clear();
                }
            });
            let done: Vec<(String, String, bool)> = results.iter().filter(|r| !r.0.ends_with("(running…)")).cloned().collect();
            let running: Vec<String> = results.iter().filter(|r| r.0.ends_with("(running…)")).map(|r| r.0.trim_end_matches(" (running…)").to_string()).collect();
            if !running.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("Waiting for {}", running.join(", "))).color(pal::MUTED()));
                });
            }
            let groups = crate::fleet::group(&done);
            let head = crate::fleet::summary(&groups);
            if !head.is_empty() {
                ui.label(RichText::new(head).strong().color(if groups.len() == 1 { pal::OK() } else { pal::WARN() }));
                ui.add_space(4.0);
            }
            let common = groups.first().map(|g| g.output.clone()).unwrap_or_default();
            for (gi, g) in groups.iter().enumerate() {
                let who = if g.hosts.len() > 3 { format!("{}, {} and {} more", g.hosts[0], g.hosts[1], g.hosts.len() - 2) } else { g.hosts.join(", ") };
                let note = if g.hosts.len() > 1 { format!("  ·  {} servers, same output", g.hosts.len()) } else { String::new() };
                let title = format!("{} {who}{note}", if g.ok { "\u{E182}" } else { "\u{E4F6}" });
                egui::CollapsingHeader::new(RichText::new(title).color(if g.ok { pal::OK() } else { pal::DANGER() }))
                    .id_salt(("run-group", gi))
                    .default_open(true)
                    .show(ui, |ui| {
                        if g.hosts.len() > 3 {
                            ui.label(RichText::new(g.hosts.join(", ")).size(11.5).color(pal::MUTED()));
                        }
                        egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&g.output).monospace().size(12.0).color(pal::TEXT()));
                        });
                        if gi > 0 {
                            egui::CollapsingHeader::new(RichText::new("Difference from the most common output").size(12.0).color(pal::MUTED())).id_salt(("run-diff", gi)).show(ui, |ui| {
                                let lines = crate::undo::compact_diff(&crate::undo::line_diff(&common, &g.output), 2);
                                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for l in lines {
                                        match l {
                                            None => {
                                                ui.label(RichText::new("   ⋯").monospace().size(12.0).color(pal::MUTED()));
                                            }
                                            Some((k, t)) => {
                                                let c = match k {
                                                    '+' => pal::OK(),
                                                    '-' => pal::DANGER(),
                                                    _ => pal::MUTED(),
                                                };
                                                ui.label(RichText::new(format!("{k} {t}")).monospace().size(12.0).color(c));
                                            }
                                        }
                                    }
                                });
                            });
                        }
                    });
            }
        }
    });
}

pub fn run_on_chosen(app: &mut App, command: &str) {
    let hosts: Vec<Host> = app.vault.hosts.iter().filter(|h| app.pages.run_hosts.contains(&h.id)).cloned().collect();
    app.pages.run_hosts.clear();
    let risky = crate::danger::check(command);
    let production = hosts.iter().any(|h| h.production);
    if hosts.len() < 2 && !production && risky.is_empty() {
        run_on(app, command, hosts);
        return;
    }
    let title = if hosts.len() == 1 { "Run on 1 server?".to_string() } else { format!("Run on {} servers?", hosts.len()) };
    let text = if risky.is_empty() { "The command runs on:".to_string() } else { format!("This command can do damage: {}. It runs on:", risky.join(", ")) };
    let mut ask = crate::confirm::Ask::new(title, text, "Run", crate::confirm::Act::RunOnServers(command.to_string(), hosts.clone())).items(crate::confirm::with_prod(&hosts)).code(command);
    if risky.is_empty() && !production {
        ask = ask.calm();
    }
    app.confirm = Some(ask);
}

pub fn run_on(app: &mut App, command: &str, hosts: Vec<Host>) {
    for h in hosts {
        let vault = app.vault.clone();
        let cmd = command.to_string();
        let results = app.pages.run_results.clone();
        let ctx = app.shared.ctx.clone();
        let events = app.shared.events.clone();
        results.lock().push((format!("{} (running…)", h.display_name()), String::new(), true));
        app.shared.rt.spawn(async move {
            let r = async {
                let c = ssh::connect(&h, &vault).await?;
                let _ = events.send(AppEvent::Connected { host: h.clone(), known: c.new_known.clone(), kind: "Snippet", by_agent: false });
                ssh::exec(&c.handle, &cmd, Duration::from_secs(300), None).await
            }
            .await;
            let (out, ok) = match r {
                Ok(r) => (format!("{}{}\n[exit code {}]", r.stdout, r.stderr, r.exit_code.map(|c| c.to_string()).unwrap_or("?".into())), r.exit_code == Some(0)),
                Err(e) => (e.to_string(), false),
            };
            let mut v = results.lock();
            let key = format!("{} (running…)", h.display_name());
            if let Some(x) = v.iter_mut().find(|x| x.0 == key) {
                *x = (h.display_name(), out, ok);
            }
            ctx.request_repaint();
        });
    }
}

fn known_hosts_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Identities of servers you connected to before. If one changes, Burrow stops and warns you before sending any password.", |app, ui| {
        if ui.button("\u{E030}  Import ~/.ssh/known_hosts").on_hover_text("Trust the servers your other SSH tools already know").clicked() {
            let path = dirs::home_dir().unwrap_or_default().join(".ssh").join("known_hosts");
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let found = model::parse_known_hosts(&text);
                    let before = app.vault.known_hosts.len();
                    model::merge(&mut app.vault, model::Vault { known_hosts: found, ..Default::default() });
                    let added = app.vault.known_hosts.len() - before;
                    app.save();
                    app.toast(format!("Imported {added} server identit{}", if added == 1 { "y" } else { "ies" }), true);
                }
                Err(e) => app.toast(format!("{}: {e}", path.display()), false),
            }
        }
    });
    let mut remove = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if app.vault.known_hosts.is_empty() {
            ui.label(RichText::new("Nothing yet. Servers are added here the first time you connect.").color(pal::MUTED()));
        }
        for (i, k) in app.vault.known_hosts.iter().enumerate() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E40C}", pal::CARD_HOVER(), 30.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 100.0).max(140.0));
                        ui.label(RichText::new(format!("{}:{}", k.host, k.port)).strong().color(pal::TEXT()));
                        ui.label(RichText::new(format!("{} · {} · first seen {}", k.key_type, k.fingerprint, k.added)).size(11.5).color(pal::MUTED()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Forget").on_hover_text("Remove so the next connection trusts the new identity").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
    if let Some(k) = remove.and_then(|i: usize| app.vault.known_hosts.get(i)) {
        let act = crate::confirm::Act::ForgetKnown { host: k.host.clone(), port: k.port, retry: None };
        app.confirm = Some(crate::confirm::Ask::new(format!("Forget {}:{}?", k.host, k.port), "The next connection trusts whatever identity the server shows. Do this only if you reinstalled it.", "Forget", act));
    }
}

fn logs_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Every connection, newest first. Click one to connect again.", |app, ui| {
        if ui.add_enabled(!app.vault.history.is_empty(), egui::Button::new("Clear")).clicked() {
            app.confirm = Some(crate::confirm::Ask::new("Clear the connection history?", "The list is emptied on this computer. Servers stay as they are.", "Clear", crate::confirm::Act::ClearHistory));
        }
    });
    let mut connect = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if app.vault.history.is_empty() {
            ui.label(RichText::new("No connections yet.").color(pal::MUTED()));
        }
        for e in &app.vault.history {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 6.0, pal::CARD());
            }
            let color = app.vault.host_by_id(&e.host_id).map(kit::host_color).unwrap_or(pal::CARD_HOVER());
            let icon = egui::Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::splat(24.0));
            ui.painter().rect_filled(icon, 6.0, color);
            ui.painter().text(rect.left_center() + Vec2::new(44.0, -7.0), egui::Align2::LEFT_CENTER, &e.label, egui::FontId::proportional(14.0), pal::TEXT());
            let who = if e.by_agent { " · by an agent" } else { "" };
            ui.painter().text(rect.left_center() + Vec2::new(44.0, 9.0), egui::Align2::LEFT_CENTER, format!("{} · {}{who}", e.kind, e.target), egui::FontId::proportional(11.5), pal::MUTED());
            ui.painter().text(rect.right_center() - Vec2::new(12.0, 0.0), egui::Align2::RIGHT_CENTER, &e.at, egui::FontId::proportional(12.0), pal::MUTED());
            if resp.clicked() {
                connect = app.vault.host_by_id(&e.host_id).cloned();
            }
        }
    });
    if let Some(h) = connect {
        app.connect(&h);
    }
}

fn copy_box(ui: &mut egui::Ui, app_toast: &mut Vec<String>, text: &str) {
    egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(pal::TEXT())).wrap());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(text.to_string());
                    app_toast.push("Copied".into());
                }
            });
        });
    });
}

fn agents_page(app: &mut App, ui: &mut egui::Ui) {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "burrow.exe".into());
    let mut toasts = vec![];
    head(app, ui, "What AI assistants (Claude, Cursor, any MCP client) may do through Burrow.", |_, _| {});
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Connect your assistant");
            ui.label(RichText::new("One click adds Burrow to the app's MCP settings. Your other settings are kept, and a .bak copy is saved first.").size(12.5).color(pal::MUTED()));
            ui.add_space(6.0);
            mcp_clients_ui(app, ui, &exe);
            ui.add_space(6.0);
            egui::CollapsingHeader::new(RichText::new("Other apps: manual setup").color(pal::MUTED())).id_salt("mcp-manual").show(ui, |ui| {
                ui.label(RichText::new("Command line (Claude Code)").size(12.5).color(pal::MUTED()));
                copy_box(ui, &mut toasts, &format!("claude mcp add burrow -s user -- \"{exe}\" --mcp"));
                ui.add_space(6.0);
                ui.label(RichText::new("MCP settings JSON (most apps)").size(12.5).color(pal::MUTED()));
                let json = serde_json::json!({"mcpServers": {"burrow": {"command": exe, "args": ["--mcp"]}}});
                copy_box(ui, &mut toasts, &serde_json::to_string_pretty(&json).unwrap_or_default());
            });
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Permissions");
            let a = &mut app.vault.settings.agent;
            let mut changed = false;
            changed |= ui.checkbox(&mut a.enabled, "Allow AI agents at all").changed();
            ui.add_enabled_ui(a.enabled, |ui| {
                ui.label(RichText::new("Ask me first").strong().color(pal::TEXT()));
                for level in [model::ConfirmLevel::Changes, model::ConfirmLevel::Risky, model::ConfirmLevel::Off] {
                    if ui.radio_value(&mut a.confirm, level, level.label()).changed() {
                        a.confirm_chosen = true;
                        changed = true;
                    }
                }
                if a.confirm == model::ConfirmLevel::Off {
                    let text = "Agents can delete files, stop services and change servers without asking you. One misread instruction, or a trap hidden in a file they read, is enough.";
                    egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.14)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{}  {text}", egui_phosphor::regular::WARNING)).size(12.5).color(pal::DANGER())).wrap());
                    });
                } else {
                    ui.label(RichText::new("Burrow shows the action and waits up to 3 minutes for Allow or Deny. With the window closed the answer is no.").size(12.0).color(pal::MUTED()));
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Agents may").strong().color(pal::TEXT()));
                changed |= ui.checkbox(&mut a.allow_exec, "Run commands on servers").changed();
                changed |= ui.checkbox(&mut a.allow_file_write, "Change files (upload, write, delete, rename, zip)").changed();
                changed |= ui.checkbox(&mut a.allow_vault_edit, "Add or change servers, snippets, keys and tunnels").changed();
                changed |= ui.checkbox(&mut a.allow_app_control, "Open and type into terminals in this window").changed();
                changed |= ui.checkbox(&mut a.allow_deploy, "Deploy and manage apps on servers").changed();
                changed |= ui.checkbox(&mut a.allow_secrets, "See and set passwords and private keys (not recommended)").changed();
            });
            if changed {
                app.dirty = true;
            }
        });
        ui.add_space(10.0);
        agent_folders_card(app, ui);
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Servers");
            ui.label(RichText::new("Read only lets agents list and read files and terminals, but not change anything or run commands.").size(12.0).color(pal::MUTED()));
            ui.add_space(4.0);
            egui::Grid::new("agent-hosts").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                let levels = ["Blocked", "Read only", "Full access"];
                for h in app.vault.hosts.iter_mut() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(h.display_name()).color(pal::TEXT()));
                        if h.production {
                            kit::prod_badge(ui);
                        }
                    });
                    let current = if !h.agent_access { 0 } else if h.agent_read_only { 1 } else { 2 };
                    let mut pick = current;
                    egui::ComboBox::from_id_salt(("agent-level", &h.id)).width(150.0).selected_text(levels[pick]).show_ui(ui, |ui| {
                        for (i, label) in levels.iter().enumerate() {
                            ui.selectable_value(&mut pick, i, *label);
                        }
                    });
                    if pick != current {
                        h.agent_access = pick > 0;
                        h.agent_read_only = pick == 1;
                        app.dirty = true;
                    }
                    ui.end_row();
                }
            });
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::heading(ui, "Agent activity");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!app.pages.agent_log.is_empty(), egui::Button::new("Clear")).clicked() {
                        app.confirm = Some(crate::confirm::Ask::new("Clear the agent activity log?", "You can no longer check what agents did. Undo on the Changes page keeps working.", "Clear", crate::confirm::Act::ClearAgentLog));
                    }
                });
            });
            ui.label(RichText::new("Kept on this computer as plain text. Passwords and tokens are hidden before anything is written.").size(12.0).color(pal::MUTED()));
            let stale = app.pages.agent_log_at.map(|t| t.elapsed() > Duration::from_secs(2)).unwrap_or(true);
            if stale {
                app.pages.agent_log = model::read_agent_log(200);
                app.pages.agent_log_at = Some(Instant::now());
            }
            if app.pages.agent_log.is_empty() {
                ui.label(RichText::new("No agent activity yet.").color(pal::MUTED()));
            }
            egui::ScrollArea::vertical().id_salt("agent-log").max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                for e in &app.pages.agent_log {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if e.ok { "\u{E182}" } else { "\u{E4F6}" }).color(if e.ok { pal::OK() } else { pal::DANGER() }));
                        ui.label(RichText::new(&e.at).size(11.5).color(pal::MUTED()));
                        ui.label(RichText::new(&e.tool).monospace().size(12.0).color(pal::ACCENT()));
                        ui.add(egui::Label::new(RichText::new(&e.summary).size(12.0).color(pal::TEXT())).truncate());
                    });
                }
            });
            ui.ctx().request_repaint_after(Duration::from_secs(2));
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let tools = crate::mcp::tool_list();
            egui::CollapsingHeader::new(RichText::new(format!("All {} tools agents can call", tools.len())).color(pal::TEXT())).id_salt("mcp-tools").show(ui, |ui| {
                ui.label(RichText::new("Tools named app_... need this window open: with them agents open terminal tabs you can watch, type into them and start tunnels.").size(12.0).color(pal::MUTED()));
                egui::Grid::new("tools").num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
                    for (name, desc) in tools {
                        ui.label(RichText::new(name).monospace().size(12.0).color(pal::ACCENT()));
                        ui.label(RichText::new(desc.split(". ").next().unwrap_or("")).size(12.0).color(pal::TEXT()));
                        ui.end_row();
                    }
                });
            });
        });
    });
    for t in toasts {
        app.toast(t, true);
    }
}

fn agent_folders_card(app: &mut App, ui: &mut egui::Ui) {
    let mut remove = None;
    let mut add = false;
    let own = app.vault.settings.agent.folders.clone();
    let other: Vec<String> = model::agent_folders(&app.vault).iter().map(|p| p.to_string_lossy().to_string()).filter(|p| !own.contains(p)).collect();
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            kit::heading(ui, "Folders on this computer");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = ui.button(format!("{}  Add folder", egui_phosphor::regular::FOLDER_PLUS)).clicked();
            });
        });
        ui.label(RichText::new("Agents can upload from and download to these folders without asking. Grey ones are always allowed: downloads, temporary files, your apps and agent chats. For any other place Burrow asks you first. Places with keys, passwords and startup programs are always off limits.").size(12.0).color(pal::MUTED()));
        ui.add_space(4.0);
        for f in &own {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Remove").clicked() {
                        remove = Some(f.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(f).monospace().size(12.5).color(pal::TEXT())).truncate());
                    });
                });
            });
        }
        for f in &other {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(f).monospace().size(12.5).color(pal::MUTED())).truncate()).on_hover_text("Always allowed: your downloads and temporary files, and the folders of your apps and agent chats");
            });
        }
        if own.is_empty() && other.is_empty() {
            ui.label(RichText::new("None yet, so Burrow asks every time.").color(pal::MUTED()));
        }
    });
    if add {
        if let Some(p) = rfd::FileDialog::new().pick_folder() {
            let p = p.to_string_lossy().to_string();
            if !own.contains(&p) {
                app.vault.settings.agent.folders.push(p);
                app.save();
            }
        }
    }
    if let Some(f) = remove {
        app.vault.settings.agent.folders.retain(|x| *x != f);
        app.save();
    }
}

const SETTINGS: [(&str, &str); 6] = [
    (egui_phosphor::regular::PALETTE, "Appearance"),
    (egui_phosphor::regular::TERMINAL_WINDOW, "Terminal"),
    (egui_phosphor::regular::SHIELD, "Files and safety"),
    (egui_phosphor::regular::SPARKLE, "AI helper"),
    (egui_phosphor::regular::ARROWS_CLOCKWISE, "Sync and export"),
    (egui_phosphor::regular::DATABASE, "Updates and data"),
];

fn settings_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "", |app, ui| {
        if app.pages.settings_saved_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            ui.label(RichText::new(format!("{}  Saved", egui_phosphor::regular::CHECK)).size(12.5).color(pal::OK()));
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        } else {
            ui.label(RichText::new("Changes are saved automatically").size(12.5).color(pal::MUTED()));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (icon, name)) in SETTINGS.iter().enumerate() {
            ui.selectable_value(&mut app.pages.settings_tab, i as u8, format!("{icon}  {name}"));
        }
    });
    ui.add_space(8.0);
    let mut changed = false;
    egui::ScrollArea::vertical().id_salt(("settings", app.pages.settings_tab)).auto_shrink([false, false]).show(ui, |ui| {
        match app.pages.settings_tab {
            0 => {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Appearance");
                ui.add_space(6.0);
                let s = &mut app.vault.settings;
                ui.label(RichText::new("Theme").size(12.5).color(pal::MUTED()));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    for (i, (name, p)) in kit::APP_THEMES.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(150.0, 86.0), Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let accent = Color32::from_rgb(s.accent[0], s.accent[1], s.accent[2]);
                        ui.painter().rect_filled(r, 10.0, p.bg);
                        let side = egui::Rect::from_min_size(r.min, Vec2::new(38.0, r.height()));
                        ui.painter().rect_filled(side, egui::CornerRadius { nw: 10, sw: 10, ne: 0, se: 0 }, p.sidebar);
                        for k in 0..3 {
                            let y = r.top() + 14.0 + k as f32 * 12.0;
                            ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(r.left() + 9.0, y), Vec2::new(20.0, 5.0)), 2.0, if k == 0 { accent } else { p.muted.gamma_multiply(0.6) });
                        }
                        let card = egui::Rect::from_min_size(egui::pos2(r.left() + 48.0, r.top() + 12.0), Vec2::new(r.width() - 60.0, 34.0));
                        ui.painter().rect_filled(card, 6.0, p.card);
                        ui.painter().rect_filled(egui::Rect::from_min_size(card.min + Vec2::new(8.0, 8.0), Vec2::new(46.0, 5.0)), 2.0, p.text.gamma_multiply(0.8));
                        ui.painter().rect_filled(egui::Rect::from_min_size(card.min + Vec2::new(8.0, 20.0), Vec2::new(30.0, 5.0)), 2.0, p.muted.gamma_multiply(0.7));
                        ui.painter().text(egui::pos2(r.left() + 48.0, r.bottom() - 16.0), egui::Align2::LEFT_CENTER, *name, egui::FontId::proportional(12.5), p.text);
                        let sel = s.app_theme == i;
                        let stroke = if sel { (2.0, accent) } else if resp.hovered() { (1.0, pal::MUTED()) } else { (1.0, pal::LINE()) };
                        ui.painter().rect_stroke(r, 10.0, stroke, egui::StrokeKind::Outside);
                        if resp.clicked() && !sel {
                            s.app_theme = i;
                            changed = true;
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(RichText::new("Accent color").size(12.5).color(pal::MUTED()));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for (name, c) in kit::ACCENTS {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                        let col = Color32::from_rgb(c[0], c[1], c[2]);
                        ui.painter().circle_filled(r.center(), 11.0, col);
                        if s.accent == c {
                            ui.painter().circle_stroke(r.center(), 13.5, (2.0, pal::TEXT()));
                        } else if resp.hovered() {
                            ui.painter().circle_stroke(r.center(), 13.5, (1.0, pal::MUTED()));
                        }
                        if resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            s.accent = c;
                            changed = true;
                        }
                    }
                    ui.add_space(6.0);
                    let mut custom = s.accent;
                    if ui.color_edit_button_srgb(&mut custom).on_hover_text("Pick any color").changed() {
                        s.accent = custom;
                        changed = true;
                    }
                });
                ui.add_space(10.0);
                egui::Grid::new("look-grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                    ui.label("Interface size");
                    ui.horizontal(|ui| {
                        let mut pct = (s.ui_scale * 100.0).round();
                        let r = kit::slider_row(ui, &mut pct, 80.0..=140.0, 5.0, |v| format!("{v:.0}%"));
                        if (r.drag_stopped() || (r.changed() && !r.dragged())) && (pct / 100.0 - s.ui_scale).abs() > 0.001 {
                            s.ui_scale = pct / 100.0;
                            changed = true;
                        }
                        if (s.ui_scale - 1.0).abs() > 0.001 && ui.button("Reset").clicked() {
                            s.ui_scale = 1.0;
                            changed = true;
                        }
                    });
                    ui.end_row();
                });
            });
            }
            1 => {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Terminal");
                ui.add_space(6.0);
                let s = &mut app.vault.settings;
                ui.label(RichText::new("Color theme").size(12.5).color(pal::MUTED()));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    for (i, t) in app.themes.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(118.0, 46.0), Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(r, 8.0, t.bg);
                        for k in 0..6 {
                            ui.painter().circle_filled(r.left_top() + Vec2::new(14.0 + k as f32 * 14.0, 32.0), 4.5, t.palette[k + 1]);
                        }
                        ui.painter().text(r.left_top() + Vec2::new(10.0, 13.0), egui::Align2::LEFT_CENTER, t.name, egui::FontId::proportional(11.5), t.fg);
                        let stroke = if s.term_theme == i { (2.0, pal::ACCENT()) } else if resp.hovered() { (1.0, pal::MUTED()) } else { (1.0, pal::LINE()) };
                        ui.painter().rect_stroke(r, 8.0, stroke, egui::StrokeKind::Outside);
                        if resp.clicked() {
                            s.term_theme = i;
                            changed = true;
                        }
                    }
                });
                ui.add_space(10.0);
                egui::Grid::new("term-grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                    ui.label("Font size");
                    changed |= kit::slider_row(ui, &mut s.font_size, 9.0..=26.0, 1.0, |v| format!("{v:.0} px")).changed();
                    ui.end_row();
                    ui.label("Line spacing");
                    changed |= kit::slider_row(ui, &mut s.line_height, 1.0..=1.6, 0.05, |v| format!("{v:.2}")).changed();
                    ui.end_row();
                    ui.label("Cursor");
                    ui.horizontal(|ui| {
                        for c in [model::CursorStyle::Block, model::CursorStyle::Bar, model::CursorStyle::Underline] {
                            changed |= ui.selectable_value(&mut s.cursor_style, c, c.label()).changed();
                        }
                        ui.add_space(8.0);
                        changed |= ui.checkbox(&mut s.cursor_blink, "Blink").changed();
                    });
                    ui.end_row();
                    ui.label("Scrollback");
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::DragValue::new(&mut s.scrollback).range(500..=100000).speed(100)).changed();
                        ui.label(RichText::new("lines").color(pal::MUTED()));
                    });
                    ui.end_row();
                    ui.label("Selection");
                    changed |= ui.checkbox(&mut s.copy_on_select, "Copy text as soon as it is selected").changed();
                    ui.end_row();
                    ui.label("Persistence");
                    ui.vertical(|ui| {
                        changed |= ui.checkbox(&mut s.persistent_terminals, "Keep terminals running on the server (tmux)").changed();
                        ui.label(RichText::new("Your work survives dropped connections, sleep and closing Burrow. Reattach from the server's menu > Persistent terminals. Without this you can still open one from that menu.").size(11.5).color(pal::MUTED()));
                    });
                    ui.end_row();
                    ui.label("History");
                    ui.vertical(|ui| {
                        changed |= ui.checkbox(&mut s.remember_commands, "Remember the commands I run on each server").changed();
                        ui.label(RichText::new("Kept on this computer only, encrypted, with passwords and tokens hidden. Find them in the terminal side panel and in Ctrl+K.").size(11.5).color(pal::MUTED()));
                    });
                    ui.end_row();
                    ui.label("Ports");
                    ui.vertical(|ui| {
                        changed |= ui.checkbox(&mut s.offer_forwards, "Offer to open ports a server starts listening on").changed();
                        ui.label(RichText::new("When a command prints something like \"Listening on port 3000\", Burrow offers to open it in your browser through SSH. Ctrl+click any link in a terminal to open it.").size(11.5).color(pal::MUTED()));
                    });
                    ui.end_row();
                });
                ui.add_space(10.0);
                let theme = &app.themes[s.term_theme.min(app.themes.len() - 1)];
                crate::term::preview(ui, theme, s.font_size);
            });
            ui.add_space(10.0);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Keyboard shortcuts");
                ui.add_space(4.0);
                if !cfg!(target_os = "macos") {
                    changed |= ui.checkbox(&mut app.vault.settings.search_key_in_terminal, "Ctrl+K opens the search in terminals too").changed();
                    ui.label(RichText::new("Off by default: in a shell Ctrl+K deletes to the end of the line.").size(11.5).color(pal::MUTED()));
                    ui.add_space(4.0);
                }
                let m = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
                egui::Grid::new("shortcut-list").num_columns(2).spacing([24.0, 5.0]).show(ui, |ui| {
                    for (key, what) in [
                        (format!("{m}+Shift+K"), "Search everything"),
                        (format!("{m}+Shift+W"), "Close the tab"),
                        ("Ctrl+Tab, Ctrl+Shift+Tab".into(), "Next or previous tab"),
                        (format!("{m}+Shift+D"), "Split the terminal"),
                        ("Ctrl+Shift+Space".into(), "AI helper in a terminal"),
                        ("Arrows, Enter, Backspace".into(), "Move around in Files"),
                        ("F2, F5, Delete".into(), "Rename, refresh, delete in Files"),
                    ] {
                        ui.label(RichText::new(key).monospace().size(12.5).color(pal::ACCENT()));
                        ui.label(RichText::new(what).size(12.5).color(pal::TEXT()));
                        ui.end_row();
                    }
                });
            });
            }
            2 => {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Safety");
                ui.add_space(4.0);
                let s = &mut app.vault.settings;
                ui.label(RichText::new("Ask before risky commands").color(pal::TEXT()));
                ui.label(RichText::new("Holds Enter on commands like rm -rf, DROP TABLE, shutdown or chmod -R 777 and asks you first. Mark production servers in each server's settings.").size(12.0).color(pal::MUTED()));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    for level in [model::WarnLevel::Off, model::WarnLevel::Production, model::WarnLevel::All] {
                        changed |= ui.selectable_value(&mut s.warn_commands, level, level.label()).changed();
                    }
                });
                ui.add_space(8.0);
                changed |= ui.checkbox(&mut s.confirm_paste, "Ask before pasting several lines (they would run as commands)").changed();
                changed |= ui.checkbox(&mut s.confirm_close, "Ask before closing a connected terminal or the whole window").changed();
            });
            ui.add_space(10.0);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Files");
                ui.add_space(4.0);
                if app.pages.editors.is_none() {
                    app.pages.editors = Some(crate::remote_edit::installed());
                }
                let found = app.pages.editors.clone().unwrap_or_default();
                let s = &mut app.vault.settings;
                let current = s.external_editor.trim().to_string();
                let known = current.is_empty() || found.iter().any(|e| e.command == current);
                if !known {
                    app.pages.custom_editor = true;
                }
                let mut rescan = false;
                egui::Grid::new("files-grid").num_columns(2).spacing([18.0, 8.0]).show(ui, |ui| {
                    ui.label("Editor");
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let shown = if app.pages.custom_editor { "Other command…".to_string() } else { crate::remote_edit::editor_name(&current) };
                            egui::ComboBox::from_id_salt("editor-pick").width(260.0).selected_text(format!("{}  {shown}", egui_phosphor::regular::CODE)).show_ui(ui, |ui| {
                                if found.is_empty() {
                                    ui.label(RichText::new("No editors found on this computer").size(12.0).color(pal::MUTED()));
                                }
                                for e in &found {
                                    let selected = !app.pages.custom_editor && (e.command == current || (current.is_empty() && e.command == "code"));
                                    let label = if e.command == "code" { format!("{}   (default)", e.name) } else { e.name.to_string() };
                                    let r = ui.selectable_label(selected, label);
                                    let r = if e.command.contains(['/', '\\']) { r.on_hover_text(format!("Found at {}", e.command.trim_matches('\''))) } else { r.on_hover_text(format!("Runs: {}", e.command)) };
                                    if r.clicked() {
                                        s.external_editor = if e.command == "code" { String::new() } else { e.command.clone() };
                                        app.pages.custom_editor = false;
                                        changed = true;
                                    }
                                }
                                ui.separator();
                                if ui.selectable_label(app.pages.custom_editor, "Other command…").clicked() {
                                    app.pages.custom_editor = true;
                                }
                            });
                            if kit::ghost(ui, egui::Button::new(RichText::new(egui_phosphor::regular::ARROW_CLOCKWISE).size(14.0)).frame(false)).on_hover_text("Look for installed editors again").clicked() {
                                rescan = true;
                            }
                        });
                        if app.pages.custom_editor {
                            changed |= ui.add(kit::field(&mut s.external_editor).hint_text("e.g. nvim-qt or \"C:\\Tools\\editor.exe\" --wait").desired_width(300.0)).changed();
                        }
                        ui.label(RichText::new(format!("Open in {} on a server file opens a copy and uploads every save back to the server.", crate::remote_edit::editor_name(&s.external_editor))).size(11.5).color(pal::MUTED()));
                    });
                    ui.end_row();
                });
                if rescan {
                    app.pages.editors = None;
                }
            });
            }
            3 => {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "AI helper in the terminal");
                ui.label(RichText::new("Explains errors and writes commands from a description (Ctrl+Shift+Space, or right-click > Explain). It uses Claude Code or Codex installed on this computer, with no tools: it can only answer, never run anything. Text that looks like passwords or keys is hidden before it is sent.").size(12.0).color(pal::MUTED()));
                ui.add_space(4.0);
                let kind = app.vault.settings.ai.kind;
                let problem = match app.pages.ai_check {
                    Some((k, at, p)) if k == kind && at.elapsed() < Duration::from_secs(10) => p,
                    _ => {
                        let p = crate::ai::check_kind(kind);
                        app.pages.ai_check = Some((kind, Instant::now(), p));
                        p
                    }
                };
                let ai = &mut app.vault.settings.ai;
                let mut changed = ui.checkbox(&mut ai.enabled, "Show the AI helper").changed();
                ui.add_enabled_ui(ai.enabled, |ui| {
                    egui::Grid::new("ai-settings").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        ui.label("Use");
                        egui::ComboBox::from_id_salt("ai-kind").width(200.0).selected_text(ai.kind.label()).show_ui(ui, |ui| {
                            for k in crate::ai::KINDS {
                                changed |= ui.selectable_value(&mut ai.kind, k, k.label()).changed();
                            }
                        });
                        ui.end_row();
                        ui.label("Model");
                        changed |= ui.add(kit::field(&mut ai.model).hint_text("Default (e.g. sonnet, haiku, gpt-5)").desired_width(200.0)).changed();
                        ui.end_row();
                    });
                    if !crate::local::valid_model(&ai.model) {
                        ui.label(RichText::new("The model name can only use letters, digits and - . _ : / @").size(12.0).color(pal::WARN()));
                    }
                    if let Some(problem) = problem {
                        ui.label(RichText::new(problem).size(12.0).color(pal::WARN()));
                    }
                });
                if changed {
                    app.dirty = true;
                    app.pages.settings_saved_at = Some(Instant::now());
                }
            });
            }
            4 => {
            crate::lan_sync_page::card(app, ui);
            ui.add_space(10.0);
            crate::bundle_page::card(app, ui);
            }
            _ => {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Updates");
                ui.label(RichText::new(format!("You have Burrow {}.", env!("CARGO_PKG_VERSION"))).size(12.5).color(pal::MUTED()));
                if ui.checkbox(&mut app.vault.settings.check_updates, "Check for updates when Burrow starts").changed() {
                    app.dirty = true;
                }
                ui.horizontal(|ui| {
                    use crate::update::State;
                    let st = app.updater.get();
                    if ui.add_enabled(!matches!(st, State::Checking | State::Downloading { .. } | State::Installing), egui::Button::new("Check now")).clicked() {
                        app.updater.check(ui.ctx());
                    }
                    if ui.button("What's new").on_hover_text("Release notes of this version").clicked() {
                        app.notes.show_current(ui.ctx());
                    }
                    match st {
                        State::Checking => {
                            ui.spinner();
                        }
                        State::UpToDate => {
                            ui.label(RichText::new("\u{E182}  You're up to date").color(pal::OK()));
                        }
                        State::Available { version, .. } => {
                            if ui.add(kit::primary_button(&format!("Install {version}"))).clicked() {
                                app.updater.install(ui.ctx());
                            }
                        }
                        State::Downloading { percent, .. } => {
                            ui.label(RichText::new(format!("Downloading {percent}%")).color(pal::ACCENT()));
                        }
                        State::Installing => {
                            ui.label(RichText::new("Installing, Burrow will restart").color(pal::ACCENT()));
                        }
                        State::Error(e) => {
                            ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
                        }
                        State::Idle => {}
                    }
                });
            });
            ui.add_space(10.0);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Data");
                ui.label(RichText::new(format!("Your vault is stored at {}", model::vault_path().display())).size(12.0).color(pal::MUTED()));
                if cfg!(windows) {
                    ui.label(RichText::new("Windows encrypts passwords and keys in this file for your account. Another account can't read them, but any program you run can.").size(12.0).color(pal::MUTED()));
                } else if crate::vault_key::has_master_password() {
                    ui.label(RichText::new("This file is encrypted with your master password. Without it nobody can open your servers, passwords and keys. While Burrow is open, any program you run can read them.").size(12.0).color(pal::MUTED()));
                    if ui.button("Change master password").clicked() {
                        app.pages.master.start();
                    }
                } else {
                    ui.label(RichText::new(format!("This file is encrypted. The key is kept in {}, so another account or a copy of your disk can't read it, but programs you run may. The key stays on this computer: to move your data, use a .burrow export.", crate::vault_key::STORE_NAME)).size(12.0).color(pal::MUTED()));
                }
                if ui.button("Open data folder").clicked() {
                    crate::files::open_with_system(&model::data_dir().to_string_lossy());
                }
            });
            }
        }
    });
    if changed {
        app.dirty = true;
        app.pages.settings_saved_at = Some(Instant::now());
    }
}

fn history_tab(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    let w = ui.available_width();
    if !app.vault.settings.remember_commands {
        ui.label(RichText::new("Burrow does not remember the commands you run. Turn it on in Settings > Terminal.").size(12.5).color(pal::MUTED()));
        return;
    }
    ui.add(kit::field(&mut app.pages.side_hist_filter).hint_text("\u{E30C} Search commands").desired_width(w));
    ui.add_space(6.0);
    ui.label(RichText::new("Click to paste, \u{E3D0} to run, right-click for more").size(11.5).color(pal::MUTED()));
    let list: Vec<(String, u32, String)> = app.commands.find(Some(&s.host.id), &app.pages.side_hist_filter).into_iter().take(400).map(|e| (e.command.clone(), e.count, e.at.clone())).collect();
    let (mut forget, mut keep, mut forget_all) = (None, None, false);
    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
        if list.is_empty() {
            ui.label(RichText::new("Commands you run on this server show up here. They stay on this computer, encrypted, with passwords and tokens hidden.").size(12.0).color(pal::MUTED()));
        }
        for (cmd, count, at) in &list {
            let (row, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
            let run_rect = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), Vec2::splat(26.0));
            let run = ui.interact(run_rect, resp.id.with("run"), Sense::click());
            ui.painter().rect_filled(row, 7.0, if resp.hovered() || run.hovered() { pal::CARD_HOVER() } else { pal::CARD() });
            let clip = egui::Rect::from_min_max(row.min, egui::pos2(run_rect.left() - 4.0, row.bottom()));
            let p = ui.painter().with_clip_rect(clip);
            p.text(row.left_center() + Vec2::new(10.0, -8.0), egui::Align2::LEFT_CENTER, cmd, egui::FontId::monospace(12.0), pal::TEXT());
            let when = at.get(..16).unwrap_or(at);
            let sub = if *count > 1 { format!("{when} · {count} times") } else { when.to_string() };
            p.text(row.left_center() + Vec2::new(10.0, 10.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(11.0), pal::MUTED());
            if run.hovered() {
                ui.painter().rect_filled(run_rect, 6.0, pal::ACCENT());
            }
            ui.painter().text(run_rect.center(), egui::Align2::CENTER_CENTER, "\u{E3D0}", egui::FontId::proportional(12.0), pal::TEXT());
            if run.on_hover_text("Run now").clicked() {
                app.send_to_terminal(cmd, true);
            } else {
                let resp = resp.on_hover_text(cmd);
                if resp.clicked() {
                    app.send_to_terminal(cmd, false);
                }
                resp.context_menu(|ui| {
                    if ui.button("\u{E860}  Save as snippet").clicked() {
                        keep = Some(cmd.clone());
                        ui.close_menu();
                    }
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(cmd.clone());
                        ui.close_menu();
                    }
                    if ui.button("Forget this command").clicked() {
                        forget = Some(cmd.clone());
                        ui.close_menu();
                    }
                });
            }
            ui.add_space(2.0);
        }
        if !list.is_empty() {
            ui.add_space(6.0);
            if ui.button("Forget all commands for this server").clicked() {
                forget_all = true;
            }
        }
    });
    if let Some(c) = forget {
        app.commands.forget(Some(&s.host.id), Some(&c));
    }
    if forget_all {
        app.confirm = Some(crate::confirm::Ask::new(format!("Forget all commands for {}?", s.host.display_name()), "The saved command history of this server is deleted from this computer.", "Forget all", crate::confirm::Act::ForgetCommands(s.host.id.clone())));
    }
    if let Some(c) = keep {
        let name: String = c.chars().take(40).collect();
        app.pages.snip_edit = Some((Snippet { name, command: c, ..Default::default() }, true));
        app.active = 0;
        app.page = Page::Snippets;
    }
}

pub fn terminal_side(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    if s.local.is_some() {
        crate::agent_page::agent_side(app, ui, s);
        return;
    }
    ui.horizontal(|ui| {
        let mut tabs: Vec<(u8, &str, &str)> = vec![
            (0, "\u{E860}", "Snippets"),
            (6, egui_phosphor::regular::CLOCK_COUNTER_CLOCKWISE, "History: commands you ran on this server"),
            (1, "\u{E2CE}", "Session"),
            (5, egui_phosphor::regular::STACK, "Running: pm2, Docker and failed services on this server"),
            (2, "\u{E6C8}", "Look"),
            (3, egui_phosphor::regular::ROBOT, "Agent: Claude Code or Codex that sees this terminal"),
        ];
        if app.vault.settings.ai.enabled {
            tabs.push((4, egui_phosphor::regular::SPARKLE, "AI helper: explain errors, write commands (Ctrl+Shift+Space)"));
        }
        let running = crate::services_page::has_running(app, &s.host.id);
        ui.spacing_mut().item_spacing.x = 4.0;
        let each = ((ui.available_width() - 4.0 * (tabs.len() as f32 - 1.0)) / tabs.len() as f32).clamp(26.0, 38.0);
        for (id, icon, tip) in tabs {
            let sel = app.side_tab == id;
            let r = kit::icon_toggle(ui, icon, sel, Vec2::new(each, 30.0)).on_hover_text(tip);
            if id == 5 && running && !sel {
                ui.painter().circle_filled(r.rect.right_top() + Vec2::new(-6.0, 6.0), 3.5, pal::OK());
            }
            if r.clicked() {
                app.side_tab = id;
            }
        }
    });
    ui.add_space(10.0);
    if app.side_tab == 3 {
        crate::agent_page::side_agent_tab(app, ui, s);
        return;
    }
    if app.side_tab == 5 {
        crate::services_page::running_tab(app, ui, s);
        return;
    }
    if app.side_tab == 6 {
        history_tab(app, ui, s);
        return;
    }
    if app.side_tab == 4 && app.vault.settings.ai.enabled {
        crate::ai::panel(app, ui, s);
        return;
    }
    match app.side_tab {
        0 => {
            let w = ui.available_width();
            ui.add(kit::field(&mut app.pages.side_snip_filter).hint_text("\u{E30C} Search snippets").desired_width(w));
            ui.add_space(6.0);
            ui.label(RichText::new("Click to paste, \u{E3D0} to run").size(11.5).color(pal::MUTED()));
            let f = app.pages.side_snip_filter.to_lowercase();
            let list: Vec<Snippet> = app.vault.snippets.iter().filter(|x| f.is_empty() || x.name.to_lowercase().contains(&f)).cloned().collect();
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                for sn in list {
                    let (row, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::click());
                    let run_rect = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), Vec2::splat(26.0));
                    let run = ui.interact(run_rect, resp.id.with("run"), Sense::click());
                    let fill = if resp.hovered() || run.hovered() { pal::CARD_HOVER() } else { pal::CARD() };
                    ui.painter().rect_filled(row, 7.0, fill);
                    let clip = egui::Rect::from_min_max(row.min, egui::pos2(run_rect.left() - 4.0, row.bottom()));
                    let p = ui.painter().with_clip_rect(clip);
                    p.text(row.left_center() + Vec2::new(10.0, -8.0), egui::Align2::LEFT_CENTER, &sn.name, egui::FontId::proportional(13.5), pal::TEXT());
                    let first = sn.command.lines().next().unwrap_or("");
                    p.text(row.left_center() + Vec2::new(10.0, 9.0), egui::Align2::LEFT_CENTER, first, egui::FontId::monospace(11.0), pal::MUTED());
                    if run.hovered() {
                        ui.painter().rect_filled(run_rect, 6.0, pal::ACCENT());
                    }
                    ui.painter().text(run_rect.center(), egui::Align2::CENTER_CENTER, "\u{E3D0}", egui::FontId::proportional(12.0), pal::TEXT());
                    if run.on_hover_text("Run now").clicked() {
                        app.use_snippet(&sn, crate::app::SnipThen::Run);
                    } else if resp.on_hover_text(&sn.command).clicked() {
                        app.use_snippet(&sn, crate::app::SnipThen::Paste);
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(6.0);
                if ui.button("+ Manage snippets").clicked() {
                    app.active = 0;
                    app.page = Page::Snippets;
                }
            });
        }
        1 => {
            ui.label(RichText::new(s.host.display_name()).strong().size(15.0).color(pal::TEXT()));
            ui.label(RichText::new(s.host.target()).color(pal::MUTED()));
            ui.label(RichText::new(format!("Opened {}", s.started)).size(12.0).color(pal::MUTED()));
            if s.by_agent {
                ui.label(RichText::new("\u{EB5A} Opened by an AI agent").color(pal::WARN()));
            }
            if s.tmux.is_some() {
                ui.add_space(4.0);
                ui.label(RichText::new("\u{221E}  Persistent terminal").strong().color(pal::ACCENT()));
                ui.label(RichText::new("It keeps running on the server in tmux. Closing this tab or losing the connection leaves it running; type exit to end it.").size(12.0).color(pal::MUTED()));
                if ui.button("\u{221E}  All persistent terminals here").clicked() {
                    let h = s.host.clone();
                    app.show_kept(&h);
                }
            }
            ui.add_space(10.0);
            if ui.button("\u{E24A}  Browse files on this server").clicked() {
                let h = s.host.clone();
                app.open_sftp(Some(&h));
            }
            if ui.button("\u{E036}  Reconnect").clicked() {
                let idx = app.active;
                app.reconnect(idx);
            }
            if ui.button("\u{E198}  Copy screen text").clicked() {
                ui.ctx().copy_text(s.screen_text());
                app.toast("Copied", true);
            }
            if ui.button("\u{E3B4}  Edit server").clicked() {
                let id = s.host.id.clone();
                app.edit_host(&id);
            }
            ui.add_space(10.0);
            let mut all = app.broadcast;
            if ui.checkbox(&mut all, "Type into all open terminals").on_hover_text("Everything you type goes to every connected terminal").changed() {
                app.set_broadcast(all);
            }
            ui.add_space(10.0);
            ui.separator();
            egui::ScrollArea::vertical().id_salt("host-notes").auto_shrink([false, true]).show(ui, |ui| {
                crate::notes::view(app, ui, s);
            });
        }
        _ => {
            let mut changed = false;
            ui.label("Font size");
            changed |= kit::slider_row(ui, &mut app.vault.settings.font_size, 9.0..=26.0, 1.0, |v| format!("{v:.0} px")).changed();
            ui.add_space(8.0);
            ui.label("Theme");
            for (i, t) in app.themes.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                ui.painter().rect_filled(r, 6.0, t.bg);
                ui.painter().text(r.left_center() + Vec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, t.name, egui::FontId::proportional(13.0), t.fg);
                for k in 0..6 {
                    ui.painter().circle_filled(r.right_center() - Vec2::new(14.0 + k as f32 * 13.0, 0.0), 4.0, t.palette[k + 1]);
                }
                if app.vault.settings.term_theme == i {
                    ui.painter().rect_stroke(r, 6.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
                }
                if resp.clicked() {
                    app.vault.settings.term_theme = i;
                    changed = true;
                }
            }
            if changed {
                app.dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_connects_to_what_is_highlighted() {
        let host = |label: &str, address: &str, user: &str| Host { label: label.into(), address: address.into(), username: user.into(), ..Default::default() };
        let shown = [host("web-1", "10.0.0.1", "root"), host("web", "10.0.0.2", "deploy")];
        assert_eq!(enter_target("web", &shown).unwrap().address, "10.0.0.2");
        assert_eq!(enter_target("we", &shown).unwrap().address, "10.0.0.1");
        assert_eq!(enter_target("root@10.0.0.1", &shown).unwrap().label, "web-1");
        let other = enter_target("admin@10.0.0.1", &shown).unwrap();
        assert_eq!((other.username.as_str(), shown.iter().any(|h| h.id == other.id)), ("admin", false));
        assert_eq!(enter_target("example.com", &[]).unwrap().address, "example.com");
        assert!(enter_target("  ", &shown).is_none());
    }

    #[test]
    fn warns_about_tunnels_others_can_reach() {
        assert!(open_to_network("0.0.0.0") && open_to_network("::") && open_to_network("192.168.1.5"));
        assert!(!open_to_network("127.0.0.1") && !open_to_network("localhost") && !open_to_network("[::1]"));
    }

    #[test]
    fn every_page_has_a_place_in_the_menu() {
        let mut all: Vec<Page> = MENU.iter().flat_map(|g| g.2.iter().map(|p| p.0)).collect();
        let n = all.len();
        all.dedup();
        assert_eq!((n, all.len()), (16, 16));
    }
}
