use crate::ssh::TermSession;
use anyhow::{anyhow, bail, Result};
use serde_json::json;
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

const BIGGEST: u64 = 200 * 1024 * 1024;

const HELD: usize = 64 * 1024;

pub fn folder() -> PathBuf {
    crate::model::data_dir().join("recordings")
}

enum Msg {
    Output(Instant, Vec<u8>, bool),
    Size(Instant, u16, u16),
    Stop,
}

pub struct Recorder {
    tx: Sender<Msg>,
    writer: Option<std::thread::JoinHandle<()>>,
    pub path: PathBuf,
    pub since: Instant,
}

impl Recorder {
    pub fn output(&self, data: &[u8], full_screen: bool) {
        let _ = self.tx.send(Msg::Output(Instant::now(), data.to_vec(), full_screen));
    }

    pub fn size(&self, cols: u16, rows: u16) {
        let _ = self.tx.send(Msg::Size(Instant::now(), cols, rows));
    }

    pub fn finish(mut self) -> PathBuf {
        let _ = self.tx.send(Msg::Stop);
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
        self.path.clone()
    }
}

pub struct Hide {
    pub in_key: bool,
}

fn is_color(seq: &str) -> bool {
    seq.starts_with("\x1b[") && seq.ends_with('m')
}

fn pieces(text: &str) -> Vec<(bool, &str)> {
    let b = text.as_bytes();
    let (mut out, mut i, mut from) = (vec![], 0, 0);
    while i < b.len() {
        if b[i] != 0x1b {
            i += 1;
            continue;
        }
        if from < i {
            out.push((false, &text[from..i]));
        }
        let start = i;
        i += 1;
        match b.get(i) {
            Some(b'[') => {
                i += 1;
                while i < b.len() && !(0x40..=0x7e).contains(&b[i]) {
                    i += 1;
                }
                i += 1;
            }
            Some(b']') => {
                while i < b.len() && b[i] != 0x07 && !(b[i] == 0x1b && i > start + 1) {
                    i += 1;
                }
                i += if b.get(i) == Some(&0x1b) { 2 } else { 1 };
            }
            Some(_) => i += 1,
            None => {}
        }
        i = i.min(b.len());
        while !text.is_char_boundary(i) {
            i += 1;
        }
        out.push((true, &text[start..i]));
        from = i;
    }
    if from < b.len() {
        out.push((false, &text[from..]));
    }
    out
}

impl Hide {
    fn line(&mut self, raw: &str, plain: &str) -> String {
        if plain.contains("-----BEGIN") && plain.contains("PRIVATE KEY") {
            self.in_key = true;
            return "[private key hidden]".into();
        }
        if self.in_key {
            self.in_key = !plain.contains("-----END");
            return String::new();
        }
        let safe = crate::ai::redact(plain);
        if safe == plain.trim_end_matches('\n') {
            raw.to_string()
        } else {
            safe
        }
    }

    pub fn text(&mut self, text: &str) -> String {
        let (mut out, mut raw, mut plain) = (String::new(), String::new(), String::new());
        for (escape, piece) in pieces(text) {
            if escape {
                if is_color(piece) {
                    raw.push_str(piece);
                    continue;
                }
                out.push_str(&self.line(&raw, &plain));
                (raw, plain) = Default::default();
                out.push_str(piece);
                continue;
            }
            for c in piece.chars() {
                match c {
                    '\r' | '\n' => {
                        out.push_str(&self.line(&raw, &plain));
                        (raw, plain) = Default::default();
                        out.push(c);
                    }
                    '\x08' => {
                        plain.pop();
                        raw.push(c);
                    }
                    _ => {
                        plain.push(c);
                        raw.push(c);
                    }
                }
            }
        }
        out.push_str(&self.line(&raw, &plain));
        out
    }
}

pub struct Held {
    pub file: std::fs::File,
    pub hide: Hide,
    pub waiting: Vec<(f64, String)>,
    pub size: usize,
    pub rest: Vec<u8>,
    pub full_screen: bool,
    pub written: u64,
}

impl Held {
    pub fn put(&mut self, at: f64, kind: &str, text: &str) {
        if text.is_empty() || self.written > BIGGEST {
            return;
        }
        let mut line = json!([(at * 1e6).round() / 1e6, kind, text]).to_string();
        line.push('\n');
        self.written += line.len() as u64;
        let _ = self.file.write_all(line.as_bytes());
        if self.written > BIGGEST {
            let _ = self.file.write_all(json!([at, "o", "\r\n[Burrow stopped this recording: it reached 200 MB]\r\n"]).to_string().as_bytes());
        }
    }

    pub fn flush(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        self.size = 0;
        let Some(first) = waiting.first().map(|w| w.0) else { return };
        let all: String = waiting.iter().map(|w| w.1.as_str()).collect();
        let was_in_key = self.hide.in_key;
        let safe = self.hide.text(&all);
        if safe == all && !was_in_key {
            for (at, text) in &waiting {
                self.put(*at, "o", text);
            }
        } else {
            self.put(first, "o", &safe);
        }
    }

    pub fn take(&mut self, at: f64, data: &[u8], full_screen: bool) {
        if full_screen != self.full_screen {
            self.flush();
            self.full_screen = full_screen;
        }
        self.rest.extend_from_slice(data);
        let good = match std::str::from_utf8(&self.rest) {
            Ok(_) => self.rest.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => self.rest.len(),
        };
        let text = String::from_utf8_lossy(&self.rest[..good]).into_owned();
        self.rest.drain(..good);
        let cut = if full_screen { 0 } else { text.rfind('\n').map_or(0, |i| i + 1) };
        let (now, later) = text.split_at(cut);
        if !now.is_empty() {
            self.waiting.push((at, now.to_string()));
            self.flush();
        }
        if !later.is_empty() {
            self.size += later.len();
            self.waiting.push((at, later.to_string()));
        }
        if self.size > HELD {
            self.flush();
        }
    }
}

fn write_loop(rx: Receiver<Msg>, mut held: Held, began: Instant) {
    let at = |t: Instant| t.saturating_duration_since(began).as_secs_f64();
    loop {
        let wait = if held.full_screen && !held.waiting.is_empty() { Duration::from_millis(60) } else { Duration::from_secs(3600) };
        match rx.recv_timeout(wait) {
            Ok(Msg::Output(t, data, full_screen)) => held.take(at(t), &data, full_screen),
            Ok(Msg::Size(t, cols, rows)) => {
                held.flush();
                held.put(at(t), "r", &format!("{cols}x{rows}"));
            }
            Err(RecvTimeoutError::Timeout) => {
                if held.full_screen {
                    held.flush();
                }
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                held.flush();
                return;
            }
        }
    }
}

fn file_name(host: &str) -> String {
    let safe: String = host.chars().map(|c| if c.is_alphanumeric() || "-_. @".contains(c) { c } else { '_' }).take(60).collect();
    format!("{} {}", safe.trim().trim_matches('.'), crate::clock::text("%Y-%m-%d %H-%M-%S"))
}

pub fn start(s: &TermSession) -> Result<()> {
    if s.recorder.lock().is_some() {
        return Ok(());
    }
    let (cols, rows, full_screen, snap) = {
        let parser = s.parser.lock();
        let screen = parser.screen();
        (screen.size().1.get(), screen.size().0.get(), screen.alternate_screen(), screen.contents_formatted())
    };
    let dir = folder();
    std::fs::create_dir_all(&dir)?;
    let name = file_name(&s.host.display_name());
    let path = (0..100).map(|n| dir.join(if n == 0 { format!("{name}.cast") } else { format!("{name} {n}.cast") })).find(|p| !p.exists()).ok_or_else(|| anyhow!("Too many recordings with one name"))?;
    let head = json!({ "version": 2, "width": cols, "height": rows, "timestamp": crate::clock::unix(), "title": s.host.display_name(), "env": { "TERM": "xterm-256color" } });
    crate::secure::write_private(&path, format!("{head}\n").as_bytes())?;
    let file = std::fs::OpenOptions::new().append(true).open(&path)?;
    let (tx, rx) = channel();
    let began = Instant::now();
    let held = Held { file, hide: Hide { in_key: false }, waiting: vec![], size: 0, rest: vec![], full_screen, written: 0 };
    let writer = std::thread::spawn(move || write_loop(rx, held, began));
    let r = Recorder { tx, writer: Some(writer), path, since: began };
    r.output(snap.as_bytes(), full_screen);
    let mut slot = s.recorder.lock();
    if slot.is_some() {
        std::thread::spawn(move || {
            let _ = r.finish();
        });
        return Ok(());
    }
    *slot = Some(r);
    Ok(())
}

pub fn stop(s: &TermSession) -> Option<PathBuf> {
    let r = s.recorder.lock().take()?;
    Some(r.finish())
}

pub fn stop_async(s: &TermSession) -> Option<PathBuf> {
    let r = s.recorder.lock().take()?;
    let path = r.path.clone();
    std::thread::spawn(move || {
        let _ = r.finish();
    });
    Some(path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub title: String,
    pub at: i64,
    pub lasts: f64,
    pub size: u64,
}

fn describe(path: &Path) -> Option<Saved> {
    let mut f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    let mut first = String::new();
    std::io::BufReader::new(&f).take(64 * 1024).read_line(&mut first).ok()?;
    let head: serde_json::Value = serde_json::from_str(&first).ok()?;
    let tail = size.saturating_sub(256 * 1024);
    f.seek(SeekFrom::Start(tail)).ok()?;
    let mut end = vec![];
    f.read_to_end(&mut end).ok()?;
    let lasts = String::from_utf8_lossy(&end).lines().rev().find_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()?.get(0)?.as_f64()).unwrap_or(0.0);
    let title = head["title"].as_str().map(String::from).unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    Some(Saved { path: path.into(), title, at: head["timestamp"].as_i64().unwrap_or(0), lasts, size })
}

pub fn list(dir: &Path) -> Vec<Saved> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "cast"));
    let mut all: Vec<Saved> = files.filter_map(|p| describe(&p)).collect();
    all.sort_by_key(|s| std::cmp::Reverse(s.at));
    all
}

pub enum What {
    Out(String),
    Size(u16, u16),
}

pub struct Tape {
    pub cols: u16,
    pub rows: u16,
    pub events: Vec<(f64, What)>,
}

pub fn read(path: &Path) -> Result<Tape> {
    let mut lines = std::io::BufReader::new(std::fs::File::open(path)?).lines();
    let head: serde_json::Value = serde_json::from_str(&lines.next().ok_or_else(|| anyhow!("This file is empty"))??).map_err(|_| anyhow!("This is not a terminal recording"))?;
    let version = head["version"].as_u64().unwrap_or(0);
    if !(2..=3).contains(&version) {
        bail!("This recording uses a format Burrow does not know (version {version})");
    }
    let side = |v: &serde_json::Value, usual: u64| v.as_u64().unwrap_or(usual).clamp(2, 1000) as u16;
    let (cols, rows) = if version == 3 { (side(&head["term"]["cols"], 80), side(&head["term"]["rows"], 24)) } else { (side(&head["width"], 80), side(&head["height"], 24)) };
    let mut events = vec![];
    let mut now = 0.0;
    for line in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line?) else { continue };
        let (Some(t), Some(kind), Some(data)) = (v[0].as_f64(), v[1].as_str(), v[2].as_str()) else { continue };
        now = if version == 3 { now + t.max(0.0) } else { t.max(now) };
        match kind {
            "o" => events.push((now, What::Out(data.to_string()))),
            "r" => {
                if let Some((c, r)) = data.split_once('x').and_then(|(c, r)| Some((c.parse().ok()?, r.parse().ok()?))) {
                    events.push((now, What::Size(c, r)));
                }
            }
            _ => {}
        }
    }
    Ok(Tape { cols, rows, events })
}

pub fn shorten(times: &[f64], longest: f64) -> Vec<f64> {
    let (mut out, mut last, mut now) = (Vec::with_capacity(times.len()), 0.0, 0.0);
    for t in times {
        now += (t - last).clamp(0.0, longest);
        last = *t;
        out.push(now);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hide(text: &str) -> String {
        Hide { in_key: false }.text(text)
    }

    #[test]
    fn secrets_never_reach_the_file() {
        for plain in ["\x1b[32mme@web\x1b[0m:~$ ls -la\r\n", "50%\r75%\r100%\r\n", "zażółć \x1b[1;5Hgęślą\x1b]0;title\x07 x"] {
            assert_eq!(hide(plain), plain);
        }
        for secret in ["DB_PASSWORD=hunter2hunter2\r\n", "\x1b[33mDB_PASSWORD\x1b[0m=\x1b[32mhunter2hunter2\x1b[0m\r\n", "\x1b[3;1HAPI_TOKEN=hunter2hunter2\x1b[4;1Hnext"] {
            let safe = hide(secret);
            assert!(!safe.contains("hunter2") && safe.contains("[hidden]"), "{safe:?}");
        }
        let key = hide("-----BEGIN OPENSSH PRIVATE KEY-----\r\nAAAAsecret\r\nBBBB\r\n-----END OPENSSH PRIVATE KEY-----\r\nafter\r\n");
        assert!(!key.contains("secret") && key.contains("after"), "{key:?}");
    }
}
