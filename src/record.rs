pub use burrow_core::record::*;
use crate::app::App;
use crate::term::{self, Parser};
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LONG_PAUSE: f64 = 2.0;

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
