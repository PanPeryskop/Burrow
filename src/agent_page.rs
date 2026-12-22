use crate::a11y::Named;
use crate::app::{App, Page};
use crate::local::{self, LocalSpec};
use crate::model::{self, AgentKind, Host};
use crate::ssh::{SessState, TermCmd, TermSession};
use crate::term::TermView;
use crate::ui::{self as kit, pal};
use egui::{RichText, Sense, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KINDS: [AgentKind; 4] = [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Antigravity, AgentKind::Custom];

#[derive(Default)]
pub struct AgentChatState {
    pub prompt: String,
    found: Option<Vec<(AgentKind, Option<PathBuf>)>>,
    antigravity_has: Option<bool>,
    scanning: crate::job::Job<(Vec<(AgentKind, Option<PathBuf>)>, bool)>,
    pick_folder: crate::job::Job<Option<PathBuf>>,
}

fn install_hint(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::ClaudeCode => "npm install -g @anthropic-ai/claude-code",
        AgentKind::Codex => "npm install -g @openai/codex",
        AgentKind::Antigravity => "install the Antigravity CLI (agy) from Google",
        AgentKind::Custom => "",
    }
}

fn program_name(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::ClaudeCode => Some("claude"),
        AgentKind::Codex => Some("codex"),
        AgentKind::Antigravity => Some("agy"),
        AgentKind::Custom => None,
    }
}

fn refresh(state: &mut AgentChatState, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
    if state.scanning.running() {
        return;
    }
    state.scanning.start(rt, ctx, async {
        tokio::task::spawn_blocking(|| {
            let found = KINDS.iter().map(|k| (*k, program_name(*k).and_then(local::find_program))).collect();
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let ag = crate::integrations::antigravity_has_burrow(&exe);
            Ok((found, ag))
        })
        .await?
    });
}

fn antigravity_connect(ui: &mut egui::Ui, state: &mut AgentChatState, kind: AgentKind, ready: bool) -> Option<(String, bool)> {
    if kind != AgentKind::Antigravity || !ready || state.antigravity_has != Some(false) {
        return None;
    }
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Antigravity doesn't have Burrow's tools yet.").size(12.0).color(pal::WARN()));
        if ui.button("Connect").clicked() {
            out = Some(match crate::integrations::Client::Antigravity.add(&exe) {
                Ok(()) => {
                    state.antigravity_has = Some(true);
                    ("Antigravity can now use Burrow's tools".to_string(), true)
                }
                Err(e) => (format!("Antigravity: {e}"), false),
            });
        }
    });
    out
}

fn installed(state: &AgentChatState, kind: AgentKind) -> Option<bool> {
    program_name(kind)?;
    Some(state.found.as_ref().and_then(|f| f.iter().find(|(k, _)| *k == kind)).is_some_and(|(_, p)| p.is_some()))
}

pub fn agent_page(app: &mut App, ui: &mut egui::Ui) {
    if let Some(Ok((found, ag))) = app.pages.agent_chat.scanning.take() {
        app.pages.agent_chat.found = Some(found);
        app.pages.agent_chat.antigravity_has = Some(ag);
    }
    if let Some(Ok(Some(p))) = app.pages.agent_chat.pick_folder.take() {
        app.vault.settings.agent_chat.folder = p.to_string_lossy().to_string();
        app.dirty = true;
    }
    if app.pages.agent_chat.found.is_none() {
        refresh(&mut app.pages.agent_chat, &app.shared.rt, ui.ctx());
    }
    let mut start = false;
    let mut note: Option<(String, bool)> = None;
    let mut show = None;
    let mut stop = None;
    crate::pages::head(app, ui, "Run Claude Code or Codex in a tab right here. It gets Burrow's tools, so it can work on your servers while you watch every step.", |_, _| {});
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::heading(ui, "Start an agent");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("\u{E036}  Look again").on_hover_text("Check which agents are installed").clicked() {
                        refresh(&mut app.pages.agent_chat, &app.shared.rt, ui.ctx());
                    }
                });
            });
            ui.add_space(6.0);
            let chat = &mut app.vault.settings.agent_chat;
            let mut changed = false;
            ui.horizontal(|ui| {
                let gaps = ui.spacing().item_spacing.x * (KINDS.len() - 1) as f32;
                let width = ((ui.available_width() - gaps) / KINDS.len() as f32).min(190.0);
                for kind in KINDS {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 58.0), Sense::click());
                    let selected = chat.kind == kind;
                    let resp = resp.choice(egui::accesskit::Role::RadioButton, kind.label(), selected);
                    ui.painter().rect_filled(rect, 8.0, if selected { pal::CARD_HOVER() } else if resp.hovered() { pal::CARD() } else { pal::PANEL2() });
                    if selected {
                        ui.painter().rect_stroke(rect, 8.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
                    }
                    let card_clip = rect.shrink2(Vec2::new(8.0, 4.0)).intersect(ui.clip_rect());
                    ui.painter().with_clip_rect(card_clip).text(rect.left_top() + Vec2::new(12.0, 10.0), egui::Align2::LEFT_TOP, kind.label(), egui::FontId::proportional(14.5), pal::TEXT());
                    let (status, color) = match installed(&app.pages.agent_chat, kind) {
                        Some(true) => ("\u{E182} Installed", pal::OK()),
                        Some(false) => ("Not installed", pal::MUTED()),
                        None => ("Any program you like", pal::MUTED()),
                    };
                    ui.painter().with_clip_rect(card_clip).text(rect.left_bottom() + Vec2::new(12.0, -10.0), egui::Align2::LEFT_BOTTOM, status, egui::FontId::proportional(12.0), color);
                    if resp.clicked() && !selected {
                        chat.kind = kind;
                        changed = true;
                    }
                }
            });
            ui.add_space(8.0);
            if installed(&app.pages.agent_chat, chat.kind) == Some(false) {
                ui.label(RichText::new(format!("Install it first, for example with:  {}", install_hint(chat.kind))).monospace().size(12.0).color(pal::WARN()));
                ui.add_space(4.0);
            }
            let ag_ready = installed(&app.pages.agent_chat, chat.kind) == Some(true);
            note = antigravity_connect(ui, &mut app.pages.agent_chat, chat.kind, ag_ready);
            let field_w = (ui.available_width() - 120.0).clamp(160.0, 420.0);
            let folder_w = (field_w - 110.0).max(120.0);
            egui::Grid::new("agent-start").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                if chat.kind == AgentKind::Custom {
                    ui.label("Command");
                    changed |= ui.add(kit::field(&mut chat.custom_command).hint_text("e.g. aider --model sonnet").desired_width(field_w)).changed();
                    ui.end_row();
                }
                ui.label("Folder");
                ui.horizontal(|ui| {
                    let home = dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    changed |= ui.add(kit::field(&mut chat.folder).hint_text(home).desired_width(folder_w)).changed();
                    if ui.button("\u{E24A}  Browse…").clicked() {
                        let fut = rfd::AsyncFileDialog::new().pick_folder();
                        app.pages.agent_chat.pick_folder.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
                    }
                    if !chat.recent_folders.is_empty() {
                        crate::ui::menu_button(ui, "\u{E136}", |ui| {
                            for f in chat.recent_folders.clone() {
                                if ui.button(&f).clicked() {
                                    chat.folder = f;
                                    changed = true;
                                    ui.close();
                                }
                            }
                        }).response.on_hover_text("Recent folders");
                    }
                });
                ui.end_row();
                ui.label("First message");
                ui.add(egui::TextEdit::multiline(&mut app.pages.agent_chat.prompt).hint_text("Optional, e.g. check disk space on all production servers").desired_rows(3).desired_width(field_w));
                ui.end_row();
            });
            if changed {
                app.dirty = true;
            }
            ui.add_space(8.0);
            let chat = &app.vault.settings.agent_chat;
            let ready = match chat.kind {
                AgentKind::Custom => !chat.custom_command.trim().is_empty(),
                k => installed(&app.pages.agent_chat, k) == Some(true),
            };
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(ready, kit::primary_button(&format!("{}  Start {}", egui_phosphor::regular::PLAY, chat.kind.label()))).clicked() {
                    start = true;
                }
                let asks = match app.vault.settings.agent.confirm {
                    model::ConfirmLevel::Off => "Agents act without asking you first",
                    model::ConfirmLevel::Risky => "Burrow asks you before risky agent actions",
                    model::ConfirmLevel::Changes => "Burrow asks you before every change",
                };
                let off = app.vault.settings.agent.confirm == model::ConfirmLevel::Off;
                let asks = if off { format!("{}  {asks}", egui_phosphor::regular::WARNING) } else { asks.to_string() };
                ui.label(RichText::new(asks).size(12.5).color(if off { pal::DANGER() } else { pal::MUTED() }));
                if ui.link(RichText::new("Change permissions").size(12.0)).clicked() {
                    app.page = Page::Agents;
                }
            });
            ui.label(RichText::new("Burrow's tools are added to this session automatically. Drop files on the agent's tab to paste their paths.").size(12.0).color(pal::MUTED()));
        });
        ui.add_space(10.0);
        let running: Vec<Arc<TermSession>> = app.shared.sessions.lock().iter().filter(|s| s.local.is_some()).cloned().collect();
        if !running.is_empty() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Agents in this window");
                for s in running {
                    let spec = s.local.clone().unwrap();
                    ui.horizontal(|ui| {
                        let (text, color) = match s.state() {
                            SessState::Connecting => ("starting".to_string(), pal::ACCENT()),
                            SessState::Connected => ("running".to_string(), pal::OK()),
                            SessState::Closed(w) => (w, pal::MUTED()),
                        };
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if s.state() == SessState::Connected && ui.button("Stop").clicked() {
                                stop = Some(s.clone());
                            }
                            if ui.button("Show").clicked() {
                                show = Some(s.id);
                            }
                            ui.label(RichText::new(text).size(12.0).color(color));
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.label(RichText::new(spec.title()).strong().color(pal::TEXT()));
                                ui.add(egui::Label::new(RichText::new(spec.cwd.display().to_string()).size(12.0).color(pal::MUTED())).truncate());
                            });
                        });
                    });
                }
            });
        }
    });
    if let Some((msg, ok)) = note {
        app.toast(msg, ok);
    }
    if let Some(s) = stop {
        let _ = s.tx.send(TermCmd::Close);
    }
    if let Some(id) = show {
        if let Some(i) = app.tabs.iter().position(|t| matches!(t, crate::app::Tab::Term(p) if p.has(id))) {
            app.active = i;
        }
    }
    if start {
        let chat = &mut app.vault.settings.agent_chat;
        let folder = match chat.folder.trim() {
            "" => dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            f => PathBuf::from(f),
        };
        let shown = folder.to_string_lossy().to_string();
        chat.recent_folders.retain(|f| *f != shown);
        chat.recent_folders.insert(0, shown);
        chat.recent_folders.truncate(8);
        let spec = LocalSpec { kind: chat.kind, cwd: folder, prompt: std::mem::take(&mut app.pages.agent_chat.prompt), custom: chat.custom_command.clone() };
        app.dirty = true;
        app.open_agent(spec);
    }
}

fn context_text(host: &Host, session_id: u64) -> String {
    format!(
        "# Working next to a Burrow terminal\n\n\
         You run inside Burrow, in a panel beside the user's SSH terminal.\n\n\
         - Server: {name} ({target}), Burrow host id `{id}`.\n\
         - The user's terminal is Burrow session `{sid}`. If it is gone (they reconnected), call `app_list_terminals` and use the open one on this host.\n\n\
         Use the Burrow MCP tools:\n\n\
         - `app_read_terminal` with `session_id: {sid}` (add `scrollback_lines: 200` for history) to see what the user sees. When they say \"this\", \"here\", \"that error\" or \"what just happened\", read their terminal first.\n\
         - `app_run_in_terminal` or `app_send_input` with `session_id: {sid}` to run something in their terminal, where they can watch it and where their current folder and shell state apply.\n\
         - `run_command` with `host: \"{id}\"` for quick checks that don't need to appear in their terminal.\n\
         - `read_file`, `write_file`, `list_directory`, `upload`, `download` with `host: \"{id}\"` for files.\n\n\
         Keep answers short; the panel is narrow. Ask before anything destructive or hard to undo.\n",
        name = host.display_name(),
        target = host.target(),
        id = host.id,
        sid = session_id,
    )
}

pub fn side_workspace(host: &Host, session_id: u64) -> std::io::Result<PathBuf> {
    let slug: String = host.display_name().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let short: String = host.id.chars().take(6).collect();
    let dir = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("BurrowAgents").join(format!("{}-{short}", slug.trim_matches('-')));
    std::fs::create_dir_all(&dir)?;
    let text = context_text(host, session_id);
    std::fs::write(dir.join("CLAUDE.md"), &text)?;
    std::fs::write(dir.join("AGENTS.md"), &text)?;
    std::fs::write(dir.join("GEMINI.md"), &text)?;
    Ok(dir)
}

fn start_side_agent(app: &mut App, s: &Arc<TermSession>) {
    let host = app.vault.host_by_id(&s.host.id).cloned().unwrap_or_else(|| s.host.clone());
    let dir = match side_workspace(&host, s.id) {
        Ok(d) => d,
        Err(e) => {
            app.toast(format!("Could not prepare the agent folder: {e}"), false);
            return;
        }
    };
    let chat = &app.vault.settings.agent_chat;
    let kind = if chat.kind == AgentKind::Custom && chat.custom_command.trim().is_empty() { AgentKind::ClaudeCode } else { chat.kind };
    let a = app.shared.open_local(LocalSpec { kind, cwd: dir, prompt: String::new(), custom: chat.custom_command.clone() }, None);
    app.side_agents.insert(s.id, a.id);
    app.side_views.insert(a.id, TermView::focused());
}

pub fn side_agent_tab(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    if let Some(Ok((found, ag))) = app.pages.agent_chat.scanning.take() {
        app.pages.agent_chat.found = Some(found);
        app.pages.agent_chat.antigravity_has = Some(ag);
    }
    if app.pages.agent_chat.found.is_none() {
        refresh(&mut app.pages.agent_chat, &app.shared.rt, ui.ctx());
    }
    let agent = app.side_agents.get(&s.id).and_then(|id| app.shared.session(*id));
    let host = app.vault.host_by_id(&s.host.id).map(|h| crate::model::agent_view(&app.vault, h));
    let Some(agent) = agent else {
        ui.label(RichText::new(format!("Agent for {}", s.host.display_name())).strong().size(15.0).color(pal::TEXT()));
        ui.label(RichText::new("Claude Code or Codex beside this terminal. It sees what your terminal shows and can run commands in it, so you can just say \"fix this error\".").size(12.0).color(pal::MUTED()));
        ui.add_space(8.0);
        match &host {
            None => {
                ui.label(RichText::new("Save this server first; agents only work on saved servers.").size(12.0).color(pal::WARN()));
            }
            Some(h) if !h.agent_access => {
                ui.label(RichText::new("Agents are blocked on this server. Allow them under Agents > Access.").size(12.0).color(pal::WARN()));
            }
            Some(h) if h.agent_read_only => {
                ui.label(RichText::new("This server is read only for agents: they can look, but not run commands.").size(12.0).color(pal::WARN()));
            }
            _ => {}
        }
        let chat = &mut app.vault.settings.agent_chat;
        let mut changed = false;
        ui.horizontal(|ui| {
            for kind in [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Antigravity] {
                changed |= ui.selectable_value(&mut chat.kind, kind, kind.label()).changed();
            }
        });
        if changed {
            app.dirty = true;
        }
        let kind = app.vault.settings.agent_chat.kind;
        let ready = installed(&app.pages.agent_chat, kind).unwrap_or(!app.vault.settings.agent_chat.custom_command.trim().is_empty());
        ui.add_space(6.0);
        if !ready {
            ui.label(RichText::new(format!("{} is not installed: {}", kind.label(), install_hint(kind))).monospace().size(11.5).color(pal::WARN()));
        }
        if let Some((msg, ok)) = antigravity_connect(ui, &mut app.pages.agent_chat, kind, ready) {
            app.toast(msg, ok);
        }
        if ui.add_enabled(ready, kit::primary_button(&format!("{}  Start {}", egui_phosphor::regular::PLAY, kind.label()))).clicked() {
            start_side_agent(app, s);
        }
        return;
    };
    let spec = agent.local.clone().unwrap_or(LocalSpec { kind: AgentKind::ClaudeCode, cwd: PathBuf::new(), prompt: String::new(), custom: String::new() });
    let state = agent.state();
    let mut restart = false;
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(spec.title()).strong().color(pal::TEXT()));
        let (text, color) = match &state {
            SessState::Connecting => ("starting", pal::ACCENT()),
            SessState::Connected => ("running", pal::OK()),
            SessState::Closed(_) => ("stopped", pal::MUTED()),
        };
        ui.label(RichText::new(text).size(11.5).color(color));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::small_button(ui, "×").on_hover_text("Close the agent").clicked() {
                close = true;
            }
            if matches!(state, SessState::Closed(_)) {
                if crate::ui::small_button(ui, "\u{E036}").on_hover_text("Start it again").clicked() {
                    restart = true;
                }
            } else if ui.button("Stop").clicked() {
                let _ = agent.tx.send(TermCmd::Close);
            }
        });
    });
    ui.add_space(4.0);
    if close || restart {
        app.shared.close_session(agent.id);
        app.side_agents.remove(&s.id);
        app.side_views.remove(&agent.id);
        if restart {
            start_side_agent(app, s);
        }
        return;
    }
    let theme = app.themes[app.vault.settings.term_theme.min(app.themes.len() - 1)].clone();
    let font = (app.vault.settings.font_size - 1.0).max(10.0);
    let opts = crate::term::TermOpts::from_settings(&app.vault.settings);
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let view = app.side_views.entry(agent.id).or_default();
    let out = crate::term::show(&mut child, &agent, view, &theme, font, opts);
    ui.allocate_rect(rect, Sense::hover());
    if let Some(t) = out.copied {
        ui.ctx().copy_text(t);
        app.toast("Copied", true);
    }
    if let Some(text) = out.paste_to_confirm {
        app.ask_paste(agent.id, text);
    }
    if !out.input.is_empty() {
        agent.send(out.input);
    }
}

pub fn agent_side(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    let Some(spec) = s.local.clone() else { return };
    ui.label(RichText::new(spec.title()).strong().size(15.0).color(pal::TEXT()));
    ui.label(RichText::new(spec.cwd.display().to_string()).size(12.0).color(pal::MUTED()));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if s.state() == SessState::Connected && ui.button("Stop").clicked() {
            let _ = s.tx.send(TermCmd::Close);
        }
        if ui.button("Permissions").clicked() {
            app.active = 0;
            app.page = Page::Agents;
        }
    });
    ui.add_space(8.0);
    ui.separator();
    ui.label(RichText::new("What it does on your servers").strong().color(pal::TEXT()));
    ui.label(RichText::new("Every Burrow tool the agent calls, newest first.").size(11.5).color(pal::MUTED()));
    ui.add_space(4.0);
    let stale = app.pages.agent_log_at.map(|t| t.elapsed() > Duration::from_millis(1200)).unwrap_or(true);
    if stale {
        app.pages.agent_log = model::read_agent_log(60);
        app.pages.agent_log_at = Some(Instant::now());
    }
    let since = &s.started;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let mut any = false;
        for e in app.pages.agent_log.iter().filter(|e| e.at >= *since) {
            any = true;
            ui.horizontal(|ui| {
                ui.label(RichText::new(if e.ok { "\u{E182}" } else { "\u{E4F6}" }).color(if e.ok { pal::OK() } else { pal::DANGER() }));
                ui.label(RichText::new(e.at.get(11..19).unwrap_or(&e.at)).size(11.0).color(pal::MUTED()));
                ui.label(RichText::new(&e.tool).monospace().size(11.5).color(pal::ACCENT()));
            });
            if e.summary != e.tool {
                ui.add(egui::Label::new(RichText::new(&e.summary).size(11.5).color(pal::TEXT())).wrap());
            }
            ui.add_space(3.0);
        }
        if !any {
            ui.label(RichText::new("Nothing yet. Ask it to do something on a server.").size(12.0).color(pal::MUTED()));
        }
    });
    ui.ctx().request_repaint_after(Duration::from_millis(1200));
}
