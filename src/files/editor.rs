use super::*;

pub(super) const EDIT_LIMIT: u64 = 1_000_000;
const MARKED: usize = 100;

pub(super) fn local_stamp(path: &str) -> Option<u32> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as u32)
}

pub(super) fn save_local(path: &str, text: &str, original: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    let changed = || std::fs::read(path).map_or_else(|_| crate::remote_edit::conflict(known, local_stamp(path)), |now| now != original.as_bytes());
    if !force && changed() {
        return Err(SaveProblem::Changed);
    }
    replace_file(path, text.as_bytes()).map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(local_stamp(path))
}

pub(super) async fn save_remote(c: &SftpConn, path: &str, text: &str, known: Option<u32>, force: bool) -> std::result::Result<Option<u32>, SaveProblem> {
    let stamp = || async { c.sftp.metadata(path.to_string()).await.ok().and_then(|m| m.mtime) };
    if !force && crate::remote_edit::conflict(known, stamp().await) {
        return Err(SaveProblem::Changed);
    }
    ssh::write_remote(c, path, text.as_bytes()).await.map_err(|e| SaveProblem::Failed(e.to_string()))?;
    Ok(stamp().await)
}

fn find_bar(ui: &mut egui::Ui, ed: &mut Editor) {
    let Some(mut f) = ed.find.take() else { return };
    let mut open = true;
    ui.horizontal(|ui| {
        let r = ui.add(kit::field(&mut f.query).hint_text("Find").desired_width(220.0));
        if std::mem::take(&mut f.focus) {
            r.request_focus();
        }
        if f.searched != f.query {
            f.hits = find_all(&ed.text, &f.query);
            f.searched = f.query.clone();
            f.at = 0;
        }
        let (enter, shift) = ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift));
        let entered = r.lost_focus() && enter;
        let n = f.hits.len();
        let next = ui.add_enabled(n > 0, egui::Button::new(egui_phosphor::regular::CARET_DOWN)).on_hover_text("Next (Enter)").clicked() || entered && !shift;
        let back = ui.add_enabled(n > 0, egui::Button::new(egui_phosphor::regular::CARET_UP)).on_hover_text("Previous (Shift+Enter)").clicked() || entered && shift;
        if n > 0 && (next || back) {
            f.at = match (f.at, back) {
                (0, false) => 1,
                (0 | 1, true) => n,
                (a, true) => a - 1,
                (a, false) => a % n + 1,
            };
            f.jump = true;
        }
        if entered {
            r.request_focus();
        }
        let text = match (f.query.is_empty(), n) {
            (true, _) => String::new(),
            (_, 0) => "Nothing found".into(),
            _ => format!("{} of {n}", f.at.max(1)),
        };
        ui.label(RichText::new(text).size(12.0).color(pal::MUTED()));
        let left = r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape));
        open = !(ui.button("×").on_hover_text("Close (Esc)").clicked() || left);
    });
    if open {
        ed.find = Some(f);
    }
}

pub(super) fn marks(galley: &egui::Galley, hits: &[usize], len: usize) -> Vec<Rect> {
    let spot = |i: usize| galley.pos_from_cursor(egui::text::CCursor::new(i));
    hits.iter().map(|i| Rect::from_min_max(spot(*i).min, spot(i + len).max)).filter(|r| r.is_positive()).collect()
}

fn text_area(ui: &mut egui::Ui, ed: &mut Editor) {
    let digits = ed.lines.max(1).to_string().len().max(2) as f32;
    let gutter = digits * 8.0 + 14.0;
    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(gutter);
            let out = egui::TextEdit::multiline(&mut ed.text).code_editor().desired_width(f32::INFINITY).desired_rows(20).show(ui);
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let clip = ui.clip_rect();
            let mut line = 1;
            let mut starts = true;
            for row in &out.galley.rows {
                let y = out.galley_pos.y + row.pos.y;
                if starts && y + 24.0 > clip.top() && y < clip.bottom() {
                    ui.painter().text(Pos2::new(out.response.rect.left() - 8.0, y), egui::Align2::RIGHT_TOP, line, font.clone(), pal::MUTED());
                }
                starts = row.ends_with_newline;
                line += starts as usize;
            }
            if let Some(f) = ed.find.as_ref().filter(|f| f.searched == f.query) {
                let now = f.at.saturating_sub(1);
                let first = now.saturating_sub(MARKED);
                let near = &f.hits[first..f.hits.len().min(now + MARKED)];
                for (i, r) in marks(&out.galley, near, f.query.chars().count()).into_iter().enumerate() {
                    let strength = if first + i == now { 0.45 } else { 0.2 };
                    ui.painter().rect_filled(r.translate(out.galley_pos.to_vec2()), 2.0, pal::WARN().gamma_multiply(strength));
                }
            }
            if let Some(f) = ed.find.as_mut().filter(|f| f.jump) {
                f.jump = false;
                if let Some(start) = f.hits.get(f.at.saturating_sub(1)) {
                    let (a, b) = (egui::text::CCursor::new(*start), egui::text::CCursor::new(start + f.query.chars().count()));
                    let mut state = out.state.clone();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(a, b)));
                    state.store(ui.ctx(), out.response.id);
                    let spot = out.galley.pos_from_cursor(a).translate(out.galley_pos.to_vec2());
                    ui.scroll_to_rect(spot.expand2(Vec2::new(40.0, 60.0)), None);
                }
            }
            if out.response.changed() {
                ed.look();
            }
        });
    });
}

impl FilesTab {
    pub(super) fn load_editor(&mut self) {
        let Some(ed) = self.editor.as_mut() else { return };
        ed.loading = true;
        ed.error = None;
        let (id, remote, full, root) = (ed.id, ed.remote.clone(), ed.path.clone(), ed.root);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let (stamp, r) = match remote {
                Some(c) if root => match crate::sudo::read(&c, &full).await {
                    Ok((data, stamp)) => (stamp, Ok(data)),
                    Err(e) => (None, Err(anyhow!("Could not read {full}: {e}"))),
                },
                Some(c) => {
                    let stamp = c.sftp.metadata(full.clone()).await.ok().and_then(|m| m.mtime);
                    (stamp, c.sftp.read(full.clone()).await.map_err(|e| anyhow!("Could not read {full}: {e}")))
                }
                None => (local_stamp(&full), tokio::fs::read(&full).await.map_err(|e| anyhow!("Could not read {full}: {e}"))),
            };
            let r = r.and_then(|b| String::from_utf8(b).map_err(|_| anyhow!("This file is not plain text")));
            let _ = tx.send(Msg::EditorLoaded(id, stamp, r));
            ctx.request_repaint();
        });
    }

    pub(super) fn save_editor(&mut self, force: bool) {
        let Some(ed) = self.editor.as_mut() else { return };
        if ed.saving || ed.loading {
            return;
        }
        ed.saving = true;
        ed.error = None;
        ed.changed_elsewhere = false;
        let (id, text, path, known) = (ed.id, ed.text.clone(), ed.path.clone(), ed.stamp);
        let original = ed.original.clone();
        let (remote, root) = (ed.remote.clone(), ed.root);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = match remote {
                Some(c) if root => match crate::sudo::write(&c, &path, text.as_bytes(), known.filter(|_| !force)).await {
                    Ok(crate::sudo::Saved::Done(stamp)) => Ok(stamp),
                    Ok(crate::sudo::Saved::Changed) => Err(SaveProblem::Changed),
                    Err(e) => Err(SaveProblem::Failed(e.to_string())),
                },
                Some(c) => save_remote(&c, &path, &text, known, force).await,
                None => {
                    let data = text.clone();
                    tokio::task::spawn_blocking(move || save_local(&path, &data, &original, known, force)).await.unwrap_or_else(|e| Err(SaveProblem::Failed(e.to_string())))
                }
            };
            let _ = tx.send(Msg::EditorSaved(id, text, r));
            ctx.request_repaint();
        });
    }

    pub(super) fn source(&self, i: usize, path: String) -> Option<crate::preview::Source> {
        match self.panes[i].mode {
            Mode::Local => Some(crate::preview::Source::Local(path.into())),
            Mode::Remote => self.panes[i].conn().map(|c| crate::preview::Source::Remote(c, path)),
            Mode::Picker => None,
        }
    }

    pub(super) fn compare_ui(&mut self, ctx: &egui::Context) {
        let Some(v) = self.compare.as_mut() else { return };
        let (open, copy) = v.ui(ctx, &self.rt, self.id);
        let roots = [v.root(0).to_string(), v.root(1).to_string()];
        if let Some(c) = copy {
            if self.panes.iter().zip(&roots).any(|(p, r)| p.path != *r) {
                let _ = self.tx.send(Msg::Done { msg: "You opened another folder since comparing. Compare again first.".into(), ok: false, refresh: [false; 2] });
                return;
            }
            let to = 1 - c.from;
            for (parent, names) in c.groups {
                let dest = if parent.is_empty() { roots[to].clone() } else { self.panes[to].full(&parent) };
                self.acts.push(Act::Transfer { from: c.from, names, to, dest, sure: true });
            }
        }
        if !open {
            self.compare = None;
        }
    }

    pub(super) fn editor_ui(&mut self, ctx: &egui::Context) {
        let editor_label = self.editor_label.clone();
        let asking = self.dialog.is_some();
        let Some(ed) = self.editor.as_mut() else { return };
        let mut open = true;
        let mut save = false;
        let mut overwrite = false;
        let mut as_root = false;
        let mut open_external: Option<(usize, String)> = None;
        let dirty = ed.dirty();
        let title = format!("{}{}", if dirty { "● " } else { "" }, ed.path);
        let room = ctx.content_rect().size() * 0.86;
        egui::Window::new(title)
            .id(egui::Id::unique(("editor", self.id)))
            .open(&mut open)
            .default_size([760.0_f32.min(room.x), 520.0_f32.min(room.y)])
            .max_size(room)
            .show(ctx, |ui| {
                if ed.loading {
                    ui.spinner();
                    return;
                }
                if let Some(e) = ed.error.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(pal::DANGER(), &e);
                        if ed.remote.is_some() && !ed.root && crate::sudo::denied(&e) {
                            let text = if ed.unread { "Open as root" } else { "Save as root" };
                            as_root = ui.button(text).on_hover_text("Uses sudo. The owner and permissions of the file stay the same.").clicked();
                        }
                    });
                }
                if ed.root {
                    ui.label(RichText::new(format!("{}  Opened as root", egui_phosphor::regular::SHIELD_WARNING)).size(12.0).color(pal::WARN()));
                }
                if ed.changed_elsewhere {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(pal::WARN(), "Someone changed this file after you opened it.");
                        if ui.button("Replace it with mine").clicked() {
                            overwrite = true;
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(dirty && !ed.saving, kit::primary_button(if ed.saving { "Saving..." } else { "Save  (Ctrl+S)" })).clicked() {
                        save = true;
                    }
                    if ui.add_enabled(dirty && !ed.saving, egui::Button::new("Revert")).clicked() {
                        ed.text = ed.original.clone();
                        ed.look();
                    }
                    ui.label(RichText::new(format!("{} lines", ed.lines)).color(pal::MUTED()));
                    if kit::icon_toggle(ui, "\u{E30C}", ed.find.is_some(), Vec2::new(28.0, 26.0)).on_hover_text("Find (Ctrl+F)").clicked() {
                        ed.find = if ed.find.is_some() { None } else { Some(FindText { focus: true, ..Default::default() }) };
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = format!("{}  Open in {}", egui_phosphor::regular::CODE, editor_label);
                        let r = ui.add_enabled(!dirty, egui::Button::new(label));
                        let r = if dirty { r.on_disabled_hover_text("Save or revert your changes first") } else { r.on_hover_text("Continue in your editor; every save goes back to the server") };
                        if r.clicked() {
                            open_external = Some((ed.pane, ed.path.clone()));
                        }
                    });
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
                    let f = ed.find.get_or_insert_with(FindText::default);
                    f.focus = true;
                }
                find_bar(ui, ed);
                text_area(ui, ed);
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::S)) {
                    save = dirty;
                }
            });
        let locked = ed.unread;
        if as_root {
            ed.root = true;
            if ed.unread {
                self.load_editor();
            } else {
                self.save_editor(false);
            }
        } else if (save && !locked) || overwrite {
            self.save_editor(overwrite);
        }
        if let Some((pane, path)) = open_external {
            self.acts.push(Act::OpenExternal(pane, path));
            self.editor = None;
        } else if !open && !asking {
            if dirty {
                self.dialog = Some(Dialog::Unsaved);
            } else {
                self.editor = None;
            }
        }
    }
}
