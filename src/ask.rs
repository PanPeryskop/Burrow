pub use burrow_core::ask::*;
use crate::ui::{self as kit, pal};
use egui::{Color32, RichText, Vec2};

fn touch_hint(ctx: &egui::Context) {
    if !touch_wanted() {
        return;
    }
    egui::Area::new(egui::Id::unique("touch-key")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, [0.0, 60.0]).show(ctx, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{}  Touch your security key to log in", egui_phosphor::regular::FINGERPRINT)).strong().color(pal::TEXT()));
            });
        });
    });
}

#[derive(Default)]
pub struct Input {
    id: u64,
    text: String,
}

pub fn window(ctx: &egui::Context, input: &mut Input) {
    touch_hint(ctx);
    let Some((id, question)) = first() else { return };
    let fresh = input.id != id;
    if fresh {
        *input = Input { id, text: String::new() };
    }
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut reply: Option<Option<String>> = esc.then_some(None);
    crate::changes_page::modal(ctx, "ask", |ui| match &question {
        Question::NewServer { server, key_type, fingerprint } => {
            ui.label(RichText::new(format!("First connection to {server}")).strong().size(16.0).color(pal::TEXT()));
            ui.add_space(6.0);
            ui.label(RichText::new("Burrow has not seen this server before. Nothing was sent to it yet. If you can, compare this fingerprint with the one shown by your hosting provider.").color(pal::MUTED()));
            ui.add_space(8.0);
            ui.label(RichText::new(key_type).size(12.0).color(pal::MUTED()));
            ui.add(egui::Label::new(RichText::new(fingerprint).monospace().size(12.5).color(pal::TEXT())).selectable(true).wrap());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Trust and connect")).clicked() {
                    reply = Some(Some(String::new()));
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 0.0))).clicked() {
                    reply = Some(None);
                }
            });
        }
        Question::Login { server, instructions, prompt, hidden } => {
            ui.label(RichText::new(format!("{server} asks")).strong().size(16.0).color(pal::TEXT()));
            if !instructions.trim().is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(instructions.trim()).color(pal::MUTED()));
            }
            ui.add_space(8.0);
            ui.label(RichText::new(prompt.trim()).color(pal::TEXT()));
            let r = ui.add(egui::TextEdit::singleline(&mut input.text).password(*hidden).desired_width(f32::INFINITY).margin(Vec2::new(8.0, 6.0)));
            if fresh {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Continue")).clicked() || enter {
                    reply = Some(Some(std::mem::take(&mut input.text)));
                }
                if ui.add(egui::Button::new(RichText::new("Cancel").color(Color32::PLACEHOLDER)).min_size(Vec2::new(90.0, 0.0))).clicked() {
                    reply = Some(None);
                }
            });
        }
    });
    if let Some(v) = reply {
        answer(id, &question, v);
        ctx.request_repaint();
    }
}
