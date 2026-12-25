pub use burrow_core::security::*;
use crate::app::App;
use crate::job::{self, Job};
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Default)]
pub struct SecurityState {
    filter: String,
    order: Option<(std::time::Instant, String, usize, Vec<usize>)>,
    opened: std::collections::HashSet<String>,
    pub reports: HashMap<String, Job<Report>>,
    last: HashMap<String, std::result::Result<Report, String>>,
    pub fixing: HashMap<String, (Fix, Job<String>)>,
    pub confirm: Option<(String, Fix, Report)>,
    pub keys: HashMap<String, Job<Vec<AuthKey>>>,
    pub remove: Option<(String, AuthKey)>,
    pub removing: Option<(String, Job<String>)>,
    pub update_all: Option<Job<Vec<(String, std::result::Result<String, String>)>>>,
    pub confirm_all: bool,
    pub stop_updates: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub rotate: Option<String>,
    pub rotating: Option<Job<Vec<Rotated>>>,
}

fn host_of(app: &App, id: &str) -> Option<Host> {
    app.vault.host_by_id(id).cloned()
}

fn start_check(app: &mut App, id: &str) {
    let Some(h) = host_of(app, id) else { return };
    let vault = app.vault.clone();
    recheck(app, id).start(&app.shared.rt, &app.shared.ctx, check(h, vault));
}

fn recheck(app: &mut App, id: &str) -> Job<Report> {
    let st = &mut app.pages.security;
    let job = st.reports.entry(id.to_string()).or_default().clone();
    if let Some(r) = job.result() {
        st.last.insert(id.to_string(), r);
    }
    job
}

fn latest(app: &App, id: &str) -> Option<std::result::Result<Report, String>> {
    let st = &app.pages.security;
    let job = st.reports.get(id)?;
    job.result().or_else(|| st.last.get(id).filter(|_| job.running()).cloned())
}

fn problems(app: &App, h: &Host) -> Option<(usize, bool)> {
    let r = latest(app, &h.id)?.ok()?;
    let list = findings(&r, h);
    Some((list.iter().filter(|f| !f.ok).count(), list.iter().any(|f| f.critical)))
}

fn in_order(app: &mut App) -> Vec<usize> {
    let (filter, count) = (app.pages.security.filter.clone(), app.vault.hosts.len());
    if let Some((at, f, n, list)) = &app.pages.security.order {
        if at.elapsed() < Duration::from_secs(1) && *f == filter && *n == count {
            return list.clone();
        }
    }
    let rank = |h: &Host| match (problems(app, h), latest(app, &h.id)) {
        (Some((n, critical)), _) if n > 0 => !critical as u8,
        (_, Some(Err(_))) => 2,
        (Some(_), _) => 4,
        _ => 3,
    };
    let mut list: Vec<(u8, usize)> = app.vault.hosts.iter().enumerate().filter(|(_, h)| h.matches(&filter)).map(|(i, h)| (rank(h), i)).collect();
    list.sort();
    let list: Vec<usize> = list.into_iter().map(|x| x.1).collect();
    app.pages.security.order = Some((std::time::Instant::now(), filter, count, list.clone()));
    list
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    {
        crate::pages::head(app, ui, "Checks how each server is protected and fixes what's missing in one click. Burrow makes sure it can still log in after every change.", |app, ui| {
            let busy = app.pages.security.update_all.as_ref().is_some_and(|j| j.running());
            let check = ui.add_enabled(!app.vault.hosts.is_empty(), kit::primary_button(&format!("{}  Check all", icon::SHIELD_CHECK))).clicked();
            if ui.add_enabled(!busy && !app.vault.hosts.is_empty(), egui::Button::new("Update all servers...")).clicked() {
                app.pages.security.confirm_all = true;
            }
            if check {
                let ids: Vec<String> = app.vault.hosts.iter().map(|h| h.id.clone()).collect();
                for id in ids {
                    start_check(app, &id);
                }
            }
        });
    }
    let count = app.vault.hosts.len();
    let mut check_ids = vec![];
    let mut read_keys_for = None;
    let mut manage = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        update_all_ui(app, ui);
        keys_card(app, ui);
        ui.add_space(8.0);
        if count > 5 {
            ui.add(kit::field(&mut app.pages.security.filter).hint_text("\u{E30C} Find a server").desired_width(260.0));
            ui.add_space(6.0);
        }
        for i in in_order(app) {
            let Some(id) = app.vault.hosts.get(i).map(|h| egui::Id::unique(("security-card", &h.id))) else { continue };
            kit::only_near(ui, id, |ui| {
                let h = &app.vault.hosts[i].clone();
                let job = app.pages.security.reports.get(&h.id).cloned();
                let mut fine = false;
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        kit::avatar(ui, &h.initials(), kit::host_color(h), 28.0);
                        ui.label(RichText::new(h.display_name()).strong().color(pal::TEXT()));
                        if h.production {
                            kit::prod_badge(ui);
                        }
                        let narrow = ui.available_width() < 700.0;
                        let named = |mark: &str, text: &str| if narrow { mark.to_string() } else { format!("{mark}  {text}") };
                        let summary = problems(app, h).map(|p| p.0);
                        fine = summary == Some(0);
                        match summary {
                            Some(0) => {
                                ui.label(RichText::new(format!("{}  All good", icon::CHECK_CIRCLE)).color(pal::OK()));
                            }
                            Some(n) => {
                                ui.label(RichText::new(format!("{}  {n} to look at", icon::WARNING)).color(pal::WARN()));
                            }
                            None => {}
                        }
                        if fine {
                            let open = app.pages.security.opened.contains(&h.id);
                            if ui.link(if open { "Hide details" } else { "Show details" }).clicked() && !app.pages.security.opened.remove(&h.id) {
                                app.pages.security.opened.insert(h.id.clone());
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let running = job.as_ref().is_some_and(|j| j.running());
                            if running {
                                ui.spinner();
                            } else if ui.button(if job.is_some() { "Check again" } else { "Check" }).clicked() {
                                check_ids.push(h.id.clone());
                            }
                            if ui.button(named(icon::USERS, "Users")).on_hover_text("Users, sudo and SSH keys on this server").clicked() {
                                manage = Some((h.clone(), crate::access::Tab::Users));
                            }
                            if ui.button(named(icon::WALL, "Firewall")).on_hover_text("See, add and remove firewall rules").clicked() {
                                manage = Some((h.clone(), crate::access::Tab::Firewall));
                            }
                            if ui.button(named(icon::KEY, "My keys")).on_hover_text("Keys that can log in as the user Burrow uses. Works without sudo.").clicked() {
                                read_keys_for = Some(h.id.clone());
                            }
                        });
                    });
                    if let Some(Err(e)) = latest(app, &h.id) {
                        ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
                    }
                    if let Some(Ok(r)) = latest(app, &h.id).filter(|_| !fine || app.pages.security.opened.contains(&h.id)) {
                        findings_ui(app, ui, h, &r);
                    }
                    authorized_ui(app, ui, h);
                });
            });
            ui.add_space(6.0);
        }
        if count == 0 {
            ui.label(RichText::new("Add a server first.").color(pal::MUTED()));
        }
    });
    for id in check_ids {
        start_check(app, &id);
    }
    if let Some((h, tab)) = manage {
        crate::access::open(app, &h, tab);
    }
    if let Some(id) = read_keys_for {
        if let Some(h) = host_of(app, &id) {
            let vault = app.vault.clone();
            let job = app.pages.security.keys.entry(id).or_default().clone();
            job.start(&app.shared.rt, &app.shared.ctx, read_keys(h, vault));
        }
    }
    dialogs(app, ui.ctx());
}

fn findings_ui(app: &mut App, ui: &mut egui::Ui, h: &Host, r: &Report) {
    let fixing = app.pages.security.fixing.get(&h.id).cloned();
    let busy = fixing.as_ref().is_some_and(|(_, j)| j.running()) || app.pages.security.reports.get(&h.id).is_some_and(|j| j.running());
    for f in findings(r, h) {
        ui.horizontal(|ui| {
            let (mark, color) = if f.ok {
                (icon::CHECK_CIRCLE, pal::OK())
            } else if f.critical {
                (icon::SHIELD_WARNING, pal::DANGER())
            } else {
                (icon::WARNING, pal::WARN())
            };
            ui.label(RichText::new(mark).color(color));
            ui.vertical(|ui| {
                ui.label(RichText::new(&f.title).color(pal::TEXT()));
                if !f.ok {
                    ui.label(RichText::new(&f.detail).size(11.5).color(pal::MUTED()));
                }
            });
            if let Some(fix) = f.fix {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(fix.label()).min_size(egui::Vec2::new(152.0, 26.0))).clicked() {
                        app.pages.security.confirm = Some((h.id.clone(), fix, r.clone()));
                    }
                });
            }
        });
    }
    if let Some((fix, j)) = fixing {
        if j.running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{}...", fix.label())).color(pal::ACCENT()));
            });
        }
        match j.result() {
            Some(Ok(m)) => {
                ui.label(RichText::new(format!("{}: {m}", fix.label())).size(12.5).color(pal::OK()));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("{}: {e}", fix.label())).size(12.5).color(pal::DANGER()));
            }
            None => {}
        }
    }
}

fn authorized_ui(app: &mut App, ui: &mut egui::Ui, h: &Host) {
    let Some(job) = app.pages.security.keys.get(&h.id).cloned() else { return };
    ui.add_space(4.0);
    ui.label(RichText::new("Keys that can log in as this user").strong().size(12.5).color(pal::TEXT()));
    if job.running() {
        ui.spinner();
        return;
    }
    match job.result() {
        Some(Err(e)) => {
            ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
        }
        Some(Ok(list)) => {
            if list.is_empty() {
                ui.label(RichText::new("No keys: only passwords work for this user.").size(12.0).color(pal::MUTED()));
            }
            let used = app.vault.keys.iter().find(|k| k.id == h.key_id).and_then(|k| key_blob(&k.public_key));
            for k in list {
                let known = app.vault.keys.iter().find(|x| key_blob(&x.public_key).as_deref() == Some(k.blob.as_str()));
                ui.horizontal(|ui| {
                    let (text, color) = match known {
                        Some(x) => (format!("{}  {} (one of your keys)", icon::KEY, x.name), pal::TEXT()),
                        None => (format!("{}  Unknown key {}", icon::QUESTION, if k.comment.is_empty() { k.kind.clone() } else { k.comment.clone() }), pal::WARN()),
                    };
                    ui.label(RichText::new(text).size(12.5).color(color)).on_hover_text(&k.fingerprint);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if used.as_deref() == Some(k.blob.as_str()) {
                            ui.label(RichText::new("Burrow logs in with this one").size(11.5).color(pal::MUTED()));
                        } else if crate::ui::small_button(ui, "Remove").clicked() {
                            app.pages.security.remove = Some((h.id.clone(), k.clone()));
                        }
                    });
                });
            }
        }
        None => {}
    }
    if let Some((hid, job)) = &app.pages.security.removing {
        if *hid == h.id {
            match job.result() {
                Some(Ok(m)) => {
                    ui.label(RichText::new(m).size(12.0).color(pal::OK()));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
                None => {}
            }
        }
    }
}

fn keys_card(app: &mut App, ui: &mut egui::Ui) {
    if app.vault.keys.is_empty() {
        return;
    }
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(format!("{}  Replace a key everywhere", icon::KEY)).strong().color(pal::TEXT()));
        ui.label(RichText::new("If a key may have leaked or is old, Burrow makes a new one, puts it on every server that uses the old key, checks it works and only then removes the old one.").size(12.0).color(pal::MUTED()));
        for k in app.vault.keys.clone() {
            let users = app.vault.hosts.iter().filter(|h| h.key_id == k.id).count();
            if users == 0 {
                continue;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}  used by {users} server{}", k.name, if users == 1 { "" } else { "s" })).color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = app.pages.security.rotating.as_ref().is_some_and(|j| j.running());
                    if ui.add_enabled(!busy, egui::Button::new("Replace")).clicked() {
                        app.pages.security.rotate = Some(k.id.clone());
                    }
                });
            });
        }
        if let Some(job) = &app.pages.security.rotating {
            if job.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Replacing the key on each server...");
                });
            }
            match job.result() {
                Some(Ok(list)) => {
                    for r in list {
                        let name = app.vault.host_by_id(&r.host_id).map(|h| h.display_name()).unwrap_or_default();
                        match r.result {
                            Ok(()) => ui.label(RichText::new(format!("{}  {name}: new key in use, old key removed", icon::CHECK_CIRCLE)).size(12.5).color(pal::OK())),
                            Err(e) => ui.label(RichText::new(format!("{}  {name}: {e}", icon::WARNING)).size(12.5).color(pal::DANGER())),
                        };
                    }
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                None => {}
            }
        }
    });
}

fn update_all_ui(app: &mut App, ui: &mut egui::Ui) {
    let Some(job) = app.pages.security.update_all.clone() else { return };
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Updating all servers").strong().color(pal::TEXT()));
            if job.running() {
                ui.spinner();
                ui.label(RichText::new("one at a time, production servers last").size(12.0).color(pal::MUTED()));
                if crate::ui::small_button(ui, "Stop").on_hover_text("Servers that were not started yet are left alone").clicked() {
                    app.pages.security.stop_updates.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !job.running() && crate::ui::small_button(ui, icon::X).clicked() {
                    app.pages.security.update_all = None;
                }
            });
        });
        if let Some(r) = job.result() {
            match r {
                Ok(list) => {
                    for (name, res) in list {
                        match res {
                            Ok(m) => ui.label(RichText::new(format!("{}  {name}: {m}", icon::CHECK_CIRCLE)).size(12.5).color(pal::OK())),
                            Err(e) => ui.label(RichText::new(format!("{}  {name}: {e}", icon::WARNING)).size(12.5).color(pal::DANGER())),
                        };
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
            }
        }
    });
    ui.add_space(8.0);
}

fn dialogs(app: &mut App, ctx: &egui::Context) {
    if let Some((id, fix, mut report)) = app.pages.security.confirm.take() {
        let Some(h) = host_of(app, &id) else { return };
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-fix", |ui| {
            kit::heading(ui, &format!("{} on {}", fix.label(), h.display_name()));
            ui.add_space(4.0);
            ui.label(fix.explain());
            if fix == Fix::Firewall {
                ui.add_space(6.0);
                ui.label(RichText::new("Keep reachable from outside:").strong().color(pal::TEXT()));
                ui.label(RichText::new(format!("{} (SSH, always)", report.ssh_port)).color(pal::MUTED()));
                let ssh_port = report.ssh_port;
                for p in report.ports.iter_mut().filter(|p| p.udp || p.number != ssh_port) {
                    let label = p.label();
                    ui.checkbox(&mut p.open, label);
                }
                ui.label(RichText::new("Databases and other internal services start unticked.").size(12.0).color(pal::MUTED()));
            }
            if h.production {
                ui.label(RichText::new("This is a production server.").color(pal::DANGER()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button(fix.label())).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            let report = report.clone();
            let job: Job<String> = Job::default();
            let vault = app.vault.clone();
            let (h2, v2, check_job) = (h.clone(), vault.clone(), recheck(app, &id));
            let (rt, ctx2) = (app.shared.rt.clone(), app.shared.ctx.clone());
            job.start(&app.shared.rt, &app.shared.ctx, async move {
                let r = apply(h2.clone(), v2.clone(), fix, report).await;
                if fix != Fix::Reboot {
                    check_job.start(&rt, &ctx2, check(h2, v2));
                }
                r
            });
            app.pages.security.fixing.insert(id.clone(), (fix, job));
        }
        if answer.is_none() {
            app.pages.security.confirm = Some((id, fix, report));
        }
    }
    if let Some((id, key)) = app.pages.security.remove.clone() {
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-remove-key", |ui| {
            kit::heading(ui, "Remove key");
            ui.add_space(4.0);
            ui.label(format!("Whoever has this key can no longer log in. Burrow keeps a copy of the old list in ~/.ssh/authorized_keys.burrow-bak.\n\n{} {}", key.kind, key.comment));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::danger_button("Remove")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            if let Some(h) = host_of(app, &id) {
                let vault = app.vault.clone();
                let list_job = app.pages.security.keys.entry(id.clone()).or_default().clone();
                let (rt, ctx2) = (app.shared.rt.clone(), app.shared.ctx.clone());
                let job = Job::default();
                job.start(&app.shared.rt, &app.shared.ctx, async move {
                    job::sh_ok(&h, &vault, &remove_key_cmd(&key.blob)?, 30).await?;
                    list_job.start(&rt, &ctx2, read_keys(h, vault));
                    Ok("Key removed.".to_string())
                });
                app.pages.security.removing = Some((id, job));
            }
        }
        if answer.is_some() {
            app.pages.security.remove = None;
        }
    }
    if app.pages.security.confirm_all {
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-update-all", |ui| {
            kit::heading(ui, "Update all servers");
            ui.add_space(4.0);
            let prod = app.vault.hosts.iter().filter(|h| h.production).count();
            ui.label(format!("Burrow installs waiting updates on all {} servers, one at a time{}. It stops at the first server where something goes wrong. Services may restart for a moment. Servers that need a restart are only marked, not restarted.", app.vault.hosts.len(), if prod > 0 { format!(", the {prod} production ones last") } else { String::new() }));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Update all")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            let job = Job::default();
            app.pages.security.stop_updates = Default::default();
            job.start(&app.shared.rt, &app.shared.ctx, update_all(app.vault.hosts.clone(), app.vault.clone(), app.pages.security.stop_updates.clone()));
            app.pages.security.update_all = Some(job);
        }
        if answer.is_some() {
            app.pages.security.confirm_all = false;
        }
    }
    if let Some(old_id) = app.pages.security.rotate.clone() {
        let mut answer = None;
        let old = app.vault.keys.iter().find(|k| k.id == old_id).cloned();
        let users: Vec<Host> = app.vault.hosts.iter().filter(|h| h.key_id == old_id).cloned().collect();
        crate::changes_page::modal(ctx, "security-replace-key", |ui| {
            kit::heading(ui, "Replace key");
            ui.add_space(4.0);
            ui.label(format!("Burrow creates a new key and puts it on {} server{}: {}. Where the new key works, the old one is removed from the server and Burrow switches to the new key. The old key stays under Security > Keys until you delete it.", users.len(), if users.len() == 1 { "" } else { "s" }, users.iter().map(|h| h.display_name()).collect::<Vec<_>>().join(", ")));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Replace")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            if let Some(old) = old {
                app.save_now();
                let job = Job::default();
                job.start(&app.shared.rt, &app.shared.ctx, rotate(users, app.vault.clone(), old));
                app.pages.security.rotating = Some(job);
            }
        }
        if answer.is_some() {
            app.pages.security.rotate = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_stays_in_place_while_it_is_checked_again() {
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &crate::ui_tests::vault(), App::new);
        s.app.page = crate::app::Page::Security;
        let bad = Report { password_login: Some(true), manager: "apt".into(), sudo: true, ..Default::default() };
        let job = recheck(&mut s.app, "h7");
        job.start(&s.app.shared.rt, &s.app.shared.ctx, async move { Ok(bad) });
        while job.running() {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.settle();
        let before = (s.need("server-7").y, s.need("to look at").y, s.need("server-1").y);
        recheck(&mut s.app, "h7").start(&s.app.shared.rt, &s.app.shared.ctx, std::future::pending());
        s.app.pages.security.order = None;
        s.settle();
        assert_eq!((s.need("server-7").y, s.need("to look at").y, s.need("server-1").y), before);
        s.click(s.need(Fix::Fail2ban.label()));
        assert!(s.app.pages.security.confirm.is_none());
    }

    #[test]
    fn servers_with_problems_come_first() {
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &crate::ui_tests::vault(), App::new);
        s.app.page = crate::app::Page::Security;
        let bad = Report { password_login: Some(true), ..Default::default() };
        let job: Job<Report> = Job::default();
        job.start(&s.app.shared.rt, &s.app.shared.ctx, async move { Ok(bad) });
        while job.running() {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.app.pages.security.reports.insert("h7".into(), job);
        s.settle();
        let y = |s: &crate::ui_tests::Screen<App>, t: &str| s.need(t).y;
        assert!(y(&s, "server-7") < y(&s, "server-1"));
        s.app.pages.security.filter = "server-11".into();
        s.settle();
        s.need("server-11");
        assert!(s.find("server-7").is_none());
    }
}
