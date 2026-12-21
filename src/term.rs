//! Terminal view: draws a vt100 screen with egui and turns keys/mouse into bytes.

use crate::ssh::TermSession;
use egui::{Color32, FontId, Key, Pos2, Rect, Sense, Vec2};

pub type Parser = vt100::Parser<Dropped>;

#[derive(Default)]
pub struct Dropped {
    pub gone: usize,
    pub marks: crate::blocks::Marks,
}

impl vt100::Callbacks for Dropped {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        if !alternate_screen {
            self.gone += 1;
        }
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"133", kind, rest @ ..] = params else { return };
        if screen.alternate_screen() {
            return;
        }
        let (row, col) = screen.cursor_position();
        let base = self.gone + screen.scrollback_len();
        match *kind {
            b"C" => {
                let mut first = row.saturating_sub(1);
                while first > 0 && screen.row_wrapped(first - 1) {
                    first -= 1;
                }
                let typed: String = (first..row).map(|r| screen.contents_between(r, 0, r, screen.size().1.get())).collect();
                self.marks.starts(base + first as usize, base + row as usize, crate::danger::strip_prompt(&typed));
            }
            b"D" => {
                let code = rest.first().and_then(|c| std::str::from_utf8(c).ok()?.parse().ok());
                self.marks.ends(base + row as usize + usize::from(col > 0), code);
            }
            _ => {}
        }
    }
}

pub fn size(rows: u16, cols: u16) -> (std::num::NonZeroU16, std::num::NonZeroU16) {
    (std::num::NonZeroU16::new(rows.max(2)).unwrap(), std::num::NonZeroU16::new(cols.max(10)).unwrap())
}

pub fn parser(rows: u16, cols: u16, scrollback: usize) -> Parser {
    let (r, c) = size(rows, cols);
    Parser::new_with_callbacks(r, c, scrollback, Dropped::default())
}

pub fn carry_over(sess: &TermSession) -> Parser {
    let mut p = sess.parser.lock();
    let (rows, cols) = p.screen().size();
    let mut old = std::mem::replace(&mut *p, parser(rows.get(), cols.get(), 0));
    old.process(b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b[?25h\x1b[r\x1b[0m\x1b[999B\r\n");
    old.screen_mut().set_scrollback(0);
    old.callbacks_mut().marks.stop();
    old
}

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
    let line_h = ui.fonts_mut(|f| f.row_height(&font));
    let cell_w = ui.fonts_mut(|f| f.glyph_width(&font, 'M'));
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
    sel_start: Option<(usize, u16)>,
    sel_end: Option<(usize, u16)>,
    sel_text: Option<(((usize, u16), (usize, u16)), u64, String)>,
    top_seen: usize,
    pressed: Option<u32>,
    mouse_cell: (u16, u16),
    pub focus_next: bool,
    pub typed: String,
    pub enter_at: Option<std::time::Instant>,
    pub after_enter: Vec<u8>,
    pub find: Find,
    pub menu_link: Option<String>,
    menu_block: Option<crate::blocks::Block>,
    sent_at: Option<std::time::Instant>,
}

#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub query: String,
    pub focus: bool,
    pub hits: Vec<(usize, u16, u16)>,
    pub at: usize,
    pub max: usize,
    searched: Option<(String, u64)>,
    read: Searched,
    searched_at: Option<std::time::Instant>,
    jump: bool,
}

impl TermView {
    pub fn focused() -> TermView {
        TermView { focus_next: true, ..Default::default() }
    }

    fn selection(&self) -> Option<((usize, u16), (usize, u16))> {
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
    pub ran: Option<String>,
    pub open_link: Option<String>,
    pub open_files: bool,
    pub download: Option<String>,
    pub focused: bool,
}

pub struct Held {
    pub send: Vec<u8>,
    pub command: String,
    pub reasons: Vec<&'static str>,
}

#[derive(Clone, Copy)]
pub struct TermOpts<'a> {
    pub suggest: Option<&'a dyn Fn(&str) -> Option<String>>,
    pub copy_on_select: bool,
    pub confirm_paste: bool,
    pub guard: bool,
    pub ai: bool,
    pub cursor: crate::model::CursorStyle,
    pub blink: bool,
    pub line_height: f32,
    pub frozen: bool,
}

impl TermOpts<'_> {
    pub fn from_settings(s: &crate::model::Settings) -> TermOpts<'static> {
        TermOpts {
            suggest: None,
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

fn typed_so_far(screen: &vt100::Screen) -> Option<String> {
    let (rows, cols) = (screen.size().0.get(), screen.size().1.get());
    let (row, col) = screen.cursor_position();
    let mut start = row;
    while start > 0 && screen.row_wrapped(start - 1) {
        start -= 1;
    }
    let mut line = String::new();
    for r in start..=row {
        line.push_str(&screen.contents_between(r, 0, r, if r == row { col } else { cols }));
    }
    let after = screen.contents_between(row, col, row, cols);
    if !after.trim().is_empty() || (row + 1 < rows && screen.row_wrapped(row)) {
        return None;
    }
    let used = line.chars().count();
    let width = (row - start) as usize * cols as usize + col as usize;
    line.extend(std::iter::repeat_n(' ', width.saturating_sub(used).min(4)));
    let marked = format!("{line}\u{1}");
    let command = crate::danger::strip_prompt(&marked);
    (command != marked.trim()).then(|| command.trim_end_matches('\u{1}').to_string())
}

pub fn input_line(screen: &vt100::Screen) -> String {
    let (rows, cols) = (screen.size().0.get(), screen.size().1.get());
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

fn row_chars(screen: &vt100::Screen, r: u16, cols: u16) -> Vec<char> {
    (0..cols)
        .map(|c| match screen.cell(r, c) {
            Some(cell) if cell.is_wide_continuation() => '\0',
            Some(cell) => cell.contents().chars().next().unwrap_or(' '),
            None => ' ',
        })
        .collect()
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

pub fn matches_in(line: &[char], q: &[char]) -> Vec<u16> {
    if q.is_empty() || q.len() > line.len() {
        return vec![];
    }
    let mut out = vec![];
    let mut i = 0;
    while i + q.len() <= line.len() {
        if line[i..i + q.len()].iter().zip(q).all(|(a, b)| fold(*a) == fold(*b)) {
            out.push(i as u16);
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Default)]
struct Searched {
    key: (String, u16, bool),
    first: usize,
    through: usize,
    #[cfg(test)]
    lines: usize,
}

type Hits = Vec<(usize, u16, u16)>;

fn search_on(p: &mut Parser, q: &str, old: &mut Searched, hits: Hits) -> (Hits, usize) {
    let (rows, cols) = (p.screen().size().0.get() as usize, p.screen().size().1.get());
    let keep = p.screen().scrollback();
    p.screen_mut().set_scrollback(usize::MAX);
    let max = p.screen().scrollback();
    let first = if p.screen().alternate_screen() { 0 } else { p.callbacks().gone };
    let key = (q.to_string(), cols, p.screen().alternate_screen());
    let known = old.key == key && old.first <= first && old.through <= first + max && old.through > first;
    let start = if known { old.through - first } else { 0 };
    let mut hits: Hits = if known {
        let gone = first - old.first;
        hits.into_iter().filter(|h| h.0 >= gone && h.0 - gone < start).map(|h| (h.0 - gone, h.1, h.2)).collect()
    } else {
        vec![]
    };
    let q: Vec<char> = q.chars().collect();
    let mut next = start;
    let mut off = max.saturating_sub(start);
    loop {
        p.screen_mut().set_scrollback(off);
        for r in 0..rows {
            let abs = max - off + r;
            if abs != next {
                continue;
            }
            next += 1;
            for c in matches_in(&row_chars(p.screen(), r as u16, cols), &q) {
                if hits.len() < 5000 {
                    hits.push((abs, c, q.len() as u16));
                }
            }
        }
        if off == 0 {
            break;
        }
        off = off.saturating_sub(rows);
    }
    p.screen_mut().set_scrollback(keep);
    *old = Searched {
        key,
        first,
        through: first + max,
        #[cfg(test)]
        lines: next - start,
    };
    (hits, max)
}

#[cfg(test)]
fn search(p: &mut Parser, q: &str) -> (Hits, usize) {
    search_on(p, q, &mut Searched::default(), vec![])
}

fn links(chars: &[char]) -> Vec<(usize, usize)> {
    let stop = |c: char| c.is_whitespace() || matches!(c, '\0' | '"' | '\'' | '<' | '>' | '`' | '|' | '{' | '}' | '^');
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| chars.get(i + k) == Some(&c));
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let scheme = match chars[i] {
            'h' if starts(i, "https://") => 8,
            'h' if starts(i, "http://") => 7,
            _ => {
                i += 1;
                continue;
            }
        };
        let mut e = i + scheme;
        while e < chars.len() && !stop(chars[e]) {
            e += 1;
        }
        while e > i + scheme && matches!(chars[e - 1], '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']') {
            e -= 1;
        }
        if e > i + scheme {
            out.push((i, e));
        }
        i = e.max(i + 1);
    }
    out
}

pub fn find_link(chars: &[char], pos: usize) -> Option<String> {
    links(chars).into_iter().find(|(a, b)| pos >= *a && pos < *b).map(|(a, b)| chars[a..b].iter().collect())
}

fn text_between(p: &mut Parser, a: (usize, u16), b: (usize, u16)) -> String {
    let (rows, cols) = (p.screen().size().0.get() as usize, p.screen().size().1.get());
    let keep = p.screen().scrollback();
    let first = p.callbacks().gone;
    let back = p.screen().scrollback_len();
    let last = first + back + rows - 1;
    let (mut a, mut b) = (a, b);
    if a.0 < first {
        a = (first, 0);
    }
    if b.0 > last {
        b = (last, cols);
    }
    let mut out = String::new();
    let mut row = a.0;
    while row <= b.0 {
        let off = (first + back).saturating_sub(row).min(back);
        p.screen_mut().set_scrollback(off);
        let top = first + back - off;
        let end = b.0.min(top + rows - 1);
        for r in row..=end {
            let y = (r - top) as u16;
            let from = if r == a.0 { a.1 } else { 0 };
            let to = if r == b.0 { b.1 } else { cols };
            out.push_str(&p.screen().contents_between(y, from, y, to));
            if r < b.0 && !p.screen().row_wrapped(y) {
                out.push('\n');
            }
        }
        row = end + 1;
    }
    p.screen_mut().set_scrollback(keep);
    out
}

pub fn output_of(p: &mut Parser, b: &crate::blocks::Block) -> String {
    let cols = p.screen().size().1.get();
    let last = p.callbacks().gone + p.screen().scrollback_len() + p.screen().cursor_position().0 as usize;
    let end = b.end.unwrap_or(last);
    if end <= b.output {
        return String::new();
    }
    let text = text_between(p, (b.output, 0), (end - 1, cols));
    text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_string()
}

pub fn clean_paste(s: &str) -> String {
    s.replace("\r\n", "\r").replace('\n', "\r").chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\t')).collect()
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

pub fn looks_like_file(t: &str) -> bool {
    !t.is_empty() && t.len() <= 255 && !t.chars().any(|c| c.is_whitespace() || c.is_control()) && !t.ends_with('/') && t != "." && t != ".."
}

pub fn local_url(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"))?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (host, port) = hostport.rsplit_once(':')?;
    if !matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::]" | "[::1]") {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    (port > 0).then(|| (port, path.to_string()))
}

fn link_at(screen: &vt100::Screen, r: u16, c: u16, rows: u16, cols: u16) -> Option<String> {
    let mut start = r;
    while start > 0 && screen.row_wrapped(start - 1) {
        start -= 1;
    }
    let mut end = r;
    while end + 1 < rows && screen.row_wrapped(end) {
        end += 1;
    }
    let mut chars = vec![];
    for row in start..=end {
        chars.extend(row_chars(screen, row, cols));
    }
    find_link(&chars, (r - start) as usize * cols as usize + c as usize)
}

pub fn listen_ports(line: &str) -> Vec<u16> {
    let l = line.to_lowercase();
    let mut out: Vec<u16> = vec![];
    let mut add = |p: u16| {
        if p > 0 && p != 22 && !out.contains(&p) {
            out.push(p);
        }
    };
    if l.contains("http") {
        let chars: Vec<char> = l.chars().collect();
        for (a, b) in links(&chars) {
            if let Some((p, _)) = local_url(&chars[a..b].iter().collect::<String>()) {
                add(p);
            }
        }
    }
    let said = ["listen", "running on", "running at", "started on", "started at", "serving on", "serving at", "server on", "available on"].iter().any(|k| l.contains(k));
    if said {
        let digits_after = |s: &str| -> Option<u16> {
            let d: String = s.chars().skip_while(|c| *c == ' ' || *c == ':' || *c == '=').take_while(|c| c.is_ascii_digit()).collect();
            if d.is_empty() || d.len() > 5 {
                return None;
            }
            d.parse().ok()
        };
        for (i, _) in l.match_indices("port") {
            if let Some(p) = digits_after(&l[i + 4..]) {
                add(p);
            }
        }
        for (i, _) in l.match_indices(':') {
            let before = l[..i].chars().last();
            if before.is_some_and(|c| c.is_ascii_digit() || c == ' ' || c == ']' || c == '*' || c.is_ascii_alphabetic()) {
                let after: String = l[i + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
                let next = l[i + 1 + after.len()..].chars().next();
                if (2..=5).contains(&after.len()) && next.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '.') {
                    if let Ok(p) = after.parse() {
                        add(p);
                    }
                }
            }
        }
    }
    out
}

pub fn prompt_cwd(line: &str) -> Option<String> {
    let t = line.trim_end();
    let at = t.find('@')?;
    let rest = &t[at..];
    let path_ok = |p: &str| (p.starts_with('/') || p.starts_with('~')) && !p.contains("  ");
    if let Some(colon) = rest.find(':') {
        let after = &rest[colon + 1..];
        if let Some(end) = after.find(['$', '#', '%']) {
            let p = after[..end].trim();
            if path_ok(p) {
                return Some(p.to_string());
            }
        }
    }
    if let (Some(sp), Some(close)) = (rest.find(' '), rest.find(']')) {
        if sp < close {
            let p = rest[sp + 1..close].trim();
            if path_ok(p) {
                return Some(p.to_string());
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = std::str::from_utf8(&b[i + 1..i + 3]).map_err(|_| ()).and_then(|h| u8::from_str_radix(h, 16).map_err(|_| ())) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[derive(Default)]
pub struct Observer {
    state: u8,
    line: Vec<u8>,
    osc: Vec<u8>,
    pub cwd: Option<String>,
    pub since_osc: u32,
    pub ports: Vec<u16>,
    seen: Vec<u16>,
}

impl Observer {
    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            match self.state {
                1 => {
                    self.state = match b {
                        b'[' => 2,
                        b']' => {
                            self.osc.clear();
                            3
                        }
                        _ => 0,
                    }
                }
                2 => {
                    if (0x40..=0x7e).contains(&b) {
                        self.state = 0;
                    }
                }
                3 => match b {
                    0x07 => {
                        self.osc_done();
                        self.state = 0;
                    }
                    0x1b => self.state = 4,
                    _ => {
                        if self.osc.len() < 4096 {
                            self.osc.push(b);
                        }
                    }
                },
                4 => {
                    if b == b'\\' {
                        self.osc_done();
                    }
                    self.state = 0;
                }
                _ => match b {
                    0x1b => self.state = 1,
                    b'\n' => {
                        self.since_osc = self.since_osc.saturating_add(1);
                        self.line_done();
                    }
                    b'\r' => self.line_done(),
                    _ => {
                        if self.line.len() < 2000 {
                            self.line.push(b);
                        }
                    }
                },
            }
        }
    }

    fn osc_done(&mut self) {
        let text = String::from_utf8_lossy(&self.osc).to_string();
        if let Some(url) = text.strip_prefix("7;") {
            if let Some(rest) = url.strip_prefix("file://") {
                if let Some(i) = rest.find('/') {
                    self.cwd = Some(percent_decode(&rest[i..]));
                    self.since_osc = 0;
                }
            }
        }
    }

    fn line_done(&mut self) {
        if self.line.is_empty() {
            return;
        }
        if !self.line.iter().any(|b| *b == b':' || *b == b'p' || *b == b'P') {
            self.line.clear();
            return;
        }
        let text = String::from_utf8_lossy(&self.line).to_string();
        self.line.clear();
        for p in listen_ports(&text) {
            if !self.seen.contains(&p) {
                self.seen.push(p);
                self.ports.push(p);
            }
        }
    }
}

struct Sheet<'a> {
    painter: &'a egui::Painter,
    theme: &'a Theme,
    font: &'a FontId,
    origin: Pos2,
    cell: Vec2,
    row_h: f32,
}

impl Sheet<'_> {
    fn draw(&self, screen: &vt100::Screen, rows: u16, cols: u16, in_sel: impl Fn(u16, u16) -> bool) {
        let Sheet { painter, theme, font, row_h, .. } = *self;
        let (cell_w, cell_h) = (self.cell.x, self.cell.y);
        let text_dy = ((cell_h - row_h) / 2.0).floor();
        for r in 0..rows {
            let y = self.origin.y + r as f32 * cell_h;
            let mut run = String::new();
            let mut run_start = 0u16;
            let mut run_color = theme.fg;
            let mut run_style = (false, false, false);
            let flush = |run: &mut String, start: u16, color: Color32, (bold, italic, underline): (bool, bool, bool)| {
                if run.trim().is_empty() && !underline {
                    run.clear();
                    return;
                }
                let pos = Pos2::new(self.origin.x + start as f32 * cell_w, y + text_dy);
                let format = egui::TextFormat { font_id: font.clone(), color, italics: italic, ..Default::default() };
                let galley = painter.layout_job(egui::text::LayoutJob { break_on_newline: false, wrap: egui::text::TextWrapping::no_max_width(), ..egui::text::LayoutJob::single_section(run.clone(), format) });
                if bold {
                    painter.galley(pos + Vec2::new(0.5, 0.0), galley.clone(), color);
                }
                painter.galley(pos, galley, color);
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
                if cell.dim() {
                    fg = fg.gamma_multiply(0.65);
                }
                let style = (cell.bold(), cell.italic(), cell.underline());
                let selected = in_sel(r, c);
                let x = self.origin.x + c as f32 * cell_w;
                let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell_w * width as f32, cell_h));
                if bg != theme.bg {
                    painter.rect_filled(cell_rect, 0.0, bg);
                }
                if selected {
                    painter.rect_filled(cell_rect, 0.0, theme.selection);
                }
                let txt = cell.contents();
                let txt = if txt.is_empty() { " " } else { txt };
                let simple = txt.len() == 1 && width == 1;
                if simple && fg == run_color && style == run_style && !run.is_empty() {
                    run.push_str(txt);
                } else {
                    flush(&mut run, run_start, run_color, run_style);
                    if simple {
                        run_start = c;
                        run_color = fg;
                        run_style = style;
                        run.push_str(txt);
                    } else {
                        // wide or unusual glyph: draw it alone, centred in its cells
                        painter.text(cell_rect.center(), egui::Align2::CENTER_CENTER, txt, font.clone(), fg);
                        run_start = c + width;
                    }
                }
                c += width;
            }
            flush(&mut run, run_start, run_color, run_style);
        }
    }
}

pub fn paint_fitted(ui: &mut egui::Ui, screen: &vt100::Screen, theme: &Theme, largest: f32) {
    let rect = ui.available_rect_before_wrap();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, theme.bg);
    let (rows, cols) = (screen.size().0.get(), screen.size().1.get());
    let room = rect.shrink(8.0).size();
    let size_at = |font: &FontId| ui.fonts_mut(|f| Vec2::new(f.glyph_width(font, 'M').max(1.0), f.row_height(font).max(1.0)));
    let fits = |px: f32| {
        let c = size_at(&FontId::monospace(px));
        c.x * cols as f32 <= room.x && c.y * rows as f32 <= room.y
    };
    let mut px = largest;
    while px > 4.0 && !fits(px) {
        px -= 0.5;
    }
    let font = FontId::monospace(px);
    let cell = size_at(&font);
    let origin = (rect.center() - Vec2::new(cell.x * cols as f32, cell.y * rows as f32) / 2.0).round();
    Sheet { painter: &painter, theme, font: &font, origin, cell, row_h: cell.y }.draw(screen, rows, cols, |_, _| false);
    if !screen.hide_cursor() {
        let (r, c) = screen.cursor_position();
        painter.rect_filled(Rect::from_min_size(origin + Vec2::new(c as f32 * cell.x, r as f32 * cell.y), cell), 1.0, theme.cursor.gamma_multiply(0.6));
    }
}

fn block_edge(ui: &egui::Ui, b: &crate::blocks::Block, theme: &Theme, hovered: bool) -> Color32 {
    let color = match (b.failed(), b.end) {
        (true, _) => theme.palette[1],
        (_, None) => ui.visuals().selection.bg_fill,
        _ => theme.fg.gamma_multiply(0.35),
    };
    if hovered { color } else { color.gamma_multiply(0.7) }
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
    let mut out = TermResult { input: vec![], copied: None, paste_to_confirm: None, held: None, explain: None, ran: None, open_link: None, open_files: false, download: None, focused: false };
    let rect = ui.available_rect_before_wrap();
    let id = ui.scope_id().with(("term", sess.id));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme.bg);

    let font = FontId::monospace(font_size);
    let cell_w = ui.fonts_mut(|f| f.glyph_width(&font, 'M')).max(1.0);
    let row_h = ui.fonts_mut(|f| f.row_height(&font)).max(1.0);
    let cell_h = (row_h * opts.line_height.clamp(1.0, 2.0)).round();
    let pad = Vec2::new(10.0, 6.0);
    let inner = rect.shrink2(pad);
    let cols = ((inner.width() / cell_w).floor() as u16).max(10);
    let rows = ((inner.height() / cell_h).floor() as u16).max(2);

    if resp.clicked() || resp.drag_started() || view.focus_next {
        resp.request_focus();
        view.focus_next = false;
    }
    let focused = resp.has_focus();
    out.focused = focused;
    if (focused || resp.hovered()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F)) {
        view.find.open = true;
        view.find.focus = true;
    }
    if focused {
        crate::a11y::without_ring(ui.ctx(), id);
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

    let mut parser = sess.parser.lock();
    ui.ctx().accesskit_node_builder(id, |n| {
        n.set_role(egui::accesskit::Role::Terminal);
        n.set_label(format!("Terminal, {}", sess.host.display_name()));
        n.set_value(parser.screen().contents());
    });
    if parser.screen().size() != size(rows, cols) {
        let (r, c) = size(rows, cols);
        parser.set_size(r, c);
        let _ = sess.tx.send(crate::ssh::TermCmd::Resize(cols, rows));
        if let Some(r) = sess.recorder.lock().as_ref() {
            r.size(cols, rows);
        }
    }

    if view.find.open {
        let bytes = sess.output_bytes.load(std::sync::atomic::Ordering::Relaxed);
        let f = &mut view.find;
        let query_changed = f.searched.as_ref().map(|s| &s.0) != Some(&f.query);
        let stale = f.searched.as_ref() != Some(&(f.query.clone(), bytes));
        if stale && (query_changed || f.searched_at.is_none_or(|t| t.elapsed() > std::time::Duration::from_millis(300))) {
            let (hits, max) = if f.query.is_empty() { (vec![], 0) } else { search_on(&mut parser, &f.query, &mut f.read, std::mem::take(&mut f.hits)) };
            if query_changed {
                f.at = hits.len().saturating_sub(1);
                f.jump = true;
            }
            f.at = f.at.min(hits.len().saturating_sub(1));
            f.hits = hits;
            f.max = max;
            f.searched = Some((f.query.clone(), bytes));
            f.searched_at = Some(std::time::Instant::now());
        } else if stale {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
        if f.jump {
            f.jump = false;
            if let Some(&(abs, _, _)) = f.hits.get(f.at) {
                view.scroll = (f.max as i64 - abs as i64 + rows as i64 / 2).clamp(0, f.max as i64) as usize;
            }
        }
    }

    let back = parser.screen().scrollback_len();
    let first = if parser.screen().alternate_screen() { 0 } else { parser.callbacks().gone };
    let bottom_top = first + back;
    if view.scroll > 0 && view.top_seen > 0 && bottom_top > view.top_seen {
        view.scroll += bottom_top - view.top_seen;
    }
    view.top_seen = bottom_top;
    view.scroll = view.scroll.min(back);
    let top = |scroll: usize| bottom_top - scroll.min(back);
    let at = |p: Pos2, scroll: usize| -> (usize, u16) {
        let (r, c) = to_cell(p);
        (top(scroll) + r as usize, c)
    };

    let mouse_mode = parser.screen().mouse_protocol_mode();
    let sgr = parser.screen().mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr;
    let report = mouse_mode != vt100::MouseProtocolMode::None && view.scroll == 0 && !ui.input(|i| i.modifiers.shift);
    let mouse = |button: u32, down: bool, (row, col): (u16, u16)| -> Vec<u8> {
        if sgr {
            format!("\x1b[<{button};{};{}{}", col + 1, row + 1, if down { 'M' } else { 'm' }).into_bytes()
        } else {
            let b = if down { button } else { 3 | (button & !3) };
            vec![0x1b, b'[', b'M', (32 + b) as u8, (33 + col.min(222)) as u8, (33 + row.min(222)) as u8]
        }
    };
    if report || view.pressed.is_some() {
        let events = ui.input(|i| i.events.clone());
        for e in events {
            match e {
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let b = match button {
                        egui::PointerButton::Primary => 0,
                        egui::PointerButton::Middle => 1,
                        egui::PointerButton::Secondary => 2,
                        _ => continue,
                    };
                    if pressed && report && resp.hovered() && inner.contains(pos) {
                        view.pressed = Some(b);
                        view.mouse_cell = to_cell(pos);
                        out.input.extend(mouse(b, true, to_cell(pos)));
                    } else if !pressed && view.pressed == Some(b) {
                        view.pressed = None;
                        if mouse_mode != vt100::MouseProtocolMode::Press {
                            out.input.extend(mouse(b, false, to_cell(pos)));
                        }
                    }
                }
                egui::Event::PointerMoved(pos) if matches!(mouse_mode, vt100::MouseProtocolMode::ButtonMotion | vt100::MouseProtocolMode::AnyMotion) => {
                    let cell = to_cell(pos);
                    if cell != view.mouse_cell {
                        if let Some(b) = view.pressed {
                            view.mouse_cell = cell;
                            out.input.extend(mouse(b + 32, true, cell));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if !report {
        if resp.drag_started() {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
                view.sel_start = Some(at(p, view.scroll));
                view.sel_end = view.sel_start;
            }
        }
        if resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                if p.y < inner.top() && view.scroll < back {
                    view.scroll += 1;
                    ui.ctx().request_repaint();
                } else if p.y > inner.bottom() && view.scroll > 0 {
                    view.scroll -= 1;
                    ui.ctx().request_repaint();
                }
                view.sel_end = Some(at(p, view.scroll));
            }
        }
        if resp.double_clicked() || resp.triple_clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let (r, c0) = to_cell(p);
                let row = top(view.scroll) + r as usize;
                parser.screen_mut().set_scrollback(view.scroll);
                let screen = parser.screen();
                let is_word = |c: u16| screen.cell(r, c).is_some_and(|x| !x.contents().trim().is_empty());
                if resp.triple_clicked() {
                    view.sel_start = Some((row, 0));
                    view.sel_end = Some((row, cols));
                } else if is_word(c0) {
                    let mut a = c0;
                    while a > 0 && is_word(a - 1) {
                        a -= 1;
                    }
                    let mut b = c0;
                    while b + 1 < cols && is_word(b + 1) {
                        b += 1;
                    }
                    view.sel_start = Some((row, a));
                    view.sel_end = Some((row, b + 1));
                }
            }
        } else if resp.clicked() {
            view.sel_start = None;
            view.sel_end = None;
        }
    }

    if resp.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            view.scroll_acc += dy / cell_h;
            let lines = view.scroll_acc.trunc() as i32;
            view.scroll_acc -= lines as f32;
            if lines != 0 {
                if mouse_mode != vt100::MouseProtocolMode::None {
                    let cell = ui.input(|i| i.pointer.hover_pos()).map(&to_cell).unwrap_or((0, 0));
                    let button: u32 = if lines > 0 { 64 } else { 65 };
                    for _ in 0..lines.unsigned_abs().min(10) {
                        out.input.extend(mouse(button, true, cell));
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

    if focused && !frozen && !parser.screen().alternate_screen() {
        let page = rows.saturating_sub(1) as usize;
        ui.input_mut(|i| {
            let shift = egui::Modifiers::SHIFT;
            if i.consume_key(shift, Key::PageUp) {
                view.scroll += page;
            }
            if i.consume_key(shift, Key::PageDown) {
                view.scroll = view.scroll.saturating_sub(page);
            }
            if i.consume_key(shift, Key::Home) {
                view.scroll = back;
            }
            if i.consume_key(shift, Key::End) {
                view.scroll = 0;
            }
            let marks = &parser.callbacks().marks;
            let jump = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            if !marks.all.is_empty() {
                let now = top(view.scroll);
                if i.consume_key(jump, Key::ArrowUp) {
                    let from = if view.scroll == 0 { bottom_top + parser.screen().cursor_position().0 as usize } else { now };
                    view.scroll = marks.before(from).map_or(view.scroll, |l| bottom_top.saturating_sub(l));
                }
                if i.consume_key(jump, Key::ArrowDown) {
                    view.scroll = marks.after(now).map_or(0, |l| bottom_top.saturating_sub(l));
                }
            }
        });
    }
    view.scroll = view.scroll.min(back);
    let sel = view.selection();
    let bytes = sess.output_bytes.load(std::sync::atomic::Ordering::Relaxed);
    match sel {
        Some(s) if view.sel_text.as_ref().is_none_or(|(k, n, _)| *k != s || *n != bytes) => {
            let text = text_between(&mut parser, s.0, s.1);
            view.sel_text = Some((s, bytes, text));
        }
        None => view.sel_text = None,
        _ => {}
    }
    parser.screen_mut().set_scrollback(view.scroll);
    let screen = parser.screen();
    let top_row = top(view.scroll);
    let in_sel = |r: u16, c: u16| -> bool {
        match sel {
            Some((a, b)) => (top_row + r as usize, c) >= a && (top_row + r as usize, c) < b,
            None => false,
        }
    };
    let sheet = Sheet { painter: &painter, theme, font: &font, origin: inner.min, cell: Vec2::new(cell_w, cell_h), row_h };
    sheet.draw(screen, rows, cols, in_sel);

    if view.find.open && !view.find.hits.is_empty() {
        let top = view.find.max.saturating_sub(view.scroll);
        let last = top + rows as usize;
        for (k, &(abs, c, len)) in view.find.hits.iter().enumerate() {
            if abs < top || abs >= last {
                continue;
            }
            let r = (abs - top) as f32;
            let hit = Rect::from_min_size(Pos2::new(inner.left() + c as f32 * cell_w, inner.top() + r * cell_h), Vec2::new(cell_w * len as f32, cell_h));
            if k == view.find.at {
                painter.rect_filled(hit, 2.0, Color32::from_rgba_unmultiplied(255, 170, 0, 110));
                painter.rect_stroke(hit, 2.0, (1.5, Color32::from_rgb(255, 170, 0)), egui::StrokeKind::Outside);
            } else {
                painter.rect_filled(hit, 2.0, Color32::from_rgba_unmultiplied(255, 210, 0, 60));
            }
        }
    }

    let mut copy_block = None;
    if !screen.alternate_screen() {
        let over = resp.hover_pos().filter(|p| rect.contains(*p)).map(|p| top_row + to_cell(p).0 as usize);
        let marks = &parser.callbacks().marks;
        let hovered = over.and_then(|r| marks.at(r)).map(|b| b.line);
        if resp.secondary_clicked() {
            view.menu_block = over.and_then(|r| marks.at(r)).cloned();
        }
        let cursor = bottom_top + screen.cursor_position().0 as usize;
        for b in marks.all.iter().rev() {
            let end = b.end.unwrap_or(cursor + 1).max(b.line + 1);
            if end <= top_row {
                break;
            }
            if b.line >= top_row + rows as usize {
                continue;
            }
            let y = |row: usize| inner.top() + (row.max(top_row) - top_row).min(rows as usize) as f32 * cell_h;
            let on = hovered == Some(b.line);
            let edge = block_edge(ui, b, theme, on);
            painter.rect_filled(Rect::from_min_max(Pos2::new(rect.left() + 3.0, y(b.line) + 1.0), Pos2::new(rect.left() + 6.0, y(end) - 1.0)), 1.5, edge);
            if !(on || b.failed()) || b.line < top_row {
                continue;
            }
            let r = (b.line - top_row) as u16;
            let used = (0..cols).rev().find(|c| screen.cell(r, *c).is_some_and(|x| !x.contents().trim().is_empty())).map_or(0, |c| c + 1);
            let color = if b.failed() { theme.palette[1] } else { theme.fg.gamma_multiply(0.6) };
            let copies = on && b.end.is_some_and(|e| e > b.output);
            let label = if copies { format!("{}   {}", b.summary(), egui_phosphor::regular::COPY) } else { b.summary() };
            let g = painter.layout_no_wrap(label, FontId::proportional(12.0), color);
            let spot = Rect::from_min_size(Pos2::new(inner.right() - g.size().x, y(b.line) + (cell_h - g.size().y) / 2.0), g.size());
            if spot.left() < inner.left() + (used + 2) as f32 * cell_w {
                continue;
            }
            painter.galley(spot.min, g, color);
            if copies && ui.interact(spot.expand(4.0), id.with(("copy", b.line)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Copy the output").clicked() {
                copy_block = Some(b.clone());
            }
        }
    }

    let ctrl = ui.input(|i| i.modifiers.command);
    let pointer_cell = resp.hover_pos().filter(|p| inner.contains(*p)).map(&to_cell);
    let pointer_link = if ctrl || resp.secondary_clicked() { pointer_cell.and_then(|(r, c)| link_at(screen, r, c, rows, cols)) } else { None };
    if resp.secondary_clicked() {
        view.menu_link = pointer_link.clone();
    }
    if ctrl && pointer_link.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            out.open_link = pointer_link.clone();
        }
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
    let echoed = view.sent_at.is_none_or(|t| *sess.last_output.lock() > t);
    let offer = opts.suggest.filter(|_| focused && !frozen && view.scroll == 0 && echoed && view.enter_at.is_none() && !view.typed.trim().is_empty());
    let rest = offer.and_then(|find| {
        let typed = typed_so_far(screen)?;
        find(&typed)?.strip_prefix(&typed).map(str::to_string).filter(|r| !r.is_empty())
    });
    if let Some(rest) = &rest {
        let (cr, cc) = screen.cursor_position();
        let shown: String = rest.chars().take(cols.saturating_sub(cc) as usize).collect();
        let spot = Pos2::new(inner.left() + cc as f32 * cell_w, inner.top() + cr as f32 * cell_h + ((cell_h - row_h) / 2.0).floor());
        painter.text(spot, egui::Align2::LEFT_TOP, shown, font.clone(), theme.fg.gamma_multiply(0.4));
    }
    if view.scroll > 0 {
        let label = format!("{} lines back. Scroll down or type to return", view.scroll);
        let p = Pos2::new(rect.right() - 12.0, rect.top() + if view.find.open { 46.0 } else { 8.0 });
        let g = painter.layout_no_wrap(label, FontId::proportional(12.0), Color32::WHITE);
        let r = egui::Align2::RIGHT_TOP.anchor_size(p, g.size()).expand(6.0);
        painter.rect_filled(r, 6.0, Color32::from_black_alpha(170));
        painter.galley(r.min + Vec2::splat(6.0), g, Color32::WHITE);
    }

    let selected_text = view.sel_text.as_ref().map(|(_, _, t)| t.clone()).filter(|t| !t.is_empty());
    let app_cursor = screen.application_cursor();
    let bracketed = screen.bracketed_paste();
    parser.screen_mut().set_scrollback(0);
    let alt = parser.screen().alternate_screen();
    let line = input_line(parser.screen());
    let at_prompt = !alt || sess.tmux.is_some() || crate::danger::strip_prompt(&line) != line.trim();
    let guard = guard && at_prompt;
    let cur_line = if at_prompt { line } else { String::new() };
    let typed_line = if guard { cur_line.clone() } else { String::new() };
    if let Some(b) = &copy_block {
        out.copied = Some(output_of(&mut parser, b));
    }
    drop(parser);

    if copy_on_select && resp.drag_stopped() {
        if let Some(t) = &selected_text {
            out.copied = Some(t.clone());
        }
    }

    // ----- context menu -----
    let menu = |ui: &mut egui::Ui| {
        if ui.add_enabled(selected_text.is_some(), egui::Button::new("Copy")).clicked() {
            out.copied = selected_text.clone();
            ui.close();
        }
        if ui.button("Copy whole screen").clicked() {
            out.copied = Some(sess.screen_text());
            ui.close();
        }
        if let Some(b) = view.menu_block.clone() {
            if ui.add_enabled(b.end.is_none_or(|e| e > b.output), egui::Button::new("Copy the output of this command")).clicked() {
                out.copied = Some(output_of(&mut sess.parser.lock(), &b));
                ui.close();
            }
            if ui.add_enabled(!b.command.is_empty(), egui::Button::new("Copy this command")).clicked() {
                out.copied = Some(b.command.clone());
                ui.close();
            }
        }
        if ui.button("Paste").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            view.focus_next = true;
            ui.close();
        }
        if ui.button("Select all").clicked() {
            view.sel_start = Some((first, 0));
            view.sel_end = Some((bottom_top + rows as usize - 1, cols));
            ui.close();
        }
        if ui.button("Clear screen").clicked() {
            out.input.push(0x0c);
            ui.close();
        }
        if ui.button("Find   Ctrl+Shift+F").clicked() {
            view.find.open = true;
            view.find.focus = true;
            ui.close();
        }
        if let Some(link) = view.menu_link.clone() {
            if ui.button(format!("Open {}", short(&link, 48))).clicked() {
                out.open_link = Some(link);
                ui.close();
            }
        }
        if sess.local.is_none() {
            ui.separator();
            if ui.button(format!("{}  Open files here", egui_phosphor::regular::FOLDER_OPEN)).clicked() {
                out.open_files = true;
                ui.close();
            }
            if let Some(name) = selected_text.as_deref().map(str::trim).filter(|t| looks_like_file(t)) {
                if ui.button(format!("{}  Download {}", egui_phosphor::regular::DOWNLOAD_SIMPLE, short(name, 40))).clicked() {
                    out.download = Some(name.to_string());
                    ui.close();
                }
            }
        }
        if ai {
            ui.separator();
            let what = if selected_text.is_some() { "selection" } else { "screen" };
            if ui.button(format!("{}  Explain {what} with AI", egui_phosphor::regular::SPARKLE)).clicked() {
                out.explain = Some(selected_text.clone().unwrap_or_else(|| sess.screen_text()));
                ui.close();
            }
        }
    };
    if !report {
        crate::ui::context_menu(&resp, menu);
    }

    if let Some(at) = view.enter_at {
        let quiet = sess.last_output.lock().elapsed() >= std::time::Duration::from_millis(120);
        let waited = at.elapsed();
        if !guard || (quiet && waited >= std::time::Duration::from_millis(120)) || waited >= std::time::Duration::from_millis(900) {
            view.enter_at = None;
            let mut send = b"\r".to_vec();
            send.append(&mut view.after_enter);
            let typed = std::mem::take(&mut view.typed);
            out.ran = Some(typed_line.clone());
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
        let mut accepted = false;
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
                    if let Some(rest) = rest.as_ref().filter(|_| !accepted && modifiers.is_none() && matches!(key, Key::ArrowRight | Key::End)) {
                        accepted = true;
                        view.typed.push_str(rest);
                        out.input.extend_from_slice(rest.as_bytes());
                        continue;
                    }
                    let enter = key == Key::Enter || (modifiers.ctrl && !modifiers.shift && !modifiers.alt && matches!(key, Key::J | Key::M));
                    if enter {
                        if guard && view.enter_at.is_none() {
                            view.enter_at = Some(std::time::Instant::now());
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
                            continue;
                        }
                        if view.enter_at.is_none() {
                            view.typed.clear();
                            out.ran = Some(cur_line.clone());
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
                    } else if !cfg!(target_os = "macos") {
                        buf.push(3);
                        view.typed.clear();
                    }
                }
                egui::Event::Cut => {
                    if !cfg!(target_os = "macos") {
                        buf.push(0x18);
                    }
                }
                egui::Event::Paste(s) => {
                    let mut s = clean_paste(&s);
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
                        let one = s.trim_end_matches('\r').to_string();
                        let one_line = !one.is_empty() && !one.contains('\r');
                        if bracketed && one_line {
                            s = one.clone();
                        }
                        if one_line && view.enter_at.is_none() {
                            view.typed.push_str(&one);
                        }
                        if !bracketed && one_line && s.ends_with('\r') && view.enter_at.is_none() {
                            out.ran = Some(format!("{cur_line}{one}"));
                            view.typed.clear();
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
            view.sent_at = Some(std::time::Instant::now());
            view.scroll = 0;
            view.sel_start = None;
            view.sel_end = None;
        }
    }
    if out.copied.is_some() {
        view.sel_start = None;
        view.sel_end = None;
    }
    if view.find.open {
        find_bar(ui, rect, view);
    }
    out
}

fn find_bar(ui: &mut egui::Ui, rect: Rect, view: &mut TermView) {
    let w = 380.0f32.min(rect.width() - 16.0);
    let bar = Rect::from_min_size(Pos2::new(rect.right() - w - 8.0, rect.top() + 6.0), Vec2::new(w, 34.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.painter().rect_filled(bar, 7.0, child.visuals().window_fill);
    child.painter().rect_stroke(bar, 7.0, child.visuals().window_stroke, egui::StrokeKind::Inside);
    child.add_space(8.0);
    let f = &mut view.find;
    let te = child.add(egui::TextEdit::singleline(&mut f.query).hint_text("Find in this terminal").desired_width(w - 190.0));
    if f.focus {
        te.request_focus();
        f.focus = false;
    }
    let mut step = 0i32;
    let mut close = false;
    if te.lost_focus() {
        let (enter, shift, esc) = child.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
        if esc {
            close = true;
        } else if enter {
            step = if shift { 1 } else { -1 };
            te.request_focus();
        }
    }
    let n = f.hits.len();
    let label = if f.query.is_empty() {
        String::new()
    } else if n == 0 {
        "no matches".to_string()
    } else {
        format!("{}/{}{}", f.at + 1, n, if n >= 5000 { "+" } else { "" })
    };
    child.add_sized([62.0, 20.0], egui::Label::new(egui::RichText::new(label).size(12.0).color(child.visuals().weak_text_color())));
    if child.add_enabled(n > 0, egui::Button::new(egui_phosphor::regular::CARET_UP).frame(false)).on_hover_text("Older match (Enter)").clicked() {
        step = -1;
    }
    if child.add_enabled(n > 0, egui::Button::new(egui_phosphor::regular::CARET_DOWN).frame(false)).on_hover_text("Newer match (Shift+Enter)").clicked() {
        step = 1;
    }
    if child.add(egui::Button::new(egui_phosphor::regular::X).frame(false)).on_hover_text("Close (Esc)").clicked() {
        close = true;
    }
    if step != 0 && n > 0 {
        f.at = (f.at as i32 + step).rem_euclid(n as i32) as usize;
        f.jump = true;
        ui.ctx().request_repaint();
    }
    if close {
        view.find = Find::default();
        view.focus_next = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn survives_shrinking_while_a_full_screen_program_runs() {
        for after in ["$ ls\r\nabc\r\n", "\x1b[K$ ", "\x1b[M", "\x1b[L", "\x1b[P", "\x1b[J$ "] {
            for (r, c) in [(12u16, 80u16), (24, 40), (12, 40), (2, 10)] {
                let mut p = parser(24, 80, 1000);
                for i in 0..30 {
                    p.process(format!("line {i} of some earlier output\r\n").as_bytes());
                }
                p.process(b"user@web:~$ vim notes.txt and a long command line that goes past column forty\x1b[?1049h\x1b[2J\x1b[Htext");
                let (r, c) = size(r, c);
                p.set_size(r, c);
                p.process(b"\x1b[?1049l");
                p.process(after.as_bytes());
                assert!(!p.screen().contents().is_empty());
            }
        }
    }

    #[test]
    fn suggestions_know_what_was_typed() {
        let typed = |text: &str| {
            let mut p = parser(5, 30, 10);
            p.process(text.as_bytes());
            typed_so_far(p.screen())
        };
        assert_eq!(typed("me@web:~$ git pu").as_deref(), Some("git pu"));
        assert_eq!(typed("me@web:~$ git ").as_deref(), Some("git "));
        assert_eq!(typed("me@web:~$ git commit --amend --no-edit").as_deref(), Some("git commit --amend --no-edit"));
        assert_eq!(typed("me@web:~$ git push\x1b[3D"), None);
        assert_eq!(typed("Password: "), None);
        assert_eq!(typed("some output"), None);
    }

    #[test]
    fn selection_follows_the_text() {
        let mut p = parser(5, 20, 10);
        for i in 0..9 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        let row = p.callbacks().gone + p.screen().scrollback_len();
        let text = text_between(&mut p, (row, 0), (row + 1, 6));
        for i in 9..14 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(text_between(&mut p, (row, 0), (row + 1, 6)), text);
        assert_eq!(text, "line 5\nline 6");
        for i in 14..60 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        assert!(p.callbacks().gone > 0);
        let end = p.callbacks().gone + p.screen().scrollback_len() + 4;
        assert!(text_between(&mut p, (0, 0), (end, 20)).ends_with("line 59\n"));
    }

    #[test]
    fn pasted_text_cannot_end_paste_mode() {
        let out = clean_paste("x\x1b[20\x1b[201~1~\r\nrm -rf /\n\ttab");
        assert!(!out.contains('\x1b'));
        assert_eq!(out, "x[20[201~1~\rrm -rf /\r\ttab");
    }

    #[test]
    fn port_search_is_fast_on_long_lines() {
        let line = "http://example.com/path:8080 ".repeat(70);
        let t = std::time::Instant::now();
        for _ in 0..200 {
            listen_ports(&line);
        }
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
    }

    #[test]
    fn finds_links_and_local_ports() {
        let line = chars("  Local:   http://localhost:5173/app.");
        assert_eq!(find_link(&line, 15).as_deref(), Some("http://localhost:5173/app"));
        assert_eq!(find_link(&line, 3), None);
        assert_eq!(local_url("http://localhost:5173/app"), Some((5173, "/app".into())));
        assert_eq!(local_url("https://0.0.0.0:8000"), Some((8000, String::new())));
        assert_eq!(local_url("https://example.com:8000/x"), None);
        assert_eq!(matches_in(&chars("Error error ERROR"), &chars("error")), [0, 6, 12]);
    }

    #[test]
    fn spots_servers_starting() {
        assert_eq!(listen_ports("  \u{279C}  Local:   http://localhost:5173/"), [5173]);
        assert_eq!(listen_ports("Server listening on port 3000"), [3000]);
        assert_eq!(listen_ports("INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)"), [8000]);
        assert_eq!(listen_ports("Listening on :8080"), [8080]);
        assert_eq!(listen_ports("listening on 0.0.0.0:9000"), [9000]);
        assert!(listen_ports("Connected to db at 10:30:15").is_empty());
        assert!(listen_ports("ssh listening on port 22").is_empty());
        assert!(listen_ports("Downloaded 3000 files").is_empty());
    }

    #[test]
    fn reads_the_folder_from_prompts_and_osc7() {
        assert_eq!(prompt_cwd("deploy@web:~/app$ ls").as_deref(), Some("~/app"));
        assert_eq!(prompt_cwd("root@db:/var/log# ").as_deref(), Some("/var/log"));
        assert_eq!(prompt_cwd("[admin@box /etc/nginx]$ ").as_deref(), Some("/etc/nginx"));
        assert_eq!(prompt_cwd("hello world"), None);
        let mut o = Observer::default();
        o.feed(b"\x1b]7;file://web/srv/my%20app\x07\x1b[32mServer listening on \x1b[1mport 4000\x1b[0m\r\n");
        assert_eq!(o.cwd.as_deref(), Some("/srv/my app"));
        assert_eq!(o.ports, [4000]);
        o.feed(b"Server listening on port 4000\r\n");
        assert_eq!(o.ports, [4000]);
        assert_eq!(o.since_osc, 2);
        o.feed(b"\x1b]7;file://web/etc\x07root@web:/etc# ");
        assert_eq!((o.cwd.as_deref(), o.since_osc), (Some("/etc"), 0));
    }

    #[test]
    fn searching_reads_only_new_lines() {
        let mut p = parser(5, 20, 50);
        let mut old = Searched::default();
        let mut hits = vec![];
        for i in 0..200 {
            p.process(format!("line {i} {}\r\n", if i % 7 == 0 { "error" } else { "ok" }).as_bytes());
            if i % 9 == 0 {
                hits = search_on(&mut p, "error", &mut old, hits).0;
                assert_eq!(hits, search(&mut p, "error").0, "after line {i}");
                assert!(i < 10 || old.lines <= 9 + 2 * 5, "{} lines read again", old.lines);
            }
        }
        hits = search_on(&mut p, "ok", &mut old, hits).0;
        assert_eq!(hits, search(&mut p, "ok").0);
        p.process(b"\x1b[2J\x1b[Hnothing");
        hits = search_on(&mut p, "ok", &mut old, hits).0;
        assert_eq!(hits, search(&mut p, "ok").0);
        p.set_size(std::num::NonZeroU16::new(5).unwrap(), std::num::NonZeroU16::new(12).unwrap());
        hits = search_on(&mut p, "ok", &mut old, hits).0;
        assert_eq!(hits, search(&mut p, "ok").0);
    }
}
