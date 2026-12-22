use crate::app::{App, SnipThen};
use crate::model::Snippet;
use crate::ssh::TermSession;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;

#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text(String),
    Code(String),
    Link(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(String),
    Line(Vec<Span>),
    Bullet(Vec<Span>),
    Code(String),
    Gap,
}

pub fn spans(line: &str) -> Vec<Span> {
    let mut out = vec![];
    let mut text = String::new();
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('`') {
            if let Some(end) = r.find('`') {
                if !text.is_empty() {
                    out.push(Span::Text(std::mem::take(&mut text)));
                }
                out.push(Span::Code(r[..end].to_string()));
                rest = &r[end + 1..];
                continue;
            }
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ')', ';']);
            if !text.is_empty() {
                out.push(Span::Text(std::mem::take(&mut text)));
            }
            out.push(Span::Link(url.to_string()));
            rest = &rest[url.len()..];
            continue;
        }
        let c = rest.chars().next().unwrap();
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !text.is_empty() {
        out.push(Span::Text(text));
    }
    out
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut code: Option<String> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(c) => out.push(Block::Code(c.trim_end_matches('\n').to_string())),
                None => code = Some(String::new()),
            }
            continue;
        }
        if let Some(c) = code.as_mut() {
            c.push_str(line);
            c.push('\n');
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            if !matches!(out.last(), Some(Block::Gap) | None) {
                out.push(Block::Gap);
            }
        } else if let Some(h) = t.strip_prefix('#') {
            out.push(Block::Heading(h.trim_start_matches('#').trim().to_string()));
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            out.push(Block::Bullet(spans(b)));
        } else if let Some(c) = t.strip_prefix("$ ") {
            out.push(Block::Code(c.to_string()));
        } else {
            out.push(Block::Line(spans(t)));
        }
    }
    if let Some(c) = code {
        out.push(Block::Code(c.trim_end_matches('\n').to_string()));
    }
    while matches!(out.last(), Some(Block::Gap)) {
        out.pop();
    }
    out
}

fn command(app: &mut App, cmd: &str, then: SnipThen) {
    let sn = Snippet { name: "From notes".into(), command: cmd.to_string(), ..Default::default() };
    app.use_snippet(&sn, then);
}

fn spans_ui(app: &mut App, ui: &mut egui::Ui, s: &TermSession, list: &[Span]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for x in list {
            match x {
                Span::Text(t) => {
                    ui.label(RichText::new(t).color(pal::TEXT()));
                }
                Span::Code(c) => {
                    let r = ui.add(egui::Label::new(RichText::new(c).monospace().color(pal::ACCENT()).background_color(pal::CARD())).sense(egui::Sense::click()));
                    let r = r.on_hover_text("Click to paste into the terminal").on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() {
                        command(app, c, SnipThen::Paste);
                    }
                }
                Span::Link(u) => {
                    if ui.link(u).clicked() {
                        app.open_link(s, u);
                    }
                }
            }
        }
    });
}

pub fn view(app: &mut App, ui: &mut egui::Ui, s: &TermSession) {
    let host_id = s.host.id.as_str();
    let Some(text) = app.vault.host_by_id(host_id).map(|h| h.notes.clone()) else { return };
    let editing = app.pages.notes_edit.as_deref() == Some(host_id);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Notes").strong().color(pal::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (label, tip) = if editing { (icon::CHECK, "Done") } else { (icon::PENCIL_SIMPLE, "Edit notes") };
            if crate::ui::small_button(ui, label).on_hover_text(tip).clicked() {
                app.pages.notes_edit = if editing { None } else { Some(host_id.to_string()) };
            }
        });
    });
    if editing {
        let mut t = text;
        let r = ui.add(egui::TextEdit::multiline(&mut t).code_editor().desired_rows(10).desired_width(f32::INFINITY).hint_text("# Deploy\n`cd /srv/app && git pull`\n\n```\nsystemctl restart app\njournalctl -u app -n 50\n```"));
        if r.changed() {
            if let Some(h) = app.vault.hosts.iter_mut().find(|h| h.id == host_id) {
                h.notes = t;
            }
            app.save();
        }
        ui.label(RichText::new("Put commands in `backticks` or ``` blocks to run them with a click. {{name}} asks for a value.").size(11.0).color(pal::MUTED()));
        return;
    }
    if text.trim().is_empty() {
        ui.label(RichText::new("Write down how this server works: where the app lives, how to deploy, what to check. Commands become clickable.").size(12.0).color(pal::MUTED()));
        return;
    }
    for (i, b) in parse(&text).into_iter().enumerate() {
        match b {
            Block::Heading(h) => {
                ui.add_space(4.0);
                ui.label(RichText::new(h).strong().size(14.0).color(pal::TEXT()));
            }
            Block::Line(x) => spans_ui(app, ui, s, &x),
            Block::Bullet(x) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("•").color(pal::MUTED()));
                    spans_ui(app, ui, s, &x);
                });
            }
            Block::Gap => ui.add_space(6.0),
            Block::Code(c) => {
                kit::card_frame().inner_margin(6.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            if crate::ui::small_button(ui, icon::PLAY).on_hover_text("Run").clicked() {
                                command(app, &c, SnipThen::Run);
                            }
                            if crate::ui::small_button(ui, icon::CLIPBOARD_TEXT).on_hover_text("Paste into the terminal").clicked() {
                                command(app, &c, SnipThen::Paste);
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                                ui.push_id(i, |ui| {
                                    ui.label(RichText::new(&c).monospace().size(12.0).color(pal::TEXT()));
                                });
                            });
                        });
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_notes() {
        let b = parse("# Deploy\nRun `git pull` then see https://x.dev/ok.\n\n- logs: `journalctl -u app`\n```\nsystemctl restart app\nsystemctl status app\n```\n$ df -h\n\n");
        assert_eq!(b[0], Block::Heading("Deploy".into()));
        assert_eq!(b[1], Block::Line(vec![Span::Text("Run ".into()), Span::Code("git pull".into()), Span::Text(" then see ".into()), Span::Link("https://x.dev/ok".into()), Span::Text(".".into())]));
        assert_eq!(b[2], Block::Gap);
        assert_eq!(b[3], Block::Bullet(vec![Span::Text("logs: ".into()), Span::Code("journalctl -u app".into())]));
        assert_eq!(b[4], Block::Code("systemctl restart app\nsystemctl status app".into()));
        assert_eq!(b[5], Block::Code("df -h".into()));
        assert_eq!(b.len(), 6);
    }
}
