pub use burrow_core::cron::*;
use crate::app::App;
use crate::job::{self, Job};
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;

pub struct CronView {
    pub host: Host,
    pub root: bool,
    pub table: Job<Table>,
    pub raw: String,
    pub saving: String,
    pub lines: Vec<Line>,
    pub loaded: bool,
    pub changed: bool,
    pub save: Job<()>,
    pub run: Job<String>,
    pub edit: Option<(Option<usize>, String, String)>,
    pub delete: Option<usize>,
}

fn load(v: &mut CronView, app: &App) {
    let (h, vault, root) = (v.host.clone(), app.vault.clone(), v.root);
    v.loaded = false;
    v.changed = false;
    v.table.start(&app.shared.rt, &app.shared.ctx, async move {
        Ok(parse_table(&job::sh_ok(&h, &vault, &read_cmd(root), 30).await?))
    });
}

pub fn open(app: &mut App, host: &Host) {
    let mut v = CronView { host: host.clone(), root: false, table: Job::default(), raw: String::new(), saving: String::new(), lines: vec![], loaded: false, changed: false, save: Job::default(), run: Job::default(), edit: None, delete: None };
    load(&mut v, app);
    app.cron = Some(v);
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.cron.take() else { return };
    if !v.loaded {
        if let Some(Ok(t)) = v.table.result() {
            v.lines = t.lines;
            v.raw = t.raw;
            v.loaded = true;
        }
    }
    if let Some(Ok(())) = v.save.result() {
        v.save.reset();
        v.raw = std::mem::take(&mut v.saving);
        v.changed = render(&v.lines).trim_end() != v.raw.trim_end();
        app.toast("Schedule saved", true);
    }
    let mut open = true;
    let now = v.table.result().and_then(|r| r.ok()).and_then(|t| t.now.map(|n| (n, t.zone)));
    egui::Window::new(format!("{}  Scheduled tasks on {}", icon::CALENDAR_DOTS, v.host.display_name()))
        .id(egui::Id::unique("cron-window"))
        .open(&mut open)
        .collapsible(false)
        .pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center())
        .default_size([640.0_f32.min((ctx.content_rect().width() - 40.0).max(320.0)), 460.0_f32.min(ctx.content_rect().height() * 0.75)])
        .max_height(ctx.content_rect().height() * 0.85)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let before = v.root;
                if v.host.username.trim() != "root" {
                    ui.add_enabled_ui(!v.changed && !v.save.running(), |ui| {
                        ui.selectable_value(&mut v.root, false, format!("{}'s tasks", v.host.username)).on_disabled_hover_text("Save or reload first");
                        ui.selectable_value(&mut v.root, true, "root's tasks").on_disabled_hover_text("Save or reload first");
                    });
                }
                if before != v.root {
                    load(&mut v, app);
                }
                if let Some((n, z)) = &now {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("Server time {} {z}", n.strftime("%H:%M"))).size(12.0).color(pal::MUTED()));
                    });
                }
            });
            ui.add_space(6.0);
            if v.table.running() {
                ui.spinner();
                return;
            }
            if let Some(Err(e)) = v.table.result() {
                ui.label(RichText::new(e).color(pal::DANGER()));
                return;
            }
            let jobs: Vec<usize> = v.lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Job { .. })).map(|(i, _)| i).collect();
            if jobs.is_empty() {
                ui.label(RichText::new("Nothing is scheduled here yet.").color(pal::MUTED()));
            }
            kit::list(320.0_f32.min(ui.ctx().content_rect().height() * 0.45)).auto_shrink([false, true]).show(ui, |ui| {
                for i in jobs {
                    let Line::Job { on, when, command } = v.lines[i].clone() else { continue };
                    kit::card_frame().inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut o = on;
                            if ui.checkbox(&mut o, "").on_hover_text(if on { "Pause this task" } else { "Turn this task back on" }).changed() {
                                v.lines[i] = Line::Job { on: o, when: when.clone(), command: command.clone() };
                                v.changed = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if crate::ui::small_button(ui, icon::TRASH).on_hover_text("Delete").clicked() {
                                    v.delete = Some(i);
                                }
                                if crate::ui::small_button(ui, icon::PENCIL_SIMPLE).on_hover_text("Edit").clicked() {
                                    v.edit = Some((Some(i), when.clone(), command.clone()));
                                }
                                if ui.add_enabled(!v.run.running() && !v.root, egui::Button::new(icon::PLAY).small()).on_hover_text("Run it now and show the output").clicked() {
                                    let (h, vault, cmd) = (v.host.clone(), app.vault.clone(), command.clone());
                                    v.run.start(&app.shared.rt, &app.shared.ctx, async move {
                                        let r = job::sh(&h, &vault, &cmd, 300).await?;
                                        let mut out = format!("{}{}", r.stdout, r.stderr);
                                        if out.trim().is_empty() {
                                            out = "No output.".into();
                                        }
                                        Ok(format!("Exit code {}\n{}", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into()), out.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")))
                                    });
                                }
                                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                    let color = if on { pal::TEXT() } else { pal::MUTED() };
                                    ui.label(RichText::new(describe(&when)).strong().color(color));
                                    let next = now.as_ref().and_then(|(n, _)| next_run(&when, *n).map(|t| (t, *n)));
                                    let sub = match (on, next) {
                                        (false, _) => "Paused".to_string(),
                                        (true, Some((t, n))) => format!("Next run {} ({})", until(n, t), t.strftime("%a %d %b %H:%M")),
                                        (true, None) => when.clone(),
                                    };
                                    ui.label(RichText::new(sub).size(11.5).color(pal::MUTED()));
                                    ui.add(egui::Label::new(RichText::new(&command).monospace().size(12.0).color(color)).truncate());
                                });
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
            });
            if v.run.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Running...");
                    if crate::ui::small_button(ui, "Stop waiting").on_hover_text("The task may keep running on the server").clicked() {
                        v.run.cancel();
                    }
                });
            }
            match v.run.result() {
                Some(Ok(o)) => {
                    kit::list(120.0).id_salt("cron-run").show(ui, |ui| {
                        ui.label(RichText::new(o).monospace().size(11.5).color(pal::TEXT()));
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                None => {}
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(format!("{}  New task", icon::PLUS)).clicked() {
                    v.edit = Some((None, "0 3 * * *".into(), String::new()));
                }
                let reload = if v.changed { "Discard changes and reload" } else { "Reload" };
                if ui.add_enabled(!v.save.running(), egui::Button::new(format!("{}  {reload}", icon::ARROW_CLOCKWISE))).clicked() {
                    load(&mut v, app);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if v.save.running() {
                        ui.spinner();
                    }
                    if ui.add_enabled(v.changed && !v.save.running(), kit::primary_button("Save")).clicked() {
                        let (h, vault, root, text) = (v.host.clone(), app.vault.clone(), v.root, render(&v.lines));
                        v.saving = text.clone();
                        v.save.start(&app.shared.rt, &app.shared.ctx, save(h, vault, root, v.raw.clone(), text));
                    }
                    if v.changed {
                        ui.label(RichText::new("Not saved yet").size(12.0).color(pal::WARN()));
                    }
                    if let Some(Err(e)) = v.save.result() {
                        ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                    }
                });
            });
        });
    editor(app, ctx, &mut v);
    if let Some(i) = v.delete {
        let mut answer = None;
        crate::changes_page::modal(ctx, "cron-delete", |ui| {
            kit::heading(ui, "Delete task");
            ui.add_space(4.0);
            if let Line::Job { command, .. } = &v.lines[i] {
                ui.add(egui::Label::new(RichText::new(command).monospace()).wrap());
            }
            ui.label("It is removed when you press Save.");
            ui.add_space(8.0);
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
            v.lines.remove(i);
            v.changed = true;
        }
        if answer.is_some() {
            v.delete = None;
        }
    }
    if open {
        app.cron = Some(v);
    } else {
        v.table.cancel();
        v.save.cancel();
        v.run.cancel();
    }
}

fn editor(app: &mut App, ctx: &egui::Context, v: &mut CronView) {
    let Some((idx, mut when, mut command)) = v.edit.take() else { return };
    let mut done = None;
    let now = v.table.result().and_then(|r| r.ok()).and_then(|t| t.now);
    crate::changes_page::modal(ctx, "cron-editor", |ui| {
        kit::heading(ui, if idx.is_some() { "Edit task" } else { "New task" });
        ui.add_space(4.0);
        ui.label("When");
        ui.horizontal(|ui| {
            ui.add(kit::field(&mut when).desired_width((ui.available_width() - 100.0).clamp(110.0, 180.0)).font(egui::TextStyle::Monospace));
            egui::ComboBox::from_id_salt("cron-presets").selected_text("Pick").show_ui(ui, |ui| {
                for (name, spec) in PRESETS {
                    if ui.selectable_label(when == spec, name).clicked() {
                        when = spec.to_string();
                    }
                }
            });
        });
        let valid = when == "@reboot" || parse_spec(&when).is_some();
        let color = if valid { pal::ACCENT() } else { pal::DANGER() };
        ui.label(RichText::new(describe(&when)).color(color));
        if let (true, Some(n)) = (valid, now) {
            let mut t = n;
            let mut next = vec![];
            for _ in 0..3 {
                match next_run(&when, t) {
                    Some(x) => {
                        next.push(x.strftime("%a %d %b %H:%M").to_string());
                        t = x;
                    }
                    None => break,
                }
            }
            if !next.is_empty() {
                ui.label(RichText::new(format!("Next: {}", next.join(", "))).size(11.5).color(pal::MUTED()));
            }
        }
        ui.label(RichText::new("minute  hour  day  month  weekday   (* means every, */5 every 5th, 1-5 Monday to Friday)").size(11.0).color(pal::MUTED()));
        ui.add_space(6.0);
        ui.label("Command");
        ui.add(egui::TextEdit::singleline(&mut command).code_editor().desired_width(f32::INFINITY).hint_text("cd /srv/app && ./backup.sh >> /var/log/backup.log 2>&1"));
        ui.label(RichText::new("Tasks run without your terminal setup, so use full paths. Add >> file.log 2>&1 to keep the output.").size(11.0).color(pal::MUTED()));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(valid && !command.trim().is_empty(), kit::primary_button("OK")).clicked() {
                done = Some(true);
            }
            if ui.button("Cancel").clicked() {
                done = Some(false);
            }
        });
    });
    match done {
        Some(true) => {
            let line = Line::Job { on: true, when: when.trim().to_string(), command: command.trim().to_string() };
            match idx {
                Some(i) => v.lines[i] = line,
                None => v.lines.push(line),
            }
            v.changed = true;
        }
        Some(false) => {}
        None => v.edit = Some((idx, when, command)),
    }
    let _ = app;
}
