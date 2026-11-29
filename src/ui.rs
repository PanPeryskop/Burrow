//! Shared look: colours, buttons, host cards, icons and the connecting card.

use crate::model::Host;
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

pub mod pal {
    use egui::Color32;
    pub const TOP: Color32 = Color32::from_rgb(0x14, 0x17, 0x29);
    pub const BG: Color32 = Color32::from_rgb(0x1E, 0x21, 0x33);
    pub const SIDEBAR: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x2E);
    pub const PANEL: Color32 = Color32::from_rgb(0x25, 0x29, 0x3D);
    pub const PANEL2: Color32 = Color32::from_rgb(0x21, 0x25, 0x38);
    pub const CARD: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x44);
    pub const CARD_HOVER: Color32 = Color32::from_rgb(0x33, 0x38, 0x52);
    pub const HOVER: Color32 = Color32::from_rgb(0x2A, 0x2F, 0x47);
    pub const SELECTED: Color32 = Color32::from_rgb(0x34, 0x3B, 0x5C);
    pub const LINE: Color32 = Color32::from_rgb(0x2E, 0x32, 0x4A);
    pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEA, 0xF2);
    pub const MUTED: Color32 = Color32::from_rgb(0x8C, 0x91, 0xAB);
    pub const ACCENT: Color32 = Color32::from_rgb(0x1E, 0x90, 0xFF);
    pub const OK: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
    pub const WARN: Color32 = Color32::from_rgb(0xF5, 0xB9, 0x42);
    pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x70);
    pub const FOLDER: Color32 = Color32::from_rgb(0x5C, 0xB8, 0xFF);
    pub const FILE: Color32 = Color32::from_rgb(0xC9, 0xCD, 0xDB);
}

/// Fonts are bundled: egui rasterizes without hinting, which makes hint-reliant
/// system fonts (Segoe UI, Cascadia, Consolas) look soft. Inter and JetBrains Mono
/// are designed to stay sharp unhinted. Phosphor provides every icon in the UI.
fn install_fonts(ctx: &egui::Context) {
    use egui::FontFamily::{Monospace, Proportional};
    let mut fonts = egui::FontDefinitions::default();
    let data = |bytes: &'static [u8]| std::sync::Arc::new(egui::FontData::from_static(bytes));
    fonts.font_data.insert("inter".into(), data(include_bytes!("../assets/fonts/Inter-Regular.ttf")));
    fonts.font_data.insert("jetbrains-mono".into(), data(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")));
    fonts.font_data.insert("phosphor".into(), egui_phosphor::Variant::Regular.font_data().into());
    // Font order matters. Phosphor can't go first: it maps a-z to empty glyphs (for
    // its ligatures), which would erase lowercase text. Inter goes first instead;
    // its own private-use glyphs, which sat on Phosphor's icon codepoints, were
    // stripped from the bundled copy (fontTools: drop U+E000..U+F8FF from the
    // cmap). In the terminal JetBrains Mono goes first so powerline prompt symbols
    // still render.
    let prop = fonts.families.entry(Proportional).or_default();
    prop.insert(0, "phosphor".into());
    prop.insert(0, "inter".into());
    let mono = fonts.families.entry(Monospace).or_default();
    mono.insert(0, "jetbrains-mono".into());
    mono.push("phosphor".into());
    ctx.set_fonts(fonts);
}

/// The window/taskbar icon, decoded from the same artwork as the .exe icon.
pub fn app_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png")).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}

pub fn apply_style(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = pal::BG;
    v.window_fill = pal::PANEL;
    v.extreme_bg_color = pal::TOP;
    v.faint_bg_color = pal::PANEL2;
    v.window_stroke = Stroke::new(1.0_f32, pal::LINE);
    v.selection.bg_fill = pal::ACCENT.gamma_multiply(0.3);
    v.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xD6, 0xE8, 0xFF));
    v.hyperlink_color = pal::ACCENT;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal::LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal::TEXT);
    // Controls must stand out from the cards they sit on (cards use pal::CARD):
    // buttons get a lighter fill, checkboxes/slider rails a dark inset, and
    // everything a thin outline so it reads as clickable.
    let outline = Color32::from_rgb(0x45, 0x4B, 0x6B);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x36, 0x3B, 0x57);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x1B, 0x1E, 0x2F);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, outline);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal::TEXT);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x41, 0x47, 0x6A);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x24, 0x28, 0x3D);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal::ACCENT.gamma_multiply(0.7));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, pal::TEXT);
    v.widgets.active.weak_bg_fill = pal::SELECTED;
    v.widgets.active.bg_fill = pal::SELECTED;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal::ACCENT);
    v.widgets.open.weak_bg_fill = Color32::from_rgb(0x41, 0x47, 0x6A);
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, outline);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    v.window_corner_radius = egui::CornerRadius::same(10);
    v.menu_corner_radius = egui::CornerRadius::same(8);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    });
}

/// A frameless (icon/toolbar) button that still shows a hover background.
/// egui draws nothing behind `Button::frame(false)` on hover, so these buttons
/// felt dead without this.
pub fn ghost(ui: &mut egui::Ui, button: egui::Button<'_>) -> egui::Response {
    ghost_enabled(ui, true, button)
}

pub fn ghost_enabled(ui: &mut egui::Ui, enabled: bool, button: egui::Button<'_>) -> egui::Response {
    let bg = ui.painter().add(egui::Shape::Noop);
    let resp = ui.add_enabled(enabled, button);
    if resp.hovered() {
        let fill = if resp.is_pointer_button_down_on() { pal::SELECTED } else { pal::CARD_HOVER };
        ui.painter().set(bg, egui::Shape::rect_filled(resp.rect.expand(2.0), 6.0, fill));
        return resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn icon_toggle(ui: &mut egui::Ui, icon: &str, selected: bool, size: Vec2) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, selected, 0.12);
    let hovered = resp.hovered();
    let painter = ui.painter();
    if hovered && t < 1.0 {
        painter.rect_filled(rect, 8.0, pal::CARD_HOVER.gamma_multiply(1.0 - t));
    }
    if t > 0.0 {
        painter.rect_filled(rect, 8.0, pal::ACCENT.gamma_multiply(0.16 * t));
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, pal::ACCENT.gamma_multiply(0.38 * t)), egui::StrokeKind::Inside);
    }
    let idle = if hovered { pal::TEXT } else { pal::MUTED };
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(15.0), idle.lerp_to_gamma(pal::ACCENT, t));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE)).fill(pal::ACCENT)
}

pub fn avatar(ui: &mut egui::Ui, text: &str, color: Color32, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, size * 0.25, color);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(size * 0.42), Color32::WHITE);
    resp
}

pub fn host_color(h: &Host) -> Color32 {
    Color32::from_rgb(h.color[0], h.color[1], h.color[2])
}

pub fn folder_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let body = Rect::from_center_size(c + Vec2::new(0.0, 1.5), Vec2::new(18.0, 13.0));
    let tab = Rect::from_min_size(body.min - Vec2::new(0.0, 3.0), Vec2::new(8.0, 4.0));
    p.rect_filled(tab, 1.5, color.gamma_multiply(0.8));
    p.rect_filled(body, 2.0, color);
}

pub fn file_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let r = Rect::from_center_size(c, Vec2::new(13.0, 17.0));
    p.rect_filled(r, 2.0, color);
    let fold = [r.right_top() + Vec2::new(-5.0, 0.0), r.right_top() + Vec2::new(0.0, 5.0), r.right_top() + Vec2::new(-5.0, 5.0)];
    p.add(egui::Shape::convex_polygon(fold.to_vec(), color.gamma_multiply(0.6), Stroke::NONE));
}

pub fn big_icon(ui: &mut egui::Ui, icon: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(60.0), Sense::hover());
    ui.painter().rect_filled(rect, 12.0, pal::CARD);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(26.0), pal::TEXT);
}

/// A host tile: coloured square with initials, name and "ssh, user".
pub fn host_card(ui: &mut egui::Ui, h: &Host, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
    let fill = if resp.hovered() { pal::CARD_HOVER } else { pal::CARD };
    ui.painter().rect_filled(rect, 8.0, fill);
    let icon = Rect::from_min_size(rect.min + Vec2::new(12.0, 10.0), Vec2::splat(40.0));
    ui.painter().rect_filled(icon, 9.0, host_color(h));
    ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, h.initials(), egui::FontId::proportional(16.0), Color32::WHITE);
    let x = icon.right() + 12.0;
    let clip = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(rect.right() - 26.0, rect.bottom()));
    let p = ui.painter().with_clip_rect(clip);
    p.text(Pos2::new(x, rect.top() + 21.0), egui::Align2::LEFT_CENTER, h.display_name(), egui::FontId::proportional(14.0), pal::TEXT);
    let user = if h.username.is_empty() { "root".to_string() } else { h.username.clone() };
    let mut sub = format!("ssh, {user}");
    if !h.tags.is_empty() {
        sub.push_str(&format!(" · {}", h.tags.join(", ")));
    }
    p.text(Pos2::new(x, rect.top() + 40.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(11.5), pal::MUTED);
    if h.favorite {
        ui.painter().text(Pos2::new(rect.right() - 12.0, rect.top() + 14.0), egui::Align2::CENTER_CENTER, "\u{E46A}", egui::FontId::proportional(12.0), pal::WARN);
    }
    if !h.agent_access {
        ui.painter().text(Pos2::new(rect.right() - 12.0, rect.bottom() - 14.0), egui::Align2::CENTER_CENTER, "\u{E2FA}", egui::FontId::proportional(11.0), pal::MUTED);
    }
    resp.on_hover_text(format!("{}\nClick to connect, right-click for more", h.target()))
}

#[derive(Default)]
pub struct CardOut {
    pub retry: bool,
    pub close: bool,
    pub edit: bool,
}

/// The "connecting…" card with progress line, logs and Retry/Close buttons.
#[allow(clippy::too_many_arguments)]
pub fn connect_card(
    ui: &mut egui::Ui,
    host: &Host,
    connecting: bool,
    error: Option<&str>,
    elapsed: f32,
    show_log: &mut bool,
    log: &[String],
    out: &mut CardOut,
) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        ui.painter().rect_filled(rect, 9.0, host_color(host));
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, host.initials(), egui::FontId::proportional(16.0), Color32::WHITE);
        ui.vertical(|ui| {
            ui.label(RichText::new(host.display_name()).strong().color(pal::TEXT));
            ui.label(RichText::new(format!("SSH {}", host.target())).size(12.0).color(pal::MUTED));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if *show_log { "Hide logs" } else { "Show logs" };
            if ui.button(RichText::new(label).strong()).clicked() {
                *show_log = !*show_log;
            }
        });
    });
    ui.add_space(14.0);
    // progress line between a plug and a prompt
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    let y = rect.center().y;
    let a = Pos2::new(rect.left() + 12.0, y);
    let b = Pos2::new(rect.right() - 12.0, y);
    ui.painter().line_segment([a, b], Stroke::new(3.0_f32, pal::LINE));
    let (frac, color) = if let Some(_) = error {
        (1.0, pal::DANGER)
    } else if connecting {
        (1.0 - (-elapsed / 2.5).exp() * 0.95, pal::ACCENT)
    } else {
        (1.0, pal::OK)
    };
    ui.painter().line_segment([a, a + (b - a) * frac], Stroke::new(3.0_f32, color));
    ui.painter().circle_filled(a, 11.0, pal::ACCENT);
    ui.painter().text(a, egui::Align2::CENTER_CENTER, "\u{E2DE}", egui::FontId::proportional(11.0), Color32::WHITE);
    ui.painter().circle_filled(b, 11.0, if frac >= 1.0 && error.is_none() { pal::ACCENT } else { pal::CARD_HOVER });
    ui.painter().text(b, egui::Align2::CENTER_CENTER, ">_", egui::FontId::monospace(9.0), Color32::WHITE);
    ui.add_space(10.0);
    if let Some(e) = error {
        egui::Frame::new().fill(pal::DANGER.gamma_multiply(0.15)).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(e).color(pal::TEXT));
        });
        ui.add_space(8.0);
    } else if connecting {
        ui.label(RichText::new("Connecting…").color(pal::MUTED));
    }
    if *show_log {
        egui::Frame::new().fill(pal::TOP).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for l in log {
                ui.label(RichText::new(l).monospace().size(11.5).color(pal::MUTED));
            }
        });
        ui.add_space(8.0);
    }
    ui.horizontal(|ui| {
        if ui.button(RichText::new("Close").strong()).clicked() {
            out.close = true;
        }
        if error.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button("Retry")).clicked() {
                    out.retry = true;
                }
                if ui.button("Edit host").clicked() {
                    out.edit = true;
                }
            });
        }
    });
}

/// A labelled section heading.
pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(15.0).color(pal::TEXT));
}

/// Rounded card frame.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new().fill(pal::CARD).corner_radius(10.0).inner_margin(14.0)
}
