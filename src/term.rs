//! Terminal view: draws a vt100 screen with egui and turns keys/mouse into bytes.

use crate::ssh::TermSession;
use egui::{Color32, FontId, Key, Pos2, Rect, Sense, Vec2};

#[derive(Clone)]
pub struct Theme {
    pub name: &'static str,
    pub bg: Color32,
    pub fg: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    pub palette: [Color32; 16],
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub fn themes() -> Vec<Theme> {
    vec![
        Theme {
            name: "Midnight",
            bg: c(0x141729),
            fg: c(0xE6E8F0),
            cursor: c(0xF2F2F2),
            selection: Color32::from_rgba_unmultiplied(80, 130, 255, 90),
            palette: [
                c(0x23263A), c(0xF2546E), c(0x4FD18B), c(0xF5C451), c(0x5B9BFF), c(0xC77DFF), c(0x43D3E0), c(0xD6D9E6),
                c(0x5A6080), c(0xFF7A8F), c(0x7EE6A8), c(0xFFDA7A), c(0x8AB8FF), c(0xDCA6FF), c(0x7DE8F0), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Graphite",
            bg: c(0x1C1C1E),
            fg: c(0xDDDDDD),
            cursor: c(0xFFCC00),
            selection: Color32::from_rgba_unmultiplied(255, 204, 0, 60),
            palette: [
                c(0x2C2C2E), c(0xFF453A), c(0x32D74B), c(0xFFD60A), c(0x0A84FF), c(0xBF5AF2), c(0x64D2FF), c(0xC7C7CC),
                c(0x636366), c(0xFF6961), c(0x5BE37A), c(0xFFE04D), c(0x409CFF), c(0xDA8FFF), c(0x8EDFFF), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Forest",
            bg: c(0x0F1A14),
            fg: c(0xCFE8D6),
            cursor: c(0x7CFFB2),
            selection: Color32::from_rgba_unmultiplied(124, 255, 178, 60),
            palette: [
                c(0x1B2B22), c(0xE06C75), c(0x7CFFB2), c(0xE5C07B), c(0x61AFEF), c(0xC678DD), c(0x56B6C2), c(0xABB2BF),
                c(0x3E5446), c(0xFF8A94), c(0xA5FFCB), c(0xFFD899), c(0x8CC8FF), c(0xE0A3F0), c(0x86D3DC), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Dusk",
            bg: c(0x1E1B2E),
            fg: c(0xE4DFF5),
            cursor: c(0xF5A8FF),
            selection: Color32::from_rgba_unmultiplied(190, 140, 255, 70),
            palette: [
                c(0x2A2640), c(0xFF6E8A), c(0x8EE6A1), c(0xF7D48B), c(0x8FA8FF), c(0xD79BFF), c(0x7FE0E6), c(0xCFC8E6),
                c(0x56507A), c(0xFF94AA), c(0xB0F2BE), c(0xFFE3AA), c(0xB2C3FF), c(0xE7BEFF), c(0xA6EDF1), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Ocean",
            bg: c(0x0E1A24),
            fg: c(0xCFE3F0),
            cursor: c(0x5CC8FF),
            selection: Color32::from_rgba_unmultiplied(92, 200, 255, 60),
            palette: [
                c(0x16283A), c(0xF07178), c(0x4FD1A5), c(0xF2C66D), c(0x4FA8FF), c(0xB48EFF), c(0x3FD7E5), c(0xB8CCDA),
                c(0x3B5468), c(0xFF8F95), c(0x7FE3C0), c(0xFFDA94), c(0x82C2FF), c(0xCBB0FF), c(0x7AE6EF), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Ember",
            bg: c(0x1C1512),
            fg: c(0xEBDDD0),
            cursor: c(0xFFB86B),
            selection: Color32::from_rgba_unmultiplied(255, 160, 90, 60),
            palette: [
                c(0x2B211C), c(0xF26D5B), c(0xB8D47A), c(0xF5B84E), c(0x7DA8E8), c(0xD98FC7), c(0x7CCFBF), c(0xD8C8B8),
                c(0x5C4A40), c(0xFF8C7A), c(0xCFE59C), c(0xFFCD78), c(0xA3C2F2), c(0xEBB0DD), c(0xA0E0D3), c(0xFFF8F0),
            ],
        },
        Theme {
            name: "Mono",
            bg: c(0x111111),
            fg: c(0xD4D4D4),
            cursor: c(0xFFFFFF),
            selection: Color32::from_rgba_unmultiplied(255, 255, 255, 50),
            palette: [
                c(0x1E1E1E), c(0xE5E5E5), c(0xBDBDBD), c(0xDADADA), c(0xA8A8A8), c(0xC4C4C4), c(0xB0B0B0), c(0xD4D4D4),
                c(0x5A5A5A), c(0xFFFFFF), c(0xD8D8D8), c(0xF0F0F0), c(0xC8C8C8), c(0xE0E0E0), c(0xCCCCCC), c(0xFFFFFF),
            ],
        },
        Theme {
            name: "Paper (light)",
            bg: c(0xFAFAF7),
            fg: c(0x2B2B2B),
            cursor: c(0x2B6CFF),
            selection: Color32::from_rgba_unmultiplied(43, 108, 255, 60),
            palette: [
                c(0x2B2B2B), c(0xC92A2A), c(0x2B8A3E), c(0xB7791F), c(0x1C5FD4), c(0x8E3FC9), c(0x0F8A99), c(0xBFBFBF),
                c(0x6B6B6B), c(0xE03131), c(0x37B24D), c(0xD9A31A), c(0x3B7BFF), c(0xAE5FE6), c(0x15AABF), c(0x8A8A8A),
            ],
        },
    ]
}

fn idx_color(i: u8, t: &Theme) -> Color32 {
    match i {
        0..=15 => t.palette[i as usize],
        16..=231 => {
            let i = i - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(lv(i / 36), lv((i / 6) % 6), lv(i % 6))
        }
        _ => {
            let g = 8 + (i - 232) * 10;
            Color32::from_rgb(g, g, g)
        }
    }
}

fn to_color(col: vt100::Color, t: &Theme, fg: bool, bold: bool) -> Color32 {
    match col {
        vt100::Color::Default => {
            if fg {
                t.fg
            } else {
                t.bg
            }
        }
        vt100::Color::Idx(i) => {
            let i = if fg && bold && i < 8 { i + 8 } else { i };
            idx_color(i, t)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// A small fake terminal drawn with `theme` and `font_size`, for the settings page.
pub fn preview(ui: &mut egui::Ui, theme: &Theme, font_size: f32) {
    let font = FontId::monospace(font_size);
    let line_h = ui.fonts(|f| f.row_height(&font));
    let cell_w = ui.fonts(|f| f.glyph_width(&font, 'M'));
    let p = &theme.palette;
    let (green, blue, red, yellow, dim) = (p[2], p[4], p[1], p[3], p[8]);
    let fg = theme.fg;
    let lines: [&[(&str, Color32)]; 7] = [
        &[("deploy@web", green), (":", fg), ("~/app", blue), ("$ ", fg), ("ls -la", fg)],
        &[("drwxr-xr-x  4 deploy  128 Nov 26 ", fg), ("src", blue)],
        &[("-rw-r--r--  1 deploy  2.1K Nov 26 ", fg), ("README.md", fg)],
        &[("deploy@web", green), (":", fg), ("~/app", blue), ("$ ", fg), ("git status", fg)],
        &[("On branch ", fg), ("main", yellow)],
        &[("  modified:   ", fg), ("src/main.rs", red)],
        &[("# changes apply to every open terminal", dim)],
    ];
    let height = line_h * lines.len() as f32 + 24.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, theme.bg);
    let mut y = rect.top() + 12.0;
    for (i, spans) in lines.iter().enumerate() {
        let mut x = rect.left() + 14.0;
        for (text, color) in spans.iter() {
            painter.text(Pos2::new(x, y), egui::Align2::LEFT_TOP, *text, font.clone(), *color);
            x += text.chars().count() as f32 * cell_w;
        }
        if i == 3 {
            painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell_w, line_h)), 1.0, theme.cursor.gamma_multiply(0.85));
        }
        y += line_h;
    }
}

#[derive(Default)]
pub struct TermView {
    pub scroll: usize,
    pub scroll_acc: f32,
    pub sel_start: Option<(u16, u16)>,
    pub sel_end: Option<(u16, u16)>,
    pub focus_next: bool,
    pub typed: String,
    pub enter_at: Option<std::time::Instant>,
    pub after_enter: Vec<u8>,
}

impl TermView {
    fn selection(&self) -> Option<((u16, u16), (u16, u16))> {
        let (a, b) = (self.sel_start?, self.sel_end?);
        if a == b {
            return None;
        }
        Some(if a <= b { (a, b) } else { (b, a) })
    }
}

pub struct TermResult {
    /// Bytes the user typed (the caller sends them, possibly to many sessions).
    pub input: Vec<u8>,
    pub copied: Option<String>,
    pub paste_to_confirm: Option<String>,
    pub held: Option<Held>,
    pub explain: Option<String>,
}

pub struct Held {
    pub send: Vec<u8>,
    pub command: String,
    pub reasons: Vec<&'static str>,
}

#[derive(Clone, Copy)]
pub struct TermOpts {
    pub copy_on_select: bool,
    pub confirm_paste: bool,
    pub guard: bool,
    pub ai: bool,
    pub cursor: crate::model::CursorStyle,
    pub blink: bool,
    pub line_height: f32,
    pub frozen: bool,
}

impl TermOpts {
    pub fn from_settings(s: &crate::model::Settings) -> TermOpts {
        TermOpts {
            copy_on_select: s.copy_on_select,
            confirm_paste: s.confirm_paste,
            guard: false,
            ai: false,
            cursor: s.cursor_style,
            blink: s.cursor_blink,
            line_height: s.line_height,
            frozen: false,
        }
    }
}

pub fn input_line(screen: &vt100::Screen) -> String {
    let (rows, cols) = screen.size();
    let (row, _) = screen.cursor_position();
    let mut start = row;
    while start > 0 && screen.row_wrapped(start - 1) {
        start -= 1;
    }
    let mut end = row;
    while end + 1 < rows && screen.row_wrapped(end) {
        end += 1;
    }
    let mut s = String::new();
    for r in start..=end {
        s.push_str(&screen.contents_between(r, 0, r, cols));
    }
    s
}


fn key_bytes(key: Key, m: egui::Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let arrow = |ch: char| {
        if m.ctrl {
            format!("\x1b[1;5{ch}")
        } else if m.shift {
            format!("\x1b[1;2{ch}")
        } else if m.alt {
            format!("\x1b[1;3{ch}")
        } else if app_cursor {
            format!("\x1bO{ch}")
        } else {
            format!("\x1b[{ch}")
        }
    };
    let s: String = match key {
        Key::Enter => "\r".into(),
        Key::Backspace => {
            if m.ctrl {
                "\x17".into()
            } else {
                "\x7f".into()
            }
        }
        Key::Tab => {
            if m.shift {
                "\x1b[Z".into()
            } else {
                "\t".into()
            }
        }
        Key::Escape => "\x1b".into(),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => {
            if app_cursor {
                "\x1bOH".into()
            } else {
                "\x1b[H".into()
            }
        }
        Key::End => {
            if app_cursor {
                "\x1bOF".into()
            } else {
                "\x1b[F".into()
            }
        }
        Key::PageUp => "\x1b[5~".into(),
        Key::PageDown => "\x1b[6~".into(),
        Key::Insert => "\x1b[2~".into(),
        Key::Delete => "\x1b[3~".into(),
        Key::F1 => "\x1bOP".into(),
        Key::F2 => "\x1bOQ".into(),
        Key::F3 => "\x1bOR".into(),
        Key::F4 => "\x1bOS".into(),
        Key::F5 => "\x1b[15~".into(),
        Key::F6 => "\x1b[17~".into(),
        Key::F7 => "\x1b[18~".into(),
        Key::F8 => "\x1b[19~".into(),
        Key::F9 => "\x1b[20~".into(),
        Key::F10 => "\x1b[21~".into(),
        Key::F11 => "\x1b[23~".into(),
        Key::F12 => "\x1b[24~".into(),
        _ => {
            if m.ctrl && !m.shift {
                let name = key.name();
                if name.len() == 1 {
                    let ch = name.chars().next().unwrap().to_ascii_lowercase();
                    if ch.is_ascii_lowercase() {
                        return Some(vec![(ch as u8) - b'a' + 1]);
                    }
                    match ch {
                        '[' => return Some(vec![0x1b]),
                        '\\' => return Some(vec![0x1c]),
                        ']' => return Some(vec![0x1d]),
                        _ => {}
                    }
                }
                if key == Key::Space {
                    return Some(vec![0]);
                }
            }
            if m.alt && !m.ctrl {
                let name = key.name();
                if name.len() == 1 {
                    let ch = name.chars().next().unwrap().to_ascii_lowercase();
                    return Some(vec![0x1b, ch as u8]);
                }
            }
            return None;
        }
    };
    Some(s.into_bytes())
}

pub fn replies(data: &[u8], screen: &vt100::Screen) -> Vec<u8> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(pos) = data[i..].iter().position(|&b| b == 0x1b) {
        let rest = &data[i + pos..];
        if rest.starts_with(b"\x1b[6n") {
            let (r, c) = screen.cursor_position();
            out.extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
        } else if rest.starts_with(b"\x1b[5n") {
            out.extend_from_slice(b"\x1b[0n");
        } else if rest.starts_with(b"\x1b[c") || rest.starts_with(b"\x1b[0c") {
            out.extend_from_slice(b"\x1b[?1;2c");
        }
        i += pos + 1;
    }
    out
}

pub fn show(
    ui: &mut egui::Ui,
    sess: &TermSession,
    view: &mut TermView,
    theme: &Theme,
    font_size: f32,
    opts: TermOpts,
) -> TermResult {
    let TermOpts { copy_on_select, confirm_paste, guard, ai, frozen, .. } = opts;
    let mut out = TermResult { input: vec![], copied: None, paste_to_confirm: None, held: None, explain: None };
    let rect = ui.available_rect_before_wrap();
    let id = ui.id().with(("term", sess.id));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme.bg);

    let font = FontId::monospace(font_size);
    let cell_w = ui.fonts(|f| f.glyph_width(&font, 'M')).max(1.0);
    let row_h = ui.fonts(|f| f.row_height(&font)).max(1.0);
    let cell_h = (row_h * opts.line_height.clamp(1.0, 2.0)).round();
    let text_dy = ((cell_h - row_h) / 2.0).floor();
    let pad = Vec2::new(10.0, 6.0);
    let inner = rect.shrink2(pad);
    let cols = ((inner.width() / cell_w).floor() as u16).max(10);
    let rows = ((inner.height() / cell_h).floor() as u16).max(2);

    if resp.clicked() || resp.drag_started() || view.focus_next {
        resp.request_focus();
        view.focus_next = false;
    }
    let focused = resp.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }

    let to_cell = |p: Pos2| -> (u16, u16) {
        let col = ((p.x - inner.left()) / cell_w).floor().clamp(0.0, cols as f32 - 1.0) as u16;
        let row = ((p.y - inner.top()) / cell_h).floor().clamp(0.0, rows as f32 - 1.0) as u16;
        (row, col)
    };

    let mut parser = sess.parser.lock().unwrap();
    if parser.screen().size() != (rows, cols) {
        parser.set_size(rows, cols);
        let _ = sess.tx.send(crate::ssh::TermCmd::Resize(cols, rows));
    }

    // ----- mouse: selection and scrolling -----
    if resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            view.sel_start = Some(to_cell(p));
            view.sel_end = view.sel_start;
        }
    }
    if resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            view.sel_end = Some(to_cell(p));
        }
    }
    if resp.double_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let (r, c0) = to_cell(p);
            let screen = parser.screen();
            let is_word = |c: u16| {
                screen
                    .cell(r, c)
                    .map(|x| {
                        let s = x.contents();
                        !s.is_empty() && !s.chars().all(|ch| ch.is_whitespace())
                    })
                    .unwrap_or(false)
            };
            if is_word(c0) {
                let mut a = c0;
                while a > 0 && is_word(a - 1) {
                    a -= 1;
                }
                let mut b = c0;
                while b + 1 < cols && is_word(b + 1) {
                    b += 1;
                }
                view.sel_start = Some((r, a));
                view.sel_end = Some((r, b + 1));
            }
        }
    } else if resp.clicked() {
        view.sel_start = None;
        view.sel_end = None;
    }

    if resp.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            view.scroll_acc += dy / cell_h;
            let lines = view.scroll_acc.trunc() as i32;
            view.scroll_acc -= lines as f32;
            if lines != 0 {
                let mode = parser.screen().mouse_protocol_mode();
                if mode != vt100::MouseProtocolMode::None {
                    let (row, col) = ui.input(|i| i.pointer.hover_pos()).map(&to_cell).unwrap_or((0, 0));
                    let button: u32 = if lines > 0 { 64 } else { 65 };
                    for _ in 0..lines.unsigned_abs().min(10) {
                        if parser.screen().mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr {
                            out.input.extend_from_slice(format!("\x1b[<{button};{};{}M", col + 1, row + 1).as_bytes());
                        } else {
                            out.input.extend_from_slice(&[0x1b, b'[', b'M', (32 + button) as u8, (33 + col.min(222)) as u8, (33 + row.min(222)) as u8]);
                        }
                    }
                } else if parser.screen().alternate_screen() {
                    let k = if lines > 0 { "\x1b[A" } else { "\x1b[B" };
                    for _ in 0..lines.unsigned_abs().min(10) {
                        out.input.extend_from_slice(k.as_bytes());
                    }
                } else {
                    view.scroll = (view.scroll as i32 + lines).max(0) as usize;
                }
            }
        }
    }

    // ----- draw -----
    parser.set_scrollback(view.scroll);
    view.scroll = parser.screen().scrollback();
    let screen = parser.screen();
    let sel = view.selection();
    let in_sel = |r: u16, c: u16| -> bool {
        match sel {
            Some((a, b)) => (r, c) >= a && (r, c) < b,
            None => false,
        }
    };
    for r in 0..rows {
        let y = inner.top() + r as f32 * cell_h;
        let mut run = String::new();
        let mut run_start = 0u16;
        let mut run_color = theme.fg;
        let mut run_underline = false;
        let flush = |run: &mut String, start: u16, color: Color32, underline: bool| {
            if run.trim().is_empty() {
                run.clear();
                return;
            }
            let pos = Pos2::new(inner.left() + start as f32 * cell_w, y + text_dy);
            painter.text(pos, egui::Align2::LEFT_TOP, run.as_str(), font.clone(), color);
            if underline {
                let w = run.chars().count() as f32 * cell_w;
                painter.hline(pos.x..=pos.x + w, pos.y + row_h - 1.5, (1.0, color));
            }
            run.clear();
        };
        let mut c = 0u16;
        while c < cols {
            let Some(cell) = screen.cell(r, c) else { break };
            if cell.is_wide_continuation() {
                c += 1;
                continue;
            }
            let width = if cell.is_wide() { 2 } else { 1 };
            let mut fg = to_color(cell.fgcolor(), theme, true, cell.bold());
            let mut bg = to_color(cell.bgcolor(), theme, false, false);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            let selected = in_sel(r, c);
            let x = inner.left() + c as f32 * cell_w;
            let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell_w * width as f32, cell_h));
            if bg != theme.bg {
                painter.rect_filled(cell_rect, 0.0, bg);
            }
            if selected {
                painter.rect_filled(cell_rect, 0.0, theme.selection);
            }
            let txt = cell.contents();
            let txt = if txt.is_empty() { " " } else { txt.as_str() };
            let simple = txt.len() == 1 && width == 1;
            if simple && fg == run_color && cell.underline() == run_underline && !run.is_empty() {
                run.push_str(txt);
            } else {
                flush(&mut run, run_start, run_color, run_underline);
                if simple {
                    run_start = c;
                    run_color = fg;
                    run_underline = cell.underline();
                    run.push_str(txt);
                } else {
                    // wide or unusual glyph: draw it alone, centred in its cells
                    painter.text(cell_rect.center(), egui::Align2::CENTER_CENTER, txt, font.clone(), fg);
                    run_start = c + width;
                }
            }
            c += width;
        }
        flush(&mut run, run_start, run_color, run_underline);
    }

    // cursor
    if view.scroll == 0 && !screen.hide_cursor() {
        let (cr, cc) = screen.cursor_position();
        let x = inner.left() + cc as f32 * cell_w;
        let y = inner.top() + cr as f32 * cell_h;
        let cr_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell_w, cell_h));
        let shown = !opts.blink || {
            let t = ui.input(|i| i.time);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(530));
            (t * 1.9) as i64 % 2 == 0
        };
        if focused {
            if shown {
                match opts.cursor {
                    crate::model::CursorStyle::Block => {
                        painter.rect_filled(cr_rect, 1.0, theme.cursor.gamma_multiply(0.85));
                        if let Some(cell) = screen.cell(cr, cc) {
                            let t = cell.contents();
                            if !t.is_empty() {
                                painter.text(cr_rect.center(), egui::Align2::CENTER_CENTER, t, font.clone(), theme.bg);
                            }
                        }
                    }
                    crate::model::CursorStyle::Bar => {
                        painter.rect_filled(Rect::from_min_size(cr_rect.min, Vec2::new(2.0, cell_h)), 0.0, theme.cursor);
                    }
                    crate::model::CursorStyle::Underline => {
                        painter.rect_filled(Rect::from_min_size(Pos2::new(x, y + cell_h - 2.0), Vec2::new(cell_w, 2.0)), 0.0, theme.cursor);
                    }
                }
            }
        } else {
            painter.rect_stroke(cr_rect, 1.0, (1.0, theme.cursor), egui::StrokeKind::Inside);
        }
    }
    if view.scroll > 0 {
        let label = format!("{} lines back. Scroll down or type to return", view.scroll);
        let p = Pos2::new(rect.right() - 12.0, rect.top() + 8.0);
        let g = painter.layout_no_wrap(label, FontId::proportional(12.0), Color32::WHITE);
        let r = egui::Align2::RIGHT_TOP.anchor_size(p, g.size()).expand(6.0);
        painter.rect_filled(r, 6.0, Color32::from_black_alpha(170));
        painter.galley(r.min + Vec2::splat(6.0), g, Color32::WHITE);
    }

    let selected_text = sel.map(|(a, b)| screen.contents_between(a.0, a.1, b.0, b.1));
    let app_cursor = screen.application_cursor();
    let bracketed = screen.bracketed_paste();
    parser.set_scrollback(0);
    let guard = guard && !parser.screen().alternate_screen();
    let typed_line = if guard { input_line(parser.screen()) } else { String::new() };
    drop(parser);

    if copy_on_select && resp.drag_stopped() {
        if let Some(t) = &selected_text {
            out.copied = Some(t.clone());
        }
    }

    // ----- context menu -----
    resp.context_menu(|ui| {
        if ui.add_enabled(selected_text.is_some(), egui::Button::new("Copy")).clicked() {
            out.copied = selected_text.clone();
            ui.close_menu();
        }
        if ui.button("Copy whole screen").clicked() {
            out.copied = Some(sess.screen_text());
            ui.close_menu();
        }
        if ui.button("Paste").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            view.focus_next = true;
            ui.close_menu();
        }
        if ui.button("Select all").clicked() {
            view.sel_start = Some((0, 0));
            view.sel_end = Some((rows - 1, cols));
            ui.close_menu();
        }
        if ui.button("Clear screen").clicked() {
            out.input.extend_from_slice(b"clear\r");
            ui.close_menu();
        }
        if ai {
            ui.separator();
            let what = if selected_text.is_some() { "selection" } else { "screen" };
            if ui.button(format!("{}  Explain {what} with AI", egui_phosphor::regular::SPARKLE)).clicked() {
                out.explain = Some(selected_text.clone().unwrap_or_else(|| sess.screen_text()));
                ui.close_menu();
            }
        }
    });

    if let Some(at) = view.enter_at {
        let quiet = sess.last_output.lock().unwrap().elapsed() >= std::time::Duration::from_millis(120);
        let waited = at.elapsed();
        if !guard || (quiet && waited >= std::time::Duration::from_millis(120)) || waited >= std::time::Duration::from_millis(900) {
            view.enter_at = None;
            let mut send = b"\r".to_vec();
            send.append(&mut view.after_enter);
            let typed = std::mem::take(&mut view.typed);
            let command = crate::danger::strip_prompt(&typed_line);
            let on_screen = if guard { crate::danger::check(&command) } else { vec![] };
            let mut reasons = on_screen.clone();
            if guard {
                for r in crate::danger::check(&typed) {
                    if !reasons.contains(&r) {
                        reasons.push(r);
                    }
                }
            }
            if reasons.is_empty() {
                out.input.extend_from_slice(&send);
            } else {
                let shown = if on_screen.is_empty() && !typed.trim().is_empty() { typed.trim().to_string() } else { command };
                out.held = Some(Held { send, command: shown, reasons });
            }
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
    if focused && !frozen {
        let events = ui.input(|i| i.events.clone());
        for ev in events {
            if out.held.is_some() {
                break;
            }
            let mut buf: Vec<u8> = vec![];
            match ev {
                egui::Event::Text(t) => {
                    buf.extend_from_slice(t.as_bytes());
                    if view.enter_at.is_none() {
                        view.typed.push_str(&t);
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    if modifiers.ctrl && modifiers.shift && key == Key::C {
                        out.copied = selected_text.clone();
                        continue;
                    }
                    if key == Key::Enter && !modifiers.any() {
                        if guard && view.enter_at.is_none() {
                            view.enter_at = Some(std::time::Instant::now());
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
                            continue;
                        }
                        if view.enter_at.is_none() {
                            view.typed.clear();
                        }
                    }
                    if view.enter_at.is_none() {
                        match key {
                            Key::Backspace if !modifiers.ctrl => {
                                view.typed.pop();
                            }
                            Key::Escape => view.typed.clear(),
                            Key::U | Key::C | Key::W if modifiers.ctrl => view.typed.clear(),
                            Key::Backspace => view.typed.clear(),
                            _ => {}
                        }
                    }
                    if let Some(b) = key_bytes(key, modifiers, app_cursor) {
                        buf.extend_from_slice(&b);
                    }
                }
                egui::Event::Copy => {
                    if let Some(t) = &selected_text {
                        out.copied = Some(t.clone());
                    } else {
                        buf.push(3);
                        view.typed.clear();
                    }
                }
                egui::Event::Cut => buf.push(0x18),
                egui::Event::Paste(s) => {
                    let s = s.replace("\x1b[200~", "").replace("\x1b[201~", "").replace("\r\n", "\r").replace('\n', "\r");
                    let reasons = if guard { crate::danger::check(&s.replace('\r', "\n")) } else { vec![] };
                    if !reasons.is_empty() {
                        let mut send = vec![];
                        if bracketed {
                            send.extend_from_slice(b"\x1b[200~");
                            send.extend_from_slice(s.as_bytes());
                            send.extend_from_slice(b"\x1b[201~");
                        } else {
                            send.extend_from_slice(s.as_bytes());
                        }
                        out.held = Some(Held { send, command: s.trim_end_matches('\r').replace('\r', "\n"), reasons });
                    } else if !bracketed && confirm_paste && s.trim_end_matches('\r').contains('\r') {
                        out.paste_to_confirm = Some(s);
                    } else {
                        if !s.contains('\r') && view.enter_at.is_none() {
                            view.typed.push_str(&s);
                        }
                        if bracketed {
                            buf.extend_from_slice(b"\x1b[200~");
                            buf.extend_from_slice(s.as_bytes());
                            buf.extend_from_slice(b"\x1b[201~");
                        } else {
                            buf.extend_from_slice(s.as_bytes());
                        }
                    }
                }
                _ => {}
            }
            if view.enter_at.is_some() {
                view.after_enter.extend_from_slice(&buf);
            } else {
                out.input.extend_from_slice(&buf);
            }
        }
        if !out.input.is_empty() || view.enter_at.is_some() {
            view.scroll = 0;
            view.sel_start = None;
            view.sel_end = None;
        }
    }
    if out.copied.is_some() {
        view.sel_start = None;
        view.sel_end = None;
    }
    out
}
