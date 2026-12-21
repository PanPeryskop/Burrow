use crate::app::{App, TabKey};
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};

#[derive(Clone)]
pub enum Act {
    DeleteHost(String),
    DeleteKey(String),
    DeleteTunnel(String),
    DeleteSnippet(String),
    DeleteScenario(String),
    DeleteWorkspace(String, String),
    ForgetScans(String),
    DiscardPlanned(Vec<String>),
    SaveSnippet(Box<crate::model::Snippet>),
    OpenLink(crate::links::Link),
    ForgetKnown { host: String, port: u16, retry: Option<u64> },
    ClearHistory,
    ClearAgentLog,
    ForgetCommands(String),
    DiscardHostEdit,
    Broadcast,
    RunOnServers(String, Vec<Host>),
    PrepareServer(String),
    AppAction(Box<crate::model::AppDef>, &'static str),
    CloseTab(TabKey),
    ClosePanes(Vec<u64>),
    Quit,
    Update,
}

pub struct Ask {
    pub title: String,
    pub text: String,
    pub items: Vec<(String, bool)>,
    pub code: String,
    pub yes: &'static str,
    pub danger: bool,
    pub dont_ask: Option<bool>,
    pub act: Act,
}

impl Ask {
    pub fn new(title: impl Into<String>, text: impl Into<String>, yes: &'static str, act: Act) -> Ask {
        Ask { title: title.into(), text: text.into(), items: vec![], code: String::new(), yes, danger: true, dont_ask: None, act }
    }

    pub fn items(mut self, items: Vec<(String, bool)>) -> Ask {
        self.items = items;
        self
    }

    pub fn code(mut self, code: impl Into<String>) -> Ask {
        self.code = code.into();
        self
    }

    pub fn calm(mut self) -> Ask {
        self.danger = false;
        self
    }
}

pub fn with_prod(hosts: &[Host]) -> Vec<(String, bool)> {
    hosts.iter().map(|h| (h.display_name(), h.production)).collect()
}

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{n} {many}")),
    }
}

pub fn delete_host(app: &App, id: &str) -> Option<Ask> {
    let h = app.vault.host_by_id(id)?;
    let v = &app.vault;
    let parts: Vec<String> = [
        count(v.forwards.iter().filter(|f| f.host_id == id).count(), "tunnel", "tunnels"),
        count(v.apps.iter().filter(|a| a.host_id == id).count(), "app", "apps"),
        count(v.backups.iter().filter(|b| b.host_id == id).count(), "backup plan", "backup plans"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let also = if parts.is_empty() { String::new() } else { format!(" This also removes {}.", parts.join(", ")) };
    let team = if crate::team::is_shared(app, id) { " It also leaves your team, the others find it in the group \"Removed from team\"." } else { "" };
    let text = format!("It is removed from Burrow only. Nothing changes on the server itself.{also}{team}");
    Some(Ask::new("Delete this server from Burrow?", text, "Delete", Act::DeleteHost(id.into())).items(with_prod(std::slice::from_ref(h))))
}

pub fn delete_key(app: &App, id: &str) -> Option<Ask> {
    let k = app.vault.keys.iter().find(|k| k.id == id)?;
    let users: Vec<Host> = app.vault.hosts.iter().filter(|h| h.key_id == id).cloned().collect();
    let text = if users.is_empty() {
        "The private key is gone for good. If you have no other copy, servers that accept only this key will lock you out.".to_string()
    } else {
        "The private key is gone for good. These servers log in with it, so you may not get in again without a password:".to_string()
    };
    Some(Ask::new(format!("Delete the key \"{}\"?", k.name), text, "Delete key", Act::DeleteKey(id.into())).items(with_prod(&users)))
}

pub fn dont_ask_again(ui: &mut egui::Ui, on: &mut bool) {
    ui.checkbox(on, "Don't ask again");
    ui.label(RichText::new("Production servers are still asked about. Turn it back on in Settings > Files and safety.").size(11.5).color(pal::MUTED()));
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut ask) = app.confirm.take() else { return };
    let mut answer = None;
    crate::changes_page::modal_fixed(ctx, "confirm", |ui| {
        ui.label(RichText::new(&ask.title).strong().size(16.0).color(pal::TEXT()));
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(&ask.text).color(pal::TEXT().gamma_multiply(0.9))).wrap());
        if !ask.items.is_empty() {
            ui.add_space(6.0);
            egui::ScrollArea::vertical().id_salt("confirm-items").max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.spacing_mut().item_spacing.y = 3.0;
                for (name, production) in &ask.items {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).strong().color(pal::TEXT()));
                        if *production {
                            kit::prod_badge(ui);
                        }
                    });
                }
            });
        }
        if !ask.code.is_empty() {
            ui.add_space(6.0);
            egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().id_salt("confirm-code").max_height(140.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&ask.code).monospace().size(12.0).color(pal::TEXT())).wrap());
                });
            });
        }
        if let Some(on) = ask.dont_ask.as_mut() {
            ui.add_space(6.0);
            dont_ask_again(ui, on);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let b = if ask.danger { kit::danger_button(ask.yes) } else { kit::primary_button(ask.yes) };
            let calm_enter = !ask.danger && crate::a11y::enter(ui);
            if ui.add(b.min_size(Vec2::new(100.0, 32.0))).clicked() || calm_enter {
                answer = Some(true);
            }
            if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    match answer {
        None => app.confirm = Some(ask),
        Some(false) => {}
        Some(true) => {
            if ask.dont_ask == Some(true) {
                app.vault.settings.confirm_close = false;
                app.save();
            }
            run(app, ctx, ask.act);
        }
    }
}

fn run(app: &mut App, ctx: &egui::Context, act: Act) {
    match act {
        Act::DeleteHost(id) => {
            let tunnels: Vec<String> = app.vault.forwards.iter().filter(|f| f.host_id == id).map(|f| f.id.clone()).collect();
            for t in tunnels {
                app.shared.stop_forward(&t);
            }
            app.vault.remove_host(&id);
            if app.editor.as_ref().is_some_and(|e| e.host.id == id) {
                app.editor = None;
            }
            app.save();
        }
        Act::DeleteKey(id) => {
            app.vault.keys.retain(|k| k.id != id);
            for h in app.vault.hosts.iter_mut().filter(|h| h.key_id == id) {
                h.key_id.clear();
            }
            app.save();
        }
        Act::DeleteTunnel(id) => {
            app.shared.stop_forward(&id);
            app.vault.forwards.retain(|f| f.id != id);
            app.save();
        }
        Act::DeleteSnippet(id) => {
            app.vault.snippets.retain(|s| s.id != id);
            if app.pages.snip_edit.as_ref().is_some_and(|(s, _)| s.id == id) {
                app.pages.snip_edit = None;
            }
            app.save();
        }
        Act::DeleteScenario(id) => crate::scenarios::forget(app, &id),
        Act::DeleteWorkspace(id, name) => {
            app.vault.settings.workspaces.retain(|w| w.id != id);
            app.dirty = true;
            app.toast(format!("Deleted \"{name}\""), true);
        }
        Act::ForgetScans(host_id) => {
            crate::inventory::forget(&host_id);
            app.pages.inventory.history = None;
            app.pages.inventory.compare = None;
            app.toast("Saved scans deleted", true);
        }
        Act::DiscardPlanned(ids) => {
            for id in ids {
                crate::planned::forget(&id);
            }
            app.pages.planned.loaded = None;
            app.toast("Discarded planned changes", true);
        }
        Act::SaveSnippet(s) => crate::pages::save_snippet(app, *s),
        Act::OpenLink(link) => crate::links::open(app, &link),
        Act::ForgetKnown { host, port, retry } => {
            let wanted = host.trim().to_lowercase();
            app.vault.known_hosts.retain(|k| !(k.host.to_lowercase() == wanted && k.port == port));
            app.save_now();
            if let Some(s) = retry {
                app.reconnect(s);
            }
        }
        Act::ClearHistory => {
            app.vault.history.clear();
            app.save();
        }
        Act::ClearAgentLog => {
            let _ = std::fs::remove_file(crate::model::agent_log_path());
            app.pages.agent_log_at = None;
        }
        Act::ForgetCommands(host) => app.commands.forget(Some(&host), None),
        Act::DiscardHostEdit => app.editor = None,
        Act::Broadcast => app.broadcast = true,
        Act::RunOnServers(cmd, hosts) => crate::pages::run_on(app, &cmd, hosts),
        Act::AppAction(a, what) => crate::apps_page::act_now(app, &a, what),
        Act::PrepareServer(id) => crate::apps_page::prepare(app, &id),
        Act::CloseTab(key) => {
            if let Some(i) = app.tab_index(key) {
                app.close_tab(i);
            }
        }
        Act::ClosePanes(ids) => ids.into_iter().for_each(|id| app.close_pane(id)),
        Act::Quit => app.quit(ctx),
        Act::Update => app.updater.launch(ctx),
    }
}
