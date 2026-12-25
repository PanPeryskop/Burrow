pub use burrow_core::branches::*;
use crate::app::App;
use crate::deploy;
use crate::job::Job;
use crate::model::AppDef;
use crate::ui::{self as kit, pal};
use egui::RichText;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    ask: Option<Ask>,
    checked: Option<Instant>,
    removing: Vec<(String, std::sync::Arc<deploy::Job>)>,
}

struct Ask {
    parent: AppDef,
    branches: Job<Vec<String>>,
    found: Option<std::result::Result<Vec<String>, String>>,
    branch: String,
    days: i64,
}

pub fn ask(app: &mut App, parent: &AppDef) {
    let branches = Job::default();
    let dir = PathBuf::from(&parent.local_path);
    branches.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || list(&dir)).await? });
    app.pages.branches.ask = Some(Ask { parent: parent.clone(), branches, found: None, branch: String::new(), days: 0 });
}

fn after(days: i64) -> String {
    match days {
        0 => "When I say so".into(),
        1 => "After 1 day".into(),
        d => format!("After {d} days"),
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(a) = app.pages.branches.ask.as_mut() else { return };
    if let Some(r) = a.branches.take() {
        a.branch = r.as_ref().ok().and_then(|b| b.first().cloned()).unwrap_or_default();
        a.found = Some(r);
    }
    let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    crate::changes_page::modal(ctx, "branch-preview", |ui| {
        kit::heading(ui, &format!("Preview a branch of {}", a.parent.name));
        ui.add_space(4.0);
        ui.label(RichText::new("Burrow puts the branch on the same server as a separate app on a free port. Open it from here through a tunnel. The running app is not touched.").color(pal::MUTED()));
        ui.add_space(10.0);
        match &a.found {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                ui.colored_label(pal::DANGER(), format!("Cannot read the branches: {e}"));
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.colored_label(pal::WARN(), "This project has no branches with commits yet.");
            }
            Some(Ok(list)) => {
                egui::Grid::new("branch-form").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label("Branch");
                    egui::ComboBox::from_id_salt("branch").width(270.0).height(260.0).selected_text(&a.branch).show_ui(ui, |ui| {
                        for b in list {
                            ui.selectable_value(&mut a.branch, b.clone(), b);
                        }
                    });
                    ui.end_row();
                    ui.label("Remove it");
                    egui::ComboBox::from_id_salt("branch-days").width(270.0).selected_text(after(a.days)).show_ui(ui, |ui| {
                        for d in [0, 1, 3, 7, 14] {
                            ui.selectable_value(&mut a.days, d, after(d));
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                if !a.parent.env.is_empty() {
                    ui.label(RichText::new(format!("{}  The preview gets the same variables as {}, so it uses the same database. Edit the preview to change them. Commands before and after a deploy are not copied.", egui_phosphor::regular::WARNING, a.parent.name)).size(12.5).color(pal::WARN()));
                }
                ui.label(RichText::new("Only committed files are sent.").size(12.5).color(pal::MUTED()));
            }
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            go = ui.add_enabled(!a.branch.is_empty(), kit::primary_button("Deploy preview")).clicked();
            close |= ui.button("Cancel").clicked();
        });
    });
    if go {
        let new = make(&a.parent, &a.branch, a.days, &app.vault.apps);
        app.pages.branches.ask = None;
        app.vault.apps.push(new.clone());
        app.save_now();
        let rt = app.shared.rt.clone();
        crate::apps_page::start_deploy(app, &new, &rt);
    } else if close {
        app.pages.branches.ask = None;
    }
}

pub fn tick(app: &mut App) {
    let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut app.pages.branches.removing).into_iter().partition(|(_, j)| j.is_done());
    app.pages.branches.removing = rest;
    for (id, j) in done {
        let Some(a) = app.vault.apps.iter().find(|a| a.id == id).cloned() else { continue };
        match j.result() {
            Some(Ok(_)) => {
                app.vault.apps.retain(|a| a.id != id);
                app.save();
                app.toast(format!("The preview {} was removed, because its time is up", a.name), true);
            }
            Some(Err(e)) => {
                app.toast(format!("Could not remove expired preview {}: {e}", a.name), false);
            }
            None => {}
        }
    }
    if !app.pages.branches.removing.is_empty() || app.pages.branches.checked.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) || app.started_at().elapsed() < Duration::from_secs(20) {
        return;
    }
    app.pages.branches.checked = Some(Instant::now());
    let now = crate::clock::unix();
    let over: Vec<AppDef> = app.vault.apps.iter().filter(|a| expired(a, now) && !crate::apps_page::is_busy(app, &a.id)).cloned().collect();
    for a in over {
        let Some(host) = app.vault.host_by_id(&a.host_id).cloned() else { continue };
        let (vault, id) = (app.vault.clone(), a.id.clone());
        let job = deploy::spawn(&app.shared.rt, &format!("Remove {}", a.name), |_| async move { crate::ssh::quietly(async move { deploy::remove(&host, &vault, &a, true).await }).await });
        app.pages.branches.removing.push((id, job));
    }
}
