pub use burrow_core::imports::*;
use crate::app::App;
use crate::job::Job;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;

struct Choice {
    found: Found,
    on: bool,
    saved: bool,
}

#[derive(Default)]
pub struct State {
    import: Option<(Source, Vec<Choice>)>,
    looking: Option<(Source, Job<Vec<Found>>)>,
    group: String,
    export: Option<(String, Vec<String>)>,
}

pub fn start(app: &mut App, source: Source) {
    let job = Job::default();
    if source == Source::File {
        let fut = rfd::AsyncFileDialog::new().pick_file();
        job.start(&app.shared.rt, &app.shared.ctx, async move {
            let Some(h) = fut.await else { return Ok(vec![]) };
            let path = Some(h.path().to_path_buf());
            tokio::task::spawn_blocking(move || look(source, path)).await?
        });
    } else {
        job.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || look(source, None)).await? });
    }
    app.pages.imports = State { looking: Some((source, job)), ..Default::default() };
}

pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    for s in Source::ALL {
        if ui.button(format!("From {}", if s == Source::File { "a file (Termius CSV, Ansible)…" } else { s.label() })).clicked() {
            ui.close();
            start(app, s);
        }
    }
}

pub fn start_export(app: &mut App) {
    let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
    app.pages.imports.export = Some(export(&app.vault, &key_files(&dir)));
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if let Some((source, job)) = app.pages.imports.looking.take() {
        match job.take() {
            None => {
                let mut stop = false;
                crate::changes_page::modal(ctx, "import", |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking for servers");
                        stop = ui.button("Cancel").clicked();
                    });
                });
                if !stop {
                    app.pages.imports.looking = Some((source, job));
                }
            }
            Some(Err(e)) => app.toast(e, false),
            Some(Ok(found)) => {
                let list = found.into_iter().map(|f| (saved(&app.vault, &f), f)).map(|(saved, found)| Choice { found, on: !saved, saved }).collect();
                app.pages.imports.import = Some((source, list));
            }
        }
    }
    import_window(app, ctx);
    export_window(app, ctx);
}

fn import_window(app: &mut App, ctx: &egui::Context) {
    let Some((source, mut list)) = app.pages.imports.import.take() else { return };
    let mut answer = None;
    let groups = app.vault.groups();
    let group = &mut app.pages.imports.group;
    crate::changes_page::modal(ctx, "import", |ui| {
        let on = list.iter().filter(|c| c.on).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new(if list.len() == 1 { "1 server found".to_string() } else { format!("{} servers found", list.len()) }).strong().size(16.0).color(pal::TEXT()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link("None").clicked() {
                    list.iter_mut().for_each(|c| c.on = false);
                }
                if ui.link("All").clicked() {
                    list.iter_mut().for_each(|c| c.on = true);
                }
            });
        });
        ui.add_space(4.0);
        kit::list((ctx.content_rect().height() * 0.85 - 235.0).clamp(120.0, 420.0)).id_salt("import-list").auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 22.0;
            for c in list.iter_mut() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut c.on, "");
                    ui.add(egui::Label::new(RichText::new(&c.found.name).color(pal::TEXT())).truncate());
                    let mut about = if c.found.target() == c.found.name { String::new() } else { c.found.target() };
                    if c.saved {
                        about.push_str("  ·  already saved");
                    }
                    ui.add(egui::Label::new(RichText::new(about).size(12.0).color(pal::MUTED())).truncate());
                });
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Put them in a group");
            ui.add(kit::field(group).hint_text("as they were").desired_width(180.0));
            if !groups.is_empty() {
                crate::ui::menu_button(ui, icon::CARET_DOWN, |ui| {
                    for g in &groups {
                        if ui.button(g).clicked() {
                            *group = g.clone();
                            ui.close();
                        }
                    }
                }).response.on_hover_text("Pick a group");
            }
        });
        let hint = match source {
            Source::Putty | Source::WinScp => "Keys are copied too. Passwords stay in the other program, type them when you connect.",
            Source::File => "Passwords written in the file are copied too. Delete the file afterwards if you do not need it.",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label(RichText::new(hint).size(12.0).color(pal::MUTED()));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(on > 0, kit::primary_button(&if on == 1 { "Import 1 server".to_string() } else { format!("Import {on} servers") })).clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    match answer {
        None => app.pages.imports.import = Some((source, list)),
        Some(false) => {}
        Some(true) => {
            let group = app.pages.imports.group.trim().to_string();
            let picked: Vec<Found> = list.into_iter().filter(|c| c.on).map(|c| Found { group: if group.is_empty() { c.found.group.clone() } else { group.clone() }, ..c.found }).collect();
            let (n, notes) = add(&mut app.vault, &picked);
            app.save();
            app.toast(if n == 1 { "Imported 1 server".to_string() } else { format!("Imported {n} servers") }, true);
            for note in notes.iter().take(3) {
                app.toast(note.clone(), false);
            }
            if notes.len() > 3 {
                app.toast(format!("{} more servers need a key or a jump server", notes.len() - 3), false);
            }
        }
    }
}

fn export_window(app: &mut App, ctx: &egui::Context) {
    let Some((text, notes)) = app.pages.imports.export.take() else { return };
    let mut close = false;
    crate::changes_page::modal(ctx, "export-ssh", |ui| {
        ui.label(RichText::new("Let the normal ssh command know these servers").strong().size(16.0).color(pal::TEXT()));
        ui.label(RichText::new(format!("Burrow writes them to ~/.ssh/{OWN_FILE} and adds one line to ~/.ssh/config. Passwords and private keys are not written.")).size(12.5).color(pal::MUTED()));
        ui.add_space(6.0);
        egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::list((ctx.content_rect().height() * 0.85 - 275.0).clamp(100.0, 320.0)).id_salt("export-text").auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text.trim_end()).monospace().size(12.0).color(pal::TEXT())).wrap());
            });
        });
        if !notes.is_empty() {
            ui.add_space(4.0);
            kit::list(70.0).id_salt("export-notes").auto_shrink([false, true]).show(ui, |ui| {
                for n in &notes {
                    ui.add(egui::Label::new(RichText::new(n).size(12.0).color(pal::WARN())).wrap());
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(kit::primary_button("Write the file")).clicked() {
                close = true;
                let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
                match write_export(&dir, &text) {
                    Ok(()) => app.toast("Done. Try ssh and the name of a server in any console.", true),
                    Err(e) => app.toast(format!("{e:#}"), false),
                }
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(text.clone());
                app.toast("Copied", true);
            }
            close |= ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if !close {
        app.pages.imports.export = Some((text, notes));
    }
}
