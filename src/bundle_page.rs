use crate::app::App;
use crate::bundle::{self, Contents, Part};
use crate::job::Job;
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use std::collections::HashSet;

pub struct BundleState {
    pub parts: HashSet<Part>,
    pub pw: String,
    pub pw2: String,
    pub import: Option<Import>,
    pub some_hosts: bool,
    pub hosts: HashSet<String>,
    pub no_secrets: bool,
    pub export: Job<Option<(String, u64)>>,
    pub opening: Job<Box<Contents>>,
    pub picking: Job<Option<std::path::PathBuf>>,
    pub applying: Job<(crate::model::Vault, bundle::Applied, bool)>,
}

impl Default for BundleState {
    fn default() -> Self {
        BundleState {
            parts: Part::ALL.into_iter().collect(),
            pw: String::new(),
            pw2: String::new(),
            import: None,
            some_hosts: false,
            hosts: HashSet::new(),
            no_secrets: false,
            export: Job::default(),
            opening: Job::default(),
            picking: Job::default(),
            applying: Job::default(),
        }
    }
}

pub enum Import {
    Password { path: std::path::PathBuf, pw: String, error: Option<String>, focused: bool },
    Preview { path: std::path::PathBuf, contents: Box<Contents>, parts: HashSet<Part>, replace: bool, confirm: bool },
}

pub fn start_import(app: &mut App, path: std::path::PathBuf) {
    app.pages.bundle.import = Some(Import::Password { path, pw: String::new(), error: None, focused: false });
}

pub fn pick_import(app: &mut App) {
    let fut = rfd::AsyncFileDialog::new().add_filter("Burrow data", &[bundle::EXT, "json"]).pick_file();
    app.pages.bundle.picking.start(&app.shared.rt, &app.shared.ctx, async move {
        Ok(fut.await.map(|h| h.path().to_path_buf()))
    });
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Move to another computer");
        ui.label(RichText::new("Everything Burrow knows in one .burrow file, compressed and locked with a password. Open it on the other computer (or double-click it) to bring it all over. Keep a copy in OneDrive or Dropbox as a backup.").size(12.0).color(pal::MUTED()));
        ui.add_space(8.0);
        let hosts: Vec<(String, String)> = app.vault.hosts.iter().map(|h| (h.id.clone(), h.display_name())).collect();
        let st = &mut app.pages.bundle;
        ui.label(RichText::new("What to include").size(12.5).color(pal::MUTED()));
        egui::Grid::new("bundle-parts").num_columns(2).spacing([28.0, 4.0]).show(ui, |ui| {
            for (i, p) in Part::ALL.into_iter().enumerate() {
                let mut on = st.parts.contains(&p);
                let label = if p.secret() { format!("{}  {}", p.label(), icon::LOCK_SIMPLE) } else { p.label().to_string() };
                if ui.checkbox(&mut on, label).on_hover_text(if p.secret() { "Contains passwords, keys or secrets" } else { "" }).changed() {
                    if on {
                        st.parts.insert(p);
                    } else {
                        st.parts.remove(&p);
                    }
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("All").clicked() {
                st.parts = Part::ALL.into_iter().collect();
            }
            if ui.button("None").clicked() {
                st.parts.clear();
            }
        });
        ui.add_space(6.0);
        ui.checkbox(&mut st.some_hosts, "Only some servers").on_hover_text("Hand a few servers to a colleague: only their keys, tunnels, apps and history go along");
        if st.some_hosts {
            egui::ScrollArea::vertical().id_salt("bundle-hosts").max_height(140.0).show(ui, |ui| {
                for (id, name) in &hosts {
                    let mut on = st.hosts.contains(id);
                    if ui.checkbox(&mut on, name).changed() {
                        if on {
                            st.hosts.insert(id.clone());
                        } else {
                            st.hosts.remove(id);
                        }
                    }
                }
            });
        }
        if st.parts.iter().any(|p| p.secret() || matches!(p, Part::Settings | Part::Changes | Part::AgentLog)) {
            ui.checkbox(&mut st.no_secrets, "Leave out all secrets").on_hover_text("No server passwords, private keys, values of app variables, sync password, agent changes or agent log");
        }
        ui.add_space(8.0);
        egui::Grid::new("bundle-pw").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label("Password");
            ui.add(kit::field(&mut st.pw).password(true).hint_text(format!("at least {} characters", bundle::MIN_PASSWORD)).desired_width(240.0));
            ui.end_row();
            ui.label("Repeat it");
            ui.add(kit::field(&mut st.pw2).password(true).desired_width(240.0));
            ui.end_row();
        });
        let long = st.pw.chars().count() >= bundle::MIN_PASSWORD;
        let same = st.pw == st.pw2;
        if !st.pw.is_empty() && !long {
            ui.label(RichText::new(format!("Use at least {} characters.", bundle::MIN_PASSWORD)).size(12.0).color(pal::WARN()));
        } else if !st.pw2.is_empty() && !same {
            ui.label(RichText::new("The passwords are not the same.").size(12.0).color(pal::WARN()));
        }
        ui.label(RichText::new("There is no way to open the file without this password, so keep it somewhere safe.").size(11.5).color(pal::MUTED()));
        ui.add_space(8.0);
        let busy = st.export.running();
        let ready = !busy && long && same && !st.parts.is_empty() && !(st.some_hosts && st.hosts.is_empty());
        let mut export = false;
        let mut import = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, kit::primary_button(&format!("{}  Export .burrow file…", icon::EXPORT))).clicked() {
                export = true;
            }
            if ui.button(format!("{}  Import a file…", icon::DOWNLOAD_SIMPLE)).clicked() {
                import = true;
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new("Packing and encrypting...").size(12.0).color(pal::MUTED()));
            }
        });
        if let Some(r) = app.pages.bundle.export.take() {
            match r {
                Ok(Some((path, size))) => {
                    app.pages.bundle.pw.clear();
                    app.pages.bundle.pw2.clear();
                    app.toast(format!("Saved {path} ({})", crate::services::human_bytes(size)), true);
                }
                Ok(None) => {}
                Err(e) => app.toast(format!("Export failed: {e}"), false),
            }
        }
        if export {
            let fut = rfd::AsyncFileDialog::new().set_file_name(bundle::default_name()).add_filter("Burrow data", &[bundle::EXT]).save_file();
            let st = &app.pages.bundle;
            let (parts, hosts, pw, no_secrets) = (st.parts.clone(), st.some_hosts.then(|| st.hosts.clone()), st.pw.clone(), st.no_secrets);
            let vault = app.vault.clone();
            st.export.start(&app.shared.rt, &app.shared.ctx, async move {
                let Some(h) = fut.await else { return Ok(None) };
                let p = h.path().to_path_buf();
                tokio::task::spawn_blocking(move || {
                    let mut contents = bundle::collect(&vault, &parts);
                    if let Some(hosts) = hosts {
                        bundle::keep_hosts(&mut contents, &vault, &hosts);
                    }
                    if no_secrets {
                        bundle::strip_secrets(&mut contents);
                    }
                    let bytes = bundle::seal(&contents, &pw)?;
                    crate::secure::write_private(&p, &bytes)?;
                    Ok(Some((p.display().to_string(), bytes.len() as u64)))
                })
                .await?
            });
        }
        if import {
            pick_import(app);
        }
    });
}

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    if let Some(Ok(Some(p))) = app.pages.bundle.picking.take() {
        start_import(app, p);
    }
    if let Some(res) = app.pages.bundle.applying.take() {
        match res {
            Ok((vault, r, replace)) => {
                app.vault = vault;
                app.save();
                app.pages.inventory = Default::default();
                let mut msg = if replace { "Imported the file".to_string() } else { format!("Imported {} new item(s)", r.items) };
                if !r.notes.is_empty() {
                    msg.push_str(&format!(" · {}", r.notes.join(" · ")));
                }
                app.toast(msg, true);
            }
            Err(e) => app.toast(format!("Import failed: {e}"), false),
        }
    }
    let Some(step) = app.pages.bundle.import.take() else { return };
    let mut keep = true;
    let next = match step {
        Import::Password { path, mut pw, mut error, mut focused } => {
            let mut open = false;
            let busy = app.pages.bundle.opening.running();
            crate::changes_page::modal(ctx, "bundle-password", |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::LOCK_SIMPLE_OPEN).size(24.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Open a Burrow file").strong().size(16.0).color(pal::TEXT()));
                        ui.label(RichText::new(path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).size(12.0).color(pal::MUTED()));
                    });
                });
                ui.add_space(10.0);
                ui.label("Password");
                let r = ui.add_enabled(!busy, kit::field(&mut pw).password(true).desired_width(f32::INFINITY));
                if !busy && !focused {
                    r.request_focus();
                    focused = true;
                }
                if let Some(e) = &error {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!pw.is_empty() && !busy, kit::primary_button("Open")).clicked() || (!pw.is_empty() && !busy && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        open = true;
                    }
                    if busy {
                        ui.spinner();
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                });
            });
            if open {
                error = None;
                let (file, pw) = (path.clone(), pw.clone());
                app.pages.bundle.opening.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || Ok(Box::new(bundle::open(&std::fs::read(&file)?, &pw)?))).await? });
            }
            if !keep {
                app.pages.bundle.opening.cancel();
            }
            match app.pages.bundle.opening.result() {
                Some(Ok(contents)) => {
                    app.pages.bundle.opening.reset();
                    let parts = contents.present().into_iter().collect();
                    Import::Preview { path, contents, parts, replace: false, confirm: false }
                }
                Some(Err(e)) => {
                    app.pages.bundle.opening.reset();
                    Import::Password { path, pw, error: Some(e), focused: false }
                }
                None => Import::Password { path, pw, error, focused },
            }
        }
        Import::Preview { path, contents, mut parts, mut replace, mut confirm } => {
            let mut go = false;
            crate::changes_page::modal(ctx, "bundle-preview", |ui| {
                ui.label(RichText::new("What's in this file").strong().size(16.0).color(pal::TEXT()));
                let from = if contents.computer.is_empty() { String::new() } else { format!(" on {}", contents.computer) };
                ui.label(RichText::new(format!("Made {}{from} with Burrow {}", contents.created, contents.app_version)).size(12.0).color(pal::MUTED()));
                ui.add_space(10.0);
                for p in contents.present() {
                    let n = contents.count(p).unwrap_or(0);
                    let mut on = parts.contains(&p);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, p.label()).changed() {
                            if on {
                                parts.insert(p);
                            } else {
                                parts.remove(&p);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(if p == Part::Settings { String::new() } else { n.to_string() }).monospace().color(pal::MUTED()));
                        });
                    });
                }
                if parts.contains(&Part::Settings) {
                    if let Some(s) = &contents.settings {
                        let w = bundle::settings_warnings(&app.vault.settings, s);
                        if !w.is_empty() {
                            ui.add_space(8.0);
                            egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.12)).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(format!("{}  Importing the settings from this file:", icon::WARNING)).strong().color(pal::DANGER()));
                                for x in &w {
                                    ui.label(RichText::new(format!("•  {x}")).size(12.5).color(pal::TEXT()));
                                }
                                ui.label(RichText::new("Only import them if you made this file yourself. Untick Settings to keep yours.").size(12.0).color(pal::MUTED()));
                            });
                        }
                    }
                }
                ui.add_space(10.0);
                ui.radio_value(&mut replace, false, "Add to what is here (keeps everything you already have)");
                ui.radio_value(&mut replace, true, "Replace what is here with the file's version");
                if replace {
                    ui.label(RichText::new("The ticked parts on this computer are overwritten. Burrow first saves a copy of your data in its vault-copies folder.").size(12.0).color(pal::WARN()));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let label = if replace { "Replace" } else { "Import" };
                    let button = if replace { egui::Button::new(RichText::new(label).strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER()) } else { kit::primary_button(label) };
                    if ui.add_enabled(!parts.is_empty(), button.min_size(Vec2::new(110.0, 32.0))).clicked() {
                        if replace && !confirm {
                            confirm = true;
                        } else {
                            go = true;
                        }
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep = false;
                    }
                    if confirm && !go {
                        ui.label(RichText::new("Click Replace again to confirm").size(12.0).color(pal::DANGER()));
                    }
                });
            });
            if go {
                keep = false;
                let mut vault = app.vault.clone();
                let contents = *contents.clone();
                let parts = parts.clone();
                app.pages.bundle.applying.start(&app.shared.rt, ctx, async move {
                    tokio::task::spawn_blocking(move || {
                        let _ = vault.save();
                        crate::model::keep_vault_copy("before-import")?;
                        let r = bundle::apply(&mut vault, contents, &parts, replace)?;
                        Ok((vault, r, replace))
                    })
                    .await?
                });
            }
            Import::Preview { path, contents, parts, replace, confirm }
        }
    };
    if keep {
        app.pages.bundle.import = Some(next);
    }
}
