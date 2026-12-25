pub use burrow_core::scenarios::*;
use crate::app::App;
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

struct Starting {
    scenario: Scenario,
    values: Vec<(String, String)>,
    hosts: Vec<String>,
}

struct Running {
    live: Arc<Mutex<Live>>,
    task: tokio::task::AbortHandle,
    told: Option<(usize, usize)>,
    told_end: bool,
}

#[derive(Default)]
pub struct State {
    edit: Option<(Scenario, bool)>,
    starting: Option<Starting>,
    running: Option<Running>,
}

pub fn forget(app: &mut App, id: &str) {
    app.vault.scenarios.retain(|s| s.id != id);
    if app.pages.scenarios.edit.as_ref().is_some_and(|(s, _)| s.id == id) {
        app.pages.scenarios.edit = None;
    }
    app.save();
}

fn start(app: &mut App, s: Starting) {
    let hosts: Vec<Host> = app.vault.hosts.iter().filter(|h| s.hosts.contains(&h.id)).cloned().collect();
    let live = Arc::new(Mutex::new(Live::new(s.scenario.name.clone(), &hosts, s.scenario.filled(&s.values))));
    let (vault, ctx) = (app.vault.clone(), app.shared.ctx.clone());
    let exec = move |h: usize, cmd: String| -> Answered {
        let (host, vault) = (hosts[h].clone(), vault.clone());
        Box::pin(async move {
            let link = crate::job::connect(&host, &vault).await?;
            crate::ssh::exec(&link.handle, &cmd, Duration::from_secs(STEP_LIMIT), None).await
        })
    };
    let task = app.shared.rt.spawn(play(live.clone(), exec, move || ctx.request_repaint())).abort_handle();
    app.pages.scenarios.running = Some(Running { live, task, told: None, told_end: false });
}

fn stop(r: &Running) {
    r.task.abort();
    let mut l = r.live.lock();
    if l.end.is_some() {
        return;
    }
    for row in l.rows.iter_mut().flatten() {
        match row.now {
            Now::Running => row.now = Now::Failed("Stopped while running. The command may still be working on the server.".into()),
            Now::Asking => row.now = Now::Waiting,
            _ => {}
        }
    }
    l.end = Some(End::Stopped("You stopped it".into()));
}

pub fn tick(app: &mut App, ctx: &egui::Context) {
    let Some(r) = app.pages.scenarios.running.as_mut() else { return };
    let away = !ctx.input(|i| i.focused);
    let l = r.live.lock();
    let asking = l.asking();
    if asking != r.told {
        r.told = asking;
        if let (Some((h, n)), true) = (asking, away) {
            crate::alerts::notify(&format!("{} waits for you", l.name), &format!("Step {} on {}", l.steps[n].title(n), l.hosts[h].0));
        }
    }
    if let (Some(end), false) = (&l.end, r.told_end) {
        r.told_end = true;
        if away {
            let text = match end {
                End::Done { failed: 0 } => "Every step worked".to_string(),
                End::Done { failed } => format!("Finished, {failed} did not work"),
                End::Stopped(why) => why.clone(),
            };
            crate::alerts::notify(&l.name, &text);
        }
    }
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    if running_ui(app, ui) {
        return;
    }
    if let Some((s, is_new)) = app.pages.scenarios.edit.take() {
        edit_ui(app, ui, s, is_new);
        return;
    }
    egui::ScrollArea::vertical().id_salt("scenarios").auto_shrink([false, false]).show(ui, |ui| {
        if app.vault.scenarios.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, icon::LIST_CHECKS);
                ui.label(RichText::new("No scenarios yet").strong().size(15.0).color(pal::TEXT()));
                ui.label(RichText::new("Put commands in order, like update, restart, check that the page answers.\nBurrow runs them one by one, asks before risky steps and stops when one fails.").color(pal::MUTED()));
            });
        }
        for s in app.vault.scenarios.clone() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, icon::LIST_CHECKS, pal::ACCENT(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 190.0).max(140.0));
                        ui.add(egui::Label::new(RichText::new(&s.name).strong().color(pal::TEXT())).truncate());
                        let asks = s.steps.iter().filter(|x| x.stops_to_ask()).count();
                        let mut text = if s.steps.len() == 1 { "1 step".to_string() } else { format!("{} steps", s.steps.len()) };
                        if asks > 0 {
                            text.push_str(&format!("  ·  asks you {}", if asks == 1 { "once".to_string() } else { format!("{asks} times") }));
                        }
                        if !s.description.trim().is_empty() {
                            text.push_str(&format!("  ·  {}", s.description.trim()));
                        }
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(pal::MUTED())).truncate());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        crate::ui::menu_button(ui, icon::DOTS_THREE, |ui| {
                            if ui.button(format!("{}  Copy as Markdown", icon::COPY)).clicked() {
                                ui.ctx().copy_text(markdown(&s));
                                app.toast("Copied as Markdown", true);
                                ui.close();
                            }
                            if ui.button(format!("{}  Save as Markdown…", icon::FILE_TEXT)).clicked() {
                                ui.close();
                                save_markdown(app, &s);
                            }
                            if ui.button(RichText::new(format!("{}  Delete", icon::TRASH)).color(pal::DANGER())).clicked() {
                                ui.close();
                                app.confirm = Some(crate::confirm::Ask::new(format!("Delete the scenario \"{}\"?", s.name), "", "Delete", crate::confirm::Act::DeleteScenario(s.id.clone())));
                            }
                        }).response.on_hover_text("More actions");
                        if ui.button(icon::PENCIL_SIMPLE).on_hover_text("Edit").clicked() {
                            app.pages.scenarios.edit = Some((s.clone(), false));
                        }
                        if ui.add(kit::primary_button("Run…")).clicked() {
                            app.pages.scenarios.starting = Some(Starting { values: s.params(), scenario: s.clone(), hosts: vec![] });
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    });
}

pub fn new(app: &mut App) {
    app.pages.scenarios.edit = Some((Scenario { name: "New scenario".into(), steps: vec![Step::default()], ..Default::default() }, true));
}

pub fn busy(app: &App) -> bool {
    app.pages.scenarios.edit.is_some() || app.pages.scenarios.running.is_some()
}

fn save_markdown(app: &mut App, s: &Scenario) {
    let name: String = s.name.trim().to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let data = markdown(s);
    let fut = rfd::AsyncFileDialog::new().add_filter("Markdown", &["md"]).set_file_name(format!("{}.md", name.trim_matches('-'))).save_file();
    let events = app.shared.events.clone();
    let ctx = app.shared.ctx.clone();
    app.shared.rt.spawn(async move {
        if let Some(h) = fut.await {
            let p = h.path().to_path_buf();
            let res = tokio::task::spawn_blocking(move || std::fs::write(&p, data).map(|()| p)).await;
            let msg = match res {
                Ok(Ok(p)) => (format!("Saved {}", p.display()), true),
                Ok(Err(e)) => (format!("{e}"), false),
                Err(e) => (format!("{e}"), false),
            };
            let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
            ctx.request_repaint();
        }
    });
}

fn step_ui(ui: &mut egui::Ui, n: usize, last: bool, s: &mut Step) -> Option<i8> {
    let mut act = None;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}", n + 1)).strong().size(15.0).color(pal::ACCENT()));
            ui.add(kit::field(&mut s.name).hint_text("What this step does").desired_width((ui.available_width() - 158.0).max(120.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(icon::TRASH).on_hover_text("Remove this step").clicked() {
                    act = Some(0);
                }
                if ui.add_enabled(!last, egui::Button::new(icon::ARROW_DOWN)).on_hover_text("Move down").clicked() {
                    act = Some(1);
                }
                if ui.add_enabled(n > 0, egui::Button::new(icon::ARROW_UP)).on_hover_text("Move up").clicked() {
                    act = Some(-1);
                }
            });
        });
        let rows = s.command.lines().count().clamp(1, 8);
        ui.add(egui::TextEdit::multiline(&mut s.command).id_salt(("step-cmd", n)).code_editor().margin(egui::Margin::symmetric(8, 5)).hint_text("sudo systemctl restart nginx").desired_rows(rows).desired_width(f32::INFINITY));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("It worked when").color(pal::MUTED()));
            egui::ComboBox::from_id_salt(("step-check", n)).width(200.0).selected_text(s.check.label()).show_ui(ui, |ui| {
                for c in Check::ALL {
                    ui.selectable_value(&mut s.check, c, c.label());
                }
            });
            if s.check.needs_text() {
                ui.add(kit::field(&mut s.text).hint_text("active (running)").desired_width(180.0));
            }
        });
        let risks = s.risks();
        ui.horizontal_wrapped(|ui| {
            if risks.is_empty() {
                ui.checkbox(&mut s.ask, "Ask me before this step");
            } else {
                ui.label(RichText::new(format!("{}  Always asks first: {}", icon::WARNING, risks.join(", "))).size(12.5).color(pal::WARN()));
            }
            if s.check != Check::Anything {
                ui.checkbox(&mut s.go_on, "Go on even when it fails");
            }
        });
    });
    ui.add_space(6.0);
    act
}

fn edit_ui(app: &mut App, ui: &mut egui::Ui, mut s: Scenario, is_new: bool) {
    let mut keep = true;
    let problem = s.problem();
    ui.horizontal(|ui| {
        if ui.add_enabled(problem.is_none(), kit::primary_button("Save")).clicked() {
            match app.vault.scenarios.iter_mut().find(|x| x.id == s.id) {
                Some(x) => *x = s.clone(),
                None => app.vault.scenarios.push(s.clone()),
            }
            app.save();
            keep = false;
        }
        if ui.button("Cancel").clicked() {
            keep = false;
        }
        if let Some(p) = problem {
            ui.label(RichText::new(p).size(12.5).color(pal::MUTED()));
        }
    });
    ui.add_space(6.0);
    egui::ScrollArea::vertical().id_salt(("scenario-edit", &s.id)).auto_shrink([false, false]).show(ui, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let wide = ui.available_width();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(wide * 0.38);
                    ui.label(RichText::new("Name").size(12.5).color(pal::MUTED()));
                    ui.add(kit::field(&mut s.name).desired_width(wide * 0.38));
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new("Description").size(12.5).color(pal::MUTED()));
                    ui.add(kit::field(&mut s.description).desired_width(f32::INFINITY));
                });
            });
        });
        ui.add_space(6.0);
        let count = s.steps.len();
        let mut act = None;
        for (n, step) in s.steps.iter_mut().enumerate() {
            if let Some(a) = step_ui(ui, n, n + 1 == count, step) {
                act = Some((n, a));
            }
        }
        match act {
            Some((n, 0)) => {
                s.steps.remove(n);
            }
            Some((n, by)) => s.steps.swap(n, n.saturating_add_signed(by as isize)),
            None => {}
        }
        ui.horizontal(|ui| {
            if ui.button("+ Add step").clicked() {
                s.steps.push(Step::default());
            }
            if !app.vault.snippets.is_empty() {
                crate::ui::menu_button(ui, "+ Add from a snippet", |ui| {
                    kit::list(260.0).show(ui, |ui| {
                        for sn in &app.vault.snippets {
                            if ui.button(&sn.name).clicked() {
                                s.steps.push(Step { name: sn.name.clone(), command: sn.for_exec(&sn.command), ..Default::default() });
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Each step starts in the home folder, so write cd in the step that needs it. {{name}} or {{name:default}} is asked once, before the first step.").size(11.5).color(pal::MUTED()));
        ui.add_space(8.0);
    });
    if keep {
        app.pages.scenarios.edit = Some((s, is_new));
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut s) = app.pages.scenarios.starting.take() else { return };
    let mut answer = None;
    crate::changes_page::modal(ctx, "scenario-start", |ui| {
        ui.label(RichText::new(format!("Run \"{}\"", s.scenario.name)).strong().size(16.0).color(pal::TEXT()));
        ui.add_space(6.0);
        if !s.values.is_empty() {
            egui::Grid::new("scenario-values").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                for (name, value) in s.values.iter_mut() {
                    ui.label(name.as_str());
                    ui.add(kit::field(value).desired_width(260.0));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
        }
        ui.label(RichText::new("On these servers, one after another").size(12.5).color(pal::MUTED()));
        kit::list(200.0).id_salt("scenario-hosts").auto_shrink([false, true]).show(ui, |ui| {
            for h in &app.vault.hosts {
                let mut on = s.hosts.contains(&h.id);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut on, h.display_name()).changed() {
                        if on {
                            s.hosts.push(h.id.clone());
                        } else {
                            s.hosts.retain(|x| *x != h.id);
                        }
                    }
                    if h.production {
                        kit::prod_badge(ui);
                    }
                });
            }
            if app.vault.hosts.is_empty() {
                ui.label(RichText::new("Add a server first").color(pal::MUTED()));
            }
        });
        ui.add_space(6.0);
        if s.hosts.len() > 1 {
            ui.label(RichText::new("When a step fails on one server, the next servers are left alone.").size(12.0).color(pal::MUTED()));
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            let label = match s.hosts.len() {
                0 | 1 => "Run".to_string(),
                n => format!("Run on {n} servers"),
            };
            if ui.add_enabled(!s.hosts.is_empty(), kit::primary_button(&label)).clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    match answer {
        Some(true) => start(app, s),
        Some(false) => {}
        None => app.pages.scenarios.starting = Some(s),
    }
}

fn row_ui(ui: &mut egui::Ui, id: (usize, usize, usize), step: &Step, row: &Row) {
    let (mark, color) = match &row.now {
        Now::Waiting => (icon::CIRCLE, pal::MUTED()),
        Now::Asking => (icon::QUESTION, pal::WARN()),
        Now::Running => (icon::CIRCLE_NOTCH, pal::ACCENT()),
        Now::Passed => (icon::CHECK_CIRCLE, pal::OK()),
        Now::Failed(_) => (icon::X_CIRCLE, pal::DANGER()),
        Now::Skipped => (icon::MINUS_CIRCLE, pal::MUTED()),
    };
    let key = egui::Id::unique(("scenario-out", id));
    let has_output = !row.output.trim().is_empty();
    let mut open = ui.data(|d| d.get_temp(key)).unwrap_or(matches!(row.now, Now::Failed(_)));
    ui.horizontal(|ui| {
        if row.now == Now::Running {
            ui.add(egui::Spinner::new().size(15.0));
        } else {
            ui.label(RichText::new(mark).size(16.0).color(color));
        }
        let note = match &row.now {
            Now::Skipped => "skipped".to_string(),
            Now::Passed | Now::Failed(_) if row.secs > 0 => crate::done::lasted(Duration::from_secs(row.secs)),
            _ => String::new(),
        };
        let text = if row.now == Now::Waiting { pal::MUTED() } else { pal::TEXT() };
        ui.add(egui::Label::new(RichText::new(step.title(id.2)).color(text)).truncate());
        ui.label(RichText::new(note).size(11.5).color(pal::MUTED()));
        if has_output {
            let arrow = if open { icon::CARET_UP } else { icon::CARET_DOWN };
            if ui.add(egui::Label::new(RichText::new(format!("Output {arrow}")).size(12.0).color(pal::ACCENT())).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                open = !open;
                ui.data_mut(|d| d.insert_temp(key, open));
            }
        }
    });
    if let Now::Failed(why) = &row.now {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.add(egui::Label::new(RichText::new(why).size(12.5).color(pal::DANGER())).wrap());
        });
    }
    if has_output && open {
        egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::list(220.0).id_salt(("scenario-out-scroll", id)).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(row.output.trim_end()).monospace().size(12.0).color(pal::TEXT())).wrap());
            });
        });
    }
}

fn running_ui(app: &mut App, ui: &mut egui::Ui) -> bool {
    let Some(r) = app.pages.scenarios.running.take() else { return false };
    let mut keep = true;
    let mut halt = false;
    let run = Arc::as_ptr(&r.live) as usize;
    {
        let mut l = r.live.lock();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&l.name).strong().size(15.0).color(pal::TEXT()));
            let (text, color) = match &l.end {
                None if l.asking().is_some() => ("Waits for you".to_string(), pal::WARN()),
                None => ("Running".to_string(), pal::ACCENT()),
                Some(End::Done { failed: 0 }) => ("Every step worked".to_string(), pal::OK()),
                Some(End::Done { failed }) => (format!("Finished, {failed} did not work"), pal::WARN()),
                Some(End::Stopped(why)) => (why.clone(), pal::DANGER()),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if l.end.is_some() {
                    keep = !ui.button("Close").clicked();
                } else {
                    halt = ui.add(kit::danger_button("Stop")).clicked();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            });
        });
        ui.add_space(6.0);
        if let Some((h, n)) = l.asking() {
            let step = l.steps[n].clone();
            let (host, production) = l.hosts[h].clone();
            let mut answer = None;
            kit::card_frame().stroke((1.5, pal::WARN())).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Run step {} on {host}?", n + 1)).strong().size(15.0).color(pal::TEXT()));
                    if production {
                        kit::prod_badge(ui);
                    }
                });
                let risks = step.risks();
                if !risks.is_empty() {
                    ui.label(RichText::new(format!("{}  This can do damage: {}", icon::WARNING, risks.join(", "))).color(pal::WARN()));
                }
                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::list(120.0).id_salt("scenario-ask").show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(step.command.trim_end()).monospace().size(12.0).color(pal::TEXT())).wrap());
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.add(kit::primary_button("Run this step")).clicked() {
                        answer = Some(Answer::Run);
                    }
                    if ui.button("Skip it").clicked() {
                        answer = Some(Answer::Skip);
                    }
                    if ui.button("Stop here").clicked() {
                        answer = Some(Answer::Stop);
                    }
                });
            });
            ui.add_space(6.0);
            if let (Some(a), Some(tx)) = (answer, if answer.is_some() { l.answer.take() } else { None }) {
                let _ = tx.send(a);
            }
        }
        egui::ScrollArea::vertical().id_salt("scenario-run").auto_shrink([false, false]).show(ui, |ui| {
            for (h, rows) in l.rows.iter().enumerate() {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&l.hosts[h].0).strong().color(pal::TEXT()));
                        if l.hosts[h].1 {
                            kit::prod_badge(ui);
                        }
                    });
                    for (n, row) in rows.iter().enumerate() {
                        row_ui(ui, (run, h, n), &l.steps[n], row);
                    }
                });
                ui.add_space(8.0);
            }
        });
    }
    if halt {
        stop(&r);
    }
    if keep {
        app.pages.scenarios.running = Some(r);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_scenario_is_made_and_run_in_the_window() {
        let mut v = crate::model::Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.hosts.push(Host { id: "web".into(), label: "web".into(), address: "127.0.0.1".into(), port: 0, ..Default::default() });
        for size in [crate::ui_tests::SIZES[0], crate::ui_tests::SIZES[1]] {
            let mut s = crate::ui_tests::Screen::new(size, &v, App::new);
            s.app.page = crate::app::Page::Scenarios;
            s.settle();
            let at = s.need("+ New scenario");
            s.click(at);
            s.need("Step 1 has no command");
            s.app.pages.scenarios.edit.as_mut().unwrap().0.steps[0].command = "sudo reboot".into();
            s.settle();
            s.need("Always asks first");
            let at = s.seen.iter().find(|x| x.text == "Save").unwrap().rect.center();
            s.click(at);
            assert_eq!(s.app.vault.scenarios.len(), 1);
            s.need("1 step  ·  asks you once");
            let at = s.need("Run…");
            s.click(at);
            let at = s.need("web");
            s.click(at);
            let at = s.seen.iter().find(|x| x.text == "Run").unwrap().rect.center();
            s.click(at);
            let from = Instant::now();
            while s.find("Run step 1 on web?").is_none() && from.elapsed() < Duration::from_secs(5) {
                s.settle();
            }
            let at = s.need("Run this step");
            s.click(at);
            while s.find("Step 1 did not work on web").is_none() && from.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(50));
                s.settle();
            }
            let at = s.need("Close");
            s.click(at);
            assert!(!busy(&s.app));
        }
    }
}
