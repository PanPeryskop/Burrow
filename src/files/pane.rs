use super::*;

pub(super) fn fit_crumbs(widths: &[f32], room: f32) -> usize {
    let mut used = 0.0;
    let mut first = widths.len();
    for (k, w) in widths.iter().enumerate().rev() {
        used += w;
        if used > room && first < widths.len() {
            break;
        }
        first = k;
    }
    first
}

pub(super) fn column_x(rect: Rect) -> [f32; 4] {
    let w = rect.width();
    if w < 480.0 {
        let size = rect.right() - 110.0;
        return [rect.left(), size, size, rect.right()];
    }
    [rect.left(), rect.left() + w * 0.46, rect.left() + w * 0.69, rect.left() + w * 0.84]
}

impl FilesTab {
    pub(super) fn pane_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        ui.painter().rect_filled(rect, 0.0, pal::BG());
        if ui.rect_contains_pointer(rect) {
            self.last_hover_pane = i;
            if ui.input(|inp| inp.pointer.any_pressed()) {
                self.active_pane = i;
            }
        }
        match self.panes[i].mode {
            Mode::Picker => return self.picker_ui(ui, i, cx),
            Mode::Remote => {
                if self.panes[i].conn().is_none() {
                    return self.connecting_ui(ui, i, cx);
                }
            }
            Mode::Local => {}
        }

        // header
        let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 80.0));
        ui.painter().rect_filled(header, 0.0, pal::PANEL());
        let mut hu = ui.new_child(egui::UiBuilder::new().max_rect(header.shrink2(Vec2::new(14.0, 7.0))));
        hu.horizontal(|ui| {
            ui.set_height(30.0);
            let (color, initials) = match self.panes[i].mode {
                Mode::Local => (pal::ACCENT(), "\u{E560}".to_string()),
                _ => {
                    let h = &self.panes[i].remote.as_ref().unwrap().host;
                    (Color32::from_rgb(h.color[0], h.color[1], h.color[2]), h.initials())
                }
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::ui::menu_button(ui, RichText::new("Actions \u{E136}").strong().color(pal::TEXT()), |ui| self.actions_menu(ui, i));
                if kit::ghost(ui, egui::Button::new(RichText::new("\u{E30C} Filter").strong().color(pal::TEXT())).frame(false)).clicked() {
                    let p = &mut self.panes[i];
                    p.show_filter = !p.show_filter;
                    if !p.show_filter {
                        p.filter.clear();
                    }
                }
                if self.panes[i].show_filter {
                    let fw = (ui.available_width() * 0.45).clamp(72.0, 150.0);
                    ui.add(kit::field(&mut self.panes[i].filter).hint_text("Filter by name").desired_width(fw));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    kit::avatar(ui, &initials, color, 26.0);
                    if self.panes[i].remote.as_ref().is_some_and(|r| r.host.production) {
                        kit::prod_badge(ui);
                    }
                    ui.add(egui::Label::new(RichText::new(self.panes[i].title()).strong().size(15.0).color(if self.active_pane == i { pal::ACCENT() } else { pal::TEXT() })).truncate());
                });
            });
        });
        hu.add_space(4.0);
        hu.horizontal(|ui| {
            let can_back = !self.panes[i].back.is_empty();
            let can_fwd = !self.panes[i].fwd.is_empty();
            if kit::ghost_enabled(ui, can_back, egui::Button::new("\u{E138}").frame(false)).on_hover_text("Back").clicked() {
                self.acts.push(Act::Back(i));
            }
            if kit::ghost_enabled(ui, can_fwd, egui::Button::new("\u{E13A}").frame(false)).on_hover_text("Forward").clicked() {
                self.acts.push(Act::Fwd(i));
            }
            let parent = self.panes[i].parent();
            if kit::ghost_enabled(ui, parent.is_some(), egui::Button::new("\u{E13C}").frame(false)).on_hover_text("Up one folder (Backspace)").clicked() {
                if let Some(p) = parent {
                    self.acts.push(Act::Navigate(i, p));
                }
            }
            if kit::ghost(ui, egui::Button::new("\u{E036}").frame(false)).on_hover_text("Refresh (F5)").clicked() {
                self.acts.push(Act::Refresh(i));
            }
            ui.add_space(4.0);
            if let Some(mut s) = self.panes[i].editing_path.take() {
                let focus_id = ui.scope_id().with(("edit-path-focus", i));
                let need_focus = !ui.ctx().data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
                let r = ui.add(kit::field(&mut s).desired_width((ui.available_width() - 10.0).max(80.0)));
                if need_focus {
                    r.request_focus();
                    ui.ctx().data_mut(|d| d.insert_temp(focus_id, true));
                }
                if r.lost_focus() {
                    ui.ctx().data_mut(|d| d.remove::<bool>(focus_id));
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        self.acts.push(Act::Navigate(i, s.trim().to_string()));
                    }
                } else {
                    self.panes[i].editing_path = Some(s);
                }
            } else {
                let crumbs = self.panes[i].crumbs();
                let n = crumbs.len();
                let font = egui::TextStyle::Button.resolve(ui.style());
                let gap = ui.spacing().item_spacing.x * 2.0 + ui.spacing().button_padding.x * 2.0 + 34.0;
                let widths: Vec<f32> = crumbs.iter().map(|(label, _)| ui.painter().layout_no_wrap(label.clone(), font.clone(), pal::TEXT()).size().x + gap).collect();
                let first = fit_crumbs(&widths, ui.available_width() - 60.0);
                if first > 0 {
                    crate::ui::menu_button(ui, RichText::new("...").color(pal::TEXT()), |ui| {
                        for (label, path) in &crumbs[..first] {
                            if ui.button(label).clicked() {
                                self.acts.push(Act::Navigate(i, path.clone()));
                                ui.close();
                            }
                        }
                    }).response.on_hover_text("Folders above");
                }
                for (k, (label, path)) in crumbs.into_iter().enumerate().skip(first) {
                    let resp = kit::ghost(ui, egui::Button::new(RichText::new(format!("\u{E24A} {label}")).color(pal::TEXT())).frame(false));
                    if resp.clicked() {
                        self.acts.push(Act::Navigate(i, path));
                    }
                    if k + 1 < n {
                        ui.label(RichText::new("\u{E13A}").color(pal::MUTED()));
                    }
                }
                let rest = ui.available_rect_before_wrap();
                if rest.width() > 10.0 {
                    let r = ui.allocate_rect(rest, Sense::click());
                    if r.on_hover_text("Click to type a path").clicked() {
                        self.panes[i].editing_path = Some(self.panes[i].path.clone());
                    }
                }
            }
        });

        // column headers
        let head_rect = Rect::from_min_size(Pos2::new(rect.left(), header.bottom()), Vec2::new(rect.width(), 28.0));
        ui.painter().rect_filled(head_rect, 0.0, pal::PANEL2());
        let col_x = column_x(rect);
        let names = ["Name", "Modified", "Size", if self.panes[i].mode == Mode::Remote { "Permissions" } else { "Kind" }];
        for (k, name) in names.iter().enumerate() {
            let x0 = col_x[k];
            let x1 = if k < 3 { col_x[k + 1] } else { rect.right() };
            if x1 - x0 < 20.0 {
                continue;
            }
            let r = Rect::from_min_max(Pos2::new(x0, head_rect.top()), Pos2::new(x1, head_rect.bottom()));
            let resp = ui.interact(r, ui.scope_id().with(("col", i, k)), Sense::click()).button(&format!("Sort by {name}"));
            let p = &self.panes[i];
            let arrow = if p.sort_col == k as u8 { if p.sort_asc { "  \u{E13C}" } else { "  \u{E136}" } } else { "" };
            ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).text(
                Pos2::new(x0 + 16.0, r.center().y),
                egui::Align2::LEFT_CENTER,
                format!("{name}{arrow}"),
                egui::FontId::proportional(12.5),
                if resp.hovered() { pal::TEXT() } else { pal::TEXT().gamma_multiply(0.85) },
            );
            if k > 0 {
                ui.painter().vline(x0, r.y_range(), (1.0, pal::LINE()));
            }
            if resp.clicked() {
                let p = &mut self.panes[i];
                if p.sort_col == k as u8 {
                    p.sort_asc = !p.sort_asc;
                } else {
                    p.sort_col = k as u8;
                    p.sort_asc = true;
                }
            }
        }

        // rows
        let footer_h = 26.0;
        let list_rect = Rect::from_min_max(Pos2::new(rect.left(), head_rect.bottom()), Pos2::new(rect.right(), rect.bottom() - footer_h));
        let visible = self.panes[i].visible();
        let remote = self.panes[i].mode == Mode::Remote;
        let row_h = ROW_H;
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect).id_salt(("list", i)));
        list_ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        self.panes[i].row_rects.clear();
        let list = ui.interact(list_rect.shrink(3.0), self.list_id(i), Sense::focusable_noninteractive()).choice(egui::accesskit::Role::ListBox, &format!("Files, {}", self.panes[i].title()), false);
        if list.gained_focus() {
            self.active_pane = i;
        }
        if list.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(list.id, egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            if let Some(e) = self.panes[i].cursor.and_then(|c| visible.get(c)) {
                let row = list.id.with(("row", &e.name));
                ui.ctx().accesskit_node_builder(list.id, |n| n.set_active_descendant(row.accesskit_id()));
            }
        }
        let parent = self.panes[i].parent();
        let total_rows = visible.len() + parent.is_some() as usize;
        let mut area = egui::ScrollArea::vertical().id_salt(("list", self.id, i, self.panes[i].path.clone())).auto_shrink([false, false]);
        if std::mem::take(&mut self.panes[i].reveal) {
            let row = self.panes[i].cursor.unwrap_or(0) + parent.is_some() as usize;
            let (top, bottom) = (row as f32 * row_h, (row + 1) as f32 * row_h);
            let seen = self.panes[i].scroll;
            let target = if top < seen { top } else { seen.max(bottom - list_rect.height()) };
            area = area.vertical_scroll_offset(target.max(0.0));
        }
        let list_resp = area
            .show_rows(&mut list_ui, row_h, total_rows, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for idx in range {
                    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                    if parent.is_some() && idx == 0 {
                        let resp = ui.interact(row_rect, ui.scope_id().with(("up", i)), Sense::CLICK).choice(egui::accesskit::Role::ListBoxOption, "Parent folder", false);
                        if resp.hovered() {
                            ui.painter().rect_filled(row_rect, 0.0, pal::HOVER());
                        }
                        kit::folder_icon(ui.painter(), Pos2::new(col_x[0] + 28.0, row_rect.center().y), pal::FOLDER());
                        ui.painter().text(Pos2::new(col_x[0] + 46.0, row_rect.center().y), egui::Align2::LEFT_CENTER, "..", egui::FontId::proportional(13.5), pal::TEXT());
                        if resp.double_clicked() {
                            self.acts.push(Act::Navigate(i, parent.clone().unwrap()));
                        }
                        self.panes[i].row_rects.push(("..".into(), true, row_rect));
                        continue;
                    }
                    let at = idx - parent.is_some() as usize;
                    self.row_ui(ui, i, at, row_rect, &col_x, &visible);
                }
            });
        self.panes[i].scroll = list_resp.state.clamped_offset().y;
        let used = total_rows as f32 * row_h - list_resp.state.clamped_offset().y;
        let empty_area = Rect::from_min_max(Pos2::new(list_rect.left(), (list_rect.top() + used).max(list_rect.top())), list_rect.max);
        if empty_area.height() > 4.0 {
            let resp = ui.interact(empty_area, ui.scope_id().with(("empty", i)), Sense::CLICK);
            if resp.clicked() {
                self.panes[i].selected.clear();
            }
            crate::ui::context_menu(&resp, |ui| self.actions_menu(ui, i));
        }
        if let Some(err) = &self.panes[i].error {
            let lost = self.panes[i].conn().is_some_and(|c| c.handle.is_closed());
            let r = Rect::from_center_size(list_rect.center(), Vec2::new(list_rect.width() * 0.8, if lost { 110.0 } else { 80.0 }));
            ui.painter().rect_filled(r, 8.0, pal::PANEL2());
            let mut box_ui = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(12.0)).layout(egui::Layout::top_down(egui::Align::Center)));
            box_ui.add(egui::Label::new(RichText::new(err).color(pal::DANGER())).wrap());
            if lost && box_ui.add(kit::primary_button("Reconnect")).clicked() {
                self.acts.push(Act::Reconnect(i));
            }
        }
        if self.panes[i].loading {
            ui.painter().text(Pos2::new(list_rect.right() - 16.0, list_rect.top() + 12.0), egui::Align2::RIGHT_CENTER, "Loading…", egui::FontId::proportional(12.0), pal::MUTED());
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        // footer
        let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - footer_h), rect.max);
        ui.painter().rect_filled(foot, 0.0, pal::PANEL());
        let p = &self.panes[i];
        let sel_size: u64 = p.entries.iter().filter(|e| p.selected.contains(&e.name)).map(|e| e.size).sum();
        let hidden = p.hidden_count();
        let mut txt = if p.selected.is_empty() {
            format!("{} items", visible.len())
        } else {
            format!("{} of {} selected · {}", p.selected.len(), visible.len(), human_size(sel_size))
        };
        if let Some((_, op)) = self.ops.last().filter(|_| self.active_pane == i) {
            txt = format!("{op}...");
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let mut sel: Vec<String> = self.panes[i].selected.iter().cloned().collect();
        sel.sort();
        let other = 1 - i;
        let other_ready = self.panes[other].ready();
        let mut foot_ui = ui.new_child(egui::UiBuilder::new().max_rect(foot.shrink2(Vec2::new(14.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        foot_ui.label(RichText::new(txt).size(12.0).color(pal::MUTED()));
        if hidden > 0 && sel.is_empty() {
            let text = if self.panes[i].show_hidden { "Hide hidden files".to_string() } else { format!("{hidden} hidden") };
            if foot_ui.link(RichText::new(text).size(12.0)).on_hover_text("Show or hide files whose name starts with a dot").clicked() {
                self.panes[i].show_hidden = !self.panes[i].show_hidden;
            }
        }
        foot_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let wide = rect.width() > 520.0;
            if !sel.is_empty() {
                if ui.link(RichText::new("Delete").size(12.0).color(pal::DANGER())).clicked() {
                    self.acts.push(Act::Dialog(Dialog::Delete(i, sel.clone())));
                }
                if other_ready && ui.link(RichText::new(format!("Copy to {}", self.panes[other].title())).size(12.0)).clicked() {
                    let dest = self.panes[other].path.clone();
                    self.acts.push(Act::Transfer { from: i, names: sel.clone(), to: other, dest, sure: false });
                } else if remote && !other_ready && ui.link(RichText::new("Download").size(12.0)).clicked() {
                    self.acts.push(Act::DownloadTo(i, sel.clone()));
                }
            } else if wide {
                let hint = if remote { "Drop files here to upload" } else { "Drag to the other side to copy" };
                ui.label(RichText::new(hint).size(11.5).color(pal::MUTED().gamma_multiply(0.8)));
            }
        });

        if self.active_pane == i && !crate::changes_page::modal_open(ui.ctx()) && (list.has_focus() || !ui.ctx().egui_wants_keyboard_input()) && self.dialog.is_none() && self.editor.is_none() && self.preview.is_none() && self.compare.is_none() {
            self.keys(ui, i, &visible, sel, list_rect.height());
        }
    }

    pub(super) fn list_id(&self, i: usize) -> egui::Id {
        egui::Id::unique(("file-list", self.id, i))
    }

    pub(super) fn keys(&mut self, ui: &egui::Ui, i: usize, visible: &[Entry], sel: Vec<String>, height: f32) {
        let hit = |k: Key| ui.input(|inp| inp.key_pressed(k));
        let (command, shift) = ui.input(|inp| (inp.modifiers.command, inp.modifiers.shift));
        if hit(Key::Delete) && !sel.is_empty() {
            self.acts.push(Act::Dialog(Dialog::Delete(i, sel.clone())));
        }
        if hit(Key::F2) && sel.len() == 1 {
            self.panes[i].renaming = Some((sel[0].clone(), sel[0].clone()));
        }
        if hit(Key::F5) {
            self.acts.push(Act::Refresh(i));
        }
        if hit(Key::Backspace) {
            if let Some(p) = self.panes[i].parent() {
                self.acts.push(Act::Navigate(i, p));
            }
        }
        if hit(Key::Enter) && sel.len() == 1 {
            self.acts.push(Act::Open(i, sel[0].clone()));
        }
        if command && hit(Key::A) {
            self.panes[i].selected = visible.iter().map(|e| e.name.clone()).collect();
        }
        if hit(Key::Escape) {
            self.panes[i].selected.clear();
        }
        if (hit(Key::ArrowLeft) && i == 1 || hit(Key::ArrowRight) && i == 0) && self.panes[1 - i].ready() {
            self.active_pane = 1 - i;
            if ui.memory(|m| m.has_focus(self.list_id(i))) {
                ui.memory_mut(|m| m.request_focus(self.list_id(1 - i)));
            }
            return;
        }
        if visible.is_empty() {
            return;
        }
        let last = visible.len() - 1;
        let page = ((height / ROW_H) as usize).saturating_sub(1).max(1);
        let at = self.panes[i].cursor.filter(|c| *c <= last);
        let to = if hit(Key::ArrowDown) {
            Some(at.map_or(0, |c| (c + 1).min(last)))
        } else if hit(Key::ArrowUp) {
            Some(at.map_or(0, |c| c.saturating_sub(1)))
        } else if hit(Key::PageDown) {
            Some(at.map_or(0, |c| (c + page).min(last)))
        } else if hit(Key::PageUp) {
            Some(at.map_or(0, |c| c.saturating_sub(page)))
        } else if hit(Key::Home) {
            Some(0)
        } else if hit(Key::End) {
            Some(last)
        } else {
            None
        };
        if let Some(to) = to {
            self.panes[i].pick(visible, to, shift);
        }
    }

    pub(super) fn row_ui(&mut self, ui: &mut egui::Ui, i: usize, at: usize, row_rect: Rect, col_x: &[f32; 4], visible: &[Entry]) {
        let e = &visible[at];
        let remote = self.panes[i].mode == Mode::Remote;
        let id = self.list_id(i).with(("row", &e.name));
        let selected = self.panes[i].selected.contains(&e.name);
        let resp = ui.interact(row_rect, id, Sense::CLICK | Sense::DRAG).choice(egui::accesskit::Role::ListBoxOption, &format!("{}, {}", e.name, if e.is_dir { "folder".to_string() } else { human_size(e.size) }), selected);
        let drop_target = self.drag.as_ref().map(|d| !(d.from == i && d.names.contains(&e.name))).unwrap_or(false)
            && e.is_dir
            && ui.rect_contains_pointer(row_rect);
        if selected {
            ui.painter().rect_filled(row_rect, 0.0, pal::SELECTED());
        } else if resp.hovered() || drop_target {
            ui.painter().rect_filled(row_rect, 0.0, pal::HOVER());
        }
        if drop_target {
            ui.painter().rect_stroke(row_rect.shrink(1.0), 4.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
        }
        self.panes[i].row_rects.push((e.name.clone(), e.is_dir, row_rect));
        let cy = row_rect.center().y;
        let icon_pos = Pos2::new(col_x[0] + 28.0, cy);
        if e.is_link {
            ui.painter().text(icon_pos, egui::Align2::CENTER_CENTER, "\u{E024}", egui::FontId::proportional(18.0), pal::FOLDER());
        } else if e.is_dir {
            kit::folder_icon(ui.painter(), icon_pos, if e.perms == "drive" { pal::MUTED() } else { pal::FOLDER() });
        } else {
            kit::file_icon(ui.painter(), icon_pos, if is_archive(&e.name) { pal::WARN() } else { pal::FILE() });
        }
        let name_x = col_x[0] + 46.0;
        let renaming = self.panes[i].renaming.as_ref().map(|(o, _)| o == &e.name).unwrap_or(false);
        if renaming {
            let r = Rect::from_min_max(Pos2::new(name_x, cy - 12.0), Pos2::new(col_x[1] - 8.0, cy + 12.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            let (old, mut new) = self.panes[i].renaming.take().unwrap();
            let te = child.add(egui::TextEdit::singleline(&mut new).desired_width(r.width()));
            te.request_focus();
            if te.lost_focus() {
                if child.input(|i| i.key_pressed(Key::Enter)) && new != old && !new.trim().is_empty() {
                    self.acts.push(Act::Rename(i, old, new));
                }
            } else {
                self.panes[i].renaming = Some((old, new));
            }
        } else {
            let font = egui::FontId::proportional(13.5);
            let galley = ui.painter().layout_no_wrap(e.name.clone(), font, pal::TEXT());
            let clip = Rect::from_min_max(Pos2::new(name_x, row_rect.top()), Pos2::new(col_x[1] - 8.0, row_rect.bottom()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(Pos2::new(name_x, cy - galley.size().y / 2.0), galley, pal::TEXT());
        }
        let cell = |k: usize, text: &str| {
            let right = if k < 3 { col_x[k + 1] } else { row_rect.right() };
            if right - col_x[k] < 20.0 {
                return;
            }
            let clip = Rect::from_min_max(Pos2::new(col_x[k], row_rect.top()), Pos2::new(right - 4.0, row_rect.bottom()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(Pos2::new(col_x[k] + 16.0, cy), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(12.5), pal::MUTED());
        };
        cell(1, &e.modified);
        cell(2, &if e.is_dir { "-".to_string() } else { human_size(e.size) });
        if remote && !e.perms.is_empty() {
            cell(3, &format!("{}{}", if e.is_dir { "d" } else if e.is_link { "l" } else { "-" }, e.perms));
        } else {
            cell(3, &e.kind());
        }

        if resp.clicked() || resp.secondary_clicked() {
            let mods = ui.input(|i| i.modifiers);
            let p = &mut self.panes[i];
            if resp.secondary_clicked() {
                if !p.selected.contains(&e.name) {
                    p.pick(visible, at, false);
                }
            } else if mods.command {
                if !p.selected.remove(&e.name) {
                    p.selected.insert(e.name.clone());
                }
                p.anchor = Some(at);
                p.cursor = Some(at);
            } else {
                p.pick(visible, at, mods.shift);
            }
            p.reveal = false;
        }
        if resp.double_clicked() {
            self.acts.push(Act::Open(i, e.name.clone()));
        }
        if resp.drag_started() {
            let p = &mut self.panes[i];
            if !p.selected.contains(&e.name) {
                p.selected.clear();
                p.selected.insert(e.name.clone());
            }
            let names: Vec<String> = p.selected.iter().cloned().collect();
            self.drag = Some(Drag { from: i, names, last: None });
        }
        crate::ui::context_menu(&resp, |ui| self.row_menu(ui, i, e));
    }

    pub(super) fn row_menu(&mut self, ui: &mut egui::Ui, i: usize, e: &Entry) {
        let sel: Vec<String> = {
            let p = &self.panes[i];
            if p.selected.contains(&e.name) {
                p.selected.iter().cloned().collect()
            } else {
                vec![e.name.clone()]
            }
        };
        let other = 1 - i;
        let remote = self.panes[i].mode == Mode::Remote;
        let other_ready = self.panes[other].ready();
        let mut close = false;
        ui.set_min_width(230.0);
        if ui.button(if e.is_dir { "\u{E256}  Open" } else { "\u{E230}  Open" }).clicked() {
            self.acts.push(Act::Open(i, e.name.clone()));
            close = true;
        }
        if !e.is_dir && ui.button(format!("{}  Preview", egui_phosphor::regular::EYE)).on_hover_text("Images, tables, JSON and the end of big logs, without downloading the file").clicked() {
            self.acts.push(Act::Preview(i, e.name.clone()));
            close = true;
        }
        if !e.is_dir && ui.button("\u{E3B4}  Edit as text").clicked() {
            self.acts.push(Act::Edit(i, e.name.clone()));
            close = true;
        }
        if !e.is_dir && ui.button(format!("{}  Open in {}", egui_phosphor::regular::CODE, self.editor_label)).on_hover_text(if remote { "Edit it in your editor; every save goes back to the server" } else { "Open it in your editor" }).clicked() {
            let full = self.panes[i].full(&e.name);
            self.acts.push(Act::OpenExternal(i, full));
            close = true;
        }
        ui.separator();
        let arrow = if i == 0 { "→" } else { "←" };
        if ui.add_enabled(other_ready, egui::Button::new(format!("{arrow}  Copy to {}", self.panes[other].title()))).clicked() {
            let dest = self.panes[other].path.clone();
            self.acts.push(Act::Transfer { from: i, names: sel.clone(), to: other, dest, sure: false });
            close = true;
        }
        if remote && ui.button("\u{E20C}  Download to…").clicked() {
            self.acts.push(Act::DownloadTo(i, sel.clone()));
            close = true;
        }
        ui.separator();
        if sel.len() == 1 && ui.button("\u{E3B4}  Rename            F2").clicked() {
            self.panes[i].renaming = Some((e.name.clone(), e.name.clone()));
            close = true;
        }
        if sel.len() == 1 && ui.button("\u{E1CA}  Duplicate").clicked() {
            self.acts.push(Act::Duplicate(i, e.name.clone()));
            close = true;
        }
        if ui.button("\u{E958}  Compress (zip / tar.gz)…").clicked() {
            let base = if sel.len() == 1 { sel[0].trim_end_matches('/').to_string() } else { "archive".into() };
            self.acts.push(Act::Dialog(Dialog::Compress(i, sel.clone(), format!("{base}.zip"), true)));
            close = true;
        }
        if !e.is_dir && is_archive(&e.name) && ui.button("\u{E390}  Extract here").clicked() {
            self.acts.push(Act::Extract(i, e.name.clone()));
            close = true;
        }
        if remote && ui.button("\u{E2FA}  Permissions…").clicked() {
            self.acts.push(Act::Dialog(Dialog::Chmod(i, sel.clone(), perm_to_octal(&e.perms), false)));
            close = true;
        }
        if ui.button("\u{E198}  Copy path").clicked() {
            self.acts.push(Act::CopyPath(i, sel.clone()));
            close = true;
        }
        ui.separator();
        if ui.button(RichText::new("\u{E4A6}  Delete            Del").color(pal::DANGER())).clicked() {
            self.acts.push(Act::Dialog(Dialog::Delete(i, sel)));
            close = true;
        }
        if close {
            ui.close();
        }
    }

    pub(super) fn actions_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        ui.set_min_width(230.0);
        let mut close = false;
        let remote = self.panes[i].mode == Mode::Remote;
        if ui.button("\u{E24A}  New folder").clicked() {
            self.acts.push(Act::Dialog(Dialog::NewFolder(i, "New folder".into())));
            close = true;
        }
        if ui.button("\u{E236}  New file").clicked() {
            self.acts.push(Act::Dialog(Dialog::NewFile(i, "untitled.txt".into())));
            close = true;
        }
        if remote {
            if ui.button("\u{E4C0}  Upload files…").clicked() {
                self.acts.push(Act::Upload(i, false));
                close = true;
            }
            if ui.button("\u{E4C0}  Upload folder…").clicked() {
                self.acts.push(Act::Upload(i, true));
                close = true;
            }
            if ui.button(">_  Open terminal here").clicked() {
                self.acts.push(Act::TerminalHere(i));
                close = true;
            }
        } else if ui.button(format!("\u{E5DA}  Open in {}", file_manager())).clicked() {
            open_with_system(&self.panes[i].path);
            close = true;
        }
        if ui.button("\u{E092}  Go to path…").clicked() {
            let p = self.panes[i].path.clone();
            self.acts.push(Act::Dialog(Dialog::GoTo(i, p)));
            close = true;
        }
        if ui.button("\u{E036}  Refresh            F5").clicked() {
            self.acts.push(Act::Refresh(i));
            close = true;
        }
        if ui.button("\u{E186}  Select all        Ctrl+A").clicked() {
            self.panes[i].selected = self.panes[i].visible().iter().map(|e| e.name.clone()).collect();
            close = true;
        }
        if self.panes[0].ready() && self.panes[1].ready() && ui.button(format!("{}  Compare both folders", egui_phosphor::regular::SCALES)).clicked() {
            self.acts.push(Act::Compare);
            close = true;
        }
        ui.checkbox(&mut self.panes[i].show_hidden, "Show hidden files");
        ui.separator();
        if remote {
            if ui.button("\u{E0A0}  Connect another server...").clicked() {
                self.acts.push(Act::SetPicker(i));
                close = true;
            }
            if ui.button("\u{E560}  Show this computer here").clicked() {
                self.acts.push(Act::SetLocal(i));
                close = true;
            }
        } else if ui.button("\u{E0A0}  Show a server here…").clicked() {
            self.acts.push(Act::SetPicker(i));
            close = true;
        }
        if close {
            ui.close();
        }
    }

    pub(super) fn picker_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(20.0, 14.0))));
        let ui = &mut child;
        if cx.vault.hosts.is_empty() {
            ui.add_space(rect.height() * 0.32);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, "\u{E24A}");
                ui.add_space(10.0);
                ui.label(RichText::new("Connect to a server").size(18.0).strong().color(pal::TEXT()));
                ui.label(RichText::new("Save a server on the Servers page first,\nthen manage its files here.").color(pal::MUTED()));
            });
            return;
        }
        let hosts: Vec<Host> = cx.vault.hosts.iter().filter(|h| h.matches(&self.panes[i].picker_search)).cloned().collect();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Select a server").strong().size(15.0).color(pal::TEXT()));
                ui.label(RichText::new("Pick a server to browse its files").size(11.5).color(pal::MUTED()));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(kit::primary_button("\u{E560} Local")).on_hover_text("Show this computer here").clicked() {
                    self.acts.push(Act::SetLocal(i));
                }
            });
        });
        ui.add_space(10.0);
        ui.add(kit::field(&mut self.panes[i].picker_search).hint_text("\u{E30C}  Search").desired_width(f32::INFINITY));
        ui.add_space(14.0);
        egui::ScrollArea::vertical().id_salt(("picker", self.id, i)).auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(12.0, 12.0);
                for h in hosts {
                    if kit::host_pick(ui, &h, 250.0).clicked() {
                        self.acts.push(Act::PickHost(i, h.clone()));
                    }
                }
            });
        });
    }

    pub(super) fn connecting_ui(&mut self, ui: &mut egui::Ui, i: usize, cx: &mut FilesCx) {
        let rect = self.panes[i].rect;
        let w = 400.0f32.min(rect.width() - 40.0);
        let area = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, rect.top() + 90.0), Vec2::new(w, rect.height() - 100.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let rs = self.panes[i].remote.as_mut().unwrap();
        let host = rs.host.clone();
        let mut out = kit::CardOut::default();
        kit::connect_card(&mut child, &host, rs.connecting, rs.error.as_deref(), rs.started.elapsed().as_secs_f32(), &mut rs.show_log, &rs.log, &mut out);
        if rs.connecting {
            child.ctx().request_repaint_after(Duration::from_millis(30));
        }
        if out.retry {
            self.connect(i, host, cx.vault, cx.events);
        } else if out.close {
            self.acts.push(Act::SetPicker(i));
        } else if out.edit {
            *cx.edit_host = Some(host.id.clone());
        }
    }
}
