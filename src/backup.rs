pub use burrow_core::backup::*;
use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{BackupJob, BackupKind};
use crate::sealed::{self};
use crate::ui::{self as kit, pal};
use anyhow::anyhow;
use egui::RichText;
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct BackupState {
    pub lock_window: Option<LockWindow>,
    pub running: Arc<Mutex<std::collections::HashSet<String>>>,
    pub stop: Arc<tokio::sync::watch::Sender<String>>,
    pub done: Arc<Mutex<Vec<Finished>>>,
    pub edit: Option<BackupJob>,
    pub found: Job<Vec<Found>>,
    pub restore: Option<(BackupJob, Vec<(PathBuf, u64, String)>, Option<PathBuf>)>,
    pub restore_list: Job<(BackupJob, Vec<(PathBuf, u64, String)>)>,
    pub pick_dir: Job<Option<PathBuf>>,
    pub pick_restore_file: Job<Option<PathBuf>>,
    pub restoring: Job<String>,
    pub no_safety_copy: bool,
    pub checked_at: Option<Instant>,
    pub delete: Option<String>,
}

pub fn start(app: &mut App, job: &BackupJob, scheduled: bool) {
    let st = &app.pages.backups;
    if !st.running.lock().insert(job.id.clone()) {
        return;
    }
    let Some(host) = app.vault.host_by_id(&job.host_id).cloned() else {
        st.running.lock().remove(&job.id);
        return;
    };
    st.stop.send_replace(String::new());
    let mut stopped = st.stop.subscribe();
    let (running, done, ctx, vault, job) = (st.running.clone(), st.done.clone(), app.shared.ctx.clone(), app.vault.clone(), job.clone());
    app.shared.rt.spawn(async move {
        let work = run(job.clone(), host, vault);
        let work = async move { if scheduled { crate::ssh::quietly(work).await } else { work.await } };
        let r = tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(6 * 3600), work) => r.unwrap_or_else(|_| Err(anyhow!("Took longer than 6 hours"))),
            _ = stopped.wait_for(|id| *id == job.id) => Err(anyhow!("Stopped by you")),
        };
        let (ok, note) = match r {
            Ok(n) => (true, n),
            Err(e) => (false, e.to_string()),
        };
        running.lock().remove(&job.id);
        done.lock().push(Finished { id: job.id.clone(), ok, note, scheduled });
        ctx.request_repaint();
    });
}

pub fn tick(app: &mut App) {
    let finished: Vec<Finished> = std::mem::take(&mut *app.pages.backups.done.lock());
    for f in finished {
        let (name, failed_before) = app.vault.backups.iter().find(|j| j.id == f.id).map(|j| (j.name.clone(), !j.last_ok && !j.last_at.is_empty())).unwrap_or_default();
        if let Some(j) = app.vault.backups.iter_mut().find(|j| j.id == f.id) {
            j.last_at = crate::model::now();
            j.last_ok = f.ok;
            j.last_note = f.note.clone();
        }
        app.save();
        if f.ok {
            if !f.scheduled {
                app.toast(format!("Backup {name}: {}", f.note), true);
            }
        } else if !(f.scheduled && failed_before) {
            app.toast(format!("Backup {name} failed: {}", f.note), false);
            if f.scheduled {
                crate::alerts::notify(&format!("Burrow: backup {name} failed"), &f.note);
            }
        }
    }
    if app.pages.backups.checked_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
        return;
    }
    if app.started_at().elapsed() < Duration::from_secs(20) {
        return;
    }
    app.pages.backups.checked_at = Some(Instant::now());
    let now = crate::clock::now();
    let jobs: Vec<BackupJob> = app.vault.backups.iter().filter(|j| due(j, now)).cloned().collect();
    for j in jobs {
        start(app, &j, true);
    }
}

fn every_label(h: u32) -> String {
    match h {
        0 => "Only when I click".into(),
        24 => "Every day".into(),
        168 => "Every week".into(),
        h => format!("Every {h} hours"),
    }
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    crate::pages::head(app, ui, "Copies of your databases and folders, saved on this computer. Scheduled ones run while Burrow is open, and catch up when it starts.", |app, ui| {
        if ui.add(kit::primary_button("+ New backup")).clicked() {
            let host_id = app.vault.hosts.first().map(|h| h.id.clone()).unwrap_or_default();
            app.pages.backups.edit = Some(BackupJob { host_id, ..Default::default() });
            app.pages.backups.found.reset();
        }
    });
    if let Some(Ok(Some(p))) = app.pages.backups.pick_dir.take() {
        app.vault.settings.backup_dir = p.to_string_lossy().to_string();
        app.save();
    }
    if let Some(Ok((j, list))) = app.pages.backups.restore_list.take() {
        app.pages.backups.restoring.reset();
        app.pages.backups.restore = Some((j, list, None));
    }
    let dir = root(&app.vault);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{}  Saved in {}", icon::FOLDER, dir.display())).size(12.5).color(pal::MUTED()));
        if ui.button("Change").clicked() {
            let fut = rfd::AsyncFileDialog::new().pick_folder();
            app.pages.backups.pick_dir.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
        }
        if ui.button("Open").clicked() {
            let dir_copy = dir.clone();
            app.shared.rt.spawn_blocking(move || {
                let _ = std::fs::create_dir_all(&dir_copy);
                crate::files::open_with_system(&dir_copy.to_string_lossy());
            });
        }
    });
    ui.horizontal(|ui| {
        let mut on = app.vault.backup_lock.on;
        if ui.checkbox(&mut on, "Encrypt new copies").changed() {
            if on {
                app.pages.backups.lock_window = Some(LockWindow { key: app.vault.backup_lock.keys.first().cloned().unwrap_or_else(sealed::new_key), turn_on: true, ..Default::default() });
            } else {
                app.vault.backup_lock.on = false;
                app.save();
            }
        }
        if app.vault.backup_lock.keys.is_empty() {
            if crate::ui::small_button(ui, "I have a recovery key").clicked() {
                app.pages.backups.lock_window = Some(LockWindow { turn_on: false, ..Default::default() });
            }
        } else if crate::ui::small_button(ui, format!("{}  Recovery key", icon::KEY)).clicked() {
            app.pages.backups.lock_window = Some(LockWindow { key: app.vault.backup_lock.keys[0].clone(), ..Default::default() });
        }
    });
    match (app.vault.backup_lock.on, cloud_folder(&dir)) {
        (true, _) => ui.label(RichText::new("New copies can be opened only with your recovery key. Older copies in the folder stay as they are.").size(12.0).color(pal::MUTED())),
        (false, Some(cloud)) => ui.label(RichText::new(format!("{}  These files are not encrypted and this folder is copied to {cloud}. Encrypt them or pick a folder outside it if the data is private.", icon::WARNING)).size(12.0).color(pal::WARN())),
        (false, None) => ui.label(RichText::new("The files are not encrypted: anyone who can open this folder can read them.").size(12.0).color(pal::MUTED())),
    };
    ui.add_space(10.0);
    let running = app.pages.backups.running.lock().clone();
    let mut go: Option<BackupJob> = None;
    let mut restore_of: Option<BackupJob> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        editor(app, ui);
        if app.vault.backups.is_empty() && app.pages.backups.edit.is_none() {
            ui.label(RichText::new("No backups yet. Click New backup, pick a server and Burrow finds its databases for you.").color(pal::MUTED()));
        }
        for j in app.vault.backups.clone() {
            let host = app.vault.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_else(|| "missing server".into());
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let ic = if j.kind == BackupKind::Folder { icon::FOLDER } else { icon::DATABASE };
                    kit::avatar(ui, ic, pal::ACCENT(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 300.0).max(140.0));
                        ui.label(RichText::new(&j.name).strong().color(pal::TEXT()));
                        let place = if j.container.is_empty() { String::new() } else { format!(" in container {}", j.container) };
                        ui.label(RichText::new(format!("{} {}{place} on {host} · {} · keeps {}", j.kind.label(), j.target, every_label(j.every_hours).to_lowercase(), j.keep)).size(12.0).color(pal::MUTED()));
                        if running.contains(&j.id) {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Backing up...").size(12.0).color(pal::ACCENT()));
                                if crate::ui::small_button(ui, "Stop").clicked() {
                                    app.pages.backups.stop.send_replace(j.id.clone());
                                }
                            });
                        } else if !j.last_at.is_empty() {
                            let (c, mark) = if j.last_ok { (pal::OK(), icon::CHECK_CIRCLE) } else { (pal::DANGER(), icon::WARNING) };
                            ui.label(RichText::new(format!("{mark}  {}: {}", &j.last_at[..j.last_at.len().min(16)], j.last_note)).size(12.0).color(c));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        crate::ui::menu_button(ui, icon::DOTS_THREE_VERTICAL, |ui| {
                            if ui.button(format!("{}  Open the folder with copies", icon::FOLDER_OPEN)).clicked() {
                                let d = folder(&app.vault, &j);
                                let _ = std::fs::create_dir_all(&d);
                                crate::files::open_with_system(&d.to_string_lossy());
                                ui.close();
                            }
                            if ui.button("\u{E3B4}  Edit").clicked() {
                                app.pages.backups.edit = Some(j.clone());
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(RichText::new(format!("{}  Delete this plan", icon::TRASH)).color(pal::DANGER())).on_hover_text("The saved files stay").clicked() {
                                app.pages.backups.delete = Some(j.id.clone());
                                ui.close();
                            }
                        }).response.on_hover_text("More actions");
                        if ui.button(format!("{}  Restore...", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                            restore_of = Some(j.clone());
                        }
                        if ui.add_enabled(!running.contains(&j.id), egui::Button::new("Back up now")).clicked() {
                            go = Some(j.clone());
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
    if let Some(j) = go {
        start(app, &j, false);
    }
    if let Some(j) = restore_of {
        let dir = folder(&app.vault, &j);
        app.pages.backups.restore_list.start(&app.shared.rt, ui.ctx(), async move {
            tokio::task::spawn_blocking(move || Ok((j, files(&dir)))).await?
        });
    }
    if let Some(id) = app.pages.backups.delete.clone() {
        let mut answer = None;
        crate::changes_page::modal(ui.ctx(), "delete-backup-plan", |ui| {
            kit::heading(ui, "Delete backup plan");
            ui.add_space(4.0);
            ui.label("Burrow stops making these backups. Files already saved on this computer stay where they are.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::danger_button("Delete")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            app.vault.backups.retain(|j| j.id != id);
            app.save();
        }
        if answer.is_some() {
            app.pages.backups.delete = None;
        }
    }
    restore_window(app, ui.ctx());
    lock_window(app, ui.ctx());
}

#[derive(Default)]
pub struct LockWindow {
    pub key: String,
    pub turn_on: bool,
    pub shown: bool,
    pub kept: bool,
    pub typed: String,
    pub error: String,
}

fn lock_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut w) = app.pages.backups.lock_window.take() else { return };
    let (mut open, mut done) = (true, false);
    egui::Window::new("Recovery key").open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_width(500.0).show(ctx, |ui| {
        ui.set_width(500.0_f32.min(ctx.content_rect().width() - 60.0));
        if !w.key.is_empty() {
            ui.label(RichText::new("This key opens your encrypted copies. Burrow keeps it in your vault. If this computer is lost and you have no other record of the key, the copies can never be opened.").color(pal::TEXT()));
            ui.add_space(6.0);
            egui::Frame::new().fill(pal::BG()).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = if w.shown { w.key.clone() } else { "\u{2022}".repeat(40) };
                ui.add(egui::Label::new(RichText::new(text).monospace().color(pal::TEXT())).wrap());
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(if w.shown { "Hide" } else { "Show" }).clicked() {
                    w.shown = !w.shown;
                }
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(w.key.clone());
                    app.toast("Recovery key copied. Paste it into your password manager.", true);
                }
                if ui.button("Save to a file...").clicked() {
                    let key = w.key.clone();
                    let fut = rfd::AsyncFileDialog::new().set_file_name("burrow-recovery-key.txt").save_file();
                    let events = app.shared.events.clone();
                    let ctx = ui.ctx().clone();
                    app.shared.rt.spawn(async move {
                        if let Some(h) = fut.await {
                            let p = h.path().to_path_buf();
                            let res = tokio::task::spawn_blocking(move || save_key_file(&p, &key)).await;
                            let msg = match res {
                                Ok(Ok(())) => ("Recovery key saved. Keep the file away from this computer.".to_string(), true),
                                Ok(Err(e)) => (e.to_string(), false),
                                Err(e) => (e.to_string(), false),
                            };
                            let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
                            ctx.request_repaint();
                        }
                    });
                }
            });
            ui.add_space(8.0);
        }
        if w.turn_on {
            ui.checkbox(&mut w.kept, "I keep this key somewhere outside this computer");
            ui.add_space(4.0);
            if ui.add_enabled(w.kept, kit::primary_button("Encrypt new copies")).clicked() {
                app.vault.backup_lock.add(w.key.clone());
                app.vault.backup_lock.on = true;
                app.save();
                app.toast("New copies will be encrypted", true);
                done = true;
            }
            ui.add_space(6.0);
        }
        ui.separator();
        ui.label(RichText::new("Use a key you already have, for example from another computer:").size(12.5).color(pal::MUTED()));
        ui.horizontal(|ui| {
            ui.add(kit::field(&mut w.typed).password(true).hint_text("AGE-SECRET-KEY-...").desired_width((ui.available_width() - 70.0).max(160.0)));
            if ui.add_enabled(!w.typed.trim().is_empty(), egui::Button::new("Use")).clicked() {
                match sealed::read_key(&w.typed) {
                    Ok(k) if w.turn_on => {
                        w.key = k;
                        w.typed.clear();
                        w.error.clear();
                    }
                    Ok(k) => {
                        app.vault.backup_lock.add(k);
                        app.save();
                        app.toast("Recovery key added. Copies made with your earlier keys still open too.", true);
                        done = true;
                    }
                    Err(e) => w.error = e.to_string(),
                }
            }
        });
        if !w.error.is_empty() {
            ui.label(RichText::new(&w.error).size(12.0).color(pal::DANGER()));
        }
    });
    if open && !done {
        app.pages.backups.lock_window = Some(w);
    }
}

fn editor(app: &mut App, ui: &mut egui::Ui) {
    let Some(mut j) = app.pages.backups.edit.take() else { return };
    let mut keep = true;
    let mut find = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new("backup-edit").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label("Server");
            if kit::server_pick(ui, "backup-host", 260.0, &app.vault.hosts, &mut j.host_id).changed() {
                app.pages.backups.found.reset();
            }
            ui.end_row();
            ui.label("What");
            ui.horizontal(|ui| {
                for k in [BackupKind::Postgres, BackupKind::Mysql, BackupKind::Folder] {
                    ui.selectable_value(&mut j.kind, k, k.label());
                }
            });
            ui.end_row();
            if j.kind == BackupKind::Folder {
                ui.label("Folder");
                let fw = (ui.available_width() - 16.0).clamp(140.0, 320.0);
                ui.add(kit::field(&mut j.target).hint_text("/var/www/uploads").desired_width(fw));
                ui.end_row();
            } else {
                ui.label("Database");
                ui.horizontal_wrapped(|ui| {
                    ui.add(kit::field(&mut j.target).hint_text("name").desired_width(150.0));
                    ui.label(RichText::new("container").color(pal::MUTED()));
                    ui.add(kit::field(&mut j.container).hint_text("none").desired_width(130.0));
                    if ui.add_enabled(!app.pages.backups.found.running() && !j.host_id.is_empty(), egui::Button::new(format!("{}  Find on server", icon::MAGNIFYING_GLASS))).clicked() {
                        find = true;
                    }
                });
                ui.end_row();
            }
            ui.label("When");
            egui::ComboBox::from_id_salt("backup-every").width(200.0).selected_text(every_label(j.every_hours)).show_ui(ui, |ui| {
                for h in [0, 6, 12, 24, 168] {
                    ui.selectable_value(&mut j.every_hours, h, every_label(h));
                }
            });
            ui.end_row();
            ui.label("Keep");
            ui.add(egui::DragValue::new(&mut j.keep).range(1..=365).suffix(" newest copies"));
            ui.end_row();
            ui.label("Name");
            let nw = (ui.available_width() - 16.0).clamp(140.0, 260.0);
            ui.add(kit::field(&mut j.name).hint_text("shown in the list").desired_width(nw));
            ui.end_row();
        });
        if j.kind != BackupKind::Folder {
            let found = &app.pages.backups.found;
            if found.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Looking for databases...").color(pal::MUTED()));
                });
            }
            match found.result() {
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("No databases found. Burrow looks for PostgreSQL and MySQL on the server and in Docker; it needs sudo without a password for databases owned by root.").size(12.0).color(pal::MUTED()));
                }
                Some(Ok(list)) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Found:").color(pal::MUTED()));
                        for f in list {
                            let where_ = if f.container.is_empty() { String::new() } else { format!(" ({})", f.container) };
                            let short = if f.kind == BackupKind::Postgres { "PostgreSQL" } else { "MySQL" };
                            if ui.button(format!("{short} {}{where_}", f.db)).clicked() {
                                j.kind = f.kind;
                                j.target = f.db.clone();
                                j.container = f.container.clone();
                            }
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
                None => {}
            }
        }
        let problem = if j.host_id.is_empty() {
            Some("Pick a server")
        } else if j.target.trim().is_empty() {
            Some(if j.kind == BackupKind::Folder { "Enter a folder" } else { "Enter or find a database" })
        } else {
            dump_cmd(&j).err().map(|_| "Check the name: only letters, digits, _ - and .")
        };
        if let Some(p) = problem {
            ui.label(RichText::new(p).size(12.0).color(pal::MUTED()));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(problem.is_none(), kit::primary_button("Save")).clicked() {
                j.target = j.target.trim().to_string();
                j.container = j.container.trim().to_string();
                if j.name.trim().is_empty() {
                    j.name = j.target.rsplit('/').find(|s| !s.is_empty()).unwrap_or("backup").to_string();
                }
                match app.vault.backups.iter_mut().find(|x| x.id == j.id) {
                    Some(x) => *x = j.clone(),
                    None => app.vault.backups.push(j.clone()),
                }
                app.save();
                keep = false;
            }
            if ui.button("Cancel").clicked() {
                keep = false;
            }
        });
    });
    if find {
        if let Some(host) = app.vault.host_by_id(&j.host_id).cloned() {
            let vault = app.vault.clone();
            app.pages.backups.found.start(&app.shared.rt, &app.shared.ctx, async move {
                let out = job::sh(&host, &vault, &format!("{SUDO}{FIND_CMD}"), 60).await?;
                Ok(parse_found(&out.stdout))
            });
        }
    }
    if keep {
        app.pages.backups.edit = Some(j);
    }
    ui.add_space(10.0);
}

fn restore_window(app: &mut App, ctx: &egui::Context) {
    let Some((j, list, mut pick)) = app.pages.backups.restore.take() else { return };
    if let Some(Ok(Some(p))) = app.pages.backups.pick_restore_file.take() {
        pick = Some(p);
    }
    let mut open = true;
    let mut go = false;
    let busy = app.pages.backups.restoring.running();
    let host = app.vault.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_default();
    let production = app.vault.host_by_id(&j.host_id).is_some_and(|h| h.production);
    let room = ctx.content_rect().size() - egui::Vec2::new(40.0, 90.0);
    egui::Window::new(format!("Restore {}", j.name)).id(egui::Id::unique("backup-restore")).open(&mut open).collapsible(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_width(480.0_f32.min(room.x.max(280.0))).max_size(room).show(ctx, |ui| {
        if production {
            ui.label(RichText::new(format!("{host} is a production server. Its users see the change right away.")).strong().color(pal::DANGER()));
        }
        let what = if j.kind == BackupKind::Folder { format!("the folder {} on {host}. Files in the copy replace the ones there; other files stay.", j.target) } else { format!("the database {} on {host}. Its current content is replaced by the copy.", j.target) };
        ui.label(RichText::new(format!("This puts a saved copy back into {what}")).color(pal::TEXT()));
        ui.add_space(6.0);
        if list.is_empty() {
            ui.label(RichText::new("No saved copies yet.").color(pal::MUTED()));
        }
        kit::list(260.0).show(ui, |ui| {
            for (p, size, name) in &list {
                let sel = pick.as_ref() == Some(p);
                if ui.selectable_label(sel, format!("{name}   {}", job::human(*size))).clicked() {
                    pick = Some(p.clone());
                }
            }
        });
        ui.add_space(6.0);
        match app.pages.backups.restoring.result() {
            Some(Ok(m)) => {
                ui.label(RichText::new(m).color(pal::OK()));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal::DANGER()));
            }
            None if busy => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Working...");
                });
            }
            None => {}
        }
        let mut safety = !app.pages.backups.no_safety_copy;
        if ui.add_enabled(!busy, egui::Checkbox::new(&mut safety, "First save a copy of what is there now")).changed() {
            app.pages.backups.no_safety_copy = !safety;
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(pick.is_some() && !busy, kit::danger_button("Restore this copy")).clicked() {
                go = true;
            }
            if ui.button(format!("{}  Other file...", icon::FILE)).clicked() {
                let fut = rfd::AsyncFileDialog::new().pick_file();
                app.pages.backups.pick_restore_file.start(&app.shared.rt, ctx, async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
            }
            let name = pick.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if let (Some(plain), Some(from)) = (name.strip_suffix(sealed::EXT), pick.clone()) {
                if ui.add_enabled(!busy, egui::Button::new("Save a readable copy...")).on_hover_text("Decrypt this copy into a file you choose, without touching the server").clicked() {
                    let fut = rfd::AsyncFileDialog::new().set_file_name(plain).save_file();
                    let keys = app.vault.backup_lock.keys.clone();
                    app.pages.backups.restoring.start(&app.shared.rt, &app.shared.ctx, async move {
                        let Some(h) = fut.await else { return Ok(String::new()) };
                        let to = h.path().to_path_buf();
                        let n = tokio::task::spawn_blocking(move || save_readable(&from, &to, &keys)).await??;
                        Ok(format!("Saved a readable copy, {}", job::human(n)))
                    });
                }
            }
        });
    });
    if go {
        if let (Some(file), Some(h)) = (pick.clone(), app.vault.host_by_id(&j.host_id).cloned()) {
            let (vault, job) = (app.vault.clone(), j.clone());
            app.pages.backups.restoring.start(&app.shared.rt, &app.shared.ctx, restore(job, h, vault, file, !app.pages.backups.no_safety_copy));
        }
    }
    if open {
        app.pages.backups.restore = Some((j, list, pick));
    }
}
