use super::*;

pub(super) fn mcp_refresh(state: &Arc<Mutex<McpUi>>, exe: &str, ctx: &egui::Context, action: Option<(Client, bool)>) {
    state.lock().busy = true;
    let (state, exe, ctx) = (state.clone(), exe.to_string(), ctx.clone());
    std::thread::spawn(move || {
        let message = action.map(|(c, add)| match if add { c.add(&exe) } else { c.remove() } {
            Ok(()) if add => (format!("{} connected. Restart it to load Burrow.", c.name()), true),
            Ok(()) => (format!("{} disconnected.", c.name()), true),
            Err(e) => (format!("{}: {e}", c.name()), false),
        });
        let statuses: Vec<(Client, Status)> = integrations::ALL.iter().map(|c| (*c, c.status(&exe))).collect();
        let mut s = state.lock();
        s.statuses = Some(statuses);
        s.busy = false;
        if message.is_some() {
            s.message = message;
        }
        ctx.request_repaint();
    });
}

pub(super) fn mcp_clients_ui(app: &mut App, ui: &mut egui::Ui, exe: &str) {
    let state = app.pages.mcp.clone();
    let (statuses, busy, message) = {
        let s = state.lock();
        (s.statuses.clone(), s.busy, s.message.clone())
    };
    if statuses.is_none() && !busy {
        mcp_refresh(&state, exe, ui.ctx(), None);
    }
    let mut action = None;
    match &statuses {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Looking for AI apps on this computer").color(pal::MUTED()));
            });
        }
        Some(list) => {
            for (client, status) in list {
                let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(Vec2::new(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                child.allocate_ui_with_layout(Vec2::new(150.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(RichText::new(client.name()).strong().color(pal::TEXT())));
                let (text, color) = match status {
                    Status::Missing => ("Not installed", pal::MUTED()),
                    Status::NotAdded => ("Not connected", pal::MUTED()),
                    Status::Added => ("\u{E182}  Connected", pal::OK()),
                    Status::Outdated => ("Uses another copy of Burrow", pal::WARN()),
                };
                child.label(RichText::new(text).size(13.0).color(color));
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(!busy, |ui| match status {
                        Status::Added => {
                            if ui.button("Disconnect").clicked() {
                                action = Some((*client, false));
                            }
                        }
                        Status::NotAdded => {
                            if ui.add(kit::primary_button("Connect")).clicked() {
                                action = Some((*client, true));
                            }
                        }
                        Status::Outdated => {
                            if ui.add(kit::primary_button("Update")).clicked() {
                                action = Some((*client, true));
                            }
                        }
                        Status::Missing => {}
                    });
                });
                ui.painter().hline(row.x_range(), row.bottom(), (1.0_f32, pal::LINE()));
            }
        }
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(!busy, egui::Button::new("\u{E036}  Check again")).clicked() {
            mcp_refresh(&state, exe, ui.ctx(), None);
        }
        if busy && statuses.is_some() {
            ui.spinner();
        }
        if let Some((m, ok)) = &message {
            ui.label(RichText::new(m).size(12.5).color(if *ok { pal::OK() } else { pal::DANGER() }));
        }
    });
    if let Some(a) = action {
        mcp_refresh(&state, exe, ui.ctx(), Some(a));
    }
}

pub(super) fn copy_box(ui: &mut egui::Ui, app_toast: &mut Vec<String>, text: &str) {
    egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(text.to_string());
                app_toast.push("Copied".into());
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(pal::TEXT())).wrap());
            });
        });
    });
}

#[derive(Clone, Copy, PartialEq)]
enum AgentMode {
    Look,
    Ask,
    Free,
}

impl AgentMode {
    fn about(self) -> (&'static str, &'static str, &'static str) {
        use egui_phosphor::regular as icon;
        match self {
            AgentMode::Look => (icon::EYE, "Only look", "List servers and read files. No commands and no changes."),
            AgentMode::Ask => (icon::HAND_PALM, "Ask me about changes", "Agents can work, and you allow or deny every change."),
            AgentMode::Free => (icon::LIGHTNING, "Work alone", "Asks only before risky commands, password files and on production."),
        }
    }

    fn set(self, a: &mut model::AgentSettings) {
        let work = self != AgentMode::Look;
        (a.allow_exec, a.allow_file_write, a.allow_vault_edit, a.allow_app_control, a.allow_deploy, a.allow_secrets) = (work, work, work, work, work, false);
        a.confirm = if self == AgentMode::Free { model::ConfirmLevel::Risky } else { model::ConfirmLevel::Changes };
        a.confirm_chosen = true;
        a.dry_run = false;
        a.on_production = model::ConfirmLevel::Changes;
        a.ask_secret_files = true;
    }

    fn of(a: &model::AgentSettings) -> Option<AgentMode> {
        [AgentMode::Look, AgentMode::Ask, AgentMode::Free].into_iter().find(|m| {
            let mut same = a.clone();
            m.set(&mut same);
            same.confirm_chosen = a.confirm_chosen;
            same == *a
        })
    }
}

fn production_label(l: model::ConfirmLevel) -> &'static str {
    match l {
        model::ConfirmLevel::Off => "Ask as on other servers",
        model::ConfirmLevel::Risky => "Ask before risky actions",
        model::ConfirmLevel::Changes => "Ask before any change",
    }
}

pub(super) const TIMED: [(&str, i64); 4] = [("Full access for 30 minutes", 30), ("Full access for 2 hours", 120), ("Full access for 8 hours", 480), ("Full access for 24 hours", 1440)];

pub(super) fn agent_servers(app: &mut App, ui: &mut egui::Ui) {
    let more = app.vault.settings.agent.per_server;
    let now = crate::clock::unix();
    let all = app.vault.settings.agent.confirm;
    let live = app.vault.settings.agent.on_production;
    let ask = |l: Option<model::ConfirmLevel>| match l {
        None => "Ask as set above",
        Some(model::ConfirmLevel::Off) => "Never ask",
        Some(model::ConfirmLevel::Risky) => "Ask before risky actions",
        Some(model::ConfirmLevel::Changes) => "Ask before any change",
    };
    let mut dirty = false;
    let avail = ui.available_width();
    let level_w = if more { (avail * 0.30).clamp(120.0, 210.0) } else { (avail * 0.35).clamp(120.0, 150.0) };
    let ask_w = (avail * 0.28).clamp(120.0, 190.0);
    egui::Grid::new("agent-hosts").num_columns(if more { 3 } else { 2 }).spacing([12.0, 6.0]).show(ui, |ui| {
        let levels = ["Blocked", "Read only", "Full access"];
        for h in app.vault.hosts.iter_mut() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(h.display_name()).color(pal::TEXT()));
                if h.production {
                    kit::prod_badge(ui);
                }
            });
            let left = (h.agent_full_until - now).max(0);
            let timed = more && h.agent_access && h.agent_read_only && left > 0;
            let current = if !h.agent_access { 0 } else if h.agent_read_only { 1 } else { 2 };
            let text = if timed { format!("Full access, {} left", crate::done::lasted(Duration::from_secs(left as u64))) } else { levels[current].to_string() };
            egui::ComboBox::from_id_salt(("agent-level", &h.id)).width(level_w).selected_text(text).show_ui(ui, |ui| {
                for (i, label) in levels.iter().enumerate() {
                    if ui.selectable_label(!timed && current == i, *label).clicked() {
                        h.agent_access = i > 0;
                        h.agent_read_only = i == 1;
                        h.agent_full_until = 0;
                        dirty = true;
                    }
                }
                for (label, mins) in TIMED.iter().filter(|_| more) {
                    if ui.selectable_label(false, *label).on_hover_text("Goes back to read only by itself").clicked() {
                        h.agent_access = true;
                        h.agent_read_only = true;
                        h.agent_full_until = now + mins * 60;
                        dirty = true;
                    }
                }
            });
            if more {
                let choice = egui::ComboBox::from_id_salt(("agent-ask", &h.id)).width(ask_w).selected_text(ask(h.agent_confirm)).show_ui(ui, |ui| {
                    for l in [None, Some(model::ConfirmLevel::Off), Some(model::ConfirmLevel::Risky), Some(model::ConfirmLevel::Changes)] {
                        dirty |= ui.selectable_value(&mut h.agent_confirm, l, ask(l)).changed();
                    }
                });
                if h.production && live != model::ConfirmLevel::Off {
                    choice.response.on_hover_text(format!("On production servers: {}", production_label(live)));
                } else if h.agent_confirm.is_none() {
                    choice.response.on_hover_text(all.label());
                }
            }
            ui.end_row();
        }
    });
    app.dirty |= dirty;
}

pub(super) fn agents_page(app: &mut App, ui: &mut egui::Ui) {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "burrow.exe".into());
    let mut toasts = vec![];
    head(app, ui, "What AI assistants (Claude, Cursor, any MCP client) may do through Burrow.", |_, _| {});
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Connect your assistant");
            ui.label(RichText::new("One click adds Burrow to the app's MCP settings. Your other settings are kept, and a .bak copy is saved first.").size(12.5).color(pal::MUTED()));
            ui.add_space(6.0);
            mcp_clients_ui(app, ui, &exe);
            ui.add_space(6.0);
            let r = egui::CollapsingHeader::new(RichText::new("Other apps: manual setup").color(pal::MUTED())).id_salt("mcp-manual").show(ui, |ui| {
                ui.label(RichText::new("Command line (Claude Code)").size(12.5).color(pal::MUTED()));
                copy_box(ui, &mut toasts, &format!("claude mcp add burrow -s user -- \"{exe}\" --mcp"));
                ui.add_space(6.0);
                ui.label(RichText::new("MCP settings JSON (most apps)").size(12.5).color(pal::MUTED()));
                let json = serde_json::json!({"mcpServers": {"burrow": {"command": exe, "args": ["--mcp"]}}});
                copy_box(ui, &mut toasts, &serde_json::to_string_pretty(&json).unwrap_or_default());
            });
            kit::reveal(ui, &r);
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Permissions");
            let a = &mut app.vault.settings.agent;
            let mut changed = false;
            changed |= ui.checkbox(&mut a.enabled, "Allow AI agents at all").changed();
            ui.add_enabled_ui(a.enabled, |ui| {
                let now = AgentMode::of(a);
                let w = ((ui.available_width() - 20.0) / 3.0 - 1.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for m in [AgentMode::Look, AgentMode::Ask, AgentMode::Free] {
                        let (icon, title, text) = m.about();
                        if kit::tile(ui, Vec2::new(w, 88.0), icon, title, text, now == Some(m)).clicked() {
                            m.set(a);
                            changed = true;
                        }
                    }
                });
                if now.is_none() {
                    ui.label(RichText::new("You use your own mix of permissions. See below.").size(12.0).color(pal::MUTED()));
                }
                ui.add_space(6.0);
                if a.confirm == model::ConfirmLevel::Off {
                    let text = "Agents can delete files, stop services and change servers without asking you. One misread instruction, or a trap hidden in a file they read, is enough.";
                    egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.14)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{}  {text}", egui_phosphor::regular::WARNING)).size(12.5).color(pal::DANGER())).wrap());
                    });
                    let asks = a.still_asks();
                    let (last, others) = asks.split_last().unwrap_or((&"", &[]));
                    let list = if others.is_empty() { last.to_string() } else { format!("{} and {last}", others.join(", ")) };
                    ui.label(RichText::new(format!("Burrow still asks {list}.")).size(12.0).color(pal::MUTED()));
                } else {
                    ui.label(RichText::new("Burrow shows the action and waits up to 3 minutes for Allow or Deny. With the window closed the answer is no.").size(12.0).color(pal::MUTED()));
                }
                if a.confirm == model::ConfirmLevel::Risky {
                    ui.label(RichText::new("Burrow knows risky commands from a list. It is a help, not a wall: a script or an unusual command can do harm without being on it. Pick \"any change\" to see everything.").size(12.0).color(pal::MUTED()));
                }
                let r = egui::CollapsingHeader::new(RichText::new("Choose each permission").color(pal::TEXT())).id_salt("agent-permissions").show(ui, |ui| {
                    ui.label(RichText::new("Ask me first").strong().color(pal::TEXT()));
                    for level in [model::ConfirmLevel::Changes, model::ConfirmLevel::Risky, model::ConfirmLevel::Off] {
                        if ui.radio_value(&mut a.confirm, level, level.label()).changed() {
                            a.confirm_chosen = true;
                            changed = true;
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("On production servers");
                        egui::ComboBox::from_id_salt("agent-production").width(210.0).selected_text(production_label(a.on_production)).show_ui(ui, |ui| {
                            for level in [model::ConfirmLevel::Changes, model::ConfirmLevel::Risky, model::ConfirmLevel::Off] {
                                changed |= ui.selectable_value(&mut a.on_production, level, production_label(level)).changed();
                            }
                        });
                    });
                    ui.add_enabled_ui(!a.allow_secrets, |ui| {
                        changed |= ui.checkbox(&mut a.ask_secret_files, "Ask before using files with passwords on servers, such as .env").on_hover_text("When this is off, agents read such files without asking, so what is in them reaches your AI provider. Passwords saved in Burrow stay hidden.").changed();
                    });
                    changed |= ui.checkbox(&mut a.dry_run, "Only let them plan: changes wait on the Changes page until I run them").on_hover_text("Agents can still look around: list servers, read files and run simple commands such as ls or docker ps.").changed();
                    ui.add_space(8.0);
                    ui.label(RichText::new("Agents may").strong().color(pal::TEXT()));
                    changed |= ui.checkbox(&mut a.allow_exec, "Run commands on servers").changed();
                    changed |= ui.checkbox(&mut a.allow_file_write, "Change files (upload, write, delete, rename, zip)").changed();
                    changed |= ui.checkbox(&mut a.allow_vault_edit, "Add or change servers, snippets, keys and tunnels").changed();
                    changed |= ui.checkbox(&mut a.allow_app_control, "Open and type into terminals in this window").changed();
                    changed |= ui.checkbox(&mut a.allow_deploy, "Deploy and manage apps on servers").changed();
                    changed |= ui.checkbox(&mut a.allow_secrets, "See and set passwords and private keys (not recommended)").changed();
                    ui.add_space(8.0);
                    ui.label(RichText::new("Your AI app may also ask by itself, before Burrow does. You turn that off in the app. In Claude Code, allow mcp__burrow under /permissions.").size(12.0).color(pal::MUTED()));
                });
                kit::reveal(ui, &r);
            });
            if changed {
                app.dirty = true;
            }
        });
        ui.add_space(10.0);
        agent_folders_card(app, ui);
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Servers");
            ui.label(RichText::new("New servers start closed to agents: turn on the ones they may use. Read only lets agents list and read files and terminals, but not change anything or run commands.").size(12.0).color(pal::MUTED()));
            let more = &mut app.vault.settings.agent.per_server;
            app.dirty |= ui.checkbox(more, "More control per server: full access for a limited time, and when to ask").changed();
            ui.add_space(4.0);
            agent_servers(app, ui);
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::heading(ui, "Agent activity");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!app.pages.agent_log.is_empty(), egui::Button::new("Clear")).clicked() {
                        app.confirm = Some(crate::confirm::Ask::new("Clear the agent activity log?", "You can no longer check what agents did. Undo on the Changes page keeps working.", "Clear", crate::confirm::Act::ClearAgentLog));
                    }
                });
            });
            ui.label(RichText::new("Kept on this computer as plain text. Passwords and tokens are hidden before anything is written.").size(12.0).color(pal::MUTED()));
            if let Some(Ok(entries)) = app.pages.agent_log_job.take() {
                app.pages.agent_log = entries;
            }
            let stale = app.pages.agent_log_at.map(|t| t.elapsed() > Duration::from_secs(2)).unwrap_or(true);
            if stale && !app.pages.agent_log_job.running() {
                app.pages.agent_log_at = Some(Instant::now());
                app.pages.agent_log_job.start(&app.shared.rt, ui.ctx(), async {
                    Ok(tokio::task::spawn_blocking(|| model::read_agent_log(200)).await?)
                });
            }
            if app.pages.agent_log.is_empty() {
                ui.label(RichText::new("No agent activity yet.").color(pal::MUTED()));
            }
            egui::ScrollArea::vertical().id_salt("agent-log").max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                for e in &app.pages.agent_log {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if e.ok { "\u{E182}" } else { "\u{E4F6}" }).color(if e.ok { pal::OK() } else { pal::DANGER() }));
                        ui.label(RichText::new(&e.at).size(11.5).color(pal::MUTED()));
                        ui.label(RichText::new(&e.tool).monospace().size(12.0).color(pal::ACCENT()));
                        ui.add(egui::Label::new(RichText::new(&e.summary).size(12.0).color(pal::TEXT())).truncate());
                    });
                }
            });
            ui.ctx().request_repaint_after(Duration::from_secs(2));
        });
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let tools = crate::mcp::tool_list();
            let r = egui::CollapsingHeader::new(RichText::new(format!("All {} tools agents can call", tools.len())).color(pal::TEXT())).id_salt("mcp-tools").show(ui, |ui| {
                ui.label(RichText::new("Tools named app_... need this window open: with them agents open terminal tabs you can watch, type into them and start tunnels.").size(12.0).color(pal::MUTED()));
                egui::Grid::new("tools").num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
                    for (name, desc) in tools {
                        ui.label(RichText::new(*name).monospace().size(12.0).color(pal::ACCENT()));
                        ui.label(RichText::new(desc.split(". ").next().unwrap_or("")).size(12.0).color(pal::TEXT()));
                        ui.end_row();
                    }
                });
            });
            kit::reveal(ui, &r);
        });
    });
    for t in toasts {
        app.toast(t, true);
    }
}

pub(super) fn agent_folders_card(app: &mut App, ui: &mut egui::Ui) {
    let mut remove = None;
    let mut block = None;
    let mut allow = None;
    let mut add = false;
    let own = app.vault.settings.agent.folders.clone();
    let other: Vec<String> = model::agent_folders(&app.vault).iter().map(|p| p.to_string_lossy().to_string()).filter(|p| !own.contains(p)).collect();
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            kit::heading(ui, "Folders on this computer");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = ui.button(format!("{}  Add folder", egui_phosphor::regular::FOLDER_PLUS)).clicked();
            });
        });
        ui.label(RichText::new("Agents can upload from and download to these folders without asking. Burrow adds the grey ones by itself: downloads, temporary files, your apps and agent chats. Remove those you don't want. For any other place Burrow asks you first. Places with keys, passwords and startup programs are always off limits.").size(12.0).color(pal::MUTED()));
        ui.add_space(4.0);
        for f in &own {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::small_button(ui, "Remove").clicked() {
                        remove = Some(f.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(f).monospace().size(12.5).color(pal::TEXT())).truncate());
                    });
                });
            });
        }
        for f in &other {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::small_button(ui, "Remove").on_hover_text("Burrow then asks before an agent uses this folder").clicked() {
                        block = Some(f.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(f).monospace().size(12.5).color(pal::MUTED())).truncate());
                    });
                });
            });
        }
        for f in &app.vault.settings.agent.blocked_folders {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::small_button(ui, "Allow again").clicked() {
                        allow = Some(f.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("Burrow asks: {f}")).size(12.5).color(pal::MUTED())).truncate());
                    });
                });
            });
        }
        if own.is_empty() && other.is_empty() {
            ui.label(RichText::new("None yet, so Burrow asks every time.").color(pal::MUTED()));
        }
    });
    if let Some(Ok(Some(p))) = app.pages.pick_agent_folder.take() {
        let p = p.to_string_lossy().to_string();
        if !app.vault.settings.agent.folders.contains(&p) {
            app.vault.settings.agent.folders.push(p);
            app.save();
        }
    }
    if add {
        let fut = rfd::AsyncFileDialog::new().pick_folder();
        app.pages.pick_agent_folder.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
    }
    if let Some(f) = block {
        app.vault.settings.agent.blocked_folders.push(f);
        app.save();
    }
    if let Some(f) = allow {
        app.vault.settings.agent.blocked_folders.retain(|x| *x != f);
        app.save();
    }
    if let Some(f) = remove {
        app.vault.settings.agent.folders.retain(|x| *x != f);
        app.save();
    }
}
