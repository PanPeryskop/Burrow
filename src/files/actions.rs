use super::*;

pub(super) fn name_list(ui: &mut egui::Ui, names: &[String]) {
    for n in names.iter().take(6) {
        ui.add(egui::Label::new(RichText::new(n).strong().color(pal::TEXT())).truncate());
    }
    if names.len() > 6 {
        ui.label(RichText::new(format!("and {} more", names.len() - 6)).color(pal::MUTED()));
    }
}

impl FilesTab {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context, cx: &mut FilesCx) {
        let Some(mut d) = self.dialog.take() else { return };
        let mut keep = true;
        let mut ok = false;
        let title = match &d {
            Dialog::NewFolder(..) => "New folder",
            Dialog::NewFile(..) => "New file",
            Dialog::Delete(..) => "Delete",
            Dialog::Compress(..) => "Compress",
            Dialog::Chmod(..) => "Permissions",
            Dialog::GoTo(..) => "Go to path",
            Dialog::Replace(..) => "Replace files?",
            Dialog::Unsaved => "Unsaved changes",
        };
        let mut discard = false;
        let focus_id = egui::Id::unique(("files-dialog-focus", self.id));
        let need_focus = !ctx.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        crate::changes_page::modal(ctx, "files-dialog", |ui| {
                kit::heading(ui, title);
                ui.add_space(4.0);
                match &mut d {
                    Dialog::NewFolder(_, name) | Dialog::NewFile(_, name) | Dialog::GoTo(_, name) => {
                        let r = ui.add(kit::field(name).desired_width(f32::INFINITY));
                        if need_focus {
                            r.request_focus();
                            ctx.data_mut(|d| d.insert_temp(focus_id, true));
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            ok = true;
                        }
                    }
                    Dialog::Delete(i, names) => {
                        ui.set_max_width(460.0);
                        let p = &self.panes[*i];
                        let what = if names.len() == 1 { "this item".to_string() } else { format!("these {} items", names.len()) };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("Delete {what} from {}?", if p.mode == Mode::Local { "this computer".to_string() } else { p.title() }));
                            if p.remote.as_ref().is_some_and(|r| r.host.production) {
                                kit::prod_badge(ui);
                            }
                        });
                        ui.add_space(4.0);
                        name_list(ui, names);
                        ui.label(RichText::new(format!("in {}", p.path)).size(12.0).color(pal::MUTED()));
                        ui.add_space(4.0);
                        if p.mode == Mode::Local {
                            ui.label(RichText::new(format!("They go to the {}.", trash_name())).color(pal::MUTED()));
                        } else {
                            ui.label(RichText::new("Folders go with everything inside. This cannot be undone.").color(pal::DANGER()));
                        }
                    }
                    Dialog::Replace(names, _) => {
                        ui.set_max_width(460.0);
                        ui.label(if names.len() == 1 { "This is already there and would be replaced:".to_string() } else { format!("These {} are already there and would be replaced:", names.len()) });
                        ui.add_space(4.0);
                        name_list(ui, names);
                    }
                    Dialog::Unsaved => {
                        ui.set_max_width(460.0);
                        let path = self.editor.as_ref().map(|e| e.path.clone()).unwrap_or_default();
                        ui.label(format!("{path} has changes that are not saved."));
                    }
                    Dialog::Compress(_, names, archive, zip) => {
                        ui.label(format!("Pack {} item(s) into one archive.", names.len()));
                        ui.horizontal(|ui| {
                            if ui.radio(*zip, ".zip").clicked() {
                                *zip = true;
                                *archive = swap_ext(archive, ".zip");
                            }
                            if ui.radio(!*zip, ".tar.gz").clicked() {
                                *zip = false;
                                *archive = swap_ext(archive, ".tar.gz");
                            }
                        });
                        ui.add(kit::field(archive).desired_width(f32::INFINITY));
                    }
                    Dialog::Chmod(_, names, mode, rec) => {
                        ui.label(format!("{} item(s)", names.len()));
                        let valid = u32::from_str_radix(mode, 8).is_ok();
                        let mut bits = u32::from_str_radix(mode, 8).unwrap_or(0o644);
                        let mut changed = false;
                        egui::Grid::new("chmod").show(ui, |ui| {
                            ui.label("");
                            for h in ["Read", "Write", "Run"] {
                                ui.label(h);
                            }
                            ui.end_row();
                            for (row, who) in ["Owner", "Group", "Everyone"].iter().enumerate() {
                                ui.label(*who);
                                for col in 0..3 {
                                    let bit = 1 << (8 - (row * 3 + col));
                                    let mut on = bits & bit != 0;
                                    if ui.checkbox(&mut on, "").changed() {
                                        changed = true;
                                        if on {
                                            bits |= bit;
                                        } else {
                                            bits &= !bit;
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                        if changed || !valid && mode.is_empty() {
                            *mode = format!("{:o}", bits);
                        }
                        ui.horizontal(|ui| {
                            ui.label("Numeric:");
                            ui.add(kit::field(mode).desired_width(60.0));
                        });
                        ui.checkbox(rec, "Apply to everything inside folders too");
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let label = match &d {
                        Dialog::Delete(..) => "Delete",
                        Dialog::GoTo(..) => "Go",
                        Dialog::Replace(..) => "Replace",
                        Dialog::Unsaved => "Save",
                        _ => "OK",
                    };
                    let danger = matches!(d, Dialog::Delete(..) | Dialog::Replace(..));
                    let b = if danger { kit::danger_button(label) } else { kit::primary_button(label) };
                    if ui.add(b).clicked() {
                        ok = true;
                    }
                    if matches!(d, Dialog::Unsaved) && ui.button("Don't save").clicked() {
                        discard = true;
                    }
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
            });
        if discard || ok || !keep {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
        }
        if discard {
            self.editor = None;
        } else if ok {
            self.run_dialog(d, cx);
        } else if keep {
            self.dialog = Some(d);
        }
    }

    pub(super) fn run_dialog(&mut self, d: Dialog, cx: &mut FilesCx) {
        match d {
            Dialog::GoTo(i, path) => self.navigate(i, path),
            Dialog::Replace(_, act) => self.apply(*act, cx),
            Dialog::Unsaved => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.close_after = true;
                }
                self.save_editor(false);
            }
            Dialog::NewFolder(i, name) | Dialog::NewFile(i, name) if check_name(&name).is_err() || !self.panes[i].ready() => {
                let why = if self.panes[i].ready() { "Type a name first" } else { "Open a folder first" };
                cx.toasts.push((why.into(), false));
            }
            Dialog::NewFolder(i, name) => {
                let full = self.panes[i].full(name.trim());
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local("Creating the folder", Self::rf(i), move || {
                        if Path::new(&full).exists() {
                            bail!("{full} already exists");
                        }
                        std::fs::create_dir_all(&full).map_err(|e| anyhow!("{full}: {e}"))?;
                        Ok(String::new())
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Creating the folder", Self::rf(i), move || async move {
                        if c.sftp.symlink_metadata(full.clone()).await.is_ok() {
                            bail!("{full} already exists");
                        }
                        c.sftp.create_dir(full.clone()).await.map_err(|e| anyhow!("Could not create {full}: {e}"))?;
                        Ok(String::new())
                    });
                }
            }
            Dialog::NewFile(i, name) => {
                let full = self.panes[i].full(name.trim());
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local("Creating the file", Self::rf(i), move || {
                        std::fs::OpenOptions::new().write(true).create_new(true).open(&full).map_err(|e| match e.kind() {
                            std::io::ErrorKind::AlreadyExists => anyhow!("{full} already exists"),
                            _ => anyhow!("{full}: {e}"),
                        })?;
                        Ok(String::new())
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Creating the file", Self::rf(i), move || async move {
                        use russh_sftp::protocol::OpenFlags;
                        use tokio::io::AsyncWriteExt;
                        if c.sftp.symlink_metadata(full.clone()).await.is_ok() {
                            bail!("{full} already exists");
                        }
                        let flags = OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE;
                        let mut f = c.sftp.open_with_flags(full.clone(), flags).await.map_err(|e| anyhow!("Could not create {full}: {e}"))?;
                        f.shutdown().await?;
                        Ok(String::new())
                    });
                }
            }
            Dialog::Delete(i, names) => {
                let fulls: Vec<String> = names.iter().filter(|n| *n != "..").map(|n| self.panes[i].full(n)).collect();
                let n = fulls.len();
                if self.panes[i].mode == Mode::Local {
                    if self.panes[i].path.is_empty() {
                        cx.toasts.push(("A drive can't be deleted".into(), false));
                        return;
                    }
                    self.spawn_local("Deleting", Self::rf(i), move || {
                        let paths: Vec<PathBuf> = fulls.into_iter().map(PathBuf::from).collect();
                        move_to_trash(&paths)?;
                        Ok(format!("Moved {n} item(s) to the {}", trash_name()))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Deleting", Self::rf(i), move || async move {
                        for f in fulls {
                            ssh::remove_tree(&c, &f).await?;
                        }
                        Ok(format!("Deleted {n} item(s)"))
                    });
                }
            }
            Dialog::Compress(i, _, archive, _) if self.panes[i].entries.iter().any(|e| e.name == archive) => {
                cx.toasts.push((format!("{archive} already exists. Choose another name."), false));
            }
            Dialog::Compress(i, names, archive, zip) => {
                let dir = self.panes[i].path.clone();
                let label = format!("Creating {archive}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        let use_tar = cfg!(windows) || !zip;
                        let local_operand = |s: &str| if s.starts_with('-') { format!("./{s}") } else { s.to_string() };
                        let mut args: Vec<String> = if use_tar {
                            let flag = if zip { "-a" } else { "-z" };
                            vec![flag.into(), "-c".into(), "-f".into(), local_operand(&archive)]
                        } else {
                            vec!["-r".into(), "-q".into(), local_operand(&archive)]
                        };
                        args.extend(names.iter().map(|n| local_operand(n)));
                        run_local(&dir, if use_tar { "tar" } else { "zip" }, &args).map_err(|e| anyhow!("Compress failed: {e}"))?;
                        Ok(format!("Created {archive}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = compress_cmd(&dir, &names, &archive, zip);
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Created {archive}"))
                    });
                }
            }
            Dialog::Chmod(i, names, mode, rec) => {
                let Some(c) = self.panes[i].conn() else { return };
                if u32::from_str_radix(&mode, 8).is_err() {
                    cx.toasts.push(("Permissions must be a number like 755".into(), false));
                    return;
                }
                let items: Vec<String> = names.iter().map(|n| ssh::shell_quote(&self.panes[i].full(n))).collect();
                let cmd = format!("chmod {}{} -- {}", if rec { "-R " } else { "" }, mode, items.join(" "));
                self.spawn_op("Changing permissions", Self::rf(i), move || async move {
                    remote_sh(&c, &cmd).await?;
                    Ok(format!("Permissions set to {mode}"))
                });
            }
        }
    }

    pub(super) fn apply(&mut self, a: Act, cx: &mut FilesCx) {
        match a {
            Act::Navigate(i, p) => self.navigate(i, p),
            Act::Refresh(i) => {
                let p = self.panes[i].path.clone();
                self.load(i, p);
            }
            Act::Reconnect(i) => {
                let Some(h) = self.panes[i].remote.as_ref().map(|r| r.host.clone()) else { return };
                self.start_path = Some(self.panes[i].path.clone());
                self.connect(i, h, cx.vault, cx.events);
            }
            Act::Back(i) => {
                if let Some(p) = self.panes[i].back.pop() {
                    let cur = self.panes[i].path.clone();
                    self.panes[i].fwd.push(cur);
                    self.load(i, p);
                }
            }
            Act::Fwd(i) => {
                if let Some(p) = self.panes[i].fwd.pop() {
                    let cur = self.panes[i].path.clone();
                    self.panes[i].back.push(cur);
                    self.load(i, p);
                }
            }
            Act::Open(i, name) => {
                if name == ".." {
                    if let Some(p) = self.panes[i].parent() {
                        self.navigate(i, p);
                    }
                    return;
                }
                let Some(e) = self.panes[i].entries.iter().find(|e| e.name == name).cloned() else { return };
                let full = self.panes[i].full(&name);
                if e.is_dir || (e.is_link && self.panes[i].mode == Mode::Remote) {
                    self.navigate(i, full);
                } else if self.panes[i].mode == Mode::Local {
                    open_with_system(&full);
                } else if crate::preview::is_image(&name) || (looks_textual(&name) && e.size >= 3_000_000) {
                    self.apply(Act::Preview(i, name), cx);
                } else if looks_textual(&name) {
                    self.apply(Act::Edit(i, name), cx);
                } else if runs_code(&name) {
                    cx.toasts.push((format!("{name} is a program, so Burrow won't run it straight from the server. Download it first if you trust it."), false));
                } else if let Some(c) = self.panes[i].conn() {
                    let local_name = match ssh::safe_local_name(&name) {
                        Ok(n) => n.to_string(),
                        Err(e) => {
                            cx.toasts.push((e.to_string(), false));
                            return;
                        }
                    };
                    let dir = std::env::temp_dir().join("Burrow").join(uuid::Uuid::new_v4().simple().to_string());
                    let _ = std::fs::create_dir_all(&dir);
                    let local = dir.join(local_name);
                    let tx = self.tx.clone();
                    let ctx = self.ctx.clone();
                    cx.toasts.push((format!("Opening {name}…"), true));
                    self.rt.spawn(async move {
                        let prog = Progress::default();
                        match crate::transfer::download_file(&c, &full, &local, &prog).await {
                            Ok(_) => {
                                let _ = tx.send(Msg::OpenLocal(local.to_string_lossy().to_string()));
                            }
                            Err(e) => {
                                let _ = tx.send(Msg::Done { msg: e.to_string(), ok: false, refresh: [false; 2] });
                            }
                        }
                        ctx.request_repaint();
                    });
                }
            }
            Act::OpenExternal(i, full) => {
                if self.panes[i].mode == Mode::Local {
                    if let Err(e) = crate::remote_edit::launch(&cx.vault.settings.external_editor, std::path::Path::new(&full)) {
                        cx.toasts.push((e.to_string(), false));
                    }
                    return;
                }
                let Some(c) = self.panes[i].conn() else { return };
                let name = crate::remote_edit::file_name(&full);
                let local = match crate::remote_edit::temp_path(&name) {
                    Ok(p) => p,
                    Err(e) => {
                        cx.toasts.push((e.to_string(), false));
                        return;
                    }
                };
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                cx.toasts.push((format!("Opening {name}…"), true));
                self.rt.spawn(async move {
                    let prog = Progress::default();
                    match crate::transfer::download_file(&c, &full, &local, &prog).await {
                        Ok(_) => {
                            let stamp = c.sftp.metadata(full.clone()).await.ok().and_then(|m| m.mtime);
                            let _ = tx.send(Msg::ExternalReady(i, full, local, c, stamp));
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Done { msg: format!("Could not open {name}: {e}"), ok: false, refresh: [false; 2] });
                        }
                    }
                    ctx.request_repaint();
                });
            }
            Act::Edit(i, name) => {
                if let Some(ed) = self.editor.as_ref().filter(|e| e.dirty() || e.saving) {
                    cx.toasts.push((format!("Save or close {} first", ed.path), false));
                    return;
                }
                let full = self.panes[i].full(&name);
                if self.panes[i].entries.iter().any(|e| e.name == name && e.size > EDIT_LIMIT) {
                    cx.toasts.push((format!("{name} is too big to edit here. Use \"Open in {}\".", self.editor_label), false));
                    return;
                }
                self.editor = Some(Editor {
                    id: next_round(),
                    pane: i,
                    remote: self.panes[i].conn().filter(|_| self.panes[i].mode == Mode::Remote),
                    path: full,
                    text: String::new(),
                    original: String::new(),
                    loading: true,
                    saving: false,
                    close_after: false,
                    changed_elsewhere: false,
                    stamp: None,
                    error: None,
                    root: false,
                    unread: true,
                });
                self.load_editor();
            }
            Act::Transfer { from, names, to, dest, sure } => {
                let clash = if sure { vec![] } else { self.clashes(to, &dest, &names) };
                if clash.is_empty() {
                    self.transfer(from, names, to, dest);
                } else {
                    self.dialog = Some(Dialog::Replace(clash, Box::new(Act::Transfer { from, names, to, dest, sure: true })));
                }
            }
            Act::Put { paths, to, dest, sure } => self.put(paths, to, dest, sure),
            Act::Move { pane, names, dest } => {
                let remote = self.panes[pane].mode == Mode::Remote;
                let srcs: Vec<(String, String)> = names
                    .iter()
                    .filter(|n| *n != "..")
                    .map(|n| {
                        let to = if remote { ssh::join_remote(&dest, n) } else { PathBuf::from(&dest).join(n).to_string_lossy().to_string() };
                        (self.panes[pane].full(n), to)
                    })
                    .collect();
                if !remote {
                    self.spawn_local("Moving", Self::rf(pane), move || {
                        let n = srcs.len();
                        for (a, b) in srcs {
                            rename_local(&a, &b)?;
                        }
                        Ok(format!("Moved {n} item(s)"))
                    });
                } else if let Some(c) = self.panes[pane].conn() {
                    self.spawn_op("Moving", Self::rf(pane), move || async move {
                        let n = srcs.len();
                        for (a, b) in srcs {
                            c.sftp.rename(a.clone(), b).await.map_err(|e| anyhow!("Could not move {a}: {e}"))?;
                        }
                        Ok(format!("Moved {n} item(s)"))
                    });
                }
            }
            Act::Rename(i, old, new) => {
                let new = new.trim().to_string();
                let a = self.panes[i].full(&old);
                let b = self.panes[i].full(&new);
                if self.panes[i].mode == Mode::Local {
                    if let Err(e) = rename_local(&a, &b) {
                        cx.toasts.push((e.to_string(), false));
                    }
                    self.acts.push(Act::Refresh(i));
                } else if let Some(c) = self.panes[i].conn() {
                    self.spawn_op("Renaming", Self::rf(i), move || async move {
                        if c.sftp.symlink_metadata(b.clone()).await.is_ok() {
                            bail!("{new} already exists");
                        }
                        c.sftp.rename(a, b).await.map_err(|e| anyhow!("Rename failed: {e}"))?;
                        Ok(format!("Renamed to {new}"))
                    });
                }
            }
            Act::Duplicate(i, name) => {
                let taken = self.panes[i].entries.iter().map(|e| e.name.clone()).collect();
                let new = free_name(&taken, &name);
                let a = self.panes[i].full(&name);
                let b = self.panes[i].full(&new);
                let label = format!("Copying {name}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        copy_local_recursive(Path::new(&a), Path::new(&b), &Progress::default())?;
                        Ok(format!("Created {new}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = format!("cp -a -- {} {}", ssh::shell_quote(&a), ssh::shell_quote(&b));
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Created {new}"))
                    });
                }
            }
            Act::Extract(i, name) => {
                let dir = self.panes[i].path.clone();
                let label = format!("Extracting {name}");
                if self.panes[i].mode == Mode::Local {
                    self.spawn_local(label, Self::rf(i), move || {
                        let operand = if name.starts_with('-') { format!("./{name}") } else { name.clone() };
                        run_local(&dir, "tar", &["-xf".into(), operand]).map_err(|e| anyhow!("Extract failed: {e}"))?;
                        Ok(format!("Extracted {name}"))
                    });
                } else if let Some(c) = self.panes[i].conn() {
                    let cmd = format!("cd {} && {}", ssh::shell_quote(&dir), extract_cmd(&name));
                    self.spawn_op(label, Self::rf(i), move || async move {
                        remote_sh(&c, &cmd).await?;
                        Ok(format!("Extracted {name}"))
                    });
                }
            }
            Act::TerminalHere(i) => {
                if let Some(rs) = &self.panes[i].remote {
                    *cx.open_terminal = Some((rs.host.clone(), self.panes[i].path.clone()));
                }
            }
            Act::PickHost(i, h) => self.connect(i, h, cx.vault, cx.events),
            Act::SetLocal(i) => {
                let mut p = Pane::new(Mode::Local);
                p.show_hidden = self.panes[i].show_hidden;
                self.panes[i] = p;
                let path = self.panes[i].path.clone();
                self.load(i, path);
            }
            Act::SetPicker(i) => self.panes[i] = Pane::new(Mode::Picker),
            Act::Upload(i, folder) => {
                let tx = self.tx.clone();
                let ctx = self.ctx.clone();
                if folder {
                    let fut = rfd::AsyncFileDialog::new().pick_folder();
                    self.rt.spawn(async move {
                        if let Some(h) = fut.await {
                            let _ = tx.send(Msg::PickedUpload(i, vec![h.path().to_path_buf()]));
                            ctx.request_repaint();
                        }
                    });
                } else {
                    let fut = rfd::AsyncFileDialog::new().pick_files();
                    self.rt.spawn(async move {
                        if let Some(hs) = fut.await {
                            let _ = tx.send(Msg::PickedUpload(i, hs.into_iter().map(|h| h.path().to_path_buf()).collect()));
                            ctx.request_repaint();
                        }
                    });
                }
            }
            Act::DownloadTo(i, names) => {
                let tx = self.tx.clone();
                let ctx = self.ctx.clone();
                let fut = rfd::AsyncFileDialog::new().pick_folder();
                self.rt.spawn(async move {
                    if let Some(h) = fut.await {
                        let _ = tx.send(Msg::PickedDownload(i, names, h.path().to_path_buf()));
                        ctx.request_repaint();
                    }
                });
            }
            Act::Preview(i, name) => {
                if let Some(s) = self.source(i, self.panes[i].full(&name)) {
                    self.preview = Some(crate::preview::View::open(s, name, &self.rt, &self.ctx));
                }
            }
            Act::Compare => {
                let roots = [self.panes[0].path.clone(), self.panes[1].path.clone()];
                if let (Some(a), Some(b)) = (self.source(0, roots[0].clone()), self.source(1, roots[1].clone())) {
                    let titles = [self.panes[0].title(), self.panes[1].title()];
                    self.compare = Some(crate::compare::View::open(roots, titles, [a, b], &self.rt, &self.ctx));
                }
            }
            Act::CopyPath(i, names) => {
                let s: Vec<String> = names.iter().map(|n| self.panes[i].full(n)).collect();
                self.ctx.copy_text(s.join("\n"));
                cx.toasts.push(("Path copied".into(), true));
            }
            Act::DragOut(i, names) => self.drag_out(i, names, cx),
            Act::Dialog(d) => self.dialog = Some(d),
        }
    }
}
