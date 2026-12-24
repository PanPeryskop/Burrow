use super::*;fn more_lines(ui: &mut egui::Ui, all: usize, shown: usize) {
    if all > shown {
        let n = all - shown;
        ui.label(RichText::new(format!("and {n} more line{}", if n == 1 { "" } else { "s" })).size(12.0).color(pal::WARN()));
    }
}

impl App {
    pub(super) fn notes_ui(&mut self, ctx: &egui::Context) {
        let (open, loading, releases, error) = {
            let s = self.notes.state.lock();
            (s.open, s.loading, s.releases.clone(), s.error.clone())
        };
        if !open {
            return;
        }
        let mut close = false;
        close |= crate::a11y::backdrop(ctx, "notes", 130);
        egui::Window::new("release-notes")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .fixed_size([680.0_f32.min(ctx.content_rect().width() - 40.0), 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(24.0).corner_radius(12.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(egui_phosphor::regular::GIFT).size(26.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("What's new in Burrow {}", env!("CARGO_PKG_VERSION"))).strong().size(17.0).color(pal::TEXT()));
                        ui.label(RichText::new("Burrow was updated. Here is what changed.").size(12.5).color(pal::MUTED()));
                    });
                });
                ui.add_space(12.0);
                let list_h = (ctx.content_rect().height() * 0.58).min((ctx.content_rect().height() - 160.0).max(100.0)).max(100.0);
                kit::list(list_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Loading release notes").color(pal::MUTED()));
                        });
                    }
                    if let Some(e) = &error {
                        ui.label(RichText::new(e).color(pal::DANGER()));
                    }
                    for (i, r) in releases.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Burrow {}", r.version)).strong().size(15.0).color(pal::TEXT()));
                            ui.label(RichText::new(&r.date).size(12.0).color(pal::MUTED()));
                        });
                        ui.add_space(4.0);
                        if r.body.is_empty() {
                            ui.label(RichText::new("No notes were written for this version.").color(pal::MUTED()));
                        } else {
                            kit::markdown(ui, &r.body);
                        }
                        if !r.page.is_empty() {
                            ui.add_space(2.0);
                            ui.hyperlink_to(RichText::new("Open on GitHub").size(12.0), &r.page);
                        }
                    }
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.add(kit::primary_button("Got it").min_size(Vec2::new(110.0, 34.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
        if close {
            self.notes.state.lock().open = false;
        }
    }

    pub(super) fn snippet_ask_ui(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.snippet_ask.take() else { return };
        let mut done = None;
        let mut keep = true;
        let focus_id = egui::Id::unique("snippet-ask-focus");
        let need_focus = !ctx.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        crate::changes_page::modal(ctx, "snippet-ask", |ui| {
            kit::heading(ui, &format!("{}  {}", egui_phosphor::regular::CODE, ask.snippet.name));
            ui.label(RichText::new("Fill in the values for this snippet.").color(pal::MUTED()));
            ui.add_space(6.0);
            let mut first = true;
            let mut submitted = false;
            egui::Grid::new("snippet-values").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                let field_w = (ui.available_width() - 120.0).clamp(140.0, 280.0);
                for (name, value) in ask.values.iter_mut() {
                    ui.label(name.as_str());
                    let r = ui.add(kit::field(value).desired_width(field_w));
                    if first && need_focus {
                        r.request_focus();
                        ctx.data_mut(|d| d.insert_temp(focus_id, true));
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submitted = true;
                    }
                    first = false;
                    ui.end_row();
                }
            });
            let preview = model::fill_snippet(&ask.snippet.command, &ask.values);
            ui.add_space(6.0);
            ui.label(RichText::new(preview.lines().take(6).collect::<Vec<_>>().join("\n")).monospace().size(12.0).color(pal::MUTED()));
            more_lines(ui, preview.lines().count(), 6);
            ui.add_space(8.0);
            let enter = submitted || crate::a11y::enter(ui);
            ui.horizontal(|ui| {
                let label = match ask.then {
                    SnipThen::Paste => "Paste",
                    SnipThen::Run => "Run",
                    SnipThen::Hosts => "Run on servers",
                };
                if ui.add(kit::primary_button(label)).clicked() || enter {
                    done = Some(preview.clone());
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    keep = false;
                }
            });
        });
        if let Some(cmd) = done {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
            let (sn, then) = (ask.snippet.clone(), ask.then);
            self.finish_snippet(&sn, &cmd, then);
            return;
        }
        if keep {
            self.snippet_ask = Some(ask);
        } else {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
        }
    }

    pub(super) fn paste_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some((sess, text, mut dont_ask)) = self.paste_confirm.take() else { return };
        let lines: Vec<&str> = text.trim_end_matches('\r').split('\r').collect();
        let production = self.shared.session(sess).is_some_and(|s| self.receivers(&s).iter().any(|t| self.is_production(t)));
        let mut answer = None;
        crate::changes_page::modal_fixed(ctx, "paste-confirm", |ui| {
            ui.label(RichText::new(format!("Paste {} lines?", lines.len())).strong().size(16.0).color(pal::TEXT()));
            ui.label(RichText::new("Each line runs as a command as soon as it is pasted.").size(12.5).color(pal::MUTED()));
            ui.add_space(6.0);
            egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                kit::list(220.0_f32.min((ctx.content_rect().height() - 210.0).max(90.0))).id_salt("paste-preview").auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for l in lines.iter().take(200) {
                        ui.label(RichText::new(*l).monospace().size(12.0).color(pal::TEXT()));
                    }
                });
            });
            more_lines(ui, lines.len(), 200);
            ui.add_space(6.0);
            if production {
                kit::prod_badge(ui);
            } else {
                crate::confirm::dont_ask_again(ui, &mut dont_ask);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Paste")).clicked() || !production && crate::a11y::enter(ui) {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        match answer {
            None => self.paste_confirm = Some((sess, text, dont_ask)),
            Some(go) => {
                if go {
                    let targets = match self.shared.session(sess) {
                        Some(s) => self.receivers(&s),
                        None => vec![],
                    };
                    for s in targets {
                        s.send(text.clone());
                    }
                }
                if dont_ask && go {
                    self.vault.settings.confirm_paste = false;
                    self.dirty = true;
                }
            }
        }
    }

    pub(super) fn kept_ui(&mut self, ctx: &egui::Context) {
        let (host, loading, result, busy) = {
            let m = self.kept.lock();
            (m.host.clone(), m.loading, m.result.clone(), m.busy.clone())
        };
        let Some(host) = host else { return };
        let mut close = false;
        let mut attach: Option<String> = None;
        let mut kill: Option<String> = None;
        let mut new_one = false;
        crate::changes_page::modal(ctx, "kept-terminals", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("\u{221E}  Persistent terminals on {}", host.display_name())).strong().size(16.0).color(pal::TEXT()));
                if loading {
                    ui.spinner();
                }
            });
            ui.label(RichText::new("These keep running on the server in tmux, even when Burrow is closed or the connection drops. Attach to pick one up again.").size(12.0).color(pal::MUTED()));
            ui.add_space(10.0);
            match &result {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("None yet. Open one with the button below.").color(pal::MUTED()));
                }
                Some(Ok(list)) => {
                    for k in list {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(busy.is_none(), egui::Button::new("End")).on_hover_text("Stop it and everything running in it").clicked() {
                                    kill = Some(k.name.clone());
                                }
                                if ui.add(kit::primary_button("Attach")).clicked() {
                                    attach = Some(k.name.clone());
                                }
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let (dot, tip) = if k.attached { (pal::OK(), "open in a terminal right now") } else { (pal::MUTED(), "running in the background") };
                                    ui.label(RichText::new("\u{25CF}").color(dot)).on_hover_text(tip);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.add(egui::Label::new(RichText::new(&k.name).strong().color(pal::TEXT())).truncate());
                                        let what = if k.command.is_empty() { String::new() } else { format!(" · running {}", k.command) };
                                        ui.add(egui::Label::new(RichText::new(format!("since {}{what}", k.created)).size(11.5).color(pal::MUTED())).truncate());
                                    });
                                });
                            });
                        });
                        ui.add_space(4.0);
                    }
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("\u{221E}  New persistent terminal").clicked() {
                    new_one = true;
                }
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        });
        if let Some(name) = attach {
            self.open_terminal(&host, None, Some(name));
            close = true;
        }
        if new_one {
            self.open_terminal(&host, None, Some(crate::persist::new_name()));
            close = true;
        }
        if let Some(name) = kill {
            crate::persist::kill(&self.kept, &self.shared.rt, &self.shared.ctx, host.clone(), self.vault.clone(), name);
        }
        if close {
            *self.kept.lock() = Default::default();
        }
    }

    pub(super) fn held_ui(&mut self, ctx: &egui::Context) {
        let Some(h) = self.held.take() else { return };
        let mut answer = None;
        let mut settings = false;
        crate::changes_page::modal(ctx, "held-command", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(egui_phosphor::regular::WARNING_OCTAGON).size(26.0).color(pal::DANGER()));
                ui.vertical(|ui| {
                    ui.label(RichText::new("This command can do damage").strong().size(16.0).color(pal::TEXT()));
                    let names: Vec<&str> = h.hosts.iter().map(|x| x.0.as_str()).collect();
                    let place = if names.len() > 1 { format!("It would run on {} servers: {}", names.len(), names.join(", ")) } else { format!("It would run on {}", names.join("")) };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(place).size(12.5).color(pal::MUTED()));
                        if h.hosts.iter().any(|x| x.1) {
                            kit::prod_badge(ui);
                        }
                    });
                });
            });
            ui.add_space(10.0);
            egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::list(160.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&h.command).monospace().size(12.5).color(pal::TEXT())).wrap());
                });
            });
            ui.add_space(8.0);
            for r in &h.reasons {
                ui.label(RichText::new(format!("{}  {r}", egui_phosphor::regular::WARNING)).color(pal::WARN()));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Run anyway").strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER()).min_size(Vec2::new(120.0, 34.0))).clicked() {
                    answer = Some(true);
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(100.0, 34.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.link(RichText::new("Warning settings").size(12.0)).clicked() {
                        settings = true;
                        answer = Some(false);
                    }
                });
            });
        });
        if settings {
            self.active = 0;
            self.page = Page::Settings;
            self.pages.settings_tab = crate::pages::SettingsTab::Safety;
        }
        match answer {
            None => self.held = Some(h),
            Some(go) => {
                if go {
                    for id in &h.targets {
                        if let Some(s) = self.shared.session(*id) {
                            s.send(h.send.clone());
                        }
                    }
                }
                if let Some(p) = self.active_pane() {
                    p.view.focus_next = true;
                }
            }
        }
    }

    pub(super) fn approvals_ui(&mut self, ctx: &egui::Context) {
        let pending = {
            let list = self.shared.approvals.lock();
            list.first().map(|a| (a.clone(), list.len()))
        };
        let Some((ask, count)) = pending else {
            self.approval_seen = None;
            return;
        };
        if self.approval_seen.as_ref().map(|s| s.0) != Some(ask.id) {
            self.approval_seen = Some((ask.id, Instant::now()));
            crate::tray::open_window(ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        if self.approval_aside == Some(ask.id) {
            let left = ask.until.saturating_duration_since(Instant::now()).as_secs();
            ctx.request_repaint_after(Duration::from_secs(1));
            egui::Window::new("approval-aside").title_bar(false).order(egui::Order::Foreground).resizable(false).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -14.0]).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}  An agent waits for you, {}:{:02} left", egui_phosphor::regular::ROBOT, left / 60, left % 60)).color(pal::WARN()));
                    if ui.add(kit::primary_button("Answer")).clicked() {
                        self.approval_aside = None;
                    }
                });
            });
            return;
        }
        let settled = self.approval_seen.as_ref().is_some_and(|s| s.1.elapsed() > Duration::from_millis(700));
        let left = ask.until.saturating_duration_since(Instant::now()).as_secs();
        ctx.request_repaint_after(Duration::from_millis(if settled { 1000 } else { 100 }));
        crate::a11y::backdrop(ctx, "approval", 140);
        let mut answer = None;
        let mut settings = false;
        let screen = ctx.content_rect();
        egui::Window::new("approval")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .fixed_size([600.0_f32.min(screen.width() - 40.0), 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(egui_phosphor::regular::ROBOT).size(22.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.label(RichText::new("An AI agent wants to do something").strong().size(16.0).color(pal::TEXT()));
                        let more = if count > 1 { format!("{count} requests are waiting. ") } else { String::new() };
                        ui.label(RichText::new(format!("{more}No answer in {}:{:02} means no.", left / 60, left % 60)).size(12.0).color(if left < 30 { pal::WARN() } else { pal::MUTED() }));
                    });
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&ask.tool).monospace().size(14.0).color(pal::ACCENT()));
                    if !ask.hosts.is_empty() {
                        ui.label(RichText::new("on").color(pal::MUTED()));
                        ui.label(RichText::new(&ask.hosts).strong().color(pal::TEXT()));
                    }
                    if ask.production {
                        kit::prod_badge(ui);
                    }
                });
                if !ask.summary.is_empty() && ask.summary != ask.tool {
                    ui.add(egui::Label::new(RichText::new(&ask.summary).size(12.5).color(pal::MUTED())).wrap());
                }
                if !ask.why.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&ask.why).size(12.5).color(pal::WARN())).wrap());
                }
                if !ask.warning.is_empty() {
                    ui.add_space(4.0);
                    egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.14)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(format!("{}  {}", egui_phosphor::regular::WARNING, ask.warning)).color(pal::DANGER())).wrap());
                    });
                }
                ui.add_space(6.0);
                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    kit::list((screen.height() * 0.4).min(320.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&ask.details).monospace().size(12.0).color(pal::TEXT())).wrap());
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let allow_fill = if ask.production || !ask.warning.is_empty() { pal::DANGER() } else { pal::ACCENT() };
                    if ui.add_enabled(settled, egui::Button::new(RichText::new("Allow").strong().color(pal::on(allow_fill))).fill(allow_fill).min_size(Vec2::new(110.0, 32.0))).clicked() {
                        answer = Some(crate::shared::Answer::Once);
                    }
                    if ui.add(egui::Button::new("Deny (Esc)").min_size(Vec2::new(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(crate::shared::Answer::No);
                    }
                    if ask.repeat {
                        let text = format!("Allow for {} min", crate::shared::REPEAT_MINUTES);
                        if ui.add_enabled(settled, egui::Button::new(text).min_size(Vec2::new(0.0, 32.0))).on_hover_text(format!("Burrow will not ask again about {} here for a while. If this uses a file with passwords, files with the same name are included. Risky commands are still asked about.", ask.tool)).clicked() {
                            answer = Some(crate::shared::Answer::Repeat);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        settings = ui.link(RichText::new("When to ask").size(12.0)).on_hover_text("Open the settings that decide when Burrow asks").clicked();
                    });
                });
            });
        if settings {
            self.active = 0;
            self.page = Page::Agents;
            self.approval_aside = Some(ask.id);
        }
        if let Some(reply) = answer {
            let mut list = self.shared.approvals.lock();
            if let Some(pos) = list.iter().position(|a| a.id == ask.id) {
                let a = list.remove(pos);
                let _ = a.reply.send(reply);
            }
        }
    }

    pub(super) fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.content_rect();
        let edge = if self.active == 0 && self.page == Page::Hosts && self.editor.is_some() { self.editor_left } else { screen.right() };
        let mut y = screen.bottom() - 16.0;
        let mut gone = None;
        let shown: Vec<Toast> = self.toasts.iter().rev().take(4).cloned().collect();
        for t in shown {
            let r = egui::Area::new(egui::Id::unique(("toast", t.id))).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(Pos2::new(edge - 16.0, y)).show(ctx, |ui| {
                let wrap_w = (edge - 90.0).clamp(180.0, 360.0);
                let g = ui.painter().layout(t.text.clone(), egui::FontId::proportional(13.5), Color32::WHITE, wrap_w);
                let (r, resp) = ui.allocate_exact_size(g.size() + Vec2::new(46.0, 20.0), Sense::CLICK);
                crate::a11y::announce(&resp, &t.text, !t.ok);
                ui.painter().rect_filled(r, 8.0, if t.ok { Color32::from_rgb(0x2E, 0x33, 0x4A) } else { Color32::from_rgb(0xB0, 0x32, 0x45) });
                if pal::STRONG() {
                    ui.painter().rect_stroke(r, 8.0, (1.5, Color32::WHITE), egui::StrokeKind::Inside);
                }
                ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(4.0, r.height())), 2.0, if t.ok { pal::ACCENT() } else { Color32::WHITE });
                ui.painter().galley(r.min + Vec2::new(14.0, 10.0), g, Color32::WHITE);
                ui.painter().text(Pos2::new(r.right() - 14.0, r.top() + 16.0), egui::Align2::CENTER_CENTER, egui_phosphor::regular::X, egui::FontId::proportional(11.0), Color32::from_white_alpha(if resp.hovered() { 255 } else { 130 }));
                resp.on_hover_text("Click to dismiss. Older messages are under the bell.")
            });
            if r.inner.clicked() {
                gone = Some(t.id);
            } else if r.inner.hovered() {
                if let Some(x) = self.toasts.iter_mut().find(|x| x.id == t.id) {
                    x.at = Instant::now();
                }
            }
            y = r.response.rect.top() - 8.0;
        }
        if let Some(id) = gone {
            self.toasts.retain(|t| t.id != id);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}
