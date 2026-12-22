use super::*;

pub fn transfers_height(list: &[Transfer], room: f32) -> f32 {
    if list.is_empty() {
        return 0.0;
    }
    let rows = if room < 620.0 { 2 } else { 4 };
    TRANSFER_HEAD + TRANSFER_ROW * list.len().min(rows) as f32 + 6.0
}

pub fn settle(list: &mut [Transfer]) {
    for t in list.iter_mut().filter(|t| t.finished_at.is_none()) {
        if t.state.lock().is_some() {
            t.finished_at = Some(Instant::now());
        }
    }
}

pub fn transfer_list(ui: &mut egui::Ui, id: u64, list: &mut Vec<Transfer>) -> Option<usize> {
    let rect = ui.max_rect();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, pal::PANEL());
    painter.hline(rect.x_range(), rect.top(), (1.0, pal::LINE()));
    let inner = rect.shrink2(Vec2::new(14.0, 0.0));
    let head = Rect::from_min_size(inner.min, Vec2::new(inner.width(), TRANSFER_HEAD));
    let active = list.iter().filter(|t| t.finished_at.is_none()).count();
    let title = if active > 0 { format!("Transfers · {active} running") } else { "Transfers".to_string() };
    painter.text(head.left_center(), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.5), pal::TEXT());
    let mut clear = false;
    if list.iter().any(|t| t.finished_at.is_some()) {
        let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(egui::Layout::right_to_left(egui::Align::Center)));
        clear = head_ui.button("Clear finished").clicked();
    }
    let mut remove = None;
    let mut retry = None;
    let area = Rect::from_min_max(Pos2::new(inner.left(), head.bottom()), Pos2::new(inner.right(), rect.bottom() - 4.0));
    let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    egui::ScrollArea::vertical().id_salt(("transfer-list", id)).auto_shrink([false, false]).stick_to_bottom(true).show_rows(&mut list_ui, TRANSFER_ROW, list.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for k in range {
            let t = &list[k];
            let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TRANSFER_ROW), Sense::hover());
            let painter = ui.painter().clone();
            let done = t.prog.done.load(Ordering::Relaxed);
            let total = t.prog.total.load(Ordering::Relaxed);
            let state = t.state.lock().clone();
            let (icon, color) = match &state {
                None => ("\u{E2B2}", pal::ACCENT()),
                Some(Ok(())) => ("\u{E182}", pal::OK()),
                Some(Err(_)) => ("\u{E4F6}", pal::DANGER()),
            };
            let frac = match &state {
                Some(Ok(())) => 1.0,
                _ if total > 0 => (done as f32 / total as f32).clamp(0.0, 1.0),
                _ => 0.0,
            };
            let secs = t.finished_at.unwrap_or_else(Instant::now).duration_since(t.started).as_secs_f32().max(0.1);
            let txt = match &state {
                Some(Err(e)) => e.clone(),
                Some(Ok(())) => format!("{} · {} files · {:.0}s", human_size(done), t.prog.files.load(Ordering::Relaxed), secs),
                None if total > 0 => format!("{} of {} · {}/s", human_size(done), human_size(total), human_size((done as f32 / secs) as u64)),
                None => format!("{} · {}/s", human_size(done), human_size((done as f32 / secs) as u64)),
            };
            painter.text(Pos2::new(row.left() + 8.0, row.center().y), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), color);
            let name_w = (row.width() * 0.3).clamp(140.0, 380.0);
            let name_rect = Rect::from_min_max(Pos2::new(row.left() + 24.0, row.top()), Pos2::new(row.left() + 24.0 + name_w, row.bottom()));
            painter.with_clip_rect(name_rect.intersect(ui.clip_rect())).text(name_rect.left_center(), egui::Align2::LEFT_CENTER, &t.label, egui::FontId::proportional(13.0), pal::TEXT());
            let buttons_w = 64.0;
            let status_w = (row.width() * 0.24).clamp(150.0, 320.0);
            let status_rect = Rect::from_min_max(Pos2::new(row.right() - buttons_w - status_w, row.top()), Pos2::new(row.right() - buttons_w - 8.0, row.bottom()));
            let status_color = if matches!(state, Some(Err(_))) { pal::DANGER() } else { pal::MUTED() };
            painter.with_clip_rect(status_rect.intersect(ui.clip_rect())).text(status_rect.right_center(), egui::Align2::RIGHT_CENTER, &txt, egui::FontId::proportional(11.5), status_color);
            let bar = Rect::from_min_max(Pos2::new(name_rect.right() + 14.0, row.center().y - 3.0), Pos2::new(status_rect.left() - 14.0, row.center().y + 3.0));
            if bar.width() > 24.0 {
                painter.rect_filled(bar, 3.0, pal::CARD_HOVER());
                if frac > 0.0 {
                    painter.rect_filled(Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())), 3.0, color);
                }
            }
            ui.interact(Rect::from_min_max(row.min, Pos2::new(status_rect.right(), row.bottom())), ui.scope_id().with(("transfer-row", k)), Sense::hover()).on_hover_text(format!("{}\n{txt}", t.label));
            let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(Pos2::new(row.right() - buttons_w, row.top()), row.max)).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let size = Vec2::new(26.0, 24.0);
            if state.is_none() {
                if kit::icon_toggle(&mut buttons, "×", false, size).on_hover_text("Cancel").clicked() {
                    t.prog.cancel.store(true, Ordering::Relaxed);
                }
            } else {
                if kit::icon_toggle(&mut buttons, "×", false, size).on_hover_text("Remove from the list").clicked() {
                    remove = Some(k);
                }
                if matches!(state, Some(Err(_))) && t.retry.is_some() && kit::icon_toggle(&mut buttons, "\u{E036}", false, size).on_hover_text("Try again, continuing where it stopped").clicked() {
                    retry = Some(k);
                }
            }
        }
    });
    if clear {
        list.retain(|t| t.finished_at.is_none());
        return None;
    }
    if let Some(k) = remove {
        list.remove(k);
        retry = None;
    }
    if list.iter().any(|t| t.finished_at.is_none()) {
        ui.ctx().request_repaint_after(Duration::from_millis(150));
    }
    retry
}

impl FilesTab {
    pub(super) fn transfers_height(&self, room: f32) -> f32 {
        transfers_height(&self.transfers, room)
    }

    pub(super) fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        let Some(k) = transfer_list(ui, self.id, &mut self.transfers) else { return };
        let t = self.transfers.remove(k);
        match t.retry {
            Some(Retry::Upload { paths, conn, host, to, dest }) => {
                let current = self.panes[to].remote.as_ref().filter(|r| r.host.id == host).and_then(|r| r.conn.clone());
                self.upload_job(current.unwrap_or(conn), host, paths, to, dest);
            }
            Some(Retry::Download { conn, srcs, dir, refresh }) => self.download_job(conn, srcs, dir, refresh),
            None => {}
        }
    }

    pub(super) fn pane_at(&self, p: Pos2) -> Option<usize> {
        (0..2).find(|&i| self.panes[i].rect.contains(p))
    }

    pub(super) fn folder_at(&self, pane: usize, p: Pos2) -> Option<String> {
        self.panes[pane].row_rects.iter().find(|(_, is_dir, r)| *is_dir && r.contains(p)).map(|(n, _, _)| n.clone())
    }

    pub(super) fn dest_for(&self, pane: usize, folder: Option<&str>) -> String {
        match folder {
            Some("..") => self.panes[pane].parent().unwrap_or_else(|| self.panes[pane].path.clone()),
            Some(f) => self.panes[pane].full(f),
            None => self.panes[pane].path.clone(),
        }
    }

    pub(super) fn handle_drag(&mut self, ui: &mut egui::Ui) {
        let (pos, released, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.any_released(), i.pointer.primary_down()));
        let screen = ui.ctx().content_rect();
        let outside = {
            let Some(drag) = self.drag.as_mut() else { return };
            let outside = match pos {
                Some(p) => !screen.shrink(2.0).contains(p),
                None => drag.last.is_some_and(|p| !screen.shrink(24.0).contains(p)),
            };
            if pos.is_some() {
                drag.last = pos;
            }
            outside
        };
        let Some(drag) = &self.drag else { return };
        if outside && down {
            let (from, names) = (drag.from, drag.names.clone());
            self.drag = None;
            self.acts.push(Act::DragOut(from, names));
            return;
        }
        if let Some(p) = pos {
            let label = if drag.names.len() == 1 { drag.names[0].clone() } else { format!("{} items", drag.names.len()) };
            let target = self.pane_at(p);
            let verb = match target {
                Some(t) if t != drag.from => format!("Copy to {}", self.panes[t].title()),
                Some(t) => match self.folder_at(t, p) {
                    Some(f) if !drag.names.contains(&f) => format!("Move into {f}"),
                    _ => format!("Drop on the other side to copy, or drag out of the window to {}", file_manager()),
                },
                None => String::new(),
            };
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dragtip")));
            let g = painter.layout_no_wrap(format!("\u{E230} {label}\n{verb}"), egui::FontId::proportional(12.5), Color32::WHITE);
            let r = Rect::from_min_size(p + Vec2::new(16.0, 12.0), g.size()).expand(8.0);
            painter.rect_filled(r, 8.0, pal::ACCENT().gamma_multiply(0.95));
            painter.galley(r.min + Vec2::splat(8.0), g, Color32::WHITE);
            if let Some(t) = target {
                if t != drag.from {
                    painter.rect_stroke(self.panes[t].rect.shrink(3.0), 8.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if released || !down {
            let drag = self.drag.take().unwrap();
            if let Some(p) = pos {
                if let Some(t) = self.pane_at(p) {
                    let folder = self.folder_at(t, p);
                    if t != drag.from {
                        if self.panes[t].ready() {
                            let dest = self.dest_for(t, folder.as_deref());
                            self.acts.push(Act::Transfer { from: drag.from, names: drag.names, to: t, dest, sure: false });
                        }
                    } else if let Some(f) = folder {
                        if !drag.names.contains(&f) {
                            let dest = self.dest_for(t, Some(&f));
                            self.acts.push(Act::Move { pane: t, names: drag.names, dest });
                        }
                    }
                }
            }
        }
    }

    pub(super) fn handle_os_drop(&mut self, ui: &mut egui::Ui) {
        let (hovered, dropped, pos) = ui.input(|i| (i.raw.hovered_files.len(), i.raw.dropped_files.clone(), i.pointer.latest_pos()));
        if hovered == 0 && dropped.is_empty() {
            return;
        }
        let mut target = pos.and_then(|p| self.pane_at(p)).unwrap_or(self.last_hover_pane);
        if self.panes[1 - target].mode == Mode::Remote && self.panes[target].mode != Mode::Remote && pos.is_none() {
            target = 1 - target;
        }
        if hovered > 0 {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("osdrop")));
            let r = self.panes[target].rect.shrink(6.0);
            painter.rect_filled(r, 10.0, pal::ACCENT().gamma_multiply(0.16));
            painter.rect_stroke(r, 10.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
            let what = match self.panes[target].mode {
                Mode::Remote => format!("Drop to upload to {}\n{}", self.panes[target].title(), self.panes[target].path),
                Mode::Local => format!("Drop to copy into\n{}", self.panes[target].path),
                Mode::Picker => "Connect to a server first".to_string(),
            };
            let galley = painter.layout(what, egui::FontId::proportional(16.0), pal::TEXT(), (r.width() - 48.0).max(120.0));
            let badge = Rect::from_center_size(r.center(), galley.size() + Vec2::new(32.0, 22.0));
            painter.rect_filled(badge, 10.0, pal::PANEL().gamma_multiply(0.95));
            painter.rect_stroke(badge, 10.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
            painter.galley(badge.center() - galley.size() / 2.0, galley, pal::TEXT());
        }
        let paths: Vec<PathBuf> = dropped.iter().map(|f| f.path().to_path_buf()).collect();
        if paths.is_empty() || !self.panes[target].ready() {
            return;
        }
        let dest = self.panes[target].path.clone();
        self.acts.push(Act::Put { paths, to: target, dest, sure: false });
    }

    pub(super) fn clashes(&self, to: usize, dest: &str, names: &[String]) -> Vec<String> {
        let p = &self.panes[to];
        if p.path != dest {
            return vec![];
        }
        let there: HashSet<&str> = p.entries.iter().map(|e| e.name.as_str()).collect();
        names.iter().filter(|n| there.contains(n.as_str())).cloned().collect()
    }

    pub(super) fn put(&mut self, paths: Vec<PathBuf>, to: usize, dest: String, sure: bool) {
        let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|s| s.to_string_lossy().to_string())).collect();
        let clash = if sure { vec![] } else { self.clashes(to, &dest, &names) };
        if clash.is_empty() {
            self.start_transfer_paths(paths, to, dest);
        } else {
            self.dialog = Some(Dialog::Replace(clash, Box::new(Act::Put { paths, to, dest, sure: true })));
        }
    }

    pub(super) fn upload_job(&mut self, conn: Arc<SftpConn>, host: String, paths: Vec<PathBuf>, to: usize, dest: String) {
        let label = if paths.len() == 1 { paths[0].file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() } else { format!("{} items", paths.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        self.transfers.push(Transfer {
            label: format!("{label} → {dest}"),
            prog: prog.clone(),
            state: state.clone(),
            started: Instant::now(),
            finished_at: None,
            retry: Some(Retry::Upload { paths: paths.clone(), conn: conn.clone(), host, to, dest: dest.clone() }),
        });
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let items = paths.iter().map(|p| (p.clone(), ssh::join_remote(&dest, &p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))).collect();
            let r = crate::transfer::upload_many(&conn, items, &prog).await;
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
            ctx.request_repaint();
        });
    }

    pub(super) fn start_transfer_paths(&mut self, paths: Vec<PathBuf>, to: usize, dest: String) {
        if let (Mode::Remote, Some(conn)) = (&self.panes[to].mode, self.panes[to].conn()) {
            let host = self.panes[to].remote.as_ref().map(|r| r.host.id.clone()).unwrap_or_default();
            self.upload_job(conn, host, paths, to, dest);
            return;
        }
        if self.panes[to].mode != Mode::Local || dest.is_empty() {
            return;
        }
        let label = if paths.len() == 1 { paths[0].file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() } else { format!("{} items", paths.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        self.transfers.push(Transfer { label: format!("{label} → {dest}"), prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: None });
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = tokio::task::spawn_blocking(move || copy_into(&paths, &PathBuf::from(dest), &prog)).await.unwrap_or_else(|e| Err(anyhow!("{e}")));
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
            ctx.request_repaint();
        });
    }

    pub(super) fn download_job(&mut self, c: Arc<SftpConn>, srcs: Vec<String>, dir: PathBuf, refresh_pane: Option<usize>) {
        let label = if srcs.len() == 1 { srcs[0].rsplit('/').next().unwrap_or("").to_string() } else { format!("{} items", srcs.len()) };
        let prog = Arc::new(Progress::default());
        let state = Arc::new(Mutex::new(None));
        let retry = Retry::Download { conn: c.clone(), srcs: srcs.clone(), dir: dir.clone(), refresh: refresh_pane };
        self.transfers.push(Transfer { label: format!("{label} → {}", dir.display()), prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: Some(retry) });
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn(async move {
            let r: Result<()> = async {
                let mut items = vec![];
                for s in &srcs {
                    let name = s.trim_end_matches('/').rsplit('/').next().unwrap_or("download");
                    items.push((s.clone(), dir.join(ssh::safe_local_name(name)?)));
                }
                crate::transfer::download_many(&c, items, &prog).await
            }
            .await;
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let mut refresh = [false; 2];
            if let Some(p) = refresh_pane {
                refresh[p] = true;
            }
            let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh });
            ctx.request_repaint();
        });
    }

    pub(super) fn transfer(&mut self, from: usize, names: Vec<String>, to: usize, dest: String) {
        let srcs: Vec<String> = names.iter().filter(|n| *n != "..").map(|n| self.panes[from].full(n)).collect();
        if srcs.is_empty() {
            return;
        }
        match (&self.panes[from].mode, &self.panes[to].mode) {
            (Mode::Local, _) => {
                let paths = srcs.into_iter().map(PathBuf::from).collect();
                self.start_transfer_paths(paths, to, dest);
            }
            (Mode::Remote, Mode::Local) => {
                if let Some(c) = self.panes[from].conn() {
                    self.download_job(c, srcs, PathBuf::from(dest), Some(to));
                }
            }
            (Mode::Remote, Mode::Remote) => {
                let (Some(a), Some(b)) = (self.panes[from].conn(), self.panes[to].conn()) else { return };
                let same = Arc::ptr_eq(&a, &b) || self.panes[from].remote.as_ref().map(|r| &r.host.id) == self.panes[to].remote.as_ref().map(|r| &r.host.id);
                if same {
                    let items: Vec<String> = srcs.iter().map(|s| ssh::shell_quote(s)).collect();
                    let cmd = format!("cp -a -- {} {}", items.join(" "), ssh::shell_quote(&dest));
                    self.spawn_op("Copying", Self::rf(to), move || async move {
                        remote_sh(&a, &cmd).await?;
                        Ok("Copied".into())
                    });
                } else {
                    let label = format!("{} item(s) → {}", srcs.len(), self.panes[to].title());
                    let prog = Arc::new(Progress::default());
                    let state = Arc::new(Mutex::new(None));
                    self.transfers.push(Transfer { label, prog: prog.clone(), state: state.clone(), started: Instant::now(), finished_at: None, retry: None });
                    let tx = self.tx.clone();
                    let ctx = self.ctx.clone();
                    self.rt.spawn(async move {
                        let tmp = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                        let r: Result<()> = async {
                            std::fs::create_dir_all(&tmp)?;
                            for s in &srcs {
                                let name = s.trim_end_matches('/').rsplit('/').next().unwrap_or("item").to_string();
                                let local = tmp.join(ssh::safe_local_name(&name)?);
                                crate::transfer::download(&a, s, &local, &prog).await?;
                                crate::transfer::upload(&b, &local, &ssh::join_remote(&dest, &name), &prog).await?;
                            }
                            Ok(())
                        }
                        .await;
                        let _ = std::fs::remove_dir_all(&tmp);
                        *state.lock() = Some(r.map_err(|e| e.to_string()));
                        let _ = tx.send(Msg::Done { msg: String::new(), ok: true, refresh: Self::rf(to) });
                        ctx.request_repaint();
                    });
                }
            }
            _ => {}
        }
    }

    pub(super) fn drag_out(&mut self, i: usize, names: Vec<String>, cx: &mut FilesCx) {
        let names: Vec<String> = names.into_iter().filter(|n| n != "..").collect();
        if names.is_empty() {
            return;
        }
        match self.panes[i].mode {
            Mode::Local => {
                self.drag_out_request = Some(names.iter().map(|n| PathBuf::from(self.panes[i].full(n))).collect());
            }
            Mode::Remote => {
                let Some(c) = self.panes[i].conn() else { return };
                let picked: Vec<&Entry> = self.panes[i].entries.iter().filter(|e| names.contains(&e.name)).collect();
                let total: u64 = picked.iter().map(|e| e.size).sum();
                if total > 20_000_000 || picked.iter().any(|e| e.is_dir || e.is_link) {
                    let Some(dir) = dirs::download_dir() else {
                        cx.toasts.push(("Use Download to… for folders and large files.".into(), false));
                        return;
                    };
                    let srcs = names.iter().map(|n| self.panes[i].full(n)).collect();
                    self.download_job(c, srcs, dir.clone(), None);
                    cx.toasts.push((format!("Folders and large files download in the background to {}", dir.display()), true));
                    return;
                }
                let tmp = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                let _ = std::fs::create_dir_all(&tmp);
                if let Some(bad) = names.iter().find(|n| ssh::safe_local_name(n).is_err()) {
                    cx.toasts.push((format!("Refusing unsafe file name from server: {bad:?}"), false));
                    return;
                }
                let srcs: Vec<(String, PathBuf)> = names.iter().map(|n| (self.panes[i].full(n), tmp.join(n))).collect();
                cx.toasts.push(("Preparing the files. Keep holding the mouse button, or let go to save them to Downloads.".into(), true));
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                self.rt.spawn(async move {
                    let r: Result<Vec<PathBuf>> = async {
                        let prog = Progress::default();
                        let mut out = vec![];
                        for (s, l) in &srcs {
                            tokio::time::timeout(Duration::from_secs(60), crate::transfer::download(&c, s, l, &prog)).await.map_err(|_| anyhow!("Download took too long"))??;
                            out.push(l.clone());
                        }
                        Ok(out)
                    }
                    .await;
                    let _ = tx.send(Msg::DragReady(r));
                    ctx.request_repaint();
                });
            }
            Mode::Picker => {}
        }
    }
}
