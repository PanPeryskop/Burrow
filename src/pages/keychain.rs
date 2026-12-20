use super::*;

pub(super) fn keychain_page(app: &mut App, ui: &mut egui::Ui) {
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
    let hosts: Vec<(String, String)> = app.vault.hosts.iter().map(|h| (h.id.clone(), h.display_name())).collect();
    let mut remove = None;
    let wide_cols = ui.available_width() >= 680.0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let draw_create = |app: &mut App, ui: &mut egui::Ui| {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(140.0);
                kit::heading(ui, "Create a new key");
                ui.label(RichText::new("A fresh key pair, kept in your vault.").size(12.0).color(pal::MUTED()));
                ui.add_space(8.0);
                let fw = (ui.available_width() - 90.0).clamp(110.0, 220.0);
                egui::Grid::new("key-new").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(kit::field(&mut app.pages.key_name).hint_text("laptop-2026").desired_width(fw));
                    ui.end_row();
                    ui.label("Type");
                    let types = ["Ed25519 (recommended)", "RSA 4096", "ECDSA P-256"];
                    egui::ComboBox::from_id_salt("keytype").width(fw).selected_text(types[app.pages.key_type]).show_ui(ui, |ui| {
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
        };
        let draw_import = |app: &mut App, ui: &mut egui::Ui| {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(140.0);
                kit::heading(ui, "Import a key");
                ui.vertical(|ui| ui.label(RichText::new("Use a private key file you already have, e.g. ~/.ssh/id_ed25519.").size(12.0).color(pal::MUTED())));
                ui.add_space(8.0);
                let fw = (ui.available_width() - 100.0).clamp(110.0, 220.0);
                egui::Grid::new("key-import").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Passphrase");
                    ui.add(kit::field(&mut app.pages.import_pass).password(true).hint_text("only if the file has one").desired_width(fw));
                    ui.end_row();
                });
                ui.add_space(8.0);
                if let Some(res) = app.pages.key_import_job.take() {
                    match res {
                        Ok(Some((k, certified))) => {
                            let name = k.name.clone();
                            app.vault.keys.push(k);
                            app.save();
                            app.pages.import_pass.clear();
                            app.toast(format!("Imported {name}{}", if certified { " with its certificate" } else { "" }), true);
                        }
                        Ok(None) => {}
                        Err(e) => app.toast(e, false),
                    }
                }
                if let Some(res) = app.pages.key_cert_job.take() {
                    match res {
                        Ok(Some((kid, cert))) => {
                            if let Some(x) = app.vault.keys.iter_mut().find(|x| x.id == kid) {
                                match crate::ssh_cert::check(x, &cert) {
                                    Ok(i) => {
                                        x.certificate = cert;
                                        app.pages.cert_lines.remove(&kid);
                                        app.save();
                                        app.toast(i.describe(crate::ssh_cert::now()), true);
                                    }
                                    Err(e) => app.toast(e.to_string(), false),
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(e) => app.toast(e, false),
                    }
                }
                if ui.horizontal(|ui| ui.add_enabled(!app.pages.key_import_job.running(), egui::Button::new(format!("{}  Choose key file", egui_phosphor::regular::FOLDER_OPEN))).clicked()).inner {
                    let start = dirs::home_dir().unwrap_or_default().join(".ssh");
                    let fut = rfd::AsyncFileDialog::new().set_directory(start).pick_file();
                    let pass = app.pages.import_pass.clone();
                    app.pages.key_import_job.start(&app.shared.rt, ui.ctx(), async move {
                        let Some(h) = fut.await else { return Ok(None) };
                        let p = h.path().to_path_buf();
                        tokio::task::spawn_blocking(move || {
                            let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            let pem = std::fs::read_to_string(&p)?;
                            let mut k = ssh::key_from_pem(&name, &pem, &pass)?;
                            let beside = crate::ssh_cert::beside(&p).to_string_lossy().to_string();
                            let certified = crate::ssh_cert::check(&k, &beside).is_ok();
                            if certified {
                                k.certificate = beside;
                            }
                            Ok(Some((k, certified)))
                        })
                        .await?
                    });
                }
            });
        };
        if wide_cols {
            ui.columns(2, |cols| {
                draw_create(app, &mut cols[0]);
                draw_import(app, &mut cols[1]);
            });
        } else {
            draw_create(app, ui);
            ui.add_space(8.0);
            draw_import(app, ui);
        }
        ui.add_space(12.0);
        if app.vault.keys.is_empty() {
            ui.label(RichText::new("No keys yet. Generate one above, then use \"Install on server\" so you can log in without a password.").color(pal::MUTED()));
        }
        for k in app.vault.keys.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let narrow = ui.available_width() < 760.0;
                    kit::avatar(ui, "\u{E2D6}", pal::WARN(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - if narrow { 350.0 } else { 440.0 }).max(140.0));
                        ui.label(RichText::new(&k.name).strong().color(pal::TEXT()));
                        let kind = k.public_key.split_whitespace().next().unwrap_or("").to_string();
                        ui.label(RichText::new(format!("{kind} · {} · added {}", k.fingerprint, k.created)).size(11.5).color(pal::MUTED()));
                        if !k.certificate.is_empty() {
                            let (text, color) = cert_line(app, &k);
                            ui.label(RichText::new(format!("{}  {text}", egui_phosphor::regular::CERTIFICATE)).size(11.5).color(color));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(RichText::new("\u{E4A6}").color(pal::DANGER())).on_hover_text("Delete key").clicked() {
                            remove = Some(k.id.clone());
                        }
                        crate::ui::menu_button(ui, "Install on server...", |ui| {
                            ui.label(RichText::new("Adds the public key to ~/.ssh/authorized_keys").size(11.5).color(pal::MUTED()));
                            for (hid, name) in &hosts {
                                if ui.button(name).clicked() {
                                    install_key(app, hid, &k.id);
                                    ui.close();
                                }
                            }
                        });
                        crate::ui::menu_button(ui, "Certificate...", |ui| certificate_menu(app, ui, &k));
                        if ui.button(if narrow { egui_phosphor::regular::COPY } else { "Copy public key" }).on_hover_text("Copy the public key").clicked() {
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

pub(super) fn cert_line(app: &mut App, k: &SshKey) -> (String, Color32) {
    let fresh = app.pages.cert_lines.get(&k.id).filter(|(saved, at, _)| *saved == k.certificate && at.elapsed() < Duration::from_secs(20)).map(|x| x.2.clone());
    let read = fresh.unwrap_or_else(|| {
        let now = crate::ssh_cert::now();
        let r = match crate::ssh_cert::info_of(k) {
            Some(Ok(i)) => (i.describe(now), i.problem(now).is_none()),
            Some(Err(e)) => (e.to_string(), false),
            None => (String::new(), true),
        };
        app.pages.cert_lines.insert(k.id.clone(), (k.certificate.clone(), Instant::now(), r.clone()));
        r
    });
    let color = if read.1 { pal::OK() } else { pal::WARN() };
    (read.0, color)
}

pub(super) fn certificate_menu(app: &mut App, ui: &mut egui::Ui, k: &SshKey) {
    ui.label(RichText::new("For companies that sign SSH keys. The certificate is sent with the key when you log in.").size(11.5).color(pal::MUTED()));
    let choose = |title: &str| rfd::AsyncFileDialog::new().set_title(title).set_directory(dirs::home_dir().unwrap_or_default().join(".ssh")).pick_file();
    if ui.button("Add from a file...").clicked() {
        let kid = k.id.clone();
        let fut = choose("Certificate, usually ...-cert.pub");
        app.pages.key_cert_job.start(&app.shared.rt, ui.ctx(), async move {
            let Some(h) = fut.await else { return Ok(None) };
            let p = h.path().to_path_buf();
            tokio::task::spawn_blocking(move || {
                let t = std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("Cannot read {}: {e}", p.display()))?;
                Ok(Some((kid, t.trim().to_string())))
            })
            .await?
        });
        ui.close();
    }
    if ui.button("Follow a file that is renewed...").on_hover_text("Burrow reads the file again at each login. Choose this when a tool gives you a new certificate every day.").clicked() {
        let kid = k.id.clone();
        let fut = choose("Certificate that is renewed, usually ...-cert.pub");
        app.pages.key_cert_job.start(&app.shared.rt, ui.ctx(), async move {
            let Some(h) = fut.await else { return Ok(None) };
            Ok(Some((kid, h.path().to_string_lossy().to_string())))
        });
        ui.close();
    }
    if !k.certificate.is_empty() && ui.button("Remove the certificate").clicked() {
        if let Some(x) = app.vault.keys.iter_mut().find(|x| x.id == k.id) {
            x.certificate.clear();
        }
        app.save();
        ui.close();
    }
}

pub(super) fn install_key(app: &mut App, host_id: &str, key_id: &str) {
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
