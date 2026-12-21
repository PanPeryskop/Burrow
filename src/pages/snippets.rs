use super::*;

pub(super) fn snippets_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Saved commands to paste or run on many servers. Scenarios run several in order.", |app, ui| {
        if app.pages.scenarios_tab {
            if !crate::scenarios::busy(app) && ui.add(kit::primary_button("+ New scenario")).clicked() {
                crate::scenarios::new(app);
            }
        } else if ui.add(kit::primary_button("+ New snippet")).clicked() {
            app.pages.snip_edit = Some((Snippet { name: "New snippet".into(), ..Default::default() }, true));
        }
    });
    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.pages.scenarios_tab, false, format!("{}  Snippets", egui_phosphor::regular::CODE));
        ui.selectable_value(&mut app.pages.scenarios_tab, true, format!("{}  Scenarios", egui_phosphor::regular::LIST_CHECKS));
    });
    ui.add_space(8.0);
    if app.pages.scenarios_tab {
        return crate::scenarios::page(app, ui);
    }
    let hosts: Vec<Host> = app.vault.hosts.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.pages.snip_edit.as_ref().is_some_and(|e| e.1) {
            snippet_form(app, ui, &hosts);
        }
        if !app.vault.snippets.iter().any(|s| s.id == app.pages.run_from) {
            results_ui(app, ui);
        }
        for s in app.vault.snippets.clone() {
            if app.pages.snip_edit.as_ref().is_some_and(|e| !e.1 && e.0.id == s.id) {
                snippet_form(app, ui, &hosts);
                continue;
            }
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E860}", pal::ACCENT(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 420.0).max(140.0));
                        ui.label(RichText::new(&s.name).strong().color(pal::TEXT()));
                        let line = s.command.lines().next().unwrap_or("");
                        let mut job = egui::text::LayoutJob::default();
                        let font = egui::FontId::monospace(12.0);
                        let mut rest = line;
                        while let Some(start) = rest.find("{{") {
                            if start > 0 {
                                job.append(&rest[..start], 0.0, egui::TextFormat::simple(font.clone(), pal::MUTED()));
                            }
                            if let Some(end) = rest[start + 2..].find("}}") {
                                let token = &rest[start..start + 2 + end + 2];
                                job.append(token, 0.0, egui::TextFormat::simple(font.clone(), pal::ACCENT()));
                                rest = &rest[start + 2 + end + 2..];
                            } else {
                                job.append(&rest[start..], 0.0, egui::TextFormat::simple(font.clone(), pal::MUTED()));
                                rest = "";
                                break;
                            }
                        }
                        if !rest.is_empty() {
                            job.append(rest, 0.0, egui::TextFormat::simple(font, pal::MUTED()));
                        }
                        ui.add(egui::Label::new(job).truncate());
                        crate::timed::badge(app, ui, &s);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new(egui_phosphor::regular::TRASH).color(pal::DANGER()))).on_hover_text("Delete snippet").clicked() {
                            app.confirm = Some(crate::confirm::Ask::new(format!("Delete the snippet \"{}\"?", s.name), "", "Delete", crate::confirm::Act::DeleteSnippet(s.id.clone())).code(s.command.clone()));
                        }
                        if ui.button("\u{E3B4}").on_hover_text("Edit").clicked() {
                            app.pages.snip_edit = Some((s.clone(), false));
                        }
                        crate::ui::menu_button(ui, "\u{E3D0} Run on servers…", |ui| {
                            ui.label(RichText::new("Runs in the background and shows each server's output under the snippet").size(11.5).color(pal::MUTED()));
                            for h in &hosts {
                                let mut on = app.pages.run_hosts.get(&s.id).is_some_and(|c| c.contains(&h.id));
                                let row = ui.horizontal(|ui| {
                                    let r = ui.checkbox(&mut on, h.display_name());
                                    if h.production {
                                        kit::prod_badge(ui);
                                    }
                                    r
                                });
                                if row.inner.changed() {
                                    let chosen = app.pages.run_hosts.entry(s.id.clone()).or_default();
                                    if on {
                                        chosen.insert(h.id.clone());
                                    } else {
                                        chosen.remove(&h.id);
                                    }
                                }
                            }
                            if ui.add_enabled(app.pages.run_hosts.get(&s.id).is_some_and(|c| !c.is_empty()), kit::primary_button("Run")).clicked() {
                                app.use_snippet(&s, crate::app::SnipThen::Hosts);
                                ui.close();
                            }
                        });
                        if ui.button("Paste into terminal").clicked() {
                            app.use_snippet(&s, crate::app::SnipThen::Paste);
                        }
                    });
                });
            });
            ui.add_space(8.0);
            if app.pages.run_from == s.id {
                results_ui(app, ui);
            }
        }
    });
}

fn snippet_form(app: &mut App, ui: &mut egui::Ui, hosts: &[Host]) {
    if let Some((mut s, is_new)) = app.pages.snip_edit.take() {
        let mut keep = true;
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            field(ui, "Name");
            ui.add(kit::field(&mut s.name).desired_width(f32::INFINITY));
            field(ui, "Commands (one per line)");
            ui.add(egui::TextEdit::multiline(&mut s.command).code_editor().desired_rows(4).desired_width(f32::INFINITY));
            ui.label(RichText::new("Write {{name}} or {{name:default}} where a value goes, like git checkout {{branch:main}}. Burrow asks for it before running.").size(11.5).color(pal::MUTED()));
            ui.checkbox(&mut s.stop_on_error, "Stop at the first command that fails");
            crate::timed::editor(ui, &mut s, hosts);
            field(ui, "Description");
            ui.add(kit::field(&mut s.description).desired_width(f32::INFINITY));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let problem = crate::timed::problem(&s);
                if ui.add_enabled(problem.is_none(), kit::primary_button("Save")).on_disabled_hover_text(problem.unwrap_or_default()).clicked() {
                    crate::timed::approve(&mut s);
                    let risks = crate::danger::check(&s.timer.command);
                    let old = app.vault.snippets.iter().find(|x| x.id == s.id).map(|x| x.timer.command.clone()).unwrap_or_default();
                    if risks.is_empty() || old == s.timer.command {
                        save_snippet(app, s.clone());
                        keep = false;
                    } else {
                        let text = format!("This command can do damage: {}. It will run {} without asking you.", risks.join(", "), crate::timed::every(s.timer.every_hours).to_lowercase());
                        app.confirm = Some(crate::confirm::Ask::new(format!("Let \"{}\" run by itself?", s.name), text, "Let it run", crate::confirm::Act::SaveSnippet(Box::new(s.clone()))).code(s.timer.command.clone()));
                    }
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
                if !is_new && ui.add(egui::Button::new(RichText::new("Delete").color(pal::DANGER()))).clicked() {
                    app.confirm = Some(crate::confirm::Ask::new(format!("Delete the snippet \"{}\"?", s.name), "", "Delete", crate::confirm::Act::DeleteSnippet(s.id.clone())).code(s.command.clone()));
                }
            });
        });
        if keep {
            app.pages.snip_edit = Some((s, is_new));
        }
        ui.add_space(10.0);
    }
}

fn results_ui(app: &mut App, ui: &mut egui::Ui) {
    let results = app.pages.run_results.lock().clone();
    if !results.is_empty() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            kit::heading(ui, "Results");
            if ui.button("Clear").clicked() {
                app.pages.run_results.lock().clear();
            }
        });
        let done: Vec<(String, String, bool)> = results.iter().filter(|r| !r.0.ends_with("(running…)")).cloned().collect();
        let running: Vec<String> = results.iter().filter(|r| r.0.ends_with("(running…)")).map(|r| r.0.trim_end_matches(" (running…)").to_string()).collect();
        if !running.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("Waiting for {}", running.join(", "))).color(pal::MUTED()));
            });
        }
        let groups = crate::fleet::group(&done);
        let head = crate::fleet::summary(&groups);
        if !head.is_empty() {
            ui.label(RichText::new(head).strong().color(if groups.len() == 1 { pal::OK() } else { pal::WARN() }));
            ui.add_space(4.0);
        }
        let common = groups.first().map(|g| g.output.clone()).unwrap_or_default();
        for (gi, g) in groups.iter().enumerate() {
            let who = if g.hosts.len() > 3 { format!("{}, {} and {} more", g.hosts[0], g.hosts[1], g.hosts.len() - 2) } else { g.hosts.join(", ") };
            let note = if g.hosts.len() > 1 { format!("  ·  {} servers, same output", g.hosts.len()) } else { String::new() };
            let title = format!("{} {who}{note}", if g.ok { "\u{E182}" } else { "\u{E4F6}" });
            egui::CollapsingHeader::new(RichText::new(title).color(if g.ok { pal::OK() } else { pal::DANGER() }))
                .id_salt(("run-group", gi))
                .default_open(true)
                .show(ui, |ui| {
                    if g.hosts.len() > 3 {
                        ui.label(RichText::new(g.hosts.join(", ")).size(11.5).color(pal::MUTED()));
                    }
                    egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(&g.output).monospace().size(12.0).color(pal::TEXT()));
                    });
                    if gi > 0 {
                        egui::CollapsingHeader::new(RichText::new("Difference from the most common output").size(12.0).color(pal::MUTED())).id_salt(("run-diff", gi)).show(ui, |ui| {
                            let lines = crate::undo::compact_diff(&crate::undo::line_diff(&common, &g.output), 2);
                            egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for l in lines {
                                    match l {
                                        None => {
                                            ui.label(RichText::new("   ⋯").monospace().size(12.0).color(pal::MUTED()));
                                        }
                                        Some((k, t)) => {
                                            let c = match k {
                                                '+' => pal::OK(),
                                                '-' => pal::DANGER(),
                                                _ => pal::MUTED(),
                                            };
                                            ui.label(RichText::new(format!("{k} {t}")).monospace().size(12.0).color(c));
                                        }
                                    }
                                }
                            });
                        });
                    }
                });
        }
    }
}

pub fn save_snippet(app: &mut App, s: Snippet) {
    if app.pages.snip_edit.as_ref().is_some_and(|(x, _)| x.id == s.id) {
        app.pages.snip_edit = None;
    }
    match app.vault.snippets.iter_mut().find(|x| x.id == s.id) {
        Some(x) => *x = s,
        None => app.vault.snippets.push(s),
    }
    app.save();
}

pub fn run_on_chosen(app: &mut App, snippet: &str, command: &str) {
    let chosen = app.pages.run_hosts.remove(snippet).unwrap_or_default();
    let hosts: Vec<Host> = app.vault.hosts.iter().filter(|h| chosen.contains(&h.id)).cloned().collect();
    if app.pages.run_from != snippet {
        app.pages.run_from = snippet.to_string();
        app.pages.run_results = Default::default();
    }
    let risky = crate::danger::check(command);
    let production = hosts.iter().any(|h| h.production);
    if hosts.len() < 2 && !production && risky.is_empty() {
        run_on(app, command, hosts);
        return;
    }
    let title = if hosts.len() == 1 { "Run on 1 server?".to_string() } else { format!("Run on {} servers?", hosts.len()) };
    let text = if risky.is_empty() { "The command runs on:".to_string() } else { format!("This command can do damage: {}. It runs on:", risky.join(", ")) };
    let mut ask = crate::confirm::Ask::new(title, text, "Run", crate::confirm::Act::RunOnServers(command.to_string(), hosts.clone())).items(crate::confirm::with_prod(&hosts)).code(command);
    if risky.is_empty() && !production {
        ask = ask.calm();
    }
    app.confirm = Some(ask);
}

pub fn run_on(app: &mut App, command: &str, hosts: Vec<Host>) {
    for h in hosts {
        let vault = app.vault.clone();
        let cmd = command.to_string();
        let results = app.pages.run_results.clone();
        let ctx = app.shared.ctx.clone();
        let events = app.shared.events.clone();
        results.lock().push((format!("{} (running…)", h.display_name()), String::new(), true));
        app.shared.rt.spawn(async move {
            let r = async {
                let c = ssh::connect(&h, &vault).await?;
                let _ = events.send(AppEvent::Connected { host: h.clone(), known: c.new_known.clone(), kind: "Snippet", by_agent: false });
                ssh::exec(&c.handle, &cmd, Duration::from_secs(300), None).await
            }
            .await;
            let (out, ok) = match r {
                Ok(r) => (format!("{}{}\n[exit code {}]", r.stdout, r.stderr, r.exit_code.map(|c| c.to_string()).unwrap_or("?".into())), r.exit_code == Some(0)),
                Err(e) => (e.to_string(), false),
            };
            let mut v = results.lock();
            let key = format!("{} (running…)", h.display_name());
            if let Some(x) = v.iter_mut().find(|x| x.0 == key) {
                *x = (h.display_name(), out, ok);
            }
            ctx.request_repaint();
        });
    }
}
