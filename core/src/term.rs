use crate::ssh::TermSession;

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

pub fn typed_so_far(screen: &vt100::Screen) -> Option<String> {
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
pub struct Searched {
    key: (String, u16, bool),
    first: usize,
    through: usize,
    #[cfg(test)]
    lines: usize,
}

type Hits = Vec<(usize, u16, u16)>;

pub fn search_on(p: &mut Parser, q: &str, old: &mut Searched, hits: Hits) -> (Hits, usize) {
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

pub fn text_between(p: &mut Parser, a: (usize, u16), b: (usize, u16)) -> String {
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

pub fn link_at(screen: &vt100::Screen, r: u16, c: u16, rows: u16, cols: u16) -> Option<String> {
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
