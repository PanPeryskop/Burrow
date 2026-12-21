use crate::history;
use crate::app::App;
use crate::deploy::{self, Job};
use crate::model::{AppDef, AppKind, Host};
use crate::ssh::{self, SshHandle};
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use std::collections::HashMap;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct AppsState {
    edit: Option<AppEdit>,
    pub(crate) jobs: HashMap<String, Arc<Job>>,
    removing: HashMap<String, (String, Arc<Job>)>,
    open_log: Option<String>,
    pub confirm_remove: Option<(String, bool)>,
    plan: Option<Result<serde_json::Value, String>>,
    pick_folder: crate::job::Job<Option<std::path::PathBuf>>,
}

struct AppEdit {
    app: AppDef,
    is_new: bool,
    env_text: String,
}

fn env_to_text(env: &[(String, String)]) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

fn text_to_env(t: &str) -> Vec<(String, String)> {
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

fn kind_icon(k: AppKind) -> &'static str {
    match k {
        AppKind::Node => "\u{E1BC}",
        AppKind::Python => "\u{EAE8}",
        AppKind::Static => "\u{E288}",
        AppKind::Compose => "\u{E390}",
        AppKind::Auto => "\u{E398}",
    }
}

pub fn edit_new(app: &mut App, a: AppDef) {
    app.pages.apps.edit = Some(AppEdit { app: a, is_new: true, env_text: String::new() });
    app.pages.apps.plan = None;
}

pub fn apps_page(app: &mut App, ui: &mut egui::Ui) {
    let rt = app.shared.rt.clone();
    let done_removing: Vec<(String, String, std::result::Result<serde_json::Value, String>)> = app
        .pages
        .apps
        .removing
        .iter()
        .filter_map(|(id, (name, j))| j.result().map(|r| (id.clone(), name.clone(), r)))
        .collect();
    if !app.pages.apps.removing.is_empty() {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    for (id, name, res) in done_removing {
        app.pages.apps.removing.remove(&id);
        match res {
            Ok(_) => {
                app.vault.apps.retain(|x| x.id != id);
                app.pages.apps.jobs.remove(&id);
                app.save();
                app.toast(format!("Removed {name}"), true);
            }
            Err(e) => {
                app.toast(format!("Could not remove {name}: {e}"), false);
            }
        }
    }
    crate::pages::head(app, ui, "Deploy a project folder from this computer to a server. Burrow keeps it running, keeps old releases and rolls back a deploy that doesn't start.", |app, ui| {
        if app.pages.apps.edit.is_none() && ui.add(kit::primary_button("+ New app")).clicked() {
            app.pages.apps.edit = Some(AppEdit { app: AppDef { host_id: kit::only_server(&app.vault.hosts), ..Default::default() }, is_new: true, env_text: String::new() });
            app.pages.apps.plan = None;
        }
    });
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.pages.apps.edit.as_ref().is_some_and(|e| e.is_new) {
            editor(app, ui, &rt);
            ui.add_space(12.0);
        }
        if app.vault.apps.is_empty() && app.pages.apps.edit.is_none() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, "\u{E398}");
                ui.add_space(8.0);
                ui.label(RichText::new("No apps yet").size(17.0).strong().color(pal::TEXT()));
                ui.label(RichText::new("Add one here, or ask your AI assistant to deploy a project: it uses the same tools.").color(pal::MUTED()));
            });
        }
        let apps = app.vault.apps.clone();
        for a in &apps {
            if app.pages.apps.edit.as_ref().is_some_and(|e| !e.is_new && e.app.id == a.id) {
                editor(app, ui, &rt);
                ui.add_space(12.0);
                continue;
            }
            app_card(app, ui, a, &rt);
            ui.add_space(10.0);
        }
    });
    confirm_remove(app, ui, &rt);
    crate::branches::window(app, ui.ctx());
}

fn editor(app: &mut App, ui: &mut egui::Ui, rt: &tokio::runtime::Handle) {
    let hosts = app.vault.hosts.clone();
    let mut save = false;
    let mut deploy_after = false;
    let mut cancel = false;
    let mut show_plan = false;
    let copies: Vec<(String, String)> = app.vault.backups.iter().map(|b| (b.id.clone(), b.name.clone())).collect();
    if let Some(Ok(Some(p))) = app.pages.apps.pick_folder.take() {
        if let Some(ed) = app.pages.apps.edit.as_mut() {
            ed.app.local_path = p.to_string_lossy().to_string();
            if ed.app.name.trim().is_empty() {
                ed.app.name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            }
        }
    }
    let Some(ed) = app.pages.apps.edit.as_mut() else { return };
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, if ed.is_new { "New app" } else { "Edit app" });
        ui.add_space(6.0);
        let field_w = (ui.available_width() - 140.0).clamp(160.0, 320.0);
        egui::Grid::new("app-form").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label("Name");
            ui.add(kit::field(&mut ed.app.name).hint_text("my-api").desired_width(field_w));
            ui.end_row();
            ui.label("Server");
            kit::server_pick(ui, "app-host", field_w, &hosts, &mut ed.app.host_id);
            ui.end_row();
            ui.label("Project folder");
            ui.horizontal(|ui| {
                ui.add(kit::field(&mut ed.app.local_path).hint_text("C:\\code\\my-api").desired_width((field_w - 86.0).max(110.0)));
                if ui.button("Browse...").clicked() {
                    let fut = rfd::AsyncFileDialog::new().pick_folder();
                    app.pages.apps.pick_folder.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
                }
            });
            ui.end_row();
            ui.label("Type");
            egui::ComboBox::from_id_salt("app-kind").width(field_w).selected_text(ed.app.kind.label()).show_ui(ui, |ui| {
                for k in [AppKind::Auto, AppKind::Node, AppKind::Python, AppKind::Static, AppKind::Compose] {
                    ui.selectable_value(&mut ed.app.kind, k, k.label());
                }
            });
            ui.end_row();
            ui.label("Port");
            if ed.app.port == 0 {
                ui.label(RichText::new("Picked on the first deploy").color(pal::MUTED()));
            } else {
                ui.add(egui::DragValue::new(&mut ed.app.port).range(1..=65535));
            }
            ui.end_row();
            ui.label("Domain");
            ui.add(kit::field(&mut ed.app.domain).hint_text("optional: app.example.com").desired_width(field_w));
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Environment variables, one KEY=value per line").size(12.5).color(pal::MUTED()));
        ui.add(egui::TextEdit::multiline(&mut ed.env_text).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY).hint_text("DATABASE_URL=postgres://..."));
        let bad_env = ed.env_text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim().is_empty())).count();
        if bad_env > 0 {
            ui.label(RichText::new(format!("{bad_env} line{} without KEY=value will be skipped.", if bad_env == 1 { "" } else { "s" })).size(11.5).color(pal::WARN()));
        }
        egui::CollapsingHeader::new(RichText::new("Advanced").color(pal::MUTED())).id_salt("app-adv").show(ui, |ui| {
            egui::Grid::new("app-adv-grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                for (label, field, hint) in [
                    ("Install command", &mut ed.app.install_command, "detected, e.g. npm ci"),
                    ("Build command", &mut ed.app.build_command, "detected, e.g. npm run build"),
                    ("Start command", &mut ed.app.start_command, "detected, e.g. npm start (gets $PORT)"),
                    ("Folder on server", &mut ed.app.remote_dir, "~/apps/<name>"),
                    ("Health check path", &mut ed.app.health_path, "/ or e.g. /healthz"),
                    ("Run before start", &mut ed.app.before_command, "e.g. npx prisma migrate deploy"),
                    ("Run after start", &mut ed.app.after_command, "e.g. curl -s localhost:$PORT/warm-up"),
                ] {
                    ui.label(label);
                    ui.add(kit::field(field).hint_text(hint).desired_width(320.0));
                    ui.end_row();
                }
                ui.label("Backup first");
                let none = "No backup".to_string();
                let chosen = copies.iter().find(|c| c.0 == ed.app.backup_first).map(|c| &c.1).unwrap_or(&none);
                egui::ComboBox::from_id_salt("app-backup").width(320.0).selected_text(chosen).show_ui(ui, |ui| {
                    ui.selectable_value(&mut ed.app.backup_first, String::new(), &none);
                    for (id, n) in &copies {
                        ui.selectable_value(&mut ed.app.backup_first, id.clone(), n);
                    }
                })
                .response
                .on_hover_text("Made after the build and before the new version starts. If it fails, nothing is deployed. Add backups on the Backups page.");
                ui.end_row();
                ui.label("Reachable without a domain");
                ui.checkbox(&mut ed.app.listen_everywhere, "").on_hover_text("Python apps then answer on http://server:port for everyone the firewall lets in. Off: only through a domain or a tunnel.");
                ui.end_row();
                ui.label("Releases to keep");
                ui.add(egui::DragValue::new(&mut ed.app.keep_releases).range(2..=50));
                ui.end_row();
            });
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = !ed.app.name.trim().is_empty() && !ed.app.host_id.is_empty() && !ed.app.local_path.trim().is_empty();
            if ui.add_enabled(ready, kit::primary_button("Save and deploy")).clicked() {
                save = true;
                deploy_after = true;
            }
            if ui.add_enabled(ready, egui::Button::new("Save")).clicked() {
                save = true;
            }
            if ui.add_enabled(!ed.app.local_path.trim().is_empty(), egui::Button::new("Show plan")).clicked() {
                show_plan = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if show_plan {
            ed.app.env = text_to_env(&ed.env_text);
        }
    });
    if show_plan {
        let a = app.pages.apps.edit.as_ref().map(|e| e.app.clone()).unwrap_or_default();
        app.pages.apps.plan = Some(deploy::plan(&a).map_err(|e| e.to_string()));
    }
    if let Some(p) = &app.pages.apps.plan {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            match p {
                Ok(v) => {
                    ui.label(RichText::new(format!("Plan: {} ({} files, {})", v["kind"].as_str().unwrap_or(""), v["files"], v["size"].as_str().unwrap_or(""))).strong().color(pal::TEXT()));
                    for (i, s) in v["steps"].as_array().into_iter().flatten().enumerate() {
                        ui.label(RichText::new(format!("{}. {}", i + 1, s.as_str().unwrap_or(""))).size(12.5).color(pal::MUTED()));
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
            }
        });
    }
    if cancel {
        app.pages.apps.edit = None;
        app.pages.apps.plan = None;
    }
    if save {
        let Some(mut ed) = app.pages.apps.edit.take() else { return };
        ed.app.name = ed.app.name.trim().to_string();
        ed.app.env = text_to_env(&ed.env_text);
        match app.vault.apps.iter_mut().find(|a| a.id == ed.app.id) {
            Some(x) => *x = ed.app.clone(),
            None => app.vault.apps.push(ed.app.clone()),
        }
        app.save_now();
        app.pages.apps.plan = None;
        if deploy_after {
            start_deploy(app, &ed.app, rt);
        }
    }
}

fn host_of(app: &App, a: &AppDef) -> Option<Host> {
    app.vault.host_by_id(&a.host_id).cloned()
}

fn ask_production(app: &mut App, a: &AppDef, what: &'static str) -> bool {
    let Some(h) = host_of(app, a).filter(|h| h.production) else { return false };
    let (title, text, yes) = match what {
        "Deploy" => (format!("Deploy {} to production?", a.name), "The new version goes live as soon as it starts. If it doesn't start, Burrow brings the old one back.", "Deploy to production"),
        "Roll back" => (format!("Roll back {} on production?", a.name), "The previous release goes live. The database and files outside the app stay as they are now.", "Roll back"),
        "Restart" => (format!("Restart {} on production?", a.name), "People using it may see errors for a moment.", "Restart"),
        _ => (format!("Set up the domain of {} on production?", a.name), "Burrow changes the web server settings and opens ports in the firewall.", "Set up"),
    };
    app.confirm = Some(crate::confirm::Ask::new(title, text, yes, crate::confirm::Act::AppAction(Box::new(a.clone()), what)).items(crate::confirm::with_prod(&[h])));
    true
}

pub fn act_now(app: &mut App, a: &AppDef, what: &'static str) {
    let rt = app.shared.rt.clone();
    if what == "Deploy" {
        deploy_now(app, a, &rt);
    } else {
        run_action(app, a, &rt, what);
    }
}

pub fn start_deploy(app: &mut App, a: &AppDef, rt: &tokio::runtime::Handle) {
    if !ask_production(app, a, "Deploy") {
        deploy_now(app, a, rt);
    }
}

fn deploy_now(app: &mut App, a: &AppDef, rt: &tokio::runtime::Handle) {
    let Some(host) = host_of(app, a) else {
        app.toast("This app's server was deleted. Edit the app and pick one.", false);
        return;
    };
    let (vault, a2) = (app.vault.clone(), a.clone());
    let job = deploy::spawn(rt, &format!("Deploy {}", a.name), |job| deploy::deploy(job, host, vault, a2));
    app.pages.apps.jobs.insert(a.id.clone(), job);
    app.pages.apps.open_log = Some(a.id.clone());
}

pub fn is_busy(app: &App, id: &str) -> bool {
    app.pages.apps.jobs.get(id).is_some_and(|j| !j.is_done())
}

pub fn busy(app: &App) -> Vec<String> {
    app.pages.apps.jobs.values().filter(|j| !j.is_done()).map(|j| format!("{} is still running", j.title)).collect()
}

pub fn prepare(app: &mut App, id: &str) {
    let Some(a) = app.vault.apps.iter().find(|a| a.id == id).cloned() else { return };
    let rt = app.shared.rt.clone();
    run_action(app, &a, &rt, "Prepare");
}

fn needs(a: &AppDef) -> Vec<&'static str> {
    deploy::components_for(if a.kind == AppKind::Auto { a.detected_kind } else { a.kind }, !a.domain.trim().is_empty())
}

fn ask_prepare(app: &mut App, a: &AppDef) {
    let Some(h) = host_of(app, a) else { return };
    let parts = needs(a);
    let mut text = format!("Burrow installs what is missing of: {}. It works as root and adds software sources of the makers of these programs to the server.", parts.join(", "));
    if parts.contains(&"node") || parts.contains(&"docker") {
        text.push_str(" Node.js and Docker are installed by running their official setup scripts from the internet as root.");
    }
    if parts.contains(&"docker") {
        text.push_str(" Your login joins the docker group, which is as powerful as root.");
    }
    app.confirm = Some(crate::confirm::Ask::new("Prepare this server?", text, "Install", crate::confirm::Act::PrepareServer(a.id.clone())).items(crate::confirm::with_prod(&[h])));
}

/// Run a quick action as a job so the window never waits on the network.
fn run_action(app: &mut App, a: &AppDef, rt: &tokio::runtime::Handle, what: &'static str) {
    let Some(host) = host_of(app, a) else { return };
    let (vault, a2) = (app.vault.clone(), a.clone());
    let title = format!("{what} {}", a.name);
    let job = match what {
        "Status" => deploy::spawn(rt, &title, |job| async move {
            let v = deploy::status(&host, &vault, &a2).await?;
            deploy::tell(&v).into_iter().for_each(|l| job.log(l));
            Ok(v)
        }),
        "Logs" => deploy::spawn(rt, &title, |job| async move {
            let l = deploy::logs(&host, &vault, &a2, 200).await?;
            job.log(l);
            Ok(serde_json::json!({"shown": true}))
        }),
        "Changes" => deploy::spawn(rt, &title, |job| async move {
            let v = crate::release_diff::changes(&host, &vault, &a2).await?;
            for l in crate::release_diff::describe(&v) {
                job.log(l);
            }
            Ok(v)
        }),
        "Restart" => deploy::spawn(rt, &title, |job| async move {
            let v = deploy::restart(&host, &vault, &a2).await?;
            deploy::tell(&v).into_iter().for_each(|l| job.log(l));
            Ok(v)
        }),
        "Roll back" => deploy::spawn(rt, &title, |job| deploy::rollback(job, host, vault, a2, None)),
        "Expose" => deploy::spawn(rt, &title, |job| deploy::expose(job, host, vault, a2, true)),
        _ => {
            let comps: Vec<String> = needs(a).into_iter().map(String::from).collect();
            deploy::spawn(rt, &title, |job| deploy::prepare_server(job, host, vault, comps, false))
        }
    };
    app.pages.apps.jobs.insert(a.id.clone(), job);
    app.pages.apps.open_log = Some(a.id.clone());
}

fn app_card(app: &mut App, ui: &mut egui::Ui, a: &AppDef, rt: &tokio::runtime::Handle) {
    let production = host_of(app, a).is_some_and(|h| h.production);
    let host = host_of(app, a).map(|h| h.display_name()).unwrap_or_else(|| "server deleted".into());
    let kind = if a.kind == AppKind::Auto { a.detected_kind } else { a.kind };
    let job = app.pages.apps.jobs.get(&a.id).cloned();
    let removing = app.pages.apps.removing.contains_key(&a.id);
    let busy = removing || job.as_ref().is_some_and(|j| !j.is_done());
    let mut action: Option<&'static str> = None;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            kit::avatar(ui, kind_icon(kind), pal::ACCENT(), 38.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&a.name).strong().size(15.0).color(pal::TEXT()));
                    if production {
                        kit::prod_badge(ui);
                    }
                });
                let mut sub = format!("{host}  ·  {}  ·  port {}", if kind == AppKind::Auto { "type detected on deploy" } else { kind.label() }, if a.port == 0 { "picked on deploy".to_string() } else { a.port.to_string() });
                if !a.domain.is_empty() {
                    sub.push_str(&format!("  ·  {}", a.domain));
                }
                ui.label(RichText::new(sub).size(12.5).color(pal::MUTED()));
                if !a.branch.is_empty() {
                    let until = if a.remove_at > 0 { format!("  ·  {}", crate::branches::left(a.remove_at, crate::clock::unix())) } else { String::new() };
                    ui.label(RichText::new(format!("{}  Preview of the branch {}{until}", egui_phosphor::regular::GIT_BRANCH, a.branch)).size(12.5).color(pal::ACCENT()));
                }
                let (status, color) = if a.last_status.is_empty() {
                    ("Not deployed yet".to_string(), pal::MUTED())
                } else if a.last_status.starts_with("ok") {
                    (format!("Running release {}  ·  deployed {}", a.current_release, a.last_deploy), pal::OK())
                } else {
                    (format!("Last deploy failed  ·  {}", a.last_deploy), pal::DANGER())
                };
                ui.label(RichText::new(status).size(12.5).color(color));
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui.add(kit::primary_button("\u{E092}  Deploy")).clicked() {
                    action = Some("Deploy");
                }
                if ui.button(format!("{}  Changes", egui_phosphor::regular::GIT_DIFF)).on_hover_text("Show which files and packages the next deploy would change").clicked() {
                    action = Some("Changes");
                }
                if !a.current_release.is_empty() && ui.button(format!("{}  Open", egui_phosphor::regular::ARROW_SQUARE_OUT)).on_hover_text(if a.domain.is_empty() { "Open it in the browser through a tunnel" } else { "Open it in the browser" }).clicked() {
                    action = Some("Open");
                }
                for (label, icon) in [("Logs", "\u{EB7A}"), ("Restart", "\u{E036}")] {
                    if ui.button(format!("{icon}  {label}")).clicked() {
                        action = Some(label);
                    }
                }
                if ui.button("\u{E3B4}  Edit").clicked() {
                    action = Some("Edit");
                }
                crate::ui::menu_button(ui, "More  \u{E136}", |ui| {
                    ui.set_min_width(210.0);
                    let mut item = |ui: &mut egui::Ui, text: String, tip: &str, what: &'static str| {
                        if ui.button(text).on_hover_text(tip).clicked() {
                            action = Some(what);
                            ui.close();
                        }
                    };
                    item(ui, "\u{E2CE}  Status".into(), "Is it running, since when and which release", "Status");
                    item(ui, "\u{E1A0}  Roll back".into(), "Go back to the previous release", "Roll back");
                    if a.branch.is_empty() {
                        item(ui, format!("{}  Preview a branch...", egui_phosphor::regular::GIT_BRANCH), "Run a git branch next to this app, on another port", "Branch");
                    }
                    if !a.domain.is_empty() {
                        item(ui, "\u{E288}  Set up domain".into(), "Point the domain at the app with HTTPS (Caddy) and open ports 80/443", "Expose");
                    }
                    item(ui, "\u{E272}  Prepare server".into(), "Install what this app needs (node and pm2, caddy or docker). Needs root or sudo.", "Prepare");
                    ui.separator();
                    if ui.button(RichText::new("\u{E4A6}  Remove").color(pal::DANGER())).clicked() {
                        action = Some("Remove");
                        ui.close();
                    }
                });
            });
            if let Some(j) = job.as_ref().filter(|_| busy) {
                ui.spinner();
                if ui.add_enabled(j.can_stop(), egui::Button::new(format!("{}  Stop", egui_phosphor::regular::STOP))).on_hover_text("Stop before the new version goes live. The old one keeps running.").on_disabled_hover_text("Too late to stop, or stopping already").clicked() {
                    j.stop();
                }
            }
        });
        if let Some(j) = &job {
            let open = app.pages.apps.open_log.as_deref() == Some(a.id.as_str());
            let head = match (j.is_done(), j.result()) {
                (false, _) => format!("{}: running...", j.title),
                (true, Some(Ok(_))) => format!("{}: done", j.title),
                (true, _) => format!("{}: failed", j.title),
            };
            let color = match j.result() {
                Some(Err(_)) => pal::DANGER(),
                Some(Ok(_)) => pal::OK(),
                None => pal::ACCENT(),
            };
            ui.add_space(6.0);
            if ui.add(egui::Label::new(RichText::new(format!("{}  {head}", if open { "\u{E136}" } else { "\u{E13A}" })).color(color)).sense(egui::Sense::click())).clicked() {
                app.pages.apps.open_log = if open { None } else { Some(a.id.clone()) };
            }
            if open {
                egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(260.0).stick_to_bottom(true).id_salt(("job-log", &a.id)).show(ui, |ui| {
                        let lines = j.lines();
                        for l in lines.iter().skip(lines.len().saturating_sub(400)) {
                            let c = if l.starts_with('>') { pal::ACCENT() } else if l.starts_with("FAILED") { pal::DANGER() } else { pal::MUTED() };
                            ui.label(RichText::new(l).monospace().size(12.0).color(c));
                        }
                        if let Some(Err(e)) = j.result() {
                            ui.label(RichText::new(e).monospace().size(12.0).color(pal::DANGER()));
                        }
                    });
                });
                if busy {
                    ui.ctx().request_repaint_after(Duration::from_millis(300));
                }
            }
        }
    });
    match action {
        Some("Deploy") => start_deploy(app, a, rt),
        Some("Edit") => {
            app.pages.apps.edit = Some(AppEdit { env_text: env_to_text(&a.env), app: a.clone(), is_new: false });
            app.pages.apps.plan = None;
        }
        Some("Prepare") => ask_prepare(app, a),
        Some("Branch") => crate::branches::ask(app, a),
        Some("Open") if !a.domain.trim().is_empty() => ui.ctx().open_url(egui::OpenUrl::new_tab(format!("https://{}", a.domain.trim()))),
        Some("Open") => {
            if let Some(h) = host_of(app, a) {
                app.forward_port(&h, a.port, "/");
            }
        }
        Some("Remove") => app.pages.apps.confirm_remove = Some((a.id.clone(), !a.branch.is_empty())),
        Some(what) if matches!(what, "Roll back" | "Restart" | "Expose") && ask_production(app, a, what) => {}
        Some(what) => run_action(app, a, rt, what),
        None => {}
    }
}

fn confirm_remove(app: &mut App, ui: &mut egui::Ui, rt: &tokio::runtime::Handle) {
    let Some((id, mut delete_files)) = app.pages.apps.confirm_remove.clone() else { return };
    let Some(a) = app.vault.apps.iter().find(|a| a.id == id).cloned() else {
        app.pages.apps.confirm_remove = None;
        return;
    };
    let mut close = false;
    let mut go = false;
    crate::changes_page::modal(ui.ctx(), "remove-app", |ui| {
        kit::heading(ui, "Remove app");
        ui.add_space(4.0);
        ui.label(format!("Stop “{}” on the server and remove it from Burrow?", a.name));
        ui.checkbox(&mut delete_files, "Also delete its files on the server");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(kit::danger_button("Remove")).clicked() {
                go = true;
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        });
    });
    app.pages.apps.confirm_remove = if close || go { None } else { Some((id.clone(), delete_files)) };
    if go {
        if let Some(host) = host_of(app, &a) {
            let (vault, a2, ctx) = (app.vault.clone(), a.clone(), ui.ctx().clone());
            let j = deploy::spawn(rt, "Remove", |_job| async move {
                let res = deploy::remove(&host, &vault, &a2, delete_files).await;
                ctx.request_repaint();
                res
            });
            app.pages.apps.removing.insert(id.clone(), (a.name.clone(), j));
        } else {
            app.vault.apps.retain(|x| x.id != id);
            app.pages.apps.jobs.remove(&id);
            app.save();
            app.toast(format!("Removed {}", a.name), true);
        }
    }
}

// ---------- Monitor ----------

#[derive(Clone)]
enum Stat {
    Loading,
    Ok { load: f32, cpus: u32, mem: (u64, u64), disk: (u64, u64), uptime: u64 },
    Err(String),
}

#[derive(Default)]
pub struct MonitorState {
    stats: Arc<Mutex<HashMap<String, Stat>>>,
    conns: Arc<Mutex<HashMap<String, (Arc<SshHandle>, Instant)>>>,
    busy: Arc<Mutex<std::collections::HashSet<String>>>,
    last: Option<Instant>,
}

fn refresh(app: &mut App) {
    let st = &mut app.pages.monitor;
    st.last = Some(Instant::now());
    let hosts: Vec<Host> = app.vault.hosts.clone();
    let vault = app.vault.clone();
    let (stats, conns, busy, ctx) = (st.stats.clone(), st.conns.clone(), st.busy.clone(), app.shared.ctx.clone());
    {
        let valid: std::collections::HashSet<String> = hosts.iter().map(ssh::login_key).collect();
        conns.lock().retain(|k, (h, used)| valid.contains(k) && !h.is_closed() && used.elapsed() < Duration::from_secs(300));
        let mut s = stats.lock();
        for h in &hosts {
            s.entry(h.id.clone()).or_insert(Stat::Loading);
        }
    }
    for h in hosts {
        if !busy.lock().insert(h.id.clone()) {
            continue;
        }
        let (stats, conns, busy, ctx, vault, events) = (stats.clone(), conns.clone(), busy.clone(), ctx.clone(), vault.clone(), app.shared.events.clone());
        app.shared.rt.spawn(async move {
            let res: anyhow::Result<Stat> = async {
                let key = ssh::login_key(&h);
                let cached = {
                    let mut map = conns.lock();
                    map.get_mut(&key).filter(|(x, _)| !x.is_closed()).map(|(x, used)| {
                        *used = Instant::now();
                        x.clone()
                    })
                };
                let handle = match cached {
                    Some(x) => x,
                    None => {
                        let conn = tokio::time::timeout(Duration::from_secs(20), ssh::connect(&h, &vault)).await.map_err(|_| anyhow::anyhow!("timed out"))??;
                        if conn.new_known.is_some() {
                            let _ = events.send(ssh::AppEvent::Connected { host: h.clone(), known: conn.new_known.clone(), kind: "Monitor", by_agent: false });
                        }
                        let x = Arc::new(conn.handle);
                        conns.lock().insert(key, (x.clone(), Instant::now()));
                        x
                    }
                };
                let r = ssh::exec(&handle, history::STATS_CMD, Duration::from_secs(15), None).await?;
                let (s, uptime) = history::parse(&r.stdout).ok_or_else(|| anyhow::anyhow!("not a Linux server (no /proc)"))?;
                let hid = h.id.clone();
                let _ = tokio::task::spawn_blocking(move || history::record(&hid, &s)).await;
                Ok(Stat::Ok { load: s.load, cpus: s.cpus, mem: s.mem, disk: s.disk, uptime })
            }
            .await;
            stats.lock().insert(h.id.clone(), res.unwrap_or_else(|e| Stat::Err(e.to_string())));
            busy.lock().remove(&h.id);
            ctx.request_repaint();
        });
    }
}

fn bar(ui: &mut egui::Ui, label: &str, frac: f32, detail: String) {
    let frac = frac.clamp(0.0, 1.0);
    let color = if frac < 0.7 { pal::OK() } else if frac < 0.9 { pal::WARN() } else { pal::DANGER() };
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), egui::Sense::hover());
    ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.5), pal::MUTED());
    ui.painter().text(row.right_center(), egui::Align2::RIGHT_CENTER, detail, egui::FontId::proportional(12.0), pal::TEXT());
    let left = row.left() + 62.0;
    let right = row.right() - 134.0;
    if right - left > 8.0 {
        let rect = egui::Rect::from_min_max(egui::pos2(left, row.center().y - 3.5), egui::pos2(right, row.center().y + 3.5));
        ui.painter().rect_filled(rect, 3.5, pal::TOP());
        if frac > 0.0 {
            let w = (rect.width() * frac).max(7.0).min(rect.width());
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(w, rect.height())), 3.5, color);
        }
    }
}

pub fn monitor_page(app: &mut App, ui: &mut egui::Ui) {
    let due = app.pages.monitor.last.map(|t| t.elapsed() > Duration::from_secs(15)).unwrap_or(true);
    if due && !app.vault.hosts.is_empty() {
        refresh(app);
    }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    crate::pages::head(app, ui, "Load, memory and disk of every saved server, refreshed every 15 seconds while this page is open.", |app, ui| {
        if ui.button("\u{E036}  Refresh").clicked() {
            app.pages.monitor.last = None;
        }
        if ui.button(format!("{}  Status page", egui_phosphor::regular::BROADCAST)).on_hover_text("Make a simple web page that says what works").clicked() {
            crate::status_page::open(app);
        }
    });
    crate::status_page::window(app, ui.ctx());
    let stats = app.pages.monitor.stats.lock().clone();
    let hosts = app.vault.hosts.clone();
    let mut open_disk: Option<Host> = None;
    let mut open_history: Option<Host> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let w = ui.available_width();
        let cols = ((w + 12.0) / 340.0).floor().max(1.0);
        let card_w = ((w - 12.0 * (cols - 1.0)) / cols).floor();
        for row in hosts.chunks(cols as usize) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for h in row {
                    kit::card_frame().show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 5.0);
                            ui.spacing_mut().interact_size.y = 20.0;
                            ui.set_width(card_w - 28.0);
                            ui.set_min_height(125.0);
                            ui.horizontal(|ui| {
                                kit::avatar(ui, &h.initials(), kit::host_color(h), 28.0);
                                ui.label(RichText::new(h.display_name()).strong().color(pal::TEXT()));
                                if h.production {
                                    kit::prod_badge(ui);
                                }
                            });
                            ui.add_space(6.0);
                            match stats.get(&h.id).cloned().unwrap_or(Stat::Loading) {
                                Stat::Loading => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(RichText::new("Connecting...").color(pal::MUTED()));
                                    });
                                }
                                Stat::Err(e) => {
                                    ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
                                }
                                Stat::Ok { load, cpus, mem, disk, uptime } => {
                                    let h_ = crate::files::human_size;
                                    bar(ui, "CPU", load / cpus.max(1) as f32, format!("{load:.2} / {cpus} cores"));
                                    bar(ui, "Memory", mem.1 as f32 / mem.0.max(1) as f32, format!("{} / {}", h_(mem.1), h_(mem.0)));
                                    bar(ui, "Disk", disk.1 as f32 / disk.0.max(1) as f32, format!("{} / {}", h_(disk.1), h_(disk.0)));
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("Up {} d {} h", uptime / 86400, (uptime % 86400) / 3600)).size(12.0).color(pal::MUTED()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            let full = disk.1 as f32 / disk.0.max(1) as f32 > 0.8;
                                            let text = RichText::new(format!("{}  What fills the disk", egui_phosphor::regular::HARD_DRIVES)).size(12.0);
                                            if ui.add(egui::Button::new(if full { text.color(pal::WARN()) } else { text }).frame(false)).clicked() {
                                                open_disk = Some(h.clone());
                                            }
                                            if ui.add(egui::Button::new(RichText::new(egui_phosphor::regular::CHART_LINE).size(14.0)).frame(false)).on_hover_text("History of the last 30 days").clicked() {
                                                open_history = Some(h.clone());
                                            }
                                        });
                                    });
                                    if let Some(d) = history::full_in(&h.id).filter(|d| *d < 30.0) {
                                        ui.label(RichText::new(format!("{}  {}", egui_phosphor::regular::WARNING, history::forecast_text(d))).size(12.0).color(pal::WARN()));
                                    }
                                }
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
        }
        if hosts.is_empty() {
            ui.label(RichText::new("Add a server first.").color(pal::MUTED()));
        }
        ui.add_space(12.0);
        crate::alerts::card(app, ui);
        ui.add_space(12.0);
        certs_card(app, ui);
    });
    if let Some(h) = open_disk {
        crate::disk::open(app, &h);
    }
    if let Some(h) = open_history {
        history::open(app, &h);
    }
}

fn certs_card(app: &mut App, ui: &mut egui::Ui) {
    let (results, checking, at) = {
        let w = app.certs.lock();
        (w.results.clone(), w.checking, w.at)
    };
    let domains = crate::certs::domains(&app.vault);
    let mut remove: Option<String> = None;
    let mut add = false;
    let mut check = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            kit::heading(ui, "Certificates");
            if checking {
                ui.spinner();
            } else if let Some(t) = at.filter(|_| !domains.is_empty()) {
                let mins = t.elapsed().as_secs() / 60;
                ui.label(RichText::new(if mins < 1 { "checked just now".to_string() } else { format!("checked {mins} min ago") }).size(12.0).color(pal::MUTED()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!checking && !domains.is_empty(), egui::Button::new(format!("{}  Check now", egui_phosphor::regular::ARROW_CLOCKWISE))).clicked() {
                    check = true;
                }
            });
        });
        ui.label(RichText::new(format!("Burrow checks the HTTPS certificates of your apps' domains and the ones you add, from this computer, twice a day, and warns you {} days before one expires.", crate::certs::WARN_DAYS)).size(12.0).color(pal::MUTED()));
        ui.add_space(8.0);
        let watched: Vec<String> = app.vault.settings.watched_domains.clone();
        for d in &domains {
            let r = results.iter().find(|r| &r.domain == d);
            let dom_w = (ui.available_width() * 0.36).clamp(110.0, 260.0);
            ui.horizontal(|ui| {
                let (text, color) = match r {
                    None => ("not checked yet".to_string(), pal::MUTED()),
                    Some(r) => match (&r.error, r.days_left()) {
                        (Some(e), _) => (e.clone(), pal::DANGER()),
                        (_, Some(n)) if r.problem.is_some() && n >= 0 => (format!("{} · {n} days left", r.problem.clone().unwrap_or_default()), pal::DANGER()),
                        (_, Some(n)) if n < 0 => (format!("expired {} days ago", -n), pal::DANGER()),
                        (_, Some(n)) if n < crate::certs::WARN_DAYS => (format!("expires in {n} days"), pal::DANGER()),
                        (_, Some(n)) if n < 30 => (format!("{n} days left"), pal::WARN()),
                        (_, Some(n)) => (format!("{n} days left"), pal::OK()),
                        _ => ("unknown".to_string(), pal::MUTED()),
                    },
                };
                ui.label(RichText::new("\u{25CF}").color(color));
                ui.allocate_ui_with_layout(Vec2::new(dom_w, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(dom_w);
                    ui.add(egui::Label::new(RichText::new(d).monospace().size(12.5).color(pal::TEXT())).truncate());
                });
                let from_app = app.vault.apps.iter().any(|a| crate::certs::clean_domain(&a.domain).map(|(h, _)| h) == crate::certs::clean_domain(d).map(|(h, _)| h));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if from_app {
                        ui.label(RichText::new("from Apps").size(11.5).color(pal::MUTED()));
                    } else if watched.iter().any(|w| crate::certs::clean_domain(w).map(|(h, p)| if p == 443 { h } else { format!("{h}:{p}") }).as_deref() == Some(d.as_str())) && kit::ghost(ui, egui::Button::new(RichText::new("\u{00D7}").size(14.0)).frame(false)).on_hover_text("Stop watching").clicked() {
                        remove = Some(d.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let status = if let Some(e) = r.and_then(|r| r.expires) {
                            format!("{text}  {}", crate::clock::text_of(e, "until %Y-%m-%d"))
                        } else {
                            text
                        };
                        ui.add(egui::Label::new(RichText::new(status).size(12.5).color(color)).truncate());
                    });
                });
            });
        }
        if domains.is_empty() {
            ui.label(RichText::new("No domains yet. Add one below, or give an app a domain on the Apps page.").size(12.5).color(pal::MUTED()));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let r = ui.add(kit::field(&mut app.pages.cert_input).hint_text("example.com").desired_width(240.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let valid = crate::certs::clean_domain(&app.pages.cert_input).is_some();
            if ui.add_enabled(valid, egui::Button::new(format!("{}  Watch domain", egui_phosphor::regular::PLUS))).clicked() || (enter && valid) {
                add = true;
            }
        });
    });
    if let Some(d) = remove {
        app.vault.settings.watched_domains.retain(|w| crate::certs::clean_domain(w).map(|(h, p)| if p == 443 { h } else { format!("{h}:{p}") }).as_deref() != Some(d.as_str()));
        app.dirty = true;
    }
    if add {
        let d = app.pages.cert_input.trim().to_string();
        app.pages.cert_input.clear();
        if !app.vault.settings.watched_domains.contains(&d) {
            app.vault.settings.watched_domains.push(d);
            app.dirty = true;
        }
        check = true;
    }
    if check {
        crate::certs::run(&app.certs, ui.ctx(), crate::certs::domains(&app.vault));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn env_text_round_trip() {
        let env = super::text_to_env("A=1\n# comment\n\nB = two words\nbad line");
        assert_eq!(env, vec![("A".into(), "1".into()), ("B".into(), "two words".into())]);
        assert_eq!(super::env_to_text(&env), "A=1\nB=two words");
    }
}
