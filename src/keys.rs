use crate::app::App;
use crate::model::Settings;
use crate::ui::{self as kit, pal};
use egui::{Event, Key, Modifiers, RichText, Vec2};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Search,
    CloseTab,
    NextTab,
    PreviousTab,
    Split,
    AiHelper,
    Lock,
    LeaveTerminal,
}

impl Action {
    pub const ALL: [Action; 8] = [Action::Search, Action::CloseTab, Action::NextTab, Action::PreviousTab, Action::Split, Action::AiHelper, Action::Lock, Action::LeaveTerminal];

    fn id(self) -> &'static str {
        match self {
            Action::Search => "search",
            Action::CloseTab => "close_tab",
            Action::NextTab => "next_tab",
            Action::PreviousTab => "previous_tab",
            Action::Split => "split",
            Action::AiHelper => "ai_helper",
            Action::Lock => "lock",
            Action::LeaveTerminal => "leave_terminal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Search => "Search everything",
            Action::CloseTab => "Close the terminal or tab",
            Action::NextTab => "Next tab",
            Action::PreviousTab => "Previous tab",
            Action::Split => "Add a terminal beside this one",
            Action::AiHelper => "AI helper in a terminal",
            Action::Lock => "Lock Burrow",
            Action::LeaveTerminal => "Keyboard out of the terminal and back",
        }
    }

    fn standard(self) -> &'static str {
        match self {
            Action::Search => "Mod+Shift+K",
            Action::CloseTab => "Mod+Shift+W",
            Action::NextTab => "Ctrl+Tab",
            Action::PreviousTab => "Ctrl+Shift+Tab",
            Action::Split => "Mod+Shift+D",
            Action::AiHelper => "Ctrl+Shift+Space",
            Action::Lock => "Mod+Shift+L",
            Action::LeaveTerminal => "Ctrl+F6",
        }
    }
}

pub fn parse(text: &str) -> Option<(Modifiers, Key)> {
    let (mods, key) = text.rsplit_once('+').unwrap_or(("", text));
    let mut m = Modifiers::NONE;
    for part in mods.split('+').filter(|p| !p.is_empty()) {
        match part {
            "Mod" => m |= Modifiers::COMMAND,
            "Ctrl" if cfg!(target_os = "macos") => m |= Modifiers::CTRL,
            "Ctrl" => m |= Modifiers::COMMAND,
            "Shift" => m |= Modifiers::SHIFT,
            "Alt" => m |= Modifiers::ALT,
            _ => return None,
        }
    }
    Some((m, Key::from_name(key)?))
}

fn write(m: Modifiers, key: Key) -> String {
    let mut out = String::new();
    if m.command {
        out.push_str("Mod+");
        if cfg!(target_os = "macos") && m.ctrl {
            out.push_str("Ctrl+");
        }
    } else if m.ctrl {
        out.push_str("Ctrl+");
    }
    if m.alt {
        out.push_str("Alt+");
    }
    if m.shift {
        out.push_str("Shift+");
    }
    out + key.name()
}

pub fn combo(s: &Settings, a: Action) -> String {
    s.shortcuts.get(a.id()).filter(|t| t.is_empty() || parse(t).is_some()).cloned().unwrap_or_else(|| a.standard().into())
}

pub fn shown(s: &Settings, a: Action) -> String {
    combo(s, a).replace("Mod", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" })
}

pub fn take(ctx: &egui::Context, (want, key): (Modifiers, Key)) -> bool {
    ctx.input_mut(|i| {
        let before = i.events.len();
        i.events.retain(|e| !matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.matches_exact(want)));
        i.events.len() < before
    })
}

pub fn pressed(ctx: &egui::Context, s: &Settings, a: Action) -> bool {
    parse(&combo(s, a)).is_some_and(|c| take(ctx, c))
}

fn problem(s: &Settings, a: Action, text: &str) -> Option<String> {
    let (m, key) = parse(text)?;
    let function = key.name().starts_with('F') && key.name().len() > 1;
    let letter = key.name().len() == 1 && key.name().chars().all(|c| c.is_ascii_alphabetic());
    if !function && !m.command && !m.ctrl && !m.alt {
        return Some("Add Ctrl, Cmd or Alt, so the key still works for typing".into());
    }
    if matches!(key, Key::F2 | Key::F5) && m.is_none() {
        return Some("Files uses this key".into());
    }
    if letter && !m.shift && !m.alt && m.ctrl | (m.command && !cfg!(target_os = "macos")) {
        return Some("The shell on the server uses this key. Add Shift or Alt.".into());
    }
    if matches!(key, Key::C | Key::V) && m.command && !m.alt {
        return Some("This is used for copy and paste".into());
    }
    if key == Key::X && m.command && !m.shift && !m.alt {
        return Some("This is used for copy and paste".into());
    }
    if matches!(key, Key::A | Key::Z | Key::S) && m.command && !m.shift && !m.alt {
        return Some("Text fields and the editor use this key".into());
    }
    if key == Key::F && m.command && m.shift && !m.alt {
        return Some("Terminal search uses this key".into());
    }
    Action::ALL.into_iter().find(|o| *o != a && parse(&combo(s, *o)) == Some((m, key))).map(|o| format!("Already used: {}", o.label()))
}

#[derive(Default)]
pub struct Editor {
    pub waiting: Option<Action>,
    error: Option<(Action, String)>,
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    let mut changed = false;
    let (s, ed) = (&mut app.vault.settings, &mut app.pages.keys);
    if let Some(a) = ed.waiting {
        if ui.input(|i| i.pointer.any_pressed()) {
            ed.waiting = None;
        } else {
            let got = ui.input_mut(|i| {
                let hit = i.events.iter().find_map(|e| match e {
                    Event::Key { key, pressed: true, modifiers, .. } => Some((*modifiers, *key)),
                    _ => None,
                });
                i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_)));
                hit
            });
            if let Some((m, key)) = got {
                ed.waiting = None;
                ed.error = None;
                if key != Key::Escape || m.any() {
                    let text = write(m, key);
                    match problem(s, a, &text) {
                        Some(e) => ed.error = Some((a, e)),
                        None => {
                            s.shortcuts.insert(a.id().into(), text);
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    egui::Grid::new("shortcut-list").num_columns(3).spacing([18.0, 5.0]).show(ui, |ui| {
        for a in Action::ALL {
            ui.label(RichText::new(a.label()).size(12.5).color(pal::TEXT()));
            let waiting = ed.waiting == Some(a);
            let keys = shown(s, a);
            let text = if waiting { "Press the new keys".to_string() } else if keys.is_empty() { "Off".into() } else { keys };
            let b = egui::Button::new(RichText::new(text).monospace().size(12.5).color(pal::ACCENT())).min_size(Vec2::new(170.0, 24.0)).selected(waiting);
            if ui.add(b).on_hover_text("Click, then press the keys you want. Esc keeps the current ones.").clicked() {
                ed.waiting = if waiting { None } else { Some(a) };
                ed.error = None;
            }
            ui.horizontal(|ui| {
                if s.shortcuts.contains_key(a.id()) && kit::ghost(ui, egui::Button::new(RichText::new("Reset").size(12.0)).frame(false)).clicked() {
                    s.shortcuts.remove(a.id());
                    changed = true;
                }
                if !combo(s, a).is_empty() && kit::ghost(ui, egui::Button::new(RichText::new("Turn off").size(12.0)).frame(false)).clicked() {
                    s.shortcuts.insert(a.id().into(), String::new());
                    changed = true;
                }
                if let Some((_, e)) = ed.error.as_ref().filter(|(x, _)| *x == a) {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
            });
            ui.end_row();
        }
        for (what, keys) in [("Move between buttons, use one", "Tab, Arrows, Enter"), ("Move around in Files", "Arrows, Enter, Backspace"), ("Rename, refresh, delete in Files", "F2, F5, Delete")] {
            ui.label(RichText::new(what).size(12.5).color(pal::TEXT()));
            ui.label(RichText::new(keys).monospace().size(12.5).color(pal::MUTED()));
            ui.end_row();
        }
    });
    if changed {
        app.dirty = true;
        app.pages.settings_saved_at = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_standard_shortcut_can_be_read_and_is_allowed() {
        let s = Settings::default();
        for a in Action::ALL {
            assert!(parse(&combo(&s, a)).is_some(), "{a:?}");
            assert_eq!(problem(&s, a, &combo(&s, a)), None, "{a:?}");
        }
    }

    #[test]
    fn own_shortcuts_replace_the_standard_ones() {
        let mut s = Settings::default();
        s.shortcuts.insert("split".into(), "Mod+Alt+S".into());
        assert_eq!(combo(&s, Action::Split), "Mod+Alt+S");
        assert!(problem(&s, Action::Lock, "Mod+Alt+S").unwrap().contains("beside"));
        assert_eq!(problem(&s, Action::Lock, "Mod+Shift+D"), None);
        s.shortcuts.insert("split".into(), "nonsense+Q".into());
        assert_eq!(combo(&s, Action::Split), "Mod+Shift+D");
        s.shortcuts.insert("split".into(), String::new());
        assert!(parse(&combo(&s, Action::Split)).is_none());
        for bad in ["K", "Shift+K", "F5", "Mod+Shift+V"] {
            assert!(problem(&s, Action::Lock, bad).is_some(), "{bad}");
        }
        assert!(problem(&s, Action::Lock, "Mod+C").is_some());
        assert_eq!(problem(&s, Action::Lock, "F9"), None);
        let (m, k) = parse("Mod+Alt+Shift+F3").unwrap();
        assert_eq!(write(m, k), "Mod+Alt+Shift+F3");
    }
}
