use crate::a11y::Named;
use crate::app::{App, Page};
use crate::integrations::{self, Client, Status};
use crate::model::{self, ForwardKind, Host, PortForward, Snippet, SshKey};
use crate::ssh::{self, AppEvent, TermSession};
use crate::ui::{self as kit, pal};
use egui::{Color32, RichText, Sense, Vec2};
use std::collections::HashSet;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod agents;
mod connections;
mod host_editor;
mod hosts;
mod keychain;
mod settings;
mod side;
mod snippets;
mod tunnels;

use agents::*;
use connections::*;
use host_editor::*;
use hosts::*;
use keychain::*;
use settings::*;
pub use settings::SettingsTab;
pub use side::*;
pub use snippets::*;
use tunnels::*;
pub use tunnels::open_to_network;

#[derive(Default)]
pub struct PageState {
    pub master: crate::lock::Change,
    pub keys: crate::keys::Editor,
    pub show_conn_log: bool,
    pub pane_filter: String,
    pub recordings: Option<crate::record::Window>,
    pub key_name: String,
    pub cert_lines: std::collections::HashMap<String, (String, Instant, (String, bool))>,
    pub key_type: usize,
    pub import_pass: String,
    pub fwd_edit: Option<(PortForward, bool)>,
    pub snip_edit: Option<(Snippet, bool)>,
    pub scenarios: crate::scenarios::State,
    pub server: String,
    pub timed: crate::timed::State,
    pub imports: crate::imports::State,
    pub first_run: crate::first_run::State,
    pub folder_sync: crate::folder_sync::State,
    pub team: crate::team::State,
    pub run_from: String,
    pub run_hosts: std::collections::HashMap<String, HashSet<String>>,
    pub run_results: Arc<Mutex<Vec<(String, String, bool)>>>,
    pub agent_log: Vec<model::AgentLogEntry>,
    pub agent_log_at: Option<Instant>,
    pub agent_log_job: crate::job::Job<Vec<model::AgentLogEntry>>,
    pub pick_agent_folder: crate::job::Job<Option<std::path::PathBuf>>,
    pub settings_tab: SettingsTab,
    pub share_by: Option<u8>,
    pub fwd_restart: Option<PortForward>,
    pub fwd_typed: String,
    pub key_job: crate::job::Job<model::SshKey>,
    pub key_import_job: crate::job::Job<Option<(model::SshKey, bool)>>,
    pub key_cert_job: crate::job::Job<Option<(String, String)>>,
    pub ai_check: Option<(model::AgentKind, Instant, Option<&'static str>)>,
    pub side_snip_filter: String,
    pub side_hist_filter: String,
    pub notes_edit: Option<String>,
    pub settings_saved_at: Option<Instant>,
    pub mcp: Arc<Mutex<McpUi>>,
    pub apps: crate::apps_page::AppsState,
    pub branches: crate::branches::State,
    pub calendar: crate::calendar::State,
    pub history: Option<crate::history::View>,
    pub docker: Option<crate::docker::View>,
    pub database: Option<crate::dbbrowse::View>,
    pub live_logs: crate::logs::State,
    pub status_page: crate::status_page::State,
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
    pub planned: crate::planned::View,
    pub access: Option<crate::access::View>,
    pub security: crate::security::SecurityState,
    pub custom_editor: bool,
}

#[derive(Default)]
pub struct McpUi {
    pub statuses: Option<Vec<(Client, Status)>>,
    pub busy: bool,
    pub message: Option<(String, bool)>,
}

pub fn vault(app: &mut App, ui: &mut egui::Ui) {
    let compact = kit::compact(ui.ctx());
    egui::Panel::left("vault-nav")
        .exact_size(if compact { 80.0 } else { 172.0 })
        .resizable(false)
        .frame(egui::Frame::new().fill(pal::SIDEBAR()).inner_margin(egui::Margin::symmetric(if compact { 6 } else { 10 }, 10)))
        .show(ui, |ui| sidebar(app, ui, compact));

    if app.page == Page::Hosts && app.editor.is_some() {
        let editor_w = (ui.available_width() * 0.48).clamp(240.0, if compact { 330.0 } else { 360.0 });
        app.editor_left = ui.max_rect().right() - editor_w;
        egui::Panel::right("host-editor")
            .exact_size(editor_w)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal::PANEL()).inner_margin(14.0))
            .show(ui, |ui| host_editor(app, ui));
    }

    egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG()).inner_margin(egui::Margin::symmetric(18, 12))).show(ui, |ui| {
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
            Page::Scenarios => scenarios_page(app, ui),
            Page::Connections => logs_page(app, ui),
            Page::Apps => crate::apps_page::apps_page(app, ui),
            Page::Monitor => crate::apps_page::monitor_page(app, ui),
            Page::Dates => crate::calendar::page(app, ui),
            Page::LiveLogs => crate::logs::page(app, ui),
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
        (icon::HARD_DRIVES, "Servers", &[(Page::Hosts, "Servers"), (Page::Forwarding, "Tunnels"), (Page::Snippets, "Snippets"), (Page::Scenarios, "Scenarios"), (Page::Connections, "Connections")]),
        (icon::ROCKET_LAUNCH, "Apps", &[(Page::Apps, "Apps")]),
        (icon::PULSE, "Monitoring", &[(Page::Monitor, "Overview"), (Page::Services, "Services"), (Page::LiveLogs, "Live logs"), (Page::Inventory, "Server state"), (Page::Dates, "Dates")]),
        (icon::SHIELD_CHECK, "Security", &[(Page::Security, "Checkup"), (Page::Keychain, "Keys"), (Page::KnownHosts, "Known servers")]),
        (icon::ARCHIVE, "Backups", &[(Page::Backups, "Backups")]),
        (icon::ROBOT, "Agents", &[(Page::AgentChat, "Chat"), (Page::Agents, "Access"), (Page::Changes, "Changes")]),
        (icon::GEAR, "Settings", &[(Page::Settings, "Settings")]),
    ]
};

fn group_of(page: Page) -> usize {
    MENU.iter().position(|g| g.2.iter().any(|(p, _)| *p == page)).unwrap_or(0)
}

pub const ALWAYS_SHOWN: [&str; 2] = ["Servers", "Settings"];

fn hidden(app: &App, title: &str) -> bool {
    !ALWAYS_SHOWN.contains(&title) && app.vault.settings.hidden_pages.iter().any(|h| h == title)
}

pub fn head(app: &mut App, ui: &mut egui::Ui, sub: &str, right: impl FnOnce(&mut App, &mut egui::Ui)) {
    let tabs = MENU[group_of(app.page)].2;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = if ui.available_width() < 440.0 { 0.0 } else { 16.0 };
        for (page, name) in tabs {
            let here = app.page == *page;
            if !here && hidden(app, name) {
                continue;
            }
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

pub fn one_server(app: &mut App) -> Option<Host> {
    let hosts = &app.vault.hosts;
    let host = hosts.iter().find(|h| h.id == app.pages.server).or(hosts.first()).cloned()?;
    app.pages.server = host.id.clone();
    Some(host)
}

pub fn server_bar(app: &mut App, ui: &mut egui::Ui, host: &Host) -> bool {
    let mut pick = host.id.clone();
    let tight = ui.available_width() < 800.0;
    kit::server_pick(ui, "one-server", if tight { 180.0 } else { 220.0 }, &app.vault.hosts, &mut pick);
    crate::ui::menu_button(ui, format!("{}  {}", if tight { "Open" } else { "Open on this server" }, egui_phosphor::regular::CARET_DOWN), |ui| {
        ui.set_min_width(240.0);
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 190.0).max(200.0)).show(ui, |ui| host_actions(app, ui, host));
    });
    let changed = pick != host.id;
    app.pages.server = pick;
    changed
}

fn nav_item(app: &mut App, ui: &mut egui::Ui, index: usize, compact: bool) {
    let (icon, name, pages) = MENU[index];
    let pages: Vec<&(Page, &str)> = pages.iter().filter(|p| !hidden(app, p.1)).collect();
    let Some(first) = pages.first().map(|p| p.0) else { return };
    let here = group_of(app.page) == index;
    let height = if compact { 50.0 } else { 36.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let resp = resp.choice(egui::accesskit::Role::Tab, name, here);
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
        app.page = first;
    }
}

fn sidebar(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let last = MENU.len() - 1;
    egui::Panel::bottom("nav-bottom").frame(egui::Frame::NONE).show_separator_line(false).show(ui, |ui| {
        nav_item(app, ui, last, compact);
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(2.0);
        let terminals = app.shared.sessions.lock().len();
        let tunnels = app.shared.forwards.lock().iter().filter(|f| f.running.load(std::sync::atomic::Ordering::Relaxed)).count();
        let on = app.shared.bridge_port.lock().is_some();
        let (dot, color) = if on { ("●", pal::OK()) } else { ("○", pal::MUTED()) };
        let tip = if on { "AI agents on this computer can reach this window" } else { "AI agents can't reach this window" };
        let status = format!("Open now: {terminals} terminals, {tunnels} tunnels");
        let open_agents = if compact {
            ui.vertical_centered(|ui| {
                kit::ghost(ui, egui::Button::new(RichText::new(format!("{dot} Agents")).size(10.5).color(color)).frame(false))
                    .on_hover_text(format!("{tip}\n{status}"))
                    .clicked()
            })
            .inner
        } else {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                kit::ghost(ui, egui::Button::new(RichText::new(format!("{dot} {}", if on { "Agents can connect" } else { "Agents are off" })).size(11.5).color(color)).frame(false))
                    .on_hover_text(format!("{tip}\n{status}"))
                    .clicked()
            })
            .inner
        };
        if open_agents {
            app.page = Page::Agents;
        }
    });
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("nav").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for i in 0..last {
                nav_item(app, ui, i, compact);
            }
        });
    });
}

fn field(ui: &mut egui::Ui, label: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(label).size(12.0).color(pal::MUTED()));
}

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
                        .frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER)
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
            let resp = resp.choice(egui::accesskit::Role::Switch, label, *on);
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
        assert_eq!((n, all.len()), (19, 19));
    }
}
