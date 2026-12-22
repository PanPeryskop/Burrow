use super::*;

pub fn local_name(name: &str) -> Option<String> {
    let f = name.trim().rsplit(['/', '\\']).next()?.trim();
    let bad = f.is_empty() || f == "." || f == ".." || f.contains(':') || f.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'));
    (!bad).then(|| f.to_string())
}

pub fn remote_path(cwd: Option<&str>, name: &str) -> String {
    let p = if name.starts_with('/') || name.starts_with('~') {
        name.to_string()
    } else {
        match cwd {
            Some(c) => format!("{}/{}", c.trim_end_matches('/'), name),
            None => name.to_string(),
        }
    };
    if p == "~" {
        ".".into()
    } else if let Some(rest) = p.strip_prefix("~/") {
        rest.to_string()
    } else {
        p
    }
}

impl App {
    pub fn connect(&mut self, host: &Host) {
        self.connect_with(host, None);
    }

    pub fn connect_with(&mut self, host: &Host, initial: Option<String>) {
        let tmux = self.vault.settings.persistent_terminals.then(crate::persist::new_name);
        self.open_terminal(host, initial, tmux);
    }

    pub fn open_terminal(&mut self, host: &Host, initial: Option<String>, tmux: Option<String>) {
        let s = self.shared.open_session(host.clone(), self.vault.clone(), false, initial, tmux);
        self.tabs.push(Tab::Term(Panes::new(s.id, TermView::focused())));
        self.active = self.tabs.len() - 1;
    }

    pub fn open_agent(&mut self, spec: crate::local::LocalSpec) {
        let s = self.shared.open_local(spec, None);
        self.tabs.push(Tab::Term(Panes::new(s.id, TermView::focused())));
        self.active = self.tabs.len() - 1;
        self.side_panel = true;
    }

    pub fn open_sftp(&mut self, host: Option<&Host>) {
        self.open_sftp_at(host, None, vec![]);
    }

    pub fn open_sftp_at(&mut self, host: Option<&Host>, path: Option<String>, uploads: Vec<std::path::PathBuf>) {
        let mut t = FilesTab::new(&self.shared.ctx, &self.shared.rt, self.next_files_id);
        self.next_files_id += 1;
        if let Some(h) = host {
            t.start_path = path;
            t.uploads = uploads;
            t.connect(1, h.clone(), &self.vault, &self.shared.events);
        }
        self.tabs.push(Tab::Files(Box::new(t)));
        self.active = self.tabs.len() - 1;
    }

    pub fn saved_host(&self, s: &crate::ssh::TermSession) -> Host {
        self.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone())
    }

    pub fn open_link(&mut self, s: &crate::ssh::TermSession, url: &str) {
        match term::local_url(url).filter(|_| s.local.is_none()) {
            Some((port, path)) => {
                let host = self.saved_host(s);
                self.forward_port(&host, port, &path);
            }
            None => self.shared.ctx.open_url(egui::OpenUrl::new_tab(url)),
        }
    }

    pub fn forward_port(&mut self, host: &Host, port: u16, path: &str) {
        let running = self.shared.forwards.lock().iter().find(|f| f.forward.host_id == host.id && f.forward.dest_port == port && f.running.load(std::sync::atomic::Ordering::Relaxed)).map(|f| f.forward.bind_port);
        if let Some(local) = running {
            self.shared.ctx.open_url(egui::OpenUrl::new_tab(format!("http://localhost:{local}{path}")));
            return;
        }
        if self.vault.host_by_id(&host.id).is_none() {
            self.toast("Save this server first to open its ports here", false);
            return;
        }
        let fwd = model::PortForward {
            name: format!("{} port {port}", host.display_name()),
            host_id: host.id.clone(),
            bind_port: crate::services_page::local_port_for(port),
            dest_host: "127.0.0.1".into(),
            dest_port: port,
            ..Default::default()
        };
        self.pages.services.pending = Some(crate::services_page::Pending { fwd, open: true, path: path.to_string(), since: Instant::now(), started: false });
    }

    pub fn open_files_here(&mut self, s: &crate::ssh::TermSession, uploads: Vec<std::path::PathBuf>) {
        let host = self.saved_host(s);
        let cwd = s.cwd();
        if !uploads.is_empty() {
            self.toast(format!("Uploading to {}", cwd.clone().unwrap_or_else(|| "your home folder".into())), true);
        }
        self.open_sftp_at(Some(&host), cwd, uploads);
    }

    pub fn download_from(&mut self, s: &crate::ssh::TermSession, name: &str) {
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
        self.download_into(s, name, &dir);
    }

    pub fn download_into(&mut self, s: &crate::ssh::TermSession, name: &str, dir: &std::path::Path) {
        let host = self.saved_host(s);
        let remote = remote_path(s.cwd().as_deref(), name);
        let Some(file) = local_name(name) else {
            self.toast(format!("{name} is not a file name Burrow can save"), false);
            return;
        };
        let mut local = dir.join(&file);
        let mut n = 1;
        while local.exists() {
            local = dir.join(format!("{n} {file}"));
            n += 1;
        }
        let (vault, events, ctx) = (self.vault.clone(), self.shared.events.clone(), self.shared.ctx.clone());
        let t = crate::files::Transfer::new(format!("{file} → {}", dir.display()));
        let (prog, state) = (t.prog.clone(), t.state.clone());
        self.downloads.push(t);
        self.shared.rt.spawn(async move {
            let work = async {
                let (conn, _) = crate::ssh::open_sftp(&host, &vault).await?;
                crate::transfer::download(&conn, &remote, &local, &prog).await
            };
            let stopped = async {
                while !prog.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            };
            let r = tokio::select! {
                r = work => r,
                _ = stopped => Err(anyhow::anyhow!("Cancelled")),
            };
            let (text, ok) = match &r {
                Ok(()) => (format!("Saved {}", local.display()), true),
                Err(e) => (format!("Could not download {file}: {e}"), false),
            };
            *state.lock() = Some(r.map_err(|e| e.to_string()));
            let _ = events.send(AppEvent::Toast(text, ok));
            ctx.request_repaint();
        });
    }

    pub fn diagnosis(&mut self, ui: &mut egui::Ui, s: &crate::ssh::TermSession, err: &str) -> Option<crate::diagnose::Act> {
        let host = self.saved_host(s);
        let quick = crate::diagnose::from_error(err, &host);
        let job = self.diag.entry(s.id).or_default().clone();
        if quick.is_none() && job.result().is_none() && !job.running() {
            job.start(&self.shared.rt, &self.shared.ctx, async move { Ok(crate::diagnose::probe(host).await) });
        }
        let tips = match quick {
            Some(t) => t,
            None => match job.result() {
                Some(Ok(t)) => t,
                _ => vec![],
            },
        };
        let mut act = None;
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("{}  What may be wrong", egui_phosphor::regular::STETHOSCOPE)).strong().color(pal::TEXT()));
            if job.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking the address, the port and SSH...").size(12.0).color(pal::MUTED()));
                });
            }
            for t in tips {
                ui.add_space(4.0);
                ui.label(RichText::new(&t.text).size(12.5).color(pal::TEXT()));
                if let Some((label, a)) = t.act {
                    if ui.button(label).clicked() {
                        act = Some(a);
                    }
                }
            }
        });
        act
    }
}
