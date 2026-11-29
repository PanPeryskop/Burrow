use crate::app::{App, Page};
use crate::local::{self, LocalSpec};
use crate::model::{self, AgentKind};
use crate::ssh::{SessState, TermCmd, TermSession};
use crate::ui::{self as kit, pal};
use egui::{RichText, Sense, Vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KINDS: [AgentKind; 3] = [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Custom];

#[derive(Default)]
pub struct AgentChatState {
    pub prompt: String,
    found: Option<Vec<(AgentKind, Option<PathBuf>)>>,
}

fn install_hint(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::ClaudeCode => "npm install -g @anthropic-ai/claude-code",
        AgentKind::Codex => "npm install -g @openai/codex",
        AgentKind::Custom => "",
    }
}

fn program_name(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::ClaudeCode => Some("claude"),
        AgentKind::Codex => Some("codex"),
        AgentKind::Custom => None,
    }
}

fn refresh(state: &mut AgentChatState) {
    state.found = Some(KINDS.iter().map(|k| (*k, program_name(*k).and_then(local::find_program))).collect());
}

fn installed(state: &AgentChatState, kind: AgentKind) -> Option<bool> {
    program_name(kind)?;
    Some(state.found.as_ref().and_then(|f| f.iter().find(|(k, _)| *k == kind)).is_some_and(|(_, p)| p.is_some()))
}

pub fn agent_page(app: &mut App, ui: &mut egui::Ui) {
    if app.pages.agent_chat.found.is_none() {
        refresh(&mut app.pages.agent_chat);
    }
    let mut start = false;
    let mut show = None;
    let mut stop = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.label(RichText::new("Agent chat").strong().size(20.0).color(pal::TEXT));
        ui.label(RichText::new("Run Claude Code or Codex in a tab right here. It gets Burrow's tools, so it can work on your servers while you watch every step.").color(pal::MUTED));
        ui.add_space(10.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                kit::heading(ui, "Start an agent");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("\u{E036}  Look again").on_hover_text("Check which agents are installed").clicked() {
                        refresh(&mut app.pages.agent_chat);
                    }
                });
            });
            ui.add_space(6.0);
            let chat = &mut app.vault.settings.agent_chat;
            let mut changed = false;
            ui.horizontal(|ui| {
                for kind in KINDS {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(190.0, 58.0), Sense::click());
                    let selected = chat.kind == kind;
                    ui.painter().rect_filled(rect, 8.0, if selected { pal::CARD_HOVER } else if resp.hovered() { pal::CARD } else { pal::PANEL2 });
                    if selected {
                        ui.painter().rect_stroke(rect, 8.0, (1.5, pal::ACCENT), egui::StrokeKind::Inside);
                    }
                    ui.painter().text(rect.left_top() + Vec2::new(12.0, 10.0), egui::Align2::LEFT_TOP, kind.label(), egui::FontId::proportional(14.5), pal::TEXT);
                    let (status, color) = match installed(&app.pages.agent_chat, kind) {
                        Some(true) => ("\u{E182} Installed", pal::OK),
                        Some(false) => ("Not installed", pal::MUTED),
                        None => ("Any program you like", pal::MUTED),
                    };
                    ui.painter().text(rect.left_bottom() + Vec2::new(12.0, -10.0), egui::Align2::LEFT_BOTTOM, status, egui::FontId::proportional(12.0), color);
                    if resp.clicked() && !selected {
                        chat.kind = kind;
                        changed = true;
                    }
                }
            });
            ui.add_space(8.0);
            if installed(&app.pages.agent_chat, chat.kind) == Some(false) {
                ui.label(RichText::new(format!("Install it first, for example with:  {}", install_hint(chat.kind))).monospace().size(12.0).color(pal::WARN));
                ui.add_space(4.0);
            }
            egui::Grid::new("agent-start").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                if chat.kind == AgentKind::Custom {
                    ui.label("Command");
                    changed |= ui.add(egui::TextEdit::singleline(&mut chat.custom_command).hint_text("e.g. aider --model sonnet").desired_width(420.0)).changed();
                    ui.end_row();
                }
                ui.label("Folder");
                ui.horizontal(|ui| {
                    let home = dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    changed |= ui.add(egui::TextEdit::singleline(&mut chat.folder).hint_text(home).desired_width(330.0)).changed();
                    if ui.button("\u{E24A}  Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            chat.folder = p.to_string_lossy().to_string();
                            changed = true;
                        }
                    }
                    if !chat.recent_folders.is_empty() {
                        ui.menu_button("\u{E136}", |ui| {
                            for f in chat.recent_folders.clone() {
                                if ui.button(&f).clicked() {
                                    chat.folder = f;
                                    changed = true;
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                });
                ui.end_row();
                ui.label("First message");
                ui.add(egui::TextEdit::multiline(&mut app.pages.agent_chat.prompt).hint_text("Optional, e.g. check disk space on all production servers").desired_rows(3).desired_width(420.0));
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
            ui.horizontal(|ui| {
                if ui.add_enabled(ready, kit::primary_button(&format!("{}  Start {}", egui_phosphor::regular::PLAY, chat.kind.label()))).clicked() {
                    start = true;
                }
                let asks = match app.vault.settings.agent.confirm {
                    model::ConfirmLevel::Off => "Agents act without asking you first",
                    model::ConfirmLevel::Risky => "Burrow asks you before risky agent actions",
                    model::ConfirmLevel::Changes => "Burrow asks you before every change",
                };
                ui.label(RichText::new(asks).size(12.0).color(pal::MUTED));
                if ui.link(RichText::new("Change permissions").size(12.0)).clicked() {
                    app.page = Page::Agents;
                }
            });
            ui.label(RichText::new("Burrow's tools are added to this session automatically. Drop files on the agent's tab to paste their paths.").size(12.0).color(pal::MUTED));
        });
        ui.add_space(10.0);
        let running: Vec<Arc<TermSession>> = app.shared.sessions.lock().unwrap().iter().filter(|s| s.local.is_some()).cloned().collect();
        if !running.is_empty() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                kit::heading(ui, "Agents in this window");
                for s in running {
                    let spec = s.local.clone().unwrap();
                    ui.horizontal(|ui| {
                        let (text, color) = match s.state() {
                            SessState::Connecting => ("starting".to_string(), pal::ACCENT),
                            SessState::Connected => ("running".to_string(), pal::OK),
                            SessState::Closed(w) => (w, pal::MUTED),
                        };
                        ui.label(RichText::new(spec.title()).strong().color(pal::TEXT));
                        ui.label(RichText::new(spec.cwd.display().to_string()).size(12.0).color(pal::MUTED));
                        ui.label(RichText::new(text).size(12.0).color(color));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if s.state() == SessState::Connected && ui.small_button("Stop").clicked() {
                                stop = Some(s.clone());
                            }
                            if ui.small_button("Show").clicked() {
                                show = Some(s.id);
                            }
                        });
                    });
                }
            });
        }
    });
    if let Some(s) = stop {
        let _ = s.tx.send(TermCmd::Close);
    }
    if let Some(id) = show {
        if let Some(i) = app.tabs.iter().position(|t| matches!(t, crate::app::Tab::Term { sess, .. } if *sess == id)) {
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

pub fn agent_side(app: &mut App, ui: &mut egui::Ui, s: &Arc<TermSession>) {
    let Some(spec) = s.local.clone() else { return };
    ui.label(RichText::new(spec.title()).strong().size(15.0).color(pal::TEXT));
    ui.label(RichText::new(spec.cwd.display().to_string()).size(12.0).color(pal::MUTED));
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
    ui.label(RichText::new("What it does on your servers").strong().color(pal::TEXT));
    ui.label(RichText::new("Every Burrow tool the agent calls, newest first.").size(11.5).color(pal::MUTED));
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
                ui.label(RichText::new(if e.ok { "\u{E182}" } else { "\u{E4F6}" }).color(if e.ok { pal::OK } else { pal::DANGER }));
                ui.label(RichText::new(e.at.get(11..19).unwrap_or(&e.at)).size(11.0).color(pal::MUTED));
                ui.label(RichText::new(&e.tool).monospace().size(11.5).color(pal::ACCENT));
            });
            if e.summary != e.tool {
                ui.add(egui::Label::new(RichText::new(&e.summary).size(11.5).color(pal::TEXT)).wrap());
            }
            ui.add_space(3.0);
        }
        if !any {
            ui.label(RichText::new("Nothing yet. Ask it to do something on a server.").size(12.0).color(pal::MUTED));
        }
    });
    ui.ctx().request_repaint_after(Duration::from_millis(1200));
}
