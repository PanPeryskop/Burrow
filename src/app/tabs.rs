use super::*;impl App {
    pub fn tab_index(&self, key: TabKey) -> Option<usize> {
        self.tabs.iter().position(|t| match (t, key) {
            (Tab::Term(p), TabKey::Term(id)) => p.has(id),
            (Tab::Files(f), TabKey::Files(id)) => f.id == id,
            _ => false,
        })
    }

    pub(super) fn request_close(&mut self, i: usize) {
        let (key, text, can_skip) = match self.tabs.get(i) {
            Some(Tab::Files(f)) => match f.unfinished() {
                Some(t) => (TabKey::Files(f.id), t, false),
                None => return self.close_tab(i),
            },
            Some(Tab::Term(p)) => {
                let live: Vec<Arc<crate::ssh::TermSession>> = p.ids().iter().filter_map(|id| self.shared.session(*id)).filter(|s| s.state() == SessState::Connected && s.tmux.is_none()).collect();
                let production = live.iter().any(|s| self.is_production(s));
                let text = match live.as_slice() {
                    [] => return self.close_tab(i),
                    _ if !self.must_ask(production) => return self.close_tab(i),
                    [s] if s.local.is_some() => "The agent in this tab stops.".to_string(),
                    [s] => format!("The terminal on {} ends, with anything still running in it.", s.host.display_name()),
                    many => format!("{} terminals end, with anything still running in them: {}.", many.len(), many.iter().map(|s| s.host.display_name()).collect::<Vec<_>>().join(", ")),
                };
                (TabKey::Term(live[0].id), text, !production)
            }
            _ => return,
        };
        let mut ask = crate::confirm::Ask::new("Close this tab?", text, "Close tab", crate::confirm::Act::CloseTab(key));
        ask.dont_ask = can_skip.then_some(false);
        self.confirm = Some(ask);
    }

    pub fn close_tab(&mut self, i: usize) {
        if i == 0 || i >= self.tabs.len() {
            return;
        }
        self.end_tab_sessions(i);
        self.tabs.remove(i);
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
    }

    /// Terminals opened by agents get their own tab automatically.
    pub(super) fn sync_tabs(&mut self) {
        let ids: Vec<u64> = self.shared.sessions.lock().iter().map(|s| s.id).collect();
        let side: std::collections::HashSet<u64> = self.side_agents.values().copied().collect();
        for id in ids.iter().filter(|id| !side.contains(id)) {
            if !self.tabs.iter().any(|t| matches!(t, Tab::Term(p) if p.has(*id))) {
                self.tabs.push(Tab::Term(Panes::new(*id, TermView::default())));
            }
        }
        let mut i = 1;
        while i < self.tabs.len() {
            if let Tab::Term(p) = &mut self.tabs[i] {
                p.keep(|id| ids.contains(&id));
                if p.all.is_empty() {
                    self.tabs.remove(i);
                    if self.active >= i && self.active > 0 {
                        self.active -= 1;
                    }
                    continue;
                }
            }
            i += 1;
        }
    }

    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        let mut new_menu = false;
        let tight = ui.ctx().content_rect().width() < 1150.0 || self.tabs.len() > 6;
        let icon_home = egui_phosphor::regular::HOUSE;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(8.0);
                {
                    use crate::update::State;
                    match self.updater.get() {
                        State::Available { version, .. } => {
                            if ui.add(kit::primary_button(&format!("\u{E030}  Update to {version}"))).on_hover_text("Downloads the new version. Burrow asks before it restarts.").clicked() {
                                self.updater.install(ui.ctx());
                            }
                        }
                        State::Downloading { percent, .. } => {
                            ui.label(RichText::new(format!("Updating {percent}%")).size(12.5).color(pal::ACCENT()));
                        }
                        State::Ready { version, .. } => {
                            if ui.add(kit::primary_button("Restart to update")).on_hover_text(format!("Burrow {version} is downloaded and checked. Burrow closes, installs it and starts again.")).clicked() {
                                self.restart_to_update(ui.ctx());
                            }
                        }
                        State::Installing => {
                            self.quitting = true;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        _ => {}
                    }
                }
                let bell = kit::ghost(ui, egui::Button::new(RichText::new("\u{E0CE}").size(15.0)).frame(false)).on_hover_text("Messages and agent activity");
                let bell_popup = egui::Id::unique("agent-activity-popup");
                if self.unseen_errors || self.agent_log_len > self.agent_log_seen {
                    ui.painter().circle_filled(bell.rect.right_top() + Vec2::new(-4.0, 5.0), 3.5, if self.unseen_errors { pal::DANGER() } else { pal::ACCENT() });
                }
                if bell.clicked() {
                    self.unseen_errors = false;
                    self.bell_entries = model::read_agent_log(12);
                    self.agent_log_seen = self.agent_log_len.max(agent_log_len());
                    egui::Popup::toggle_id(ui.ctx(), bell_popup);
                }
                let mut see_all = false;
                crate::ui::popup_below(bell_popup, &bell, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                    let screen = ui.ctx().content_rect();
                    ui.set_width(400.0_f32.min((screen.width() - 40.0).max(240.0)));
                    let half_h = ((screen.height() - 180.0) * 0.45).clamp(80.0, 170.0);
                    if !self.recent.is_empty() {
                        ui.label(RichText::new("Messages").strong().color(pal::TEXT()));
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical().id_salt("recent-toasts").max_height(half_h).auto_shrink([false, true]).show(ui, |ui| {
                            for t in self.recent.iter().take(20) {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new(&t.time).size(11.5).color(pal::MUTED()));
                                    ui.add(egui::Label::new(RichText::new(&t.text).size(12.0).color(if t.ok { pal::TEXT() } else { pal::DANGER() })).wrap());
                                });
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new("Agent activity").strong().color(pal::TEXT()));
                    ui.add_space(4.0);
                    if self.bell_entries.is_empty() {
                        ui.label(RichText::new("No agent activity yet. Connect an assistant under Agents > Access.").size(12.5).color(pal::MUTED()));
                    } else {
                        egui::ScrollArea::vertical().id_salt("bell-agent-activity").max_height(half_h).auto_shrink([false, true]).show(ui, |ui| {
                            for e in &self.bell_entries {
                                ui.horizontal(|ui| {
                                    let (icon, color) = if e.ok { ("\u{E182}", pal::OK()) } else { ("\u{E4F6}", pal::DANGER()) };
                                    ui.label(RichText::new(icon).color(color));
                                    ui.label(RichText::new(e.at.get(11..16).unwrap_or(&e.at)).size(11.5).color(pal::MUTED()));
                                    ui.label(RichText::new(&e.tool).monospace().size(12.0).color(pal::ACCENT()));
                                    if e.summary != e.tool {
                                        ui.add(egui::Label::new(RichText::new(&e.summary).size(12.0).color(pal::TEXT())).truncate());
                                    }
                                });
                            }
                        });
                    }
                    ui.add_space(4.0);
                    if ui.button("See all agent activity").clicked() {
                        see_all = true;
                    }
                });
                if see_all {
                    egui::Popup::close_all(ui.ctx());
                    self.active = 0;
                    self.page = Page::Agents;
                }
                let keys = self.search_keys();
                let label = if tight { "\u{E30C}".to_string() } else { format!("\u{E30C}  Search   {keys}") };
                if kit::ghost(ui, egui::Button::new(RichText::new(label).size(if tight { 15.0 } else { 12.0 }).color(pal::MUTED())).frame(false)).on_hover_text(format!("Search everything ({keys})")).clicked() {
                    self.palette = Some((String::new(), 0));
                }
                if let Some(Tab::Term(panes)) = self.tabs.get(self.active) {
                    let (div, _) = ui.allocate_exact_size(Vec2::new(6.0, 20.0), Sense::hover());
                    ui.painter().line_segment([Pos2::new(div.center().x, div.top() + 2.0), Pos2::new(div.center().x, div.bottom() - 2.0)], egui::Stroke::new(1.0, pal::LINE()));
                    let panes = panes.all.len();
                    let size = Vec2::new(30.0, 28.0);
                    let panel_on = self.side_panel && self.side_tab != 3;
                    if kit::icon_toggle(ui, "\u{E2F0}", panel_on, size).on_hover_text("Show or hide the side panel (snippets, info, themes)").clicked() {
                        self.side_panel = !panel_on;
                        if self.side_tab == 3 {
                            self.side_tab = 0;
                        }
                    }
                    if self.active_session().is_some_and(|s| s.local.is_none()) {
                        let agent_on = self.side_panel && self.side_tab == 3;
                        if kit::icon_toggle(ui, egui_phosphor::regular::ROBOT, agent_on, size).on_hover_text("Agent beside this terminal: Claude Code or Codex that sees what you see").clicked() {
                            self.side_panel = !agent_on;
                            self.side_tab = 3;
                        }
                    }
                    if self.vault.settings.record_terminals {
                        let since = self.active_session().and_then(|s| s.recorder.lock().as_ref().map(|r| r.since.elapsed()));
                        let on = since.is_some();
                        let tip = since.map_or("Record this terminal".to_string(), |t| format!("Recording for {}. Click to stop.", crate::done::lasted(t)));
                        let r = kit::icon_toggle(ui, if on { " " } else { egui_phosphor::regular::RECORD }, on, size).on_hover_text(tip);
                        if on {
                            crate::panes::record_dot(ui, r.rect.center());
                        }
                        if r.clicked() {
                            self.toggle_recording();
                        }
                    }
                    let split = kit::icon_toggle(ui, "\u{E870}", panes > 1, size).on_hover_text("Terminals side by side: the same server again or different ones, up to 4");
                    let split_popup = egui::Id::unique("split-popup");
                    if split.clicked() {
                        egui::Popup::toggle_id(ui.ctx(), split_popup);
                    }
                    crate::ui::popup_below(split_popup, &split, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| crate::panes::menu(self, ui));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.add_space(6.0);
                    let home = if tight { 40.0 } else { 92.0 };
                    let room = (ui.available_width() - 44.0).max(40.0);
                    let others = self.tabs.len().saturating_sub(1).max(1) as f32;
                    let each = ((room - home) / others - 5.0).clamp(104.0, 190.0);
                    ui.style_mut().always_scroll_the_only_direction = true;
                    let bar = egui::ScrollArea::horizontal().id_salt("tab-scroll").max_width(room).auto_shrink([true, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                    bar.show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                for i in 0..self.tabs.len() {
                    let mut prod = false;
                    let mut recorded = false;
                    let (label, color, closable, connecting) = match &self.tabs[i] {
                        Tab::Vault => (if tight { icon_home.to_string() } else { format!("{icon_home}  Home") }, None, false, false),
                        Tab::Files(f) => (format!("\u{E24A}  {}", f.title()), f.host_color(), true, false),
                        Tab::Term(p) => match p.current().and_then(|c| self.shared.session(c.sess)) {
                            Some(s) => {
                                let st = s.state();
                                let dot = match st {
                                    SessState::Connected => "",
                                    SessState::Connecting => "",
                                    SessState::Closed(_) => "\u{E4E0} ",
                                };
                                let agent = if s.by_agent { "\u{EB5A} " } else if s.tmux.is_some() { "\u{221E} " } else { "" };
                                prod = p.ids().iter().filter_map(|id| self.shared.session(*id)).any(|s| self.is_production(&s));
                                recorded = p.ids().iter().filter_map(|id| self.shared.session(*id)).any(|s| s.recorder.lock().is_some());
                                let more = if p.all.len() > 1 { format!("  +{}", p.all.len() - 1) } else { String::new() };
                                (format!("{agent}{dot}{}{more}", s.host.display_name()), Some(s.host.color), true, st == SessState::Connecting)
                            }
                            None => ("closed".into(), None, true, false),
                        },
                    };
                    let name = label.clone();
                    let selected = self.active == i;
                    let width = if matches!(self.tabs[i], Tab::Vault) { home } else { each };
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
                    let resp = resp.choice(egui::accesskit::Role::Tab, &name, selected);
                    if selected && std::mem::take(&mut self.focus_tab) {
                        resp.request_focus();
                    }
                    let fill = if connecting {
                        pal::OK().gamma_multiply(0.25)
                    } else if selected {
                        pal::CARD_HOVER()
                    } else if resp.hovered() {
                        pal::CARD()
                    } else {
                        pal::PANEL2()
                    };
                    ui.painter().rect_filled(rect, 7.0, fill);
                    if prod {
                        ui.painter().rect_stroke(rect, 7.0, (1.0, pal::DANGER().gamma_multiply(if selected { 0.9 } else { 0.5 })), egui::StrokeKind::Inside);
                        let bar = Rect::from_min_max(Pos2::new(rect.left() + 8.0, rect.bottom() - 3.0), Pos2::new(rect.right() - 8.0, rect.bottom() - 1.0));
                        ui.painter().rect_filled(bar, 1.0, pal::DANGER());
                    }
                    let mut x = rect.left() + 10.0;
                    if let Some(c) = color {
                        let r = Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0));
                        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                        x += 24.0;
                    }
                    if recorded {
                        crate::panes::record_dot(ui, Pos2::new(x + 4.0, rect.center().y));
                        x += 14.0;
                    }
                    let text_color = if connecting { pal::OK() } else if selected { pal::TEXT() } else { pal::MUTED() };
                    let room = rect.right() - x - if closable && (selected || ui.rect_contains_pointer(rect)) { 24.0 } else { 6.0 };
                    let mut job = egui::text::LayoutJob::simple_singleline(label, egui::FontId::proportional(13.5), text_color);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, text_color);
                    if closable {
                        let cr = Rect::from_center_size(Pos2::new(rect.right() - 14.0, rect.center().y), Vec2::splat(18.0));
                        let cresp = ui.interact(cr, ui.scope_id().with(("close", i)), Sense::click()).button(&format!("Close {name}"));
                        if cresp.hovered() {
                            ui.painter().rect_filled(cr, 4.0, pal::SELECTED());
                        }
                        if resp.hovered() || selected || cresp.hovered() || cresp.has_focus() {
                            ui.painter().text(cr.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(11.0), pal::MUTED());
                        }
                        if cresp.clicked() {
                            close = Some(i);
                            continue;
                        }
                    }
                    if selected && self.scrolled_tab != i {
                        self.scrolled_tab = i;
                        resp.scroll_to_me(None);
                    }
                    let resp = if prod { resp.on_hover_text(format!("{name}\nProduction server: Burrow asks before risky commands")) } else if closable { resp.on_hover_text(name) } else { resp };
                    if resp.clicked() {
                        self.active = i;
                        if closable {
                            resp.surrender_focus();
                        }
                    }
                    if resp.middle_clicked() && closable {
                        close = Some(i);
                    }
                }
                        });
                    });
                    let (prect, presp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                    let presp = presp.button("New connection");
                    let pfill = if presp.is_pointer_button_down_on() {
                        pal::SELECTED()
                    } else if presp.hovered() {
                        pal::CARD_HOVER()
                    } else {
                        pal::PANEL2()
                    };
                    let pstroke = if presp.is_pointer_button_down_on() {
                        pal::ACCENT()
                    } else if presp.hovered() || presp.has_focus() {
                        pal::ACCENT().gamma_multiply(0.55)
                    } else {
                        pal::LINE()
                    };
                    let pfg = if presp.hovered() || presp.has_focus() { pal::TEXT() } else { pal::MUTED() };
                    ui.painter().rect_filled(prect, 7.0, pfill);
                    ui.painter().rect_stroke(prect, 7.0, egui::Stroke::new(1.0, pstroke), egui::StrokeKind::Inside);
                    ui.painter().text(prect.center(), egui::Align2::CENTER_CENTER, egui_phosphor::regular::PLUS, egui::FontId::proportional(14.0), pfg);
                    if presp.on_hover_text("New connection").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        new_menu = true;
                    }
                });
        });
        if let Some(i) = close {
            self.request_close(i);
        }
        if new_menu {
            self.palette = Some((String::new(), 0));
        }
    }

    pub(super) fn search_keys(&self) -> String {
        if cfg!(target_os = "macos") {
            "Cmd+K".into()
        } else if self.palette_on_k() {
            "Ctrl+K".into()
        } else {
            crate::keys::shown(&self.vault.settings, crate::keys::Action::Search)
        }
    }

    pub(super) fn palette_on_k(&self) -> bool {
        cfg!(target_os = "macos") || self.vault.settings.search_key_in_terminal || !matches!(self.tabs.get(self.active), Some(Tab::Term(_)))
    }
}
