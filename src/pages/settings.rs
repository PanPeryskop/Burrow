use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Terminal,
    Safety,
    Ai,
    Sharing,
}

const SETTINGS: [(SettingsTab, &str, &str); 6] = [
    (SettingsTab::General, egui_phosphor::regular::GEAR, "General"),
    (SettingsTab::Appearance, egui_phosphor::regular::PALETTE, "Appearance"),
    (SettingsTab::Terminal, egui_phosphor::regular::TERMINAL_WINDOW, "Terminal"),
    (SettingsTab::Safety, egui_phosphor::regular::SHIELD, "Files and safety"),
    (SettingsTab::Ai, egui_phosphor::regular::SPARKLE, "AI helper"),
    (SettingsTab::Sharing, egui_phosphor::regular::ARROWS_CLOCKWISE, "Sync and export"),
];

pub(super) fn settings_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "", |app, ui| {
        if app.pages.settings_saved_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            ui.label(RichText::new(format!("{}  Saved", egui_phosphor::regular::CHECK)).size(12.5).color(pal::OK()));
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        } else {
            ui.label(RichText::new("Changes are saved automatically").size(12.5).color(pal::MUTED()));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (tab, icon, name) in SETTINGS {
            ui.selectable_value(&mut app.pages.settings_tab, tab, format!("{icon}  {name}"));
        }
    });
    ui.add_space(8.0);
    let mut changed = false;
    egui::ScrollArea::vertical().id_salt(("settings", app.pages.settings_tab)).auto_shrink([false, false]).show(ui, |ui| {
        match app.pages.settings_tab {
            SettingsTab::Appearance => {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Appearance");
                    ui.add_space(6.0);
                    let s = &mut app.vault.settings;
                    ui.label(RichText::new("Theme").size(12.5).color(pal::MUTED()));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                        for (i, (name, p)) in kit::APP_THEMES.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(150.0, 86.0), Sense::click());
                            let resp = resp.choice(egui::accesskit::Role::RadioButton, name, s.app_theme == i).on_hover_cursor(egui::CursorIcon::PointingHand);
                            let accent = Color32::from_rgb(s.accent[0], s.accent[1], s.accent[2]);
                            ui.painter().rect_filled(r, 10.0, p.bg);
                            let side = egui::Rect::from_min_size(r.min, Vec2::new(38.0, r.height()));
                            ui.painter().rect_filled(side, egui::CornerRadius { nw: 10, sw: 10, ne: 0, se: 0 }, p.sidebar);
                            for k in 0..3 {
                                let y = r.top() + 14.0 + k as f32 * 12.0;
                                ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(r.left() + 9.0, y), Vec2::new(20.0, 5.0)), 2.0, if k == 0 { accent } else { p.muted.gamma_multiply(0.6) });
                            }
                            let card = egui::Rect::from_min_size(egui::pos2(r.left() + 48.0, r.top() + 12.0), Vec2::new(r.width() - 60.0, 34.0));
                            ui.painter().rect_filled(card, 6.0, p.card);
                            ui.painter().rect_filled(egui::Rect::from_min_size(card.min + Vec2::new(8.0, 8.0), Vec2::new(46.0, 5.0)), 2.0, p.text.gamma_multiply(0.8));
                            ui.painter().rect_filled(egui::Rect::from_min_size(card.min + Vec2::new(8.0, 20.0), Vec2::new(30.0, 5.0)), 2.0, p.muted.gamma_multiply(0.7));
                            ui.painter().text(egui::pos2(r.left() + 48.0, r.bottom() - 16.0), egui::Align2::LEFT_CENTER, *name, egui::FontId::proportional(12.5), p.text);
                            let sel = s.app_theme == i;
                            let stroke = if sel { (2.0, accent) } else if resp.hovered() { (1.0, pal::MUTED()) } else { (1.0, pal::LINE()) };
                            ui.painter().rect_stroke(r, 10.0, stroke, egui::StrokeKind::Outside);
                            if resp.clicked() && !sel {
                                s.app_theme = i;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Accent color").size(12.5).color(pal::MUTED()));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 8.0);
                        for (name, c) in kit::ACCENTS {
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                            let resp = resp.choice(egui::accesskit::Role::RadioButton, name, s.accent == c);
                            let col = Color32::from_rgb(c[0], c[1], c[2]);
                            ui.painter().circle_filled(r.center(), 11.0, col);
                            if s.accent == c {
                                ui.painter().circle_stroke(r.center(), 13.5, (2.0, pal::TEXT()));
                            } else if resp.hovered() {
                                ui.painter().circle_stroke(r.center(), 13.5, (1.0, pal::MUTED()));
                            }
                            if resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                s.accent = c;
                                changed = true;
                            }
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new("Custom").size(12.0).color(pal::MUTED()));
                        let mut custom = s.accent;
                        if ui.color_edit_button_srgb(&mut custom).on_hover_text("Pick any accent color").changed() {
                            s.accent = custom;
                            changed = true;
                        }
                    });
                    ui.add_space(10.0);
                    egui::Grid::new("look-grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                        ui.label("Interface size");
                        ui.horizontal(|ui| {
                            let mut pct = (s.ui_scale * 100.0).round();
                            let r = kit::slider_row(ui, &mut pct, 80.0..=140.0, 5.0, |v| format!("{v:.0}%"));
                            if (r.drag_stopped() || (r.changed() && !r.dragged())) && (pct / 100.0 - s.ui_scale).abs() > 0.001 {
                                s.ui_scale = pct / 100.0;
                                changed = true;
                            }
                            if (s.ui_scale - 1.0).abs() > 0.001 && ui.button("Reset").clicked() {
                                s.ui_scale = 1.0;
                                changed = true;
                            }
                        });
                        ui.end_row();
                    });
                });
                ui.add_space(10.0);
                changed |= menu_card(app, ui);
            }
            SettingsTab::Terminal => {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Terminal");
                    ui.add_space(6.0);
                    let s = &mut app.vault.settings;
                    ui.label(RichText::new("Color theme").size(12.5).color(pal::MUTED()));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                        for (i, t) in app.themes.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(118.0, 46.0), Sense::click());
                            let resp = resp.choice(egui::accesskit::Role::RadioButton, t.name, s.term_theme == i).on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.painter().rect_filled(r, 8.0, t.bg);
                            for k in 0..6 {
                                ui.painter().circle_filled(r.left_top() + Vec2::new(14.0 + k as f32 * 14.0, 32.0), 4.5, t.palette[k + 1]);
                            }
                            ui.painter().text(r.left_top() + Vec2::new(10.0, 13.0), egui::Align2::LEFT_CENTER, t.name, egui::FontId::proportional(11.5), t.fg);
                            let stroke = if s.term_theme == i { (2.0, pal::ACCENT()) } else if resp.hovered() { (1.0, pal::MUTED()) } else { (1.0, pal::LINE()) };
                            ui.painter().rect_stroke(r, 8.0, stroke, egui::StrokeKind::Outside);
                            if resp.clicked() {
                                s.term_theme = i;
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(10.0);
                    let mut show_recordings = false;
                    egui::Grid::new("term-grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                        ui.label("Font size");
                        changed |= kit::slider_row(ui, &mut s.font_size, 9.0..=26.0, 1.0, |v| format!("{v:.0} px")).changed();
                        ui.end_row();
                        ui.label("Line spacing");
                        changed |= kit::slider_row(ui, &mut s.line_height, 1.0..=1.6, 0.05, |v| format!("{v:.2}")).changed();
                        ui.end_row();
                        ui.label("Cursor");
                        ui.horizontal(|ui| {
                            for c in [model::CursorStyle::Block, model::CursorStyle::Bar, model::CursorStyle::Underline] {
                                changed |= ui.selectable_value(&mut s.cursor_style, c, c.label()).changed();
                            }
                            ui.add_space(8.0);
                            changed |= ui.checkbox(&mut s.cursor_blink, "Blink").changed();
                        });
                        ui.end_row();
                        ui.label("Scrollback");
                        ui.horizontal(|ui| {
                            changed |= ui.add(egui::DragValue::new(&mut s.scrollback).range(500..=100000).speed(100)).changed();
                            ui.label(RichText::new("lines").color(pal::MUTED()));
                        });
                        ui.end_row();
                        ui.label("Selection");
                        changed |= ui.checkbox(&mut s.copy_on_select, "Copy text as soon as it is selected").changed();
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    let r = egui::CollapsingHeader::new(RichText::new("More terminal settings").color(pal::TEXT())).id_salt("term-more").show(ui, |ui| {
                        egui::Grid::new("term-more-grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                            ui.label("Persistence");
                            ui.vertical(|ui| {
                                changed |= ui.checkbox(&mut s.persistent_terminals, "Keep terminals running on the server (tmux)").changed();
                                ui.label(RichText::new("Your work survives dropped connections, sleep and closing Burrow. Reattach from the server's menu > Persistent terminals. Without this you can still open one from that menu.").size(11.5).color(pal::MUTED()));
                            });
                            ui.end_row();
                            ui.label("History");
                            ui.vertical(|ui| {
                                changed |= ui.checkbox(&mut s.remember_commands, "Remember the commands I run on each server").changed();
                                ui.label(RichText::new("Kept on this computer only, encrypted, with passwords and tokens hidden. Find them in the terminal side panel and in Ctrl+K.").size(11.5).color(pal::MUTED()));
                            });
                            ui.end_row();
                            ui.label("Suggestions");
                            ui.add_enabled_ui(s.remember_commands, |ui| {
                                changed |= ui.checkbox(&mut s.suggest_commands, "Suggest commands I used before, in gray after the cursor (Right arrow accepts)").changed();
                            });
                            ui.end_row();
                            ui.label("Commands");
                            ui.vertical(|ui| {
                                changed |= ui.checkbox(&mut s.command_blocks, "Mark where each command starts and ends").changed();
                                ui.label(RichText::new("Shows how long it took and a red bar when it failed, copies its output with one click, jumps between commands with Ctrl+Shift+Up and Down. Burrow adds a few lines to the bash, zsh or fish it starts, only for that terminal; nothing is saved on the server. New terminals only, not in tmux.").size(11.5).color(pal::MUTED()));
                            });
                            ui.end_row();
                            ui.label("Recording");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    changed |= ui.checkbox(&mut s.record_terminals, "Let me record terminals").changed();
                                    show_recordings = ui.link("Recordings").clicked();
                                });
                                if s.record_terminals {
                                    changed |= ui.checkbox(&mut s.record_production, "Start by itself on production servers").changed();
                                }
                                ui.label(RichText::new("Adds a round button above terminals. Recordings are plain .cast files on this computer; passwords and tokens Burrow recognises are hidden, anything else you see on the screen is in them.").size(11.5).color(pal::MUTED()));
                            });
                            ui.end_row();
                            ui.label("Long commands");
                            ui.horizontal(|ui| {
                                changed |= ui.checkbox(&mut s.tell_when_done, "Tell me when a command in another tab ends, if it ran over").changed();
                                changed |= ui.add_enabled(s.tell_when_done, egui::DragValue::new(&mut s.done_after_secs).range(5..=3600).suffix(" s")).changed();
                            });
                            ui.end_row();
                            ui.label("Ports");
                            ui.vertical(|ui| {
                                changed |= ui.checkbox(&mut s.offer_forwards, "Offer to open ports a server starts listening on").changed();
                                ui.label(RichText::new("When a command prints something like \"Listening on port 3000\", Burrow offers to open it in your browser through SSH. Ctrl+click any link in a terminal to open it.").size(11.5).color(pal::MUTED()));
                            });
                            ui.end_row();
                        });
                    });
                    kit::reveal(ui, &r);
                    ui.add_space(10.0);
                    let theme = &app.themes[s.term_theme.min(app.themes.len() - 1)];
                    crate::term::preview(ui, theme, s.font_size);
                    if show_recordings {
                        crate::record::open(app);
                    }
                });
                ui.add_space(10.0);
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Keyboard shortcuts");
                    ui.add_space(4.0);
                    if !cfg!(target_os = "macos") {
                        changed |= ui.checkbox(&mut app.vault.settings.search_key_in_terminal, "Ctrl+K opens the search in terminals too").changed();
                        ui.label(RichText::new("Off by default: in a shell Ctrl+K deletes to the end of the line.").size(11.5).color(pal::MUTED()));
                        ui.add_space(4.0);
                    }
                    crate::keys::card(app, ui);
                });
            }
            SettingsTab::Safety => {
                changed |= crate::lock::card(app, ui);
                ui.add_space(10.0);
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Safety");
                    ui.add_space(4.0);
                    let s = &mut app.vault.settings;
                    ui.label(RichText::new("Ask before risky commands").color(pal::TEXT()));
                    ui.label(RichText::new("Holds Enter on commands like rm -rf, DROP TABLE, shutdown or chmod -R 777 and asks you first. Mark production servers in each server's settings.").size(12.0).color(pal::MUTED()));
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        for level in [model::WarnLevel::Off, model::WarnLevel::Production, model::WarnLevel::All] {
                            changed |= ui.selectable_value(&mut s.warn_commands, level, level.label()).changed();
                        }
                    });
                    ui.add_space(8.0);
                    changed |= ui.checkbox(&mut s.confirm_paste, "Ask before pasting several lines (they would run as commands)").changed();
                    changed |= ui.checkbox(&mut s.confirm_close, "Ask before closing a connected terminal or the whole window").changed();
                    ui.label(RichText::new("Production servers are always asked about, also with these turned off.").size(11.5).color(pal::MUTED()));
                });
                ui.add_space(10.0);
                changed |= crate::cli::settings(app, ui);
                ui.add_space(10.0);
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Files");
                    ui.add_space(4.0);
                    if app.pages.editors.is_none() {
                        app.pages.editors = Some(crate::remote_edit::installed());
                    }
                    let found = app.pages.editors.clone().unwrap_or_default();
                    let s = &mut app.vault.settings;
                    let current = s.external_editor.trim().to_string();
                    let known = current.is_empty() || found.iter().any(|e| e.command == current);
                    if !known {
                        app.pages.custom_editor = true;
                    }
                    let mut rescan = false;
                    egui::Grid::new("files-grid").num_columns(2).spacing([18.0, 8.0]).show(ui, |ui| {
                        ui.label("Editor");
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let shown = if app.pages.custom_editor { "Other command…".to_string() } else { crate::remote_edit::editor_name(&current) };
                                egui::ComboBox::from_id_salt("editor-pick").width(260.0).selected_text(format!("{}  {shown}", egui_phosphor::regular::CODE)).show_ui(ui, |ui| {
                                    if found.is_empty() {
                                        ui.label(RichText::new("No editors found on this computer").size(12.0).color(pal::MUTED()));
                                    }
                                    for e in &found {
                                        let selected = !app.pages.custom_editor && (e.command == current || (current.is_empty() && e.command == "code"));
                                        let label = if e.command == "code" { format!("{}   (default)", e.name) } else { e.name.to_string() };
                                        let r = ui.selectable_label(selected, label);
                                        let r = if e.command.contains(['/', '\\']) { r.on_hover_text(format!("Found at {}", e.command.trim_matches('\''))) } else { r.on_hover_text(format!("Runs: {}", e.command)) };
                                        if r.clicked() {
                                            s.external_editor = if e.command == "code" { String::new() } else { e.command.clone() };
                                            app.pages.custom_editor = false;
                                            changed = true;
                                        }
                                    }
                                    ui.separator();
                                    if ui.selectable_label(app.pages.custom_editor, "Other command…").clicked() {
                                        app.pages.custom_editor = true;
                                    }
                                }).response.on_hover_text("Program that opens files from servers");
                                if kit::ghost(ui, egui::Button::new(RichText::new(egui_phosphor::regular::ARROW_CLOCKWISE).size(14.0)).frame(false)).on_hover_text("Look for installed editors again").clicked() {
                                    rescan = true;
                                }
                            });
                            if app.pages.custom_editor {
                                changed |= ui.add(kit::field(&mut s.external_editor).hint_text("e.g. nvim-qt or \"C:\\Tools\\editor.exe\" --wait").desired_width(300.0)).changed();
                            }
                            ui.label(RichText::new(format!("Open in {} on a server file opens a copy and uploads every save back to the server.", crate::remote_edit::editor_name(&s.external_editor))).size(11.5).color(pal::MUTED()));
                        });
                        ui.end_row();
                    });
                    if rescan {
                        app.pages.editors = None;
                    }
                });
            }
            SettingsTab::Ai => {
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "AI helper in the terminal");
                    ui.label(RichText::new("Explains errors and writes commands from a description (Ctrl+Shift+Space, or right-click > Explain). It uses Claude Code or Codex installed on this computer, with no tools: it can only answer, never run anything. Text that looks like passwords or keys is hidden before it is sent.").size(12.0).color(pal::MUTED()));
                    ui.add_space(4.0);
                    let kind = app.vault.settings.ai.kind;
                    let problem = match app.pages.ai_check {
                        Some((k, at, p)) if k == kind && at.elapsed() < Duration::from_secs(10) => p,
                        _ => {
                            let p = crate::ai::check_kind(kind);
                            app.pages.ai_check = Some((kind, Instant::now(), p));
                            p
                        }
                    };
                    let ai = &mut app.vault.settings.ai;
                    let mut changed = ui.checkbox(&mut ai.enabled, "Show the AI helper").changed();
                    ui.add_enabled_ui(ai.enabled, |ui| {
                        egui::Grid::new("ai-settings").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                            ui.label("Use");
                            egui::ComboBox::from_id_salt("ai-kind").width(200.0).selected_text(ai.kind.label()).show_ui(ui, |ui| {
                                for k in crate::ai::KINDS {
                                    changed |= ui.selectable_value(&mut ai.kind, k, k.label()).changed();
                                }
                            });
                            ui.end_row();
                            ui.label("Model");
                            changed |= ui.add(kit::field(&mut ai.model).hint_text("Default (e.g. sonnet, haiku, gpt-5)").desired_width(200.0)).changed();
                            ui.end_row();
                        });
                        if !crate::local::valid_model(&ai.model) {
                            ui.label(RichText::new("The model name can only use letters, digits and - . _ : / @").size(12.0).color(pal::WARN()));
                        }
                        if let Some(problem) = problem {
                            ui.label(RichText::new(problem).size(12.0).color(pal::WARN()));
                        }
                    });
                    if changed {
                        app.dirty = true;
                        app.pages.settings_saved_at = Some(Instant::now());
                    }
                });
            }
            SettingsTab::Sharing => {
                share_page(app, ui);
            }
            SettingsTab::General => {
                changed |= running_card(app, ui);
                ui.add_space(10.0);
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Updates");
                    ui.label(RichText::new(format!("You have Burrow {}.", env!("CARGO_PKG_VERSION"))).size(12.5).color(pal::MUTED()));
                    if ui.checkbox(&mut app.vault.settings.check_updates, "Check for updates when Burrow starts").changed() {
                        app.dirty = true;
                    }
                    ui.horizontal(|ui| {
                        use crate::update::State;
                        let st = app.updater.get();
                        if ui.add_enabled(!matches!(st, State::Checking | State::Downloading { .. } | State::Ready { .. } | State::Installing), egui::Button::new("Check now")).clicked() {
                            app.updater.check(ui.ctx());
                        }
                        if ui.button("What's new").on_hover_text("Release notes of this version").clicked() {
                            app.notes.show_current(ui.ctx());
                        }
                        match st {
                            State::Checking => {
                                ui.spinner();
                            }
                            State::UpToDate => {
                                ui.label(RichText::new("\u{E182}  You're up to date").color(pal::OK()));
                            }
                            State::Available { version, .. } => {
                                if ui.add(kit::primary_button(&format!("Install {version}"))).clicked() {
                                    app.updater.install(ui.ctx());
                                }
                            }
                            State::Downloading { percent, .. } => {
                                ui.label(RichText::new(format!("Downloading {percent}%")).color(pal::ACCENT()));
                            }
                            State::Ready { version, .. } => {
                                if ui.add(kit::primary_button(&format!("Restart to update to {version}"))).clicked() {
                                    app.restart_to_update(ui.ctx());
                                }
                            }
                            State::Installing => {
                                ui.label(RichText::new("Installing, Burrow will restart").color(pal::ACCENT()));
                            }
                            State::Error(e) => {
                                ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
                            }
                            State::Idle => {}
                        }
                    });
                });
                ui.add_space(10.0);
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    kit::heading(ui, "Data");
                    ui.label(RichText::new(format!("Your vault is stored at {}", model::vault_path().display())).size(12.0).color(pal::MUTED()));
                    if cfg!(windows) && !crate::vault_key::has_master_password() {
                        ui.label(RichText::new("Windows encrypts passwords and keys in this file for your account. Another account can't read them, but any program you run can.").size(12.0).color(pal::MUTED()));
                    } else if crate::vault_key::has_master_password() {
                        ui.label(RichText::new("This file is encrypted with your master password. Without it nobody can open your servers, passwords and keys. While Burrow is open, any program you run can read them.").size(12.0).color(pal::MUTED()));
                    } else {
                        ui.label(RichText::new(format!("This file is encrypted. The key is kept in {}, so another account or a copy of your disk can't read it, but programs you run may. The key stays on this computer: to move your data, use a .burrow export.", crate::vault_key::STORE_NAME)).size(12.0).color(pal::MUTED()));
                    }
                    if ui.button("Open data folder").clicked() {
                        crate::files::open_with_system(&model::data_dir().to_string_lossy());
                    }
                });
            }
        }
    });
    if changed {
        app.dirty = true;
        app.pages.settings_saved_at = Some(Instant::now());
    }
}

fn running_card(app: &mut App, ui: &mut egui::Ui) -> bool {
    let mut changed = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Starting and closing");
        ui.add_space(4.0);
        let s = &mut app.vault.settings;
        ui.horizontal_wrapped(|ui| {
            ui.label("When Burrow starts");
            egui::ComboBox::from_id_salt("start-tabs").width(230.0).selected_text(s.start_tabs.label()).show_ui(ui, |ui| {
                for t in [model::StartTabs::Offer, model::StartTabs::Reopen, model::StartTabs::Nothing] {
                    changed |= ui.selectable_value(&mut s.start_tabs, t, t.label()).changed();
                }
            });
        });
        ui.add_space(6.0);
        changed |= ui.checkbox(&mut s.alerts.keep_running, "Keep running in the background when I close the window").changed();
        ui.label(RichText::new(if cfg!(target_os = "macos") {
            "Burrow stays in the menu bar instead of closing, so tunnels, terminals, sync, scheduled backups and alerts keep working. Click its icon to open it or quit."
        } else if cfg!(windows) || crate::tray::placed() {
            "Burrow stays beside the clock instead of closing, so tunnels, terminals, sync, scheduled backups and alerts keep working. Click its icon to open it, right-click it to quit."
        } else {
            "Your desktop has no place for icons beside the clock, so Burrow stays in the taskbar while a tunnel, scheduled backups or alerts are on. Close it from there to quit."
        }).size(12.0).color(pal::MUTED()));
        ui.add_space(6.0);
        crate::cli::command_option(app, ui);
    });
    changed
}

fn menu_card(app: &mut App, ui: &mut egui::Ui) -> bool {
    let mut changed = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Pages in the menu");
        ui.label(RichText::new("Turn off what you don't use. A hidden page still opens from the search.").size(12.0).color(pal::MUTED()));
        ui.add_space(4.0);
        let list = &mut app.vault.settings.hidden_pages;
        for (icon, group, pages) in MENU {
            let pages: Vec<&str> = pages.iter().map(|p| p.1).filter(|p| !ALWAYS_SHOWN.contains(p)).collect();
            if pages.is_empty() {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                ui.allocate_ui(Vec2::new(110.0, 22.0), |ui| {
                    ui.set_min_width(110.0);
                    ui.label(RichText::new(format!("{icon}  {group}")).size(12.5).color(pal::MUTED()));
                });
                for p in pages {
                    let mut on = !list.iter().any(|h| h == p);
                    if ui.checkbox(&mut on, p).changed() {
                        list.retain(|h| h != p);
                        if !on {
                            list.push(p.to_string());
                        }
                        changed = true;
                    }
                }
            });
        }
    });
    changed
}

const WAYS: [(&str, &str, &str); 4] = [
    (egui_phosphor::regular::WIFI_HIGH, "Sync at home", "My computers are on the same network"),
    (egui_phosphor::regular::FOLDER, "Sync through a folder", "My computers share OneDrive, Dropbox or Syncthing"),
    (egui_phosphor::regular::USERS, "Share servers with a team", "Other people need the same servers"),
    (egui_phosphor::regular::FILE_ARROW_DOWN, "Move with a file", "Copy everything once, or keep a backup"),
];

fn share_page(app: &mut App, ui: &mut egui::Ui) {
    let s = &app.vault.settings;
    let in_use = [s.sync.enabled, s.sync.folder_on, s.team.on, false];
    ui.label(RichText::new("What do you want to do?").strong().size(15.0).color(pal::TEXT()));
    ui.add_space(6.0);
    let picked = app.pages.share_by.or(in_use.iter().position(|on| *on).map(|i| i as u8));
    let cols = if ui.available_width() < 900.0 { 2 } else { 4 };
    let w = (ui.available_width() - 10.0 * (cols as f32 - 1.0)) / cols as f32 - 1.0;
    for row in [0, 1, 2, 3].chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for &i in row {
                let (icon, title, text) = WAYS[i];
                let text = if in_use[i] { format!("{text}. Turned on.") } else { text.to_string() };
                if kit::tile(ui, Vec2::new(w, 74.0), icon, title, &text, picked == Some(i as u8)).clicked() {
                    app.pages.share_by = Some(i as u8);
                }
            }
        });
    }
    ui.add_space(10.0);
    match picked {
        Some(0) => crate::lan_sync_page::card(app, ui),
        Some(1) => crate::folder_sync::card(app, ui),
        Some(2) => crate::team::card(app, ui),
        Some(_) => crate::bundle_page::card(app, ui),
        None => {}
    }
}
