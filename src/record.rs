use crate::app::App;
use crate::ssh::TermSession;
use crate::term::{self, Parser};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use serde_json::json;
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BIGGEST: u64 = 200 * 1024 * 1024;
const HELD: usize = 64 * 1024;
const LONG_PAUSE: f64 = 2.0;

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

struct Hide {
    in_key: bool,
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

    fn text(&mut self, text: &str) -> String {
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

struct Held {
    file: std::fs::File,
    hide: Hide,
    waiting: Vec<(f64, String)>,
    size: usize,
    rest: Vec<u8>,
    full_screen: bool,
    written: u64,
}

impl Held {
    fn put(&mut self, at: f64, kind: &str, text: &str) {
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

    fn flush(&mut self) {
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

    fn take(&mut self, at: f64, data: &[u8], full_screen: bool) {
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

enum What {
    Out(String),
    Size(u16, u16),
}

pub struct Tape {
    cols: u16,
    rows: u16,
    events: Vec<(f64, What)>,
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

pub struct Player {
    title: String,
    tape: Tape,
    times: Vec<f64>,
    skip: bool,
    speed: f32,
    at: f64,
    next: usize,
    playing: bool,
    seen: Instant,
    parser: Parser,
}

impl Player {
    fn new(title: String, tape: Tape) -> Player {
        let parser = term::parser(tape.rows, tape.cols, 0);
        let mut p = Player { title, tape, times: vec![], skip: true, speed: 1.0, at: 0.0, next: 0, playing: true, seen: Instant::now(), parser };
        p.retime();
        p
    }

    fn retime(&mut self) {
        let real: Vec<f64> = self.tape.events.iter().map(|e| e.0).collect();
        self.times = if self.skip { shorten(&real, LONG_PAUSE) } else { real };
    }

    fn length(&self) -> f64 {
        self.times.last().copied().unwrap_or(0.0)
    }

    fn go(&mut self, to: f64) {
        if to < self.at {
            self.parser = term::parser(self.tape.rows, self.tape.cols, 0);
            self.next = 0;
        }
        self.at = to.clamp(0.0, self.length());
        while self.next < self.times.len() && self.times[self.next] <= self.at {
            match &self.tape.events[self.next].1 {
                What::Out(text) => self.parser.process(text.as_bytes()),
                What::Size(c, r) => {
                    let (rows, cols) = term::size(*r, *c);
                    self.parser.set_size(rows, cols);
                }
            }
            self.next += 1;
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        let passed = self.seen.elapsed().as_secs_f64();
        self.seen = Instant::now();
        if !self.playing {
            return;
        }
        self.go(self.at + passed * self.speed as f64);
        if self.at >= self.length() {
            self.playing = false;
        }
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}

type Loading = Arc<Mutex<Option<std::result::Result<(String, Tape), String>>>>;

#[derive(Default)]
pub struct Window {
    all: Vec<Saved>,
    list_job: crate::job::Job<Vec<Saved>>,
    pick_open: crate::job::Job<Option<PathBuf>>,
    loading: Option<Loading>,
    player: Option<Player>,
    error: String,
    deleting: Option<PathBuf>,
}

pub fn open(app: &mut App) {
    let list_job = crate::job::Job::default();
    list_job.start(&app.shared.rt, &app.shared.ctx, async {
        Ok(tokio::task::spawn_blocking(|| list(&folder())).await?)
    });
    app.pages.recordings = Some(Window { list_job, ..Default::default() });
}

fn play(w: &mut Window, path: PathBuf, title: String, ctx: &egui::Context) {
    let slot: Loading = Default::default();
    w.error.clear();
    w.loading = Some(slot.clone());
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        *slot.lock() = Some(read(&path).map(|t| (title, t)).map_err(|e| e.to_string()));
        ctx.request_repaint();
    });
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut w) = app.pages.recordings.take() else { return };
    if let Some(Ok(all)) = w.list_job.take() {
        w.all = all;
    }
    if let Some(Ok(Some(p))) = w.pick_open.take() {
        let title = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        play(&mut w, p, title, ctx);
    }
    if let Some(done) = w.loading.as_ref().and_then(|l| l.lock().take()) {
        w.loading = None;
        match done {
            Ok((title, tape)) => w.player = Some(Player::new(title, tape)),
            Err(e) => w.error = e,
        }
    }
    let room = ctx.content_rect().size() - Vec2::new(40.0, 90.0);
    let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let title = format!("{}  {}", icon::RECORD, w.player.as_ref().map_or("Recordings".to_string(), |p| p.title.clone()));
    egui::Window::new(title).id(egui::Id::unique("recordings")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center() + Vec2::new(0.0, 12.0)).fixed_size([900.0_f32.min(room.x), 540.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.set_min_size(ui.available_size());
        if w.player.is_some() {
            player_ui(app, ui, &mut w);
        } else {
            list_ui(app, ui, &mut w);
        }
    });
    if open {
        app.pages.recordings = Some(w);
    } else {
        w.list_job.cancel();
        w.pick_open.cancel();
    }
}

fn list_ui(app: &mut App, ui: &mut egui::Ui, w: &mut Window) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(format!("{}  Open a .cast file", icon::FOLDER_OPEN)).clicked() {
                let fut = rfd::AsyncFileDialog::new().add_filter("Terminal recording", &["cast"]).pick_file();
                w.pick_open.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new("Plain .cast files on this computer, also for asciinema. Passwords and tokens Burrow recognises are hidden.").size(12.0).color(pal::MUTED())).wrap());
            });
        });
    });
    if !w.error.is_empty() {
        ui.label(RichText::new(&w.error).color(pal::DANGER()));
    }
    ui.add_space(6.0);
    if w.list_job.running() && w.all.is_empty() {
        ui.add_space(50.0);
        ui.vertical_centered(|ui| {
            ui.spinner();
            ui.label(RichText::new("Loading recordings...").color(pal::MUTED()));
        });
        return;
    }
    if w.all.is_empty() {
        ui.add_space(50.0);
        ui.vertical_centered(|ui| {
            kit::big_icon(ui, icon::RECORD);
            ui.add_space(6.0);
            let text = if app.vault.settings.record_terminals { "Nothing recorded yet. Press the round button above a terminal." } else { "Nothing recorded yet. Turn recording on in Settings > Terminal." };
            ui.label(RichText::new(text).color(pal::MUTED()));
        });
        return;
    }
    let mut start = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for s in w.all.clone() {
            kit::card_frame().inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if ui.button(icon::PLAY).on_hover_text("Play").clicked() {
                        start = Some(s.clone());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if w.deleting.as_ref() == Some(&s.path) {
                            if ui.button("Cancel").clicked() {
                                w.deleting = None;
                            }
                            if ui.add(kit::danger_button("Delete")).clicked() {
                                match std::fs::remove_file(&s.path) {
                                    Ok(()) => w.all.retain(|x| x.path != s.path),
                                    Err(e) => w.error = format!("Could not delete the recording: {e}"),
                                }
                                w.deleting = None;
                            }
                        } else {
                            if ui.button(icon::TRASH).on_hover_text("Delete").clicked() {
                                w.deleting = Some(s.path.clone());
                            }
                            if ui.button(icon::EXPORT).on_hover_text("Save a copy").clicked() {
                                let name = s.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                                let from = s.path.clone();
                                let fut = rfd::AsyncFileDialog::new().set_file_name(name).add_filter("Terminal recording", &["cast"]).save_file();
                                let events = app.shared.events.clone();
                                let ctx = ui.ctx().clone();
                                app.shared.rt.spawn(async move {
                                    if let Some(h) = fut.await {
                                        let to = h.path().to_path_buf();
                                        let res = tokio::task::spawn_blocking(move || std::fs::copy(&from, &to).map(|_| to)).await;
                                        let msg = match res {
                                            Ok(Ok(p)) => (format!("Saved {}", p.display()), true),
                                            Ok(Err(e)) => (format!("Could not save the file: {e}"), false),
                                            Err(e) => (format!("Could not save the file: {e}"), false),
                                        };
                                        let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
                                        ctx.request_repaint();
                                    }
                                });
                            }
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let when = crate::clock::minute_of(s.at);
                            ui.add(egui::Label::new(RichText::new(&s.title).color(pal::TEXT())).truncate());
                            ui.add(egui::Label::new(RichText::new(format!("{when}  ·  {}  ·  {}", clock(s.lasts), crate::files::human_size(s.size))).size(12.0).color(pal::MUTED())).truncate());
                        });
                    });
                });
            });
            ui.add_space(4.0);
        }
    });
    if let Some(s) = start {
        play(w, s.path, s.title, ui.ctx());
    }
}

fn player_ui(app: &mut App, ui: &mut egui::Ui, w: &mut Window) {
    let Some(p) = w.player.as_mut() else { return };
    p.tick(ui.ctx());
    let mut back = false;
    egui::Panel::bottom("player-controls").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })).show(ui, |ui| {
        ui.horizontal(|ui| {
            back = ui.button(format!("{}  All", icon::ARROW_LEFT)).clicked();
            let ended = p.at >= p.length();
            let sign = if p.playing { icon::PAUSE } else if ended { icon::ARROW_COUNTER_CLOCKWISE } else { icon::PLAY };
            let space = !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Space));
            if ui.add(egui::Button::new(sign).min_size(Vec2::new(32.0, 0.0))).on_hover_text("Space").clicked() || space {
                if ended {
                    p.go(0.0);
                }
                p.playing = !p.playing;
                p.seen = Instant::now();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for s in [4.0, 2.0, 1.0] {
                    ui.selectable_value(&mut p.speed, s, format!("{s}x"));
                }
                if ui.checkbox(&mut p.skip, "Skip pauses").on_hover_text("No pause lasts longer than 2 seconds").changed() {
                    let share = if p.length() > 0.0 { p.next } else { 0 };
                    p.retime();
                    let to = p.times.get(share.saturating_sub(1)).copied().unwrap_or(0.0);
                    p.at = to;
                }
                ui.label(RichText::new(format!("{} / {}", clock(p.at), clock(p.length()))).monospace().size(12.0).color(pal::MUTED()));
                let mut at = p.at;
                ui.spacing_mut().slider_width = (ui.available_width() - 12.0).max(60.0);
                let length = p.length().max(0.1);
                if ui.add(egui::Slider::new(&mut at, 0.0..=length).show_value(false)).changed() {
                    p.go(at);
                }
            });
        });
    });
    egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
        let theme = &app.themes[app.vault.settings.term_theme.min(app.themes.len() - 1)];
        term::paint_fitted(ui, p.parser.screen(), theme, app.vault.settings.font_size);
    });
    if back {
        w.player = None;
        w.all = list(&folder());
    }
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

    #[test]
    fn a_session_is_recorded_and_played_back() {
        let dir = std::env::temp_dir().join(format!("burrow-cast-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.cast");
        std::fs::write(&path, "{\"version\":2,\"width\":40,\"height\":6,\"timestamp\":1700000000,\"title\":\"web\"}\n").unwrap();
        let file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        let mut h = Held { file, hide: Hide { in_key: false }, waiting: vec![], size: 0, rest: vec![], full_screen: false, written: 0 };
        for (i, part) in ["$ ", "e", "x", "port TOK", "EN=abcdef", "123456\r", "\n"].iter().enumerate() {
            h.take(i as f64, part.as_bytes(), false);
        }
        h.take(8.0, &"ż".as_bytes()[..1], false);
        h.take(8.1, &"ż".as_bytes()[1..], false);
        h.take(8.2, b" done\r\n", false);
        h.take(30.0, b"\x1b[?1049hfull", true);
        h.flush();
        h.put(31.0, "r", "50x8");
        drop(h);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("abcdef") && text.contains("[hidden]"), "{text}");
        let all = list(&dir);
        assert_eq!((all.len(), all[0].title.as_str(), all[0].lasts), (1, "web", 31.0));
        let mut p = Player::new("web".into(), read(&path).unwrap());
        assert!((p.length() - 5.0).abs() < 1.0, "pauses are cut: {}", p.length());
        p.skip = false;
        p.retime();
        p.go(9.0);
        assert!(p.parser.screen().contents().contains("ż done"), "{}", p.parser.screen().contents());
        p.go(31.0);
        assert_eq!((p.parser.screen().size().1.get(), p.parser.screen().contents().trim()), (50, "full"));
        p.go(0.5);
        assert!(!p.parser.screen().contents().contains("done"));
        std::fs::write(&path, "hello").unwrap();
        assert!(read(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
