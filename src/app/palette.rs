use super::*;

const MOST_SERVERS: usize = 60;

fn rank(title: &str, q: &str) -> u8 {
    let title = title.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    match title.find(q) {
        Some(0) if title.len() == q.len() => 0,
        Some(0) => 1,
        Some(_) if title.contains(&format!(" {q}")) => 2,
        Some(_) => 3,
        None => 4,
    }
}

impl App {
    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some((mut q, mut sel)) = self.palette.take() else { return };
        enum Item {
            Connect(Host),
            Sftp(Host),
            Snippet(String),
            Saved(model::Snippet),
            Action(&'static str, Page),
            Quick(Host),
            Tool(Host, u8),
            Tunnel(model::PortForward, bool),
            Deploy(model::AppDef),
            Workspace(String),
            Lock,
            Recordings,
        }
        let mut items: Vec<(String, String, Item)> = vec![];
        if let Some(h) = Host::parse_quick(&q) {
            if q.contains('@') || q.contains('.') {
                items.push((format!("\u{E2DE} Connect to {}", h.target()), "quick connect".into(), Item::Quick(h)));
            }
        }
        let mut hosts: Vec<&Host> = self.vault.hosts.iter().filter(|h| h.matches(&q)).collect();
        hosts.sort_by(|a, b| b.last_connected.cmp(&a.last_connected));
        for h in hosts.into_iter().take(MOST_SERVERS) {
            items.push((format!("\u{E3D0} {}", h.display_name()), h.target(), Item::Connect(h.clone())));
            if !q.trim().is_empty() {
                items.push((format!("\u{E24A} Files on {}", h.display_name()), "SFTP".into(), Item::Sftp(h.clone())));
            }
        }
        let ql = q.trim().to_lowercase();
        for w in self.vault.settings.workspaces.iter().filter(|w| !ql.is_empty() && (w.name.to_lowercase().contains(&ql) || "workspace".contains(&ql))) {
            items.push((format!("{}  Open workspace {}", egui_phosphor::regular::SQUARES_FOUR, w.name), crate::workspace::list(self, &w.tabs, 3), Item::Workspace(w.id.clone())));
        }
        if ql.len() >= 3 && "terminal recordings".contains(&ql) {
            items.push((format!("{}  Terminal recordings", egui_phosphor::regular::RECORD), "play back".into(), Item::Recordings));
        }
        if ql.len() >= 2 && "lock burrow".contains(&ql) {
            items.push((format!("{}  Lock Burrow", egui_phosphor::regular::LOCK), crate::keys::shown(&self.vault.settings, crate::keys::Action::Lock), Item::Lock));
        }
        if ql.len() >= 2 {
            use egui_phosphor::regular as ic;
            for h in &self.vault.hosts {
                if items.len() > 6 * MOST_SERVERS {
                    break;
                }
                let host_hit = h.matches(&q);
                let tools = [
                    (ic::HARD_DRIVES, "Disk usage on", "what fills the disk", 1u8, "disk usage space clean"),
                    (ic::CALENDAR_DOTS, "Scheduled tasks on", "cron", 2, "scheduled tasks cron jobs"),
                    (ic::DATABASE, "Databases on", "psql, mysql, tunnel", 3, "databases psql mysql postgres"),
                    (ic::POWER, "Wake up", "Wake-on-LAN", 4, "wake up wake-on-lan wol"),
                ];
                for (icon, label, sub, n, words) in tools {
                    if n == 4 && crate::wol::parse_mac(&h.mac).is_none() {
                        continue;
                    }
                    if host_hit || words.contains(&ql) || ql.split_whitespace().all(|w| words.contains(w) || label.to_lowercase().contains(w) || h.display_name().to_lowercase().contains(w)) {
                        items.push((format!("{icon}  {label} {}", h.display_name()), sub.into(), Item::Tool(h.clone(), n)));
                    }
                }
            }
        }
        if !ql.is_empty() {
            for f in &self.vault.forwards {
                if f.name.to_lowercase().contains(&ql) || "tunnel".contains(&ql) || ql.contains("tunnel") {
                    let on = self.shared.forward_running(&f.id);
                    let title = format!("{}  {} tunnel {}", egui_phosphor::regular::PLUGS_CONNECTED, if on { "Stop" } else { "Start" }, f.name);
                    items.push((title, format!("localhost:{}", f.bind_port), Item::Tunnel(f.clone(), !on)));
                }
            }
            for a in &self.vault.apps {
                if a.name.to_lowercase().contains(&ql) || ql.contains("deploy") {
                    items.push((format!("{}  Deploy {}", egui_phosphor::regular::ROCKET_LAUNCH, a.name), "app".into(), Item::Deploy(a.clone())));
                }
            }
        }
        for s in self.vault.snippets.iter().filter(|s| !ql.is_empty() && s.name.to_lowercase().contains(&q.to_lowercase())) {
            items.push((format!("\u{E860}  {}", s.name), "paste snippet into terminal".into(), Item::Saved(s.clone())));
        }
        if let Some(s) = self.active_session().filter(|s| s.local.is_none() && q.trim().len() >= 2) {
            for e in self.commands.find(Some(&s.host.id), q.trim()).into_iter().take(8) {
                items.push((format!("{}  {}", egui_phosphor::regular::CLOCK_COUNTER_CLOCKWISE, e.command), "from history".into(), Item::Snippet(e.command.clone())));
            }
        }
        for (name, page) in [
            ("New server", Page::Hosts),
            ("Keys", Page::Keychain),
            ("Tunnels (port forwarding)", Page::Forwarding),
            ("Snippets", Page::Snippets),
            ("Scenarios", Page::Scenarios),
            ("Known servers", Page::KnownHosts),
            ("Connection history", Page::Connections),
            ("Apps", Page::Apps),
            ("Monitoring", Page::Monitor),
            ("Services (pm2, Docker, systemd)", Page::Services),
            ("Server state (what changed)", Page::Inventory),
            ("Dates (certificates, domains, keys)", Page::Dates),
            ("Live logs of many servers", Page::LiveLogs),
            ("Backups (databases and folders)", Page::Backups),
            ("Security check and updates", Page::Security),
            ("Agent access (MCP)", Page::Agents),
            ("Agent changes (undo)", Page::Changes),
            ("Agent chat (Claude Code, Codex)", Page::AgentChat),
            ("Settings", Page::Settings),
            ("Move to another computer (export, import)", Page::Settings),
        ] {
            if q.is_empty() || name.to_lowercase().contains(&q.to_lowercase()) {
                items.push((format!("\u{E272} {name}"), "open".into(), Item::Action(name, page)));
            }
        }
        if !ql.is_empty() {
            items.sort_by_key(|i| if matches!(i.2, Item::Quick(_)) { 0 } else { rank(&i.0, &ql) });
        }
        let mut chosen: Option<usize> = None;
        let mut close = false;
        let focus_id = egui::Id::unique("palette-focused");
        let need_focus = !ctx.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        crate::changes_page::mark_modal(ctx);
        close |= crate::a11y::backdrop(ctx, "palette", 110);
        egui::Window::new("palette")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .fixed_size([560.0_f32.min((ctx.content_rect().width() - 40.0).max(240.0)), 420.0_f32.min((ctx.content_rect().height() - 120.0).max(180.0))])
            .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0_f32.min(ctx.content_rect().height() * 0.12)])
            .show(ctx, |ui| {
                let r = ui
                    .horizontal(|ui| {
                        ui.label(RichText::new("\u{E30C}").size(17.0).color(pal::MUTED()));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut q)
                                .hint_text("Search servers, snippets, pages, or type user@address to connect")
                                .frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER)
                                .desired_width((ui.available_width() - 36.0).max(80.0))
                                .font(egui::FontId::proportional(16.0)),
                        );
                        if kit::ghost(ui, egui::Button::new(RichText::new("\u{E4F6}").size(15.0).color(pal::MUTED())).frame(false))
                            .on_hover_text("Close (Esc)")
                            .clicked()
                        {
                            close = true;
                        }
                        r
                    })
                    .inner;
                if need_focus {
                    r.request_focus();
                    ctx.data_mut(|d| d.insert_temp(focus_id, true));
                }
                ui.input(|i| {
                    if i.key_pressed(egui::Key::ArrowDown) {
                        sel += 1;
                    }
                    if i.key_pressed(egui::Key::ArrowUp) {
                        sel = sel.saturating_sub(1);
                    }
                    if i.key_pressed(egui::Key::Enter) {
                        chosen = Some(sel);
                    }
                    if i.key_pressed(egui::Key::Escape) {
                        close = true;
                    }
                });
                sel = sel.min(items.len().saturating_sub(1));
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (k, (title, sub, item)) in items.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                        if k != sel && !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let resp = resp.choice(egui::accesskit::Role::ListBoxOption, &format!("{title}, {sub}"), k == sel);
                        if k == sel || resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, pal::SELECTED());
                        }
                        let sub_font = egui::FontId::proportional(12.0);
                        let sub_w = ui.painter().layout_no_wrap(sub.clone(), sub_font.clone(), pal::MUTED()).size().x.min(rect.width() * 0.4);
                        let title_max_x = (rect.right() - sub_w - 22.0).max(rect.left() + 60.0);
                        let title_clip = Rect::from_min_max(rect.min, Pos2::new(title_max_x, rect.max.y)).intersect(ui.clip_rect());
                        let sub_clip = Rect::from_min_max(Pos2::new(title_max_x + 4.0, rect.min.y), rect.max).intersect(ui.clip_rect());
                        let name = ui.painter().with_clip_rect(title_clip).text(rect.left_center() + Vec2::new(10.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(14.0), pal::TEXT());
                        if matches!(item, Item::Connect(h) | Item::Sftp(h) if h.production) {
                            ui.painter().with_clip_rect(title_clip).text(name.right_center() + Vec2::new(8.0, 0.0), egui::Align2::LEFT_CENTER, "PROD", egui::FontId::proportional(10.0), pal::DANGER());
                        }
                        ui.painter().with_clip_rect(sub_clip).text(rect.right_center() - Vec2::new(10.0, 0.0), egui::Align2::RIGHT_CENTER, sub, sub_font, pal::MUTED());
                        if resp.clicked() {
                            chosen = Some(k);
                        }
                        if k == sel && ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
                            resp.scroll_to_me(None);
                        }
                    }
                    if items.is_empty() {
                        ui.label(RichText::new("Nothing found").color(pal::MUTED()));
                    }
                });
            });
        if close || chosen.is_some() {
            ctx.data_mut(|d| d.remove::<bool>(focus_id));
        }
        if let Some(k) = chosen {
            if let Some((_, _, item)) = items.into_iter().nth(k) {
                match item {
                    Item::Connect(h) => self.connect(&h),
                    Item::Quick(h) => self.connect(&h),
                    Item::Sftp(h) => self.open_sftp(Some(&h)),
                    Item::Snippet(cmd) => self.send_to_terminal(&cmd, false),
                    Item::Saved(sn) => self.use_snippet(&sn, SnipThen::Paste),
                    Item::Tool(h, 1) => crate::disk::open(self, &h),
                    Item::Tool(h, 2) => crate::cron::open(self, &h),
                    Item::Tool(h, 3) => crate::dbopen::open(self, &h),
                    Item::Tool(h, _) => crate::wol::wake_ui(self, &h),
                    Item::Tunnel(f, true) => match self.shared.start_forward(f.clone(), self.vault.clone(), false) {
                        Ok(()) => self.toast(format!("{} is on localhost:{}", f.name, f.bind_port), true),
                        Err(e) => self.toast(e.to_string(), false),
                    },
                    Item::Tunnel(f, false) => {
                        self.shared.stop_forward(&f.id);
                        self.toast(format!("Stopped {}", f.name), true);
                    }
                    Item::Workspace(id) => crate::workspace::open(self, &id),
                    Item::Lock => self.lock(),
                    Item::Recordings => crate::record::open(self),
                    Item::Deploy(a) => {
                        let rt = self.shared.rt.clone();
                        crate::apps_page::start_deploy(self, &a, &rt);
                        self.active = 0;
                        self.page = Page::Apps;
                    }
                    Item::Action(name, page) => {
                        self.active = 0;
                        self.page = page;
                        if name.starts_with("Move to") {
                            self.pages.settings_tab = crate::pages::SettingsTab::Sharing;
                            self.pages.share_by = Some(3);
                        }
                        if name == "New server" {
                            self.new_host();
                        }
                    }
                }
            }
            return;
        }
        if !close {
            self.palette = Some((q, sel));
        }
    }
}
