pub use burrow_core::access::*;
use crate::app::App;
use crate::job::Job;
use crate::model::Host;
use crate::security::{key_blob, Port};
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Firewall,
    Users,
}

#[derive(Clone)]
struct Ask {
    title: String,
    text: String,
    button: &'static str,
    step: Step,
}

pub struct View {
    pub host: Host,
    pub tab: Tab,
    pub data: Job<Access>,
    pub shown: Option<Access>,
    pub work: Job<String>,
    pub rule: NewRule,
    pub user: NewUser,
    pub key_for: String,
    pub pasted: String,
    files_too: bool,
    ask: Option<Ask>,
}

impl View {
    pub fn new(host: Host, tab: Tab) -> View {
        View { host, tab, data: Job::default(), shown: None, work: Job::default(), rule: NewRule::default(), user: NewUser::default(), key_for: String::new(), pasted: String::new(), files_too: false, ask: None }
    }
}

pub fn open(app: &mut App, h: &Host, tab: Tab) {
    let v = View::new(h.clone(), tab);
    refresh(&v, app);
    app.pages.access = Some(v);
}

fn refresh(v: &View, app: &App) {
    v.data.start(&app.shared.rt, &app.shared.ctx, read(v.host.clone(), app.vault.clone()));
}

fn look(act: Act) -> (&'static str, egui::Color32) {
    match act {
        Act::Allow => (icon::CHECK_CIRCLE, pal::OK()),
        Act::Block => (icon::PROHIBIT, pal::DANGER()),
        Act::Limit => (icon::HOURGLASS_MEDIUM, pal::WARN()),
    }
}

fn firewall_tab(ui: &mut egui::Ui, v: &mut View, a: &Access, busy: bool) -> Option<Step> {
    let mut step = None;
    if a.tool == Tool::Missing {
        ui.label(RichText::new("This server has no ufw or firewalld. Use \"Turn on the firewall\" in the server's check: Burrow installs ufw and keeps SSH open.").color(pal::MUTED()));
        return None;
    }
    if !a.on {
        ui.label(RichText::new(format!("{}  The firewall is off, so these rules do nothing yet. Turn it on from the server's check on the Security page.", icon::WARNING)).size(12.5).color(pal::WARN()));
    } else {
        ui.label(RichText::new(format!("The firewall is on. SSH uses port {}. After each change Burrow logs in again and takes the change back if it can't. Docker's published ports go around these rules.", a.ssh_port)).size(12.5).color(pal::MUTED()));
    }
    ui.add_space(4.0);
    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("rule-act").width(96.0).selected_text(v.rule.act.label()).show_ui(ui, |ui| {
                for x in [Act::Allow, Act::Block, Act::Limit] {
                    if x != Act::Limit || a.tool == Tool::Ufw {
                        ui.selectable_value(&mut v.rule.act, x, x.label()).on_hover_text(match x {
                            Act::Allow => "Let connections in",
                            Act::Block => "Drop connections",
                            Act::Limit => "Let in, but stop an address that connects more than 6 times in 30 seconds",
                        });
                    }
                }
            });
            ui.add(kit::field(&mut v.rule.port).hint_text("port").desired_width(86.0));
            egui::ComboBox::from_id_salt("rule-proto").width(60.0).selected_text(if v.rule.udp { "UDP" } else { "TCP" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut v.rule.udp, false, "TCP");
                ui.selectable_value(&mut v.rule.udp, true, "UDP");
            });
            ui.add(kit::field(&mut v.rule.from).hint_text("from anyone").desired_width(130.0)).on_hover_text("An address like 203.0.113.7 or a network like 10.0.0.0/8. Empty means everyone.");
            if a.tool == Tool::Ufw {
                ui.add(kit::field(&mut v.rule.note).hint_text("note").desired_width(110.0));
            }
            let problem = v.rule.check().err();
            let r = ui.add_enabled(!busy && a.sudo && problem.is_none(), kit::primary_button("Add"));
            if let Some(p) = problem {
                r.on_disabled_hover_text(p.to_string());
            } else if r.clicked() {
                step = Some(Step::AddRule(v.rule.clone()));
            }
        });
        let shut: Vec<&Port> = a.ports.iter().filter(|p| !a.rules.iter().any(|r| r.text.split(['/', ' ']).next() == Some(p.number.to_string().as_str())) && (p.udp || p.number != a.ssh_port)).take(8).collect();
        if !shut.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Running without a rule:").size(12.0).color(pal::MUTED()));
                for p in shut {
                    if crate::ui::small_button(ui, p.label()).on_hover_text("Fill in this port").clicked() {
                        v.rule.port = p.number.to_string();
                        v.rule.udp = p.udp;
                    }
                }
            });
        }
    });
    ui.add_space(6.0);
    if a.rules.is_empty() {
        ui.label(RichText::new(if a.sudo { "No rules yet." } else { "The rules can't be read without sudo." }).color(pal::MUTED()));
    }
    for r in &a.rules {
        ui.horizontal(|ui| {
            let (mark, color) = look(r.act);
            ui.label(RichText::new(mark).color(color));
            ui.allocate_ui_with_layout(Vec2::new(72.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(72.0);
                ui.label(RichText::new(r.act.label()).color(color));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy && a.sudo, egui::Button::new(RichText::new(icon::TRASH).color(pal::DANGER()))).on_hover_text("Remove this rule").clicked() {
                    v.ask = Some(Ask { title: "Remove this rule?".into(), text: format!("{} {}. If Burrow can't log in afterwards, it puts the rule back.", r.act.label(), r.text), button: "Remove", step: Step::DropRule(r.clone()) });
                }
                if !r.note.is_empty() {
                    ui.label(RichText::new(&r.note).size(12.0).color(pal::MUTED()));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&r.text).monospace().size(12.5).color(pal::TEXT())).truncate()));
            });
        });
        ui.separator();
    }
    step
}

fn users_tab(app: &App, ui: &mut egui::Ui, v: &mut View, a: &Access, busy: bool) -> Option<Step> {
    let mut step = None;
    let can = !busy && a.sudo;
    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("New user").strong().color(pal::TEXT()));
            ui.add(kit::field(&mut v.user.name).hint_text("name").desired_width(104.0));
            let chosen = app.vault.keys.iter().find(|k| k.id == v.user.key_id);
            let other = !v.user.public.trim().is_empty();
            ui.add_enabled_ui(!other, |ui| {
                egui::ComboBox::from_id_salt("user-key").width(120.0).selected_text(chosen.map_or("Pick a key".into(), |k| k.name.clone())).show_ui(ui, |ui| {
                    for k in &app.vault.keys {
                        ui.selectable_value(&mut v.user.key_id, k.id.clone(), &k.name);
                    }
                });
            });
            ui.add(kit::field(&mut v.user.public).hint_text("or paste a public key").desired_width(146.0)).on_hover_text("For someone else: their public key, a line like ssh-ed25519 AAAA...");
            ui.checkbox(&mut v.user.admin, "sudo").on_hover_text("Full control over the server, without typing a password");
            let key = if other { Some(v.user.public.trim().to_string()).filter(|k| key_blob(k).is_some()) } else { chosen.map(|k| k.public_key.clone()) };
            if ui.add_enabled(can && user_name_ok(&v.user.name) && key.is_some(), kit::primary_button("Add")).on_disabled_hover_text("Type a name in small letters and choose the key they log in with").clicked() {
                step = key.map(|key| Step::AddUser { name: v.user.name.clone(), admin: v.user.admin, key });
            }
        });
    });
    ui.add_space(6.0);
    let used = app.vault.keys.iter().find(|k| k.id == v.host.key_id).and_then(|k| key_blob(&k.public_key));
    for u in &a.users {
        let me = u.name == a.me || u.name == login_name(&v.host);
        kit::card_frame().inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let color = if u.blocked { pal::MUTED() } else { pal::TEXT() };
                ui.label(RichText::new(if u.admin { icon::SHIELD_STAR } else { icon::USER }).color(color));
                ui.label(RichText::new(&u.name).strong().color(color));
                let mut facts = vec![];
                if me {
                    facts.push("Burrow logs in as this user");
                }
                if u.uid == 0 {
                    facts.push("full control");
                } else if u.admin {
                    facts.push("can use sudo");
                }
                if u.blocked {
                    facts.push("login blocked");
                } else if u.shell.ends_with("nologin") || u.shell.ends_with("/false") {
                    facts.push("no terminal");
                }
                ui.label(RichText::new(facts.join(" · ")).size(12.0).color(pal::MUTED()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !me && u.uid != 0 {
                        ui.add_enabled_ui(can, |ui| {
                            crate::ui::menu_button(ui, RichText::new(icon::DOTS_THREE).size(16.0), |ui| {
                                if ui.button(if u.admin { "Take sudo away" } else { "Let use sudo" }).clicked() {
                                    let text = if u.admin { "They keep their login but can't change the system any more." } else { "They get full control over the server, without typing a password." };
                                    v.ask = Some(Ask { title: format!("{} {}?", if u.admin { "Take sudo away from" } else { "Give sudo to" }, u.name), text: text.into(), button: if u.admin { "Take away" } else { "Give" }, step: Step::Admin { name: u.name.clone(), on: !u.admin } });
                                    ui.close();
                                }
                                if ui.button(if u.blocked { "Let log in again" } else { "Block login" }).clicked() {
                                    let text = if u.blocked { "Their keys and password work again." } else { "Their keys and password stop working, and everything they run now is stopped. Files stay. You can undo this." };
                                    v.ask = Some(Ask { title: format!("{} {}?", if u.blocked { "Unblock" } else { "Block" }, u.name), text: text.into(), button: if u.blocked { "Unblock" } else { "Block" }, step: Step::Block { name: u.name.clone(), on: !u.blocked } });
                                    ui.close();
                                }
                                if ui.button(RichText::new("Remove user...").color(pal::DANGER())).clicked() {
                                    v.files_too = false;
                                    v.ask = Some(Ask { title: format!("Remove {}?", u.name), text: "This can't be undone. To only stop them from logging in, use Block login.".into(), button: "Remove", step: Step::DropUser { name: u.name.clone(), files: false } });
                                    ui.close();
                                }
                            }).response.on_hover_text("More actions");
                        });
                    }
                    if ui.add_enabled(can, egui::Button::new(format!("{}  Add key", icon::KEY))).clicked() {
                        v.key_for = if v.key_for == u.name { String::new() } else { u.name.clone() };
                    }
                });
            });
            if v.key_for == u.name {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Pick one of yours:").size(12.0).color(pal::MUTED()));
                    for k in &app.vault.keys {
                        let there = key_blob(&k.public_key).is_some_and(|b| u.keys.iter().any(|x| x.blob == b));
                        if ui.add_enabled(can && !there, egui::Button::new(&k.name).small()).clicked() {
                            step = Some(Step::AddKey { name: u.name.clone(), key: k.public_key.clone() });
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(kit::field(&mut v.pasted).hint_text("or paste someone's public key: ssh-ed25519 AAAA...").desired_width((ui.available_width() - 84.0).max(140.0)));
                    if ui.add_enabled(can && key_blob(&v.pasted).is_some(), egui::Button::new("Add")).clicked() {
                        step = Some(Step::AddKey { name: u.name.clone(), key: v.pasted.clone() });
                    }
                });
            }
            for k in &u.keys {
                ui.horizontal(|ui| {
                    let mine = app.vault.keys.iter().find(|x| key_blob(&x.public_key).as_deref() == Some(k.blob.as_str()));
                    let name = match mine {
                        Some(x) => format!("{} (one of your keys)", x.name),
                        None if k.comment.is_empty() => format!("{}...", k.fingerprint.chars().take(24).collect::<String>()),
                        None => k.comment.clone(),
                    };
                    ui.add_space(22.0);
                    ui.label(RichText::new(format!("{}  {name}", icon::KEY)).size(12.5).color(pal::MUTED())).on_hover_text(&k.fingerprint);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if me && used.as_deref() == Some(k.blob.as_str()) {
                            ui.label(RichText::new("Burrow uses it").size(11.5).color(pal::MUTED()));
                        } else if ui.add_enabled(can, egui::Button::new("Remove").small()).clicked() {
                            v.ask = Some(Ask { title: "Remove this key?".into(), text: format!("Whoever holds {name} can no longer log in as {} with it.", u.name), button: "Remove", step: Step::DropKey { name: u.name.clone(), blob: k.blob.clone() } });
                        }
                    });
                });
            }
        });
        ui.add_space(6.0);
    }
    step
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.pages.access.take() else { return };
    let mut error = None;
    match v.data.result() {
        Some(Ok(d)) => v.shown = Some(d),
        Some(Err(e)) => error = Some(e),
        None => {}
    }
    if let Some(r) = v.work.take() {
        match r {
            Ok(m) => {
                app.toast(m, true);
                v.rule = NewRule::default();
                v.user = NewUser::default();
                v.key_for.clear();
                v.pasted.clear();
            }
            Err(e) => app.toast(e, false),
        }
        refresh(&v, app);
    }
    let busy = v.work.running() || v.data.running();
    let room = ctx.content_rect().size() - Vec2::new(40.0, 90.0);
    let (mut open, mut again) = (true, false);
    let mut step: Option<Step> = None;
    egui::Window::new(format!("{}  Who can reach {}", icon::SHIELD_CHECK, v.host.display_name())).id(egui::Id::unique("access-panel")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center() + Vec2::new(0.0, 12.0)).fixed_size([680.0_f32.min(room.x), 460.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.set_min_height(ui.available_height());
        ui.horizontal(|ui| {
            ui.selectable_value(&mut v.tab, Tab::Firewall, "Firewall");
            ui.selectable_value(&mut v.tab, Tab::Users, "Users");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                again = ui.add_enabled(!busy, egui::Button::new(format!("{}  Refresh", icon::ARROW_CLOCKWISE))).clicked();
                if busy {
                    ui.spinner();
                }
            });
        });
        ui.add_space(4.0);
        if let Some(e) = &error {
            ui.label(RichText::new(e).color(pal::DANGER()));
            return;
        }
        let Some(a) = v.shown.clone() else {
            ui.label(RichText::new("Reading the server's settings...").color(pal::MUTED()));
            return;
        };
        if !a.sudo {
            ui.label(RichText::new(format!("{}  {} can't use sudo without a password, so Burrow can only look here.", icon::WARNING, a.me)).size(12.5).color(pal::WARN()));
        }
        egui::ScrollArea::vertical().id_salt(v.tab as u8).auto_shrink([false, false]).show(ui, |ui| {
            step = match v.tab {
                Tab::Firewall => firewall_tab(ui, &mut v, &a, busy),
                Tab::Users => users_tab(app, ui, &mut v, &a, busy),
            };
        });
    });
    if let Some(mut k) = v.ask.take() {
        let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        crate::changes_page::modal(ctx, "access-ask", |ui| {
            kit::heading(ui, &k.title);
            ui.label(RichText::new(&k.text).color(pal::TEXT()));
            if let Step::DropUser { files, .. } = &mut k.step {
                ui.checkbox(&mut v.files_too, "Also delete their home folder and everything in it");
                *files = v.files_too;
            }
            if v.host.production {
                ui.label(RichText::new(format!("{} is a production server.", v.host.display_name())).strong().color(pal::DANGER()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                go = ui.add(kit::danger_button(k.button)).clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        if go {
            step = Some(k.step);
        } else if !close {
            v.ask = Some(k);
        }
    }
    if let Some(s) = step {
        let tool = v.shown.as_ref().map(|a| a.tool).unwrap_or_default();
        v.work.start(&app.shared.rt, ctx, apply(v.host.clone(), app.vault.clone(), tool, s));
    }
    if again {
        refresh(&v, app);
    }
    if open {
        app.pages.access = Some(v);
    } else {
        v.data.cancel();
        v.work.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ anna@laptop";

    #[test]
    #[ignore = "needs root in its own network namespace, see tests/ssh/firewall.sh"]
    fn live_firewall_and_users() {
        use crate::live_ssh_tests::{runtime, vault};
        use crate::ssh;
        let v = vault();
        let h = v.host_by_id("burrow-code").unwrap().clone();
        runtime().block_on(async {
            let look = || async { read(h.clone(), v.clone()).await.unwrap() };
            let go = |s: Step| apply(h.clone(), v.clone(), Tool::Ufw, s);
            let a = look().await;
            assert!(a.on && a.sudo && a.tool == Tool::Ufw && a.me == "burrow-code", "{a:?}");
            let before = a.rules.clone();
            go(Step::AddRule(NewRule { port: "8000-8010".into(), from: "10.0.0.0/8".into(), note: "web apps".into(), ..Default::default() })).await.unwrap();
            let added = look().await.rules.into_iter().find(|r| r.note == "web apps").unwrap();
            assert_eq!(added.text, "8000:8010/tcp from 10.0.0.0/8");
            go(Step::DropRule(added)).await.unwrap();
            assert_eq!(look().await.rules, before);
            let ssh = a.ssh_port.to_string();
            assert_eq!(ssh, h.port.to_string());
            let e = go(Step::AddRule(NewRule { act: Act::Block, port: ssh.clone(), ..Default::default() })).await.unwrap_err().to_string();
            assert!(e.contains("put the old setting back"), "{e}");
            assert_eq!(look().await.rules, before);
            go(Step::AddRule(NewRule { port: "9100".into(), ..Default::default() })).await.unwrap();
            go(Step::AddRule(NewRule { act: Act::Block, port: "9100".into(), ..Default::default() })).await.unwrap();
            let blocked = look().await.rules.into_iter().find(|r| r.text == "9100/tcp").unwrap();
            assert_eq!(blocked.act, Act::Block, "a block replaces the rule that let the port in");
            go(Step::DropRule(blocked)).await.unwrap();
            assert_eq!(look().await.rules, before);
            let own = before.iter().find(|r| r.text.starts_with(&ssh)).unwrap().clone();
            assert!(go(Step::DropRule(own)).await.unwrap_err().to_string().contains("put the old setting back"));
            assert_eq!(look().await.rules, before);

            let name = "burrow-new".to_string();
            let public = std::fs::read_to_string(std::path::Path::new(&std::env::var("BURROW_TEST_SSH").unwrap()).join("id.pub")).unwrap();
            go(Step::AddUser { name: name.clone(), admin: true, key: public.clone() }).await.unwrap();
            let user = |a: Access| a.users.into_iter().find(|u| u.name == name);
            let u = user(look().await).unwrap();
            assert!(u.admin && !u.blocked && u.keys.len() == 1, "{u:?}");
            assert!(go(Step::AddUser { name: name.clone(), admin: false, key: public }).await.unwrap_err().to_string().contains("exists already"));
            go(Step::Block { name: name.clone(), on: true }).await.unwrap();
            assert!(user(look().await).unwrap().blocked);
            go(Step::Block { name: name.clone(), on: false }).await.unwrap();
            go(Step::Admin { name: name.clone(), on: false }).await.unwrap();
            go(Step::AddKey { name: name.clone(), key: KEY.into() }).await.unwrap();
            go(Step::DropKey { name: name.clone(), blob: u.keys[0].blob.clone() }).await.unwrap();
            let u = user(look().await).unwrap();
            assert!(!u.admin && !u.blocked && u.keys.len() == 1 && u.keys[0].comment == "anna@laptop", "{u:?}");
            go(Step::DropUser { name: name.clone(), files: true }).await.unwrap();
            assert!(user(look().await).is_none());
            assert!(go(Step::DropUser { name: "burrow-code".into(), files: true }).await.unwrap_err().to_string().contains("lock itself out"));
            assert!(ssh::connect(&h, &v).await.is_ok());
        });
    }
}
