use super::*;

pub(super) fn history_tab(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    let w = ui.available_width();
    if !app.vault.settings.remember_commands {
        ui.label(RichText::new("Burrow does not remember the commands you run. Turn it on in Settings > Terminal.").size(12.5).color(pal::MUTED()));
        return;
    }
    ui.add(kit::field(&mut app.pages.side_hist_filter).hint_text("\u{E30C} Search commands").desired_width(w));
    ui.add_space(6.0);
    ui.label(RichText::new("Click to paste, \u{E3D0} to run, right-click for more").size(11.5).color(pal::MUTED()));
    let list: Vec<(String, u32, String)> = app.commands.find(Some(&s.host.id), &app.pages.side_hist_filter).into_iter().take(400).map(|e| (e.command.clone(), e.count, e.at.clone())).collect();
    let (mut forget, mut keep, mut forget_all) = (None, None, false);
    egui::ScrollArea::vertical().id_salt("side-history").auto_shrink([false, true]).show(ui, |ui| {
        if list.is_empty() {
            ui.label(RichText::new("Commands you run on this server show up here. They stay on this computer, encrypted, with passwords and tokens hidden.").size(12.0).color(pal::MUTED()));
        }
        for (cmd, count, at) in &list {
            let (row, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
            let resp = resp.button(cmd);
            let run_rect = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), Vec2::splat(26.0));
            let run = ui.interact(run_rect, resp.id.with("run"), Sense::click()).button("Run now");
            ui.painter().rect_filled(row, 7.0, if resp.hovered() || run.hovered() { pal::CARD_HOVER() } else { pal::CARD() });
            let clip = egui::Rect::from_min_max(row.min, egui::pos2(run_rect.left() - 4.0, row.bottom())).intersect(ui.clip_rect());
            let p = ui.painter().with_clip_rect(clip);
            p.text(row.left_center() + Vec2::new(10.0, -8.0), egui::Align2::LEFT_CENTER, cmd, egui::FontId::monospace(12.0), pal::TEXT());
            let when = at.get(..16).unwrap_or(at);
            let sub = if *count > 1 { format!("{when} · {count} times") } else { when.to_string() };
            p.text(row.left_center() + Vec2::new(10.0, 10.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(11.0), pal::MUTED());
            if run.hovered() {
                ui.painter().rect_filled(run_rect, 6.0, pal::ACCENT());
            }
            ui.painter().text(run_rect.center(), egui::Align2::CENTER_CENTER, "\u{E3D0}", egui::FontId::proportional(12.0), pal::TEXT());
            if run.on_hover_text("Run now").clicked() {
                app.send_to_terminal(cmd, true);
            } else {
                let resp = resp.on_hover_text(cmd);
                if resp.clicked() {
                    app.send_to_terminal(cmd, false);
                }
                crate::ui::context_menu(&resp, |ui| {
                    if ui.button("\u{E860}  Save as snippet").clicked() {
                        keep = Some(cmd.clone());
                        ui.close();
                    }
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(cmd.clone());
                        ui.close();
                    }
                    if ui.button("Forget this command").clicked() {
                        forget = Some(cmd.clone());
                        ui.close();
                    }
                });
            }
            ui.add_space(2.0);
        }
        if !list.is_empty() {
            ui.add_space(6.0);
            if ui.button("Forget all commands for this server").clicked() {
                forget_all = true;
            }
        }
    });
    if let Some(c) = forget {
        app.commands.forget(Some(&s.host.id), Some(&c));
    }
    if forget_all {
        app.confirm = Some(crate::confirm::Ask::new(format!("Forget all commands for {}?", s.host.display_name()), "The saved command history of this server is deleted from this computer.", "Forget all", crate::confirm::Act::ForgetCommands(s.host.id.clone())));
    }
    if let Some(c) = keep {
        let name: String = c.chars().take(40).collect();
        app.pages.snip_edit = Some((Snippet { name, command: c, ..Default::default() }, true));
        app.pages.scenarios_tab = false;
        app.active = 0;
        app.page = Page::Snippets;
    }
}

pub fn terminal_side(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    if s.local.is_some() {
        crate::agent_page::agent_side(app, ui, s);
        return;
    }
    ui.horizontal(|ui| {
        let mut tabs: Vec<(u8, &str, &str)> = vec![
            (0, "\u{E860}", "Snippets"),
            (6, egui_phosphor::regular::CLOCK_COUNTER_CLOCKWISE, "History: commands you ran on this server"),
            (1, "\u{E2CE}", "Session"),
            (5, egui_phosphor::regular::STACK, "Running: pm2, Docker and failed services on this server"),
            (2, "\u{E6C8}", "Look"),
            (3, egui_phosphor::regular::ROBOT, "Agent: Claude Code or Codex that sees this terminal"),
        ];
        if app.vault.settings.ai.enabled {
            tabs.push((4, egui_phosphor::regular::SPARKLE, "AI helper: explain errors, write commands (Ctrl+Shift+Space)"));
        }
        let running = crate::services_page::has_running(app, &s.host.id);
        ui.spacing_mut().item_spacing.x = 4.0;
        let each = ((ui.available_width() - 4.0 * (tabs.len() as f32 - 1.0)) / tabs.len() as f32).clamp(26.0, 38.0);
        for (id, icon, tip) in tabs {
            let sel = app.side_tab == id;
            let r = kit::icon_toggle(ui, icon, sel, Vec2::new(each, 30.0)).on_hover_text(tip);
            if id == 5 && running && !sel {
                ui.painter().circle_filled(r.rect.right_top() + Vec2::new(-6.0, 6.0), 3.5, pal::OK());
            }
            if r.clicked() {
                app.side_tab = id;
            }
        }
    });
    ui.add_space(10.0);
    if app.side_tab == 3 {
        crate::agent_page::side_agent_tab(app, ui, s);
        return;
    }
    if app.side_tab == 5 {
        crate::services_page::running_tab(app, ui, s);
        return;
    }
    if app.side_tab == 6 {
        history_tab(app, ui, s);
        return;
    }
    if app.side_tab == 4 && app.vault.settings.ai.enabled {
        crate::ai::panel(app, ui, s);
        return;
    }
    match app.side_tab {
        0 => {
            let w = ui.available_width();
            ui.add(kit::field(&mut app.pages.side_snip_filter).hint_text("\u{E30C} Search snippets").desired_width(w));
            ui.add_space(6.0);
            ui.label(RichText::new("Click to paste, \u{E3D0} to run").size(11.5).color(pal::MUTED()));
            let f = app.pages.side_snip_filter.to_lowercase();
            let list: Vec<Snippet> = app.vault.snippets.iter().filter(|x| f.is_empty() || x.name.to_lowercase().contains(&f)).cloned().collect();
            egui::ScrollArea::vertical().id_salt("side-snippets").auto_shrink([false, true]).show(ui, |ui| {
                for sn in list {
                    let (row, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::click());
                    let resp = resp.button(&sn.name);
                    let run_rect = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), Vec2::splat(26.0));
                    let run = ui.interact(run_rect, resp.id.with("run"), Sense::click()).button("Run now");
                    let fill = if resp.hovered() || run.hovered() { pal::CARD_HOVER() } else { pal::CARD() };
                    ui.painter().rect_filled(row, 7.0, fill);
                    let clip = egui::Rect::from_min_max(row.min, egui::pos2(run_rect.left() - 4.0, row.bottom())).intersect(ui.clip_rect());
                    let p = ui.painter().with_clip_rect(clip);
                    p.text(row.left_center() + Vec2::new(10.0, -8.0), egui::Align2::LEFT_CENTER, &sn.name, egui::FontId::proportional(13.5), pal::TEXT());
                    let first = sn.command.lines().next().unwrap_or("");
                    p.text(row.left_center() + Vec2::new(10.0, 9.0), egui::Align2::LEFT_CENTER, first, egui::FontId::monospace(11.0), pal::MUTED());
                    if run.hovered() {
                        ui.painter().rect_filled(run_rect, 6.0, pal::ACCENT());
                    }
                    ui.painter().text(run_rect.center(), egui::Align2::CENTER_CENTER, "\u{E3D0}", egui::FontId::proportional(12.0), pal::TEXT());
                    if run.on_hover_text("Run now").clicked() {
                        app.use_snippet(&sn, crate::app::SnipThen::Run);
                    } else if resp.on_hover_text(&sn.command).clicked() {
                        app.use_snippet(&sn, crate::app::SnipThen::Paste);
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(6.0);
                if ui.button("+ Manage snippets").clicked() {
                    app.active = 0;
                    app.page = Page::Snippets;
                }
            });
        }
        1 => {
            egui::ScrollArea::vertical().id_salt("side-session").auto_shrink([false, false]).show(ui, |ui| {
                ui.label(RichText::new(s.host.display_name()).strong().size(15.0).color(pal::TEXT()));
                ui.label(RichText::new(s.host.target()).color(pal::MUTED()));
                ui.label(RichText::new(format!("Opened {}", s.started)).size(12.0).color(pal::MUTED()));
                if s.by_agent {
                    ui.label(RichText::new("\u{EB5A} Opened by an AI agent").color(pal::WARN()));
                }
                if s.tmux.is_some() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("\u{221E}  Persistent terminal").strong().color(pal::ACCENT()));
                    ui.label(RichText::new("It keeps running on the server in tmux. Closing this tab or losing the connection leaves it running; type exit to end it.").size(12.0).color(pal::MUTED()));
                    if ui.button("\u{221E}  All persistent terminals here").clicked() {
                        let h = s.host.clone();
                        app.show_kept(&h);
                    }
                }
                ui.add_space(10.0);
                if ui.button("\u{E24A}  Browse files on this server").clicked() {
                    let h = s.host.clone();
                    app.open_sftp(Some(&h));
                }
                if ui.button("\u{E036}  Reconnect").clicked() {
                    app.reconnect(s.id);
                }
                if app.vault.settings.record_terminals && ui.button(format!("{}  Recordings", egui_phosphor::regular::RECORD)).clicked() {
                    crate::record::open(app);
                }
                if ui.button("\u{E198}  Copy screen text").clicked() {
                    ui.ctx().copy_text(s.screen_text());
                    app.toast("Copied", true);
                }
                if ui.button("\u{E3B4}  Edit server").clicked() {
                    let id = s.host.id.clone();
                    app.edit_host(&id);
                }
                ui.add_space(10.0);
                let mut all = app.broadcast;
                if ui.checkbox(&mut all, "Type into all open terminals").on_hover_text("Everything you type goes to every connected terminal").changed() {
                    app.set_broadcast(all);
                }
                ui.add_space(10.0);
                ui.separator();
                crate::notes::view(app, ui, s);
            });
        }
        _ => {
            egui::ScrollArea::vertical().id_salt("side-look").auto_shrink([false, false]).show(ui, |ui| {
                let mut changed = false;
                ui.label("Font size");
                changed |= kit::slider_row(ui, &mut app.vault.settings.font_size, 9.0..=26.0, 1.0, |v| format!("{v:.0} px")).changed();
                ui.add_space(8.0);
                ui.label("Theme");
                for (i, t) in app.themes.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                    let resp = resp.choice(egui::accesskit::Role::RadioButton, t.name, app.vault.settings.term_theme == i);
                    ui.painter().rect_filled(r, 6.0, t.bg);
                    ui.painter().text(r.left_center() + Vec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, t.name, egui::FontId::proportional(13.0), t.fg);
                    for k in 0..6 {
                        ui.painter().circle_filled(r.right_center() - Vec2::new(14.0 + k as f32 * 13.0, 0.0), 4.0, t.palette[k + 1]);
                    }
                    if app.vault.settings.term_theme == i {
                        ui.painter().rect_stroke(r, 6.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
                    }
                    if resp.clicked() {
                        app.vault.settings.term_theme = i;
                        changed = true;
                    }
                }
                if changed {
                    app.dirty = true;
                }
            });
        }
    }
}
