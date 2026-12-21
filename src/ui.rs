//! Shared look: colours, buttons, host cards, icons and the connecting card.

use crate::a11y::Named;
use crate::model::Host;
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

pub mod pal {
    #![allow(non_snake_case)]
    use egui::Color32;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Palette {
        pub top: Color32,
        pub bg: Color32,
        pub sidebar: Color32,
        pub panel: Color32,
        pub panel2: Color32,
        pub card: Color32,
        pub card_hover: Color32,
        pub hover: Color32,
        pub selected: Color32,
        pub line: Color32,
        pub text: Color32,
        pub muted: Color32,
        pub accent: Color32,
        pub ok: Color32,
        pub warn: Color32,
        pub danger: Color32,
        pub folder: Color32,
        pub file: Color32,
        pub control: Color32,
        pub control_hover: Color32,
        pub inset: Color32,
        pub outline: Color32,
        pub dark: bool,
    }

    static SLOTS: [AtomicU32; 22] = [const { AtomicU32::new(0) }; 22];

    fn pack(c: Color32) -> u32 {
        let [r, g, b, a] = c.to_array();
        u32::from_be_bytes([r, g, b, a])
    }

    fn get(i: usize) -> Color32 {
        let [r, g, b, a] = SLOTS[i].load(Ordering::Relaxed).to_be_bytes();
        Color32::from_rgba_premultiplied(r, g, b, a)
    }

    pub fn set(p: &Palette) {
        let all = [p.top, p.bg, p.sidebar, p.panel, p.panel2, p.card, p.card_hover, p.hover, p.selected, p.line, p.text, p.muted, p.accent, p.ok, p.warn, p.danger, p.folder, p.file, p.control, p.control_hover, p.inset, p.outline];
        for (i, c) in all.iter().enumerate() {
            SLOTS[i].store(pack(*c), Ordering::Relaxed);
        }
    }

    pub fn luminance(fill: Color32) -> f32 {
        let c = egui::Rgba::from(fill);
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
    }

    pub fn on(fill: Color32) -> Color32 {
        let l = luminance(fill);
        if STRONG() {
            if l > 0.18 { Color32::BLACK } else { Color32::WHITE }
        } else if l > 0.35 {
            Color32::from_rgb(0x10, 0x13, 0x1A)
        } else {
            Color32::WHITE
        }
    }

    pub fn TOP() -> Color32 { get(0) }
    pub fn BG() -> Color32 { get(1) }
    pub fn SIDEBAR() -> Color32 { get(2) }
    pub fn PANEL() -> Color32 { get(3) }
    pub fn PANEL2() -> Color32 { get(4) }
    pub fn CARD() -> Color32 { get(5) }
    pub fn CARD_HOVER() -> Color32 { get(6) }
    pub fn HOVER() -> Color32 { get(7) }
    pub fn SELECTED() -> Color32 { get(8) }
    pub fn LINE() -> Color32 { get(9) }
    pub fn TEXT() -> Color32 { get(10) }
    pub fn MUTED() -> Color32 { get(11) }
    pub fn ACCENT() -> Color32 { get(12) }
    pub fn OK() -> Color32 { get(13) }
    pub fn WARN() -> Color32 { get(14) }
    pub fn DANGER() -> Color32 { get(15) }
    pub fn FOLDER() -> Color32 { get(16) }
    pub fn FILE() -> Color32 { get(17) }
    pub fn INSET() -> Color32 { get(20) }
    pub fn STRONG() -> bool { get(0) == Color32::BLACK }
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const ACCENTS: [(&str, [u8; 3]); 7] = [
    ("Blue", [0x1E, 0x90, 0xFF]),
    ("Violet", [0x8B, 0x5C, 0xF6]),
    ("Teal", [0x14, 0xB8, 0xA6]),
    ("Green", [0x22, 0xC5, 0x5E]),
    ("Orange", [0xF9, 0x73, 0x16]),
    ("Pink", [0xEC, 0x48, 0x99]),
    ("Red", [0xEF, 0x44, 0x44]),
];

#[allow(clippy::too_many_arguments)]
const fn palette(top: u32, bg: u32, sidebar: u32, panel: u32, panel2: u32, card: u32, card_hover: u32, hover: u32, selected: u32, line: u32, text: u32, muted: u32, ok: u32, warn: u32, danger: u32, folder: u32, file: u32, control: u32, control_hover: u32, inset: u32, outline: u32, dark: bool) -> pal::Palette {
    pal::Palette {
        top: hex(top),
        bg: hex(bg),
        sidebar: hex(sidebar),
        panel: hex(panel),
        panel2: hex(panel2),
        card: hex(card),
        card_hover: hex(card_hover),
        hover: hex(hover),
        selected: hex(selected),
        line: hex(line),
        text: hex(text),
        muted: hex(muted),
        accent: hex(0x1E90FF),
        ok: hex(ok),
        warn: hex(warn),
        danger: hex(danger),
        folder: hex(folder),
        file: hex(file),
        control: hex(control),
        control_hover: hex(control_hover),
        inset: hex(inset),
        outline: hex(outline),
        dark,
    }
}

pub const APP_THEMES: [(&str, pal::Palette); 5] = [
    ("Midnight", palette(0x141729, 0x1E2133, 0x1A1D2E, 0x25293D, 0x212538, 0x2A2E44, 0x333852, 0x2A2F47, 0x343B5C, 0x2E324A, 0xE8EAF2, 0x8C91AB, 0x3DD68C, 0xF5B942, 0xFF5C70, 0x5CB8FF, 0xC9CDDB, 0x363B57, 0x41476A, 0x1B1E2F, 0x454B6B, true)),
    ("Graphite", palette(0x151517, 0x1D1D20, 0x19191C, 0x252529, 0x212124, 0x2A2A2F, 0x34343A, 0x2D2D32, 0x3A3A43, 0x2F2F35, 0xEAEAEC, 0x94949C, 0x34C77B, 0xF0B03C, 0xF25767, 0x64B5F6, 0xCFCFD4, 0x3A3A41, 0x46464E, 0x17171A, 0x4A4A53, true)),
    ("Fjord", palette(0x22272F, 0x2B313C, 0x272C36, 0x333A47, 0x2F3541, 0x38404E, 0x414A5B, 0x3B4352, 0x4A5469, 0x3A4252, 0xECEFF4, 0x9BA4B5, 0xA3BE8C, 0xEBCB8B, 0xD8707A, 0x88C0D0, 0xD8DEE9, 0x465064, 0x515C73, 0x242931, 0x586379, true)),
    ("Daylight", palette(0xE6E9EF, 0xF4F5F8, 0xECEEF3, 0xFFFFFF, 0xF0F2F6, 0xFFFFFF, 0xEDF0F6, 0xE7EAF1, 0xD9E3F5, 0xD9DDE5, 0x1D2230, 0x687086, 0x1C9A58, 0xB06F12, 0xD5384D, 0x2F80ED, 0x5B6275, 0xF4F6FA, 0xE5E9F1, 0xFFFFFF, 0xC5CBD7, false)),
    ("High contrast", palette(0x000000, 0x000000, 0x000000, 0x000000, 0x000000, 0x0A0A0A, 0x2B2B2B, 0x242424, 0x303A5C, 0xB0B0B0, 0xFFFFFF, 0xDADADA, 0x4DF29B, 0xFFD84D, 0xFF8A96, 0x8CCBFF, 0xFFFFFF, 0x1C1C1C, 0x3A3A3A, 0x000000, 0xFFFFFF, true)),
];

pub fn theme_palette(theme: usize, accent: [u8; 3]) -> pal::Palette {
    let mut p = APP_THEMES[theme.min(APP_THEMES.len() - 1)].1;
    p.accent = Color32::from_rgb(accent[0], accent[1], accent[2]);
    p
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
    let key = egui::Id::unique("burrow-style-installed");
    if ctx.data(|d| d.get_temp::<bool>(key).unwrap_or(false)) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, true));
    install_fonts(ctx);
    ctx.add_plugin(crate::a11y::Helper::default());
    apply_theme(ctx, 0, ACCENTS[0].1, 1.0);
}

pub fn apply_theme(ctx: &egui::Context, theme: usize, accent: [u8; 3], scale: f32) {
    let p = theme_palette(theme, accent);
    pal::set(&p);
    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.inset;
    v.faint_bg_color = p.panel2;
    v.window_stroke = Stroke::new(1.0_f32, p.line);
    v.selection.bg_fill = p.accent.gamma_multiply(if p.dark { 0.3 } else { 0.22 });
    v.selection.stroke = Stroke::new(1.0_f32, if p.dark { Color32::from_rgb(0xD6, 0xE8, 0xFF) } else { p.accent });
    v.hyperlink_color = p.accent;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.line);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.noninteractive.bg_fill = p.panel;
    let rail = if p.dark { p.control } else { hex(0xD5DAE3) };
    v.slider_trailing_fill = true;
    v.widgets.inactive.weak_bg_fill = p.control;
    v.widgets.inactive.bg_fill = rail;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.outline);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.hovered.weak_bg_fill = p.control_hover;
    v.widgets.hovered.bg_fill = rail;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent.gamma_multiply(0.7));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, p.text);
    v.widgets.active.weak_bg_fill = p.selected;
    v.widgets.active.bg_fill = p.selected;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.5_f32, p.text);
    v.widgets.open.weak_bg_fill = p.control_hover;
    v.widgets.open.bg_fill = rail;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.outline);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(5);
    }
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.menu_corner_radius = egui::CornerRadius::same(9);
    v.window_shadow = egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }) };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.item_spacing = Vec2::new(8.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.icon_spacing = 6.0;
        s.spacing.menu_margin = egui::Margin::same(8);
        s.spacing.combo_width = 120.0;
        s.spacing.slider_width = 200.0;
        s.spacing.slider_rail_height = 6.0;
        s.spacing.icon_width = 16.0;
        s.spacing.icon_width_inner = 9.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    });
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.set_zoom_factor(scale.clamp(0.8, 1.4));
}

pub fn menu_button<'a, R>(ui: &mut egui::Ui, text: impl egui::IntoAtoms<'a>, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<Option<R>> {
    let config = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, inner) = egui::containers::menu::MenuButton::new(text).config(config).ui(ui, add);
    egui::InnerResponse::new(inner.map(|i| i.inner), response)
}

pub fn context_menu(r: &egui::Response, add: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::context_menu(r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(add);
}

pub fn popup_below(id: egui::Id, r: &egui::Response, close: egui::PopupCloseBehavior, add: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::from_response(r).id(id).open_memory(None).close_behavior(close).show(add);
}

pub fn field(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(Vec2::new(9.0, 6.0))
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
        let fill = if resp.is_pointer_button_down_on() { pal::SELECTED() } else { pal::CARD_HOVER() };
        ui.painter().set(bg, egui::Shape::rect_filled(resp.rect.expand(2.0), 6.0, fill));
        return resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn icon_toggle(ui: &mut egui::Ui, icon: &str, selected: bool, size: Vec2) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.choice(egui::accesskit::Role::Button, icon, selected);
    let t = ui.ctx().animate_bool_with_time(resp.id, selected, 0.12);
    let hovered = resp.hovered();
    let painter = ui.painter();
    if hovered && t < 1.0 {
        painter.rect_filled(rect, 8.0, pal::CARD_HOVER().gamma_multiply(1.0 - t));
    }
    if t > 0.0 {
        painter.rect_filled(rect, 8.0, pal::ACCENT().gamma_multiply(0.16 * t));
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, pal::ACCENT().gamma_multiply(0.38 * t)), egui::StrokeKind::Inside);
    }
    let idle = if hovered { pal::TEXT() } else { pal::MUTED() };
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(15.0), idle.lerp_to_gamma(pal::ACCENT(), t));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn danger_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER())
}

pub fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(pal::on(pal::ACCENT()))).fill(pal::ACCENT())
}

pub fn avatar(ui: &mut egui::Ui, text: &str, color: Color32, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, size * 0.25, color);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(size * 0.42), pal::on(color));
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
    ui.painter().rect_filled(rect, 12.0, pal::CARD());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(26.0), pal::TEXT());
}

fn card_details(h: &Host) -> String {
    if h.tags.is_empty() {
        h.target()
    } else {
        format!("{} · {}", h.target(), h.tags.join(", "))
    }
}

fn card_body(ui: &egui::Ui, h: &Host, rect: Rect, over: bool, right: f32) {
    ui.painter().rect_filled(rect, 8.0, if over { pal::CARD_HOVER() } else { pal::CARD() });
    if pal::STRONG() {
        ui.painter().rect_stroke(rect, 8.0, (1.0, pal::LINE()), egui::StrokeKind::Inside);
    }
    let icon = Rect::from_min_size(rect.min + Vec2::new(9.0, 9.0), Vec2::splat(36.0));
    let bg = host_color(h);
    ui.painter().rect_filled(icon, 8.0, bg);
    ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, h.initials(), egui::FontId::proportional(14.5), pal::on(bg));
    let x = icon.right() + 10.0;
    let clip = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(right, rect.bottom()));
    let p = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
    let star = if h.favorite { format!("{}  ", egui_phosphor::regular::STAR) } else { String::new() };
    let name_room = if h.production { (right - x - 42.0).max(20.0) } else { (right - x).max(20.0) };
    let mut job = egui::text::LayoutJob::simple_singleline(format!("{star}{}", h.display_name()), egui::FontId::proportional(14.0), pal::TEXT());
    job.wrap = egui::text::TextWrapping::truncate_at_width(name_room);
    let galley = p.layout_job(job);
    let name_w = galley.size().x;
    p.galley(Pos2::new(x, rect.top() + 18.0 - galley.size().y / 2.0), galley, pal::TEXT());
    if h.production && x + name_w + 6.0 + 34.0 <= right + 2.0 {
        let tag = Rect::from_min_size(Pos2::new(x + name_w + 6.0, rect.top() + 11.0), Vec2::new(34.0, 14.0));
        p.rect_filled(tag, 4.0, pal::DANGER());
        p.text(tag.center(), egui::Align2::CENTER_CENTER, "PROD", egui::FontId::proportional(8.5), pal::on(pal::DANGER()));
    }
    p.text(Pos2::new(x, rect.top() + 37.0), egui::Align2::LEFT_CENTER, card_details(h), egui::FontId::proportional(11.5), pal::MUTED());
}

pub fn spoken(h: &Host) -> String {
    format!("{}, {}{}", h.display_name(), h.target(), if h.production { ", production" } else { "" })
}

pub fn host_pick(ui: &mut egui::Ui, h: &Host, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::click());
    let resp = resp.button(&spoken(h));
    card_body(ui, h, rect, resp.hovered(), rect.right() - 10.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub const CARD_HEIGHT: f32 = 54.0;
const NEAR: f32 = 200.0;

pub fn far(ui: &mut egui::Ui, height: f32) -> bool {
    let (top, clip) = (ui.next_widget_position().y, ui.clip_rect());
    let far = top + height < clip.top() - NEAR || top - height > clip.bottom() + NEAR;
    if far {
        ui.allocate_space(Vec2::new(ui.available_width(), height));
    }
    far
}

pub fn only_near(ui: &mut egui::Ui, id: egui::Id, draw: impl FnOnce(&mut egui::Ui)) {
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    if known.is_some_and(|h| far(ui, h)) {
        return;
    }
    let height = ui.scope(draw).response.rect.height();
    if known != Some(height) {
        ui.data_mut(|d| d.insert_temp(id, height));
    }
}

pub fn host_card(ui: &mut egui::Ui, h: &Host, width: f32, picked: bool) -> HostCard {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, CARD_HEIGHT), Sense::click());
    let resp = resp.button(&spoken(h));
    let over = ui.rect_contains_pointer(rect);
    let button = |n: f32| Rect::from_center_size(Pos2::new(rect.right() - 20.0 - n * 28.0, rect.center().y), Vec2::splat(26.0));
    card_body(ui, h, rect, over, button(1.0).left() - 4.0);
    if picked {
        ui.painter().rect_stroke(rect, 8.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
    }
    let files = ui.interact(button(1.0), resp.id.with("files"), Sense::click()).button(&format!("Files of {}", h.display_name()));
    let more = ui.interact(button(0.0), resp.id.with("more"), Sense::click()).button(&format!("More actions for {}", h.display_name()));
    for (r, icon) in [(&files, egui_phosphor::regular::FOLDER), (&more, egui_phosphor::regular::DOTS_THREE_VERTICAL)] {
        if r.hovered() {
            ui.painter().rect_filled(r.rect, 6.0, pal::SELECTED());
        }
        let color = if r.hovered() { pal::TEXT() } else { pal::MUTED() };
        ui.painter().text(r.rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(16.0), color);
    }
    let sub = card_details(h);
    let files = files.on_hover_text("Browse files").on_hover_cursor(egui::CursorIcon::PointingHand);
    let more = more.on_hover_text("More actions").on_hover_cursor(egui::CursorIcon::PointingHand);
    let agents = if h.agent_access { "" } else { "\nAI agents are blocked on this server" };
    let open = resp.on_hover_text(format!("{sub}\nClick to open a terminal{agents}")).on_hover_cursor(egui::CursorIcon::PointingHand);
    HostCard { files: files.clicked(), open, more }
}

pub fn compact(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() < 1400.0
}

pub fn short(ctx: &egui::Context) -> bool {
    ctx.content_rect().height() < 760.0
}

pub fn title_tab(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let size = if compact(ui.ctx()) { 16.0 } else { 18.0 };
    let color = if selected { pal::TEXT() } else { pal::MUTED() };
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(size), color);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + Vec2::new(4.0, 10.0), Sense::click());
    let resp = resp.choice(egui::accesskit::Role::Tab, text, selected);
    let color = if resp.hovered() { pal::TEXT() } else { color };
    ui.painter().galley_with_override_text_color(Pos2::new(rect.left() + 2.0, rect.center().y - galley.size().y / 2.0 - 1.0), galley, color);
    if selected {
        ui.painter().rect_filled(Rect::from_min_max(Pos2::new(rect.left() + 2.0, rect.bottom() - 3.0), Pos2::new(rect.right() - 2.0, rect.bottom() - 1.0)), 1.0, pal::ACCENT());
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub struct HostCard {
    pub open: egui::Response,
    pub files: bool,
    pub more: egui::Response,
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
        let bg = host_color(host);
        ui.painter().rect_filled(rect, 9.0, bg);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, host.initials(), egui::FontId::proportional(16.0), pal::on(bg));
        ui.vertical(|ui| {
            ui.label(RichText::new(host.display_name()).strong().color(pal::TEXT()));
            ui.label(RichText::new(format!("SSH {}", host.target())).size(12.0).color(pal::MUTED()));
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
    ui.painter().line_segment([a, b], Stroke::new(3.0_f32, pal::LINE()));
    let (frac, color) = if error.is_some() {
        (1.0, pal::DANGER())
    } else if connecting {
        (1.0 - (-elapsed / 2.5).exp() * 0.95, pal::ACCENT())
    } else {
        (1.0, pal::OK())
    };
    ui.painter().line_segment([a, a + (b - a) * frac], Stroke::new(3.0_f32, color));
    ui.painter().circle_filled(a, 11.0, pal::ACCENT());
    ui.painter().text(a, egui::Align2::CENTER_CENTER, "\u{E2DE}", egui::FontId::proportional(11.0), pal::on(pal::ACCENT()));
    let b_fill = if frac >= 1.0 && error.is_none() { pal::ACCENT() } else { pal::CARD_HOVER() };
    ui.painter().circle_filled(b, 11.0, b_fill);
    ui.painter().text(b, egui::Align2::CENTER_CENTER, ">_", egui::FontId::monospace(9.0), if frac >= 1.0 && error.is_none() { pal::on(b_fill) } else { pal::TEXT() });
    ui.add_space(10.0);
    if let Some(e) = error {
        egui::Frame::new().fill(pal::DANGER().gamma_multiply(0.15)).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(e).color(pal::TEXT()));
        });
        ui.add_space(8.0);
    } else if connecting {
        ui.label(RichText::new("Connecting…").color(pal::MUTED()));
    }
    if *show_log {
        egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("connect-log").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
                for l in log {
                    ui.label(RichText::new(l).monospace().size(11.5).color(pal::MUTED()));
                }
            });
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
                if ui.button("Edit server").clicked() {
                    out.edit = true;
                }
            });
        }
    });
}

pub fn prod_badge(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 16.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, pal::DANGER());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "PROD", egui::FontId::proportional(10.0), pal::on(pal::DANGER()));
    resp.on_hover_text("Production server")
}

pub fn server_name(h: &crate::model::Host) -> egui::WidgetText {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::proportional(14.0);
    job.append(&h.display_name(), 0.0, egui::TextFormat::simple(font, pal::TEXT()));
    if h.production {
        job.append("  PROD", 0.0, egui::TextFormat::simple(egui::FontId::proportional(10.0), pal::DANGER()));
    }
    job.into()
}

pub fn server_pick(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, width: f32, hosts: &[crate::model::Host], value: &mut String) -> egui::Response {
    let current = hosts.iter().find(|h| h.id == *value).map_or_else(|| "Pick a server".into(), server_name);
    let before = value.clone();
    let mut r = egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(current)
        .show_ui(ui, |ui| {
            for h in hosts {
                ui.selectable_value(value, h.id.clone(), server_name(h));
            }
        })
        .response
        .on_hover_text("Server");
    if *value != before {
        r.mark_changed();
    }
    r
}

pub fn only_server(hosts: &[crate::model::Host]) -> String {
    match hosts {
        [h] => h.id.clone(),
        _ => String::new(),
    }
}

pub fn tile(ui: &mut egui::Ui, size: Vec2, icon: &str, title: &str, text: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.choice(egui::accesskit::Role::RadioButton, title, on).on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if on { pal::SELECTED() } else if resp.hovered() { pal::CARD_HOVER() } else { pal::CARD() };
    ui.painter().rect_filled(rect, 10.0, fill);
    let edge = if on { (1.5, pal::ACCENT()) } else { (1.0, pal::LINE()) };
    ui.painter().rect_stroke(rect, 10.0, edge, egui::StrokeKind::Inside);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.text(rect.left_top() + Vec2::new(12.0, 20.0), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(16.0), pal::ACCENT());
    p.text(rect.left_top() + Vec2::new(36.0, 20.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.5), pal::TEXT());
    let g = p.layout(text.to_string(), egui::FontId::proportional(11.5), pal::MUTED(), size.x - 24.0);
    p.galley(rect.left_top() + Vec2::new(12.0, 36.0), g, pal::MUTED());
    resp
}

pub fn menu_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(10.5).strong().color(pal::MUTED()));
}

pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(15.0).color(pal::TEXT()));
}

/// Rounded card frame.
pub fn card_frame() -> egui::Frame {
    let (edge, margin) = if pal::STRONG() { (Stroke::new(1.0_f32, pal::LINE()), 13.0) } else { (Stroke::NONE, 14.0) };
    egui::Frame::new().fill(pal::CARD()).stroke(edge).corner_radius(10.0).inner_margin(margin)
}

fn plain_markdown(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close) = chars[i..].iter().position(|c| *c == ']').map(|p| p + i) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close..].iter().position(|c| *c == ')').map(|p| p + close) {
                        out.extend(&chars[i + 1..close]);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.replace("**", "").replace("__", "").replace('`', "")
}

pub fn markdown(ui: &mut egui::Ui, text: &str) {
    for line in text.lines() {
        let t = line.trim_end();
        let tt = t.trim_start();
        if tt.is_empty() {
            ui.add_space(4.0);
            continue;
        }
        if let Some(h) = tt.strip_prefix("### ").or_else(|| tt.strip_prefix("## ")).or_else(|| tt.strip_prefix("# ")) {
            ui.add_space(4.0);
            ui.label(RichText::new(plain_markdown(h)).strong().size(13.5).color(pal::TEXT()));
            continue;
        }
        let indent = (t.len() - tt.len()) as f32;
        if let Some(b) = tt.strip_prefix("- ").or_else(|| tt.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.add_space(4.0 + indent * 5.0);
                ui.label(RichText::new("•").color(pal::ACCENT()));
                ui.add(egui::Label::new(RichText::new(plain_markdown(b)).color(pal::TEXT())).wrap());
            });
            continue;
        }
        ui.add(egui::Label::new(RichText::new(plain_markdown(tt)).color(pal::TEXT())).wrap());
    }
}

pub fn slider(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32) -> egui::Response {
    let size = Vec2::new(ui.spacing().slider_width, 24.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let pad = 9.0;
    let (x0, x1) = (rect.left() + pad, rect.right() - pad);
    if resp.is_pointer_button_down_on() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let t = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            let mut v = lo + t * (hi - lo);
            if step > 0.0 {
                v = (v / step).round() * step;
            }
            let v = v.clamp(lo, hi);
            if (v - *value).abs() > f32::EPSILON {
                *value = v;
                resp.mark_changed();
            }
        }
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
    }
    if resp.hovered() || resp.has_focus() {
        let hovered = resp.hovered();
        let delta = ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowRight) || (hovered && i.key_pressed(egui::Key::ArrowUp)) {
                1.0
            } else if i.key_pressed(egui::Key::ArrowLeft) || (hovered && i.key_pressed(egui::Key::ArrowDown)) {
                -1.0
            } else {
                0.0
            }
        });
        if delta != 0.0 {
            let s = if step > 0.0 { step } else { (hi - lo) / 100.0 };
            *value = (*value + delta * s).clamp(lo, hi);
            resp.mark_changed();
        }
    }
    resp.widget_info(|| egui::WidgetInfo { value: Some(*value as f64), ..egui::WidgetInfo::new(egui::accesskit::Role::Slider) });
    let t = if hi > lo { ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
    let cy = rect.center().y;
    let cx = x0 + t * (x1 - x0);
    let painter = ui.painter();
    let rail = Rect::from_min_max(Pos2::new(x0, cy - 3.0), Pos2::new(x1, cy + 3.0));
    painter.rect_filled(rail, 3.0, pal::MUTED().gamma_multiply(0.35));
    painter.rect_filled(Rect::from_min_max(rail.min, Pos2::new(cx, rail.max.y)), 3.0, pal::ACCENT());
    let active = resp.hovered() || resp.dragged();
    let r = if active { 8.5 } else { 7.5 };
    let c = Pos2::new(cx, cy);
    painter.circle_filled(c + Vec2::new(0.0, 1.0), r + 1.0, Color32::from_black_alpha(60));
    painter.circle_filled(c, r, Color32::WHITE);
    painter.circle_stroke(c, r, Stroke::new(2.0_f32, pal::ACCENT()));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn slider_row(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32, text: impl Fn(f32) -> String) -> egui::Response {
    ui.horizontal(|ui| {
        let r = slider(ui, value, range, step);
        ui.add_sized([54.0, 22.0], egui::Label::new(RichText::new(text(*value)).monospace().size(12.5).color(pal::MUTED())));
        r
    })
    .inner
}
