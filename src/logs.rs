use crate::app::App;
use crate::job::{self, SUDO};
use crate::model::{Host, LogKind, LogSource, Vault};
use crate::services::Kind;
use crate::ssh::{self, shell_quote as q};
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use egui::{Color32, FontId, RichText, Vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use russh::ChannelMsg;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEEP: usize = 10_000;
const LONGEST: usize = 4000;
const AWAY: Duration = Duration::from_secs(60);
const DARK: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];
const LIGHT: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub source: String,
    pub text: String,
    pub note: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connecting,
    Live,
    Waiting(String),
}

#[derive(Default)]
struct Board {
    lines: VecDeque<Line>,
    version: u64,
    wanted: Vec<String>,
    links: HashMap<String, Link>,
    seen: Option<Instant>,
}

impl Board {
    fn push(&mut self, l: Line) {
        self.lines.push_back(l);
        while self.lines.len() > KEEP {
            self.lines.pop_front();
        }
        self.version = self.version.wrapping_add(1);
    }

    fn needs(&self, id: &str) -> bool {
        self.seen.is_some_and(|t| t.elapsed() < AWAY) && self.wanted.iter().any(|w| w == id)
    }
}

#[derive(Default)]
pub struct State {
    board: Arc<Mutex<Board>>,
    tasks: HashMap<String, tokio::task::JoinHandle<()>>,
    filter: String,
    frozen: Option<Vec<Line>>,
    cache_key: Option<(u64, bool, String, Vec<String>)>,
    cached: Vec<Line>,
    new: LogSource,
    adding: bool,
}

impl Drop for State {
    fn drop(&mut self) {
        self.board.lock().wanted.clear();
    }
}

pub fn command(s: &LogSource, lines: u32) -> String {
    let n = q(s.name.trim());
    let (ask, run) = match s.kind {
        LogKind::File => (format!("[ -r {n} ]"), format!("tail -n {lines} -F -- {n}")),
        LogKind::Systemd => ("id -nG | grep -qwE 'root|adm|systemd-journal'".into(), format!("journalctl -f -n {lines} -o short-iso -u {n}")),
        LogKind::Docker => ("docker ps >/dev/null 2>&1".into(), format!("docker logs -f --tail {lines} {n}")),
        LogKind::Pm2 => ("true".into(), format!("pm2 logs {n} --raw --lines {lines}")),
    };
    let script = format!("exec 3<&0; {run} </dev/null 2>&1 & p=$!; (cat <&3 >/dev/null; kill $p) >/dev/null 2>&1 & w=$!; wait $p; c=$?; kill $w 2>/dev/null; exit $c");
    format!("bash -lc {}", q(&format!("{SUDO}if {ask}; then S=''; fi; exec $S sh -c {}", q(&script))))
}

pub fn clean(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
        if out.len() > LONGEST {
            out.push_str(" ...");
            break;
        }
    }
    out
}

pub fn matches(filter: &str, name: &str, text: &str) -> bool {
    let hay = format!("{name} {text}").to_lowercase();
    filter.to_lowercase().split_whitespace().all(|w| match w.strip_prefix('-').filter(|w| !w.is_empty()) {
        Some(not) => !hay.contains(not),
        None => hay.contains(w),
    })
}

pub async fn follow(host: &Host, vault: &Vault, s: &LogSource, lines: u32, mut on: impl FnMut(String) -> bool) -> Result<()> {
    let link = job::connect(host, vault).await?;
    let mut ch = link.handle.channel_open_session().await?;
    ch.exec(true, command(s, lines)).await?;
    let mut rest: Vec<u8> = vec![];
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ch.wait()).await {
            Err(_) => {
                if !on(String::new()) {
                    break;
                }
            }
            Ok(Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. })) => {
                rest.extend_from_slice(&data);
                let mut keep = true;
                while let Some(i) = rest.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = rest.drain(..=i).collect();
                    let text = clean(&String::from_utf8_lossy(&line));
                    keep &= text.is_empty() || on(text);
                }
                if rest.len() > 4 * LONGEST {
                    keep &= on(clean(&String::from_utf8_lossy(&rest)));
                    rest.clear();
                }
                if !keep {
                    break;
                }
            }
            Ok(Some(ChannelMsg::ExitStatus { exit_status })) => bail!("The log ended (exit code {exit_status})"),
            Ok(Some(ChannelMsg::Close) | None) => bail!("The connection was lost"),
            Ok(Some(_)) => {}
        }
    }
    let _ = ch.close().await;
    Ok(())
}

async fn watch(board: Arc<Mutex<Board>>, ctx: egui::Context, host: Host, vault: Vault, s: LogSource) {
    let mut lines = 200;
    loop {
        board.lock().links.insert(s.id.clone(), Link::Connecting);
        let mut got = false;
        let r = ssh::quietly(follow(&host, &vault, &s, lines, |text| {
            let mut b = board.lock();
            if !b.needs(&s.id) {
                return false;
            }
            b.links.insert(s.id.clone(), Link::Live);
            got = true;
            if !text.is_empty() {
                b.push(Line { source: s.id.clone(), text, note: false });
                drop(b);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            true
        }))
        .await;
        let Err(e) = r else {
            board.lock().links.remove(&s.id);
            return;
        };
        {
            let mut b = board.lock();
            let why = e.to_string();
            if got {
                lines = 0;
                b.push(Line { source: s.id.clone(), text: format!("{why}. Lines may be missing here."), note: true });
            }
            b.links.insert(s.id.clone(), Link::Waiting(why));
        }
        ctx.request_repaint();
        tokio::time::sleep(Duration::from_secs(10)).await;
        let mut b = board.lock();
        if !b.needs(&s.id) {
            b.links.remove(&s.id);
            return;
        }
    }
}

fn color(slot: usize) -> Color32 {
    let light = pal::BG().r() > 128;
    let c = if light { LIGHT } else { DARK }[slot % 8];
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn keep_running(app: &mut App) {
    let sources = app.vault.settings.log_sources.clone();
    let st = &mut app.pages.live_logs;
    {
        let mut b = st.board.lock();
        b.seen = Some(Instant::now());
        b.wanted = sources.iter().filter(|s| s.on).map(|s| s.id.clone()).collect();
    }
    st.tasks.retain(|_, t| !t.is_finished());
    for s in sources.iter().filter(|s| s.on) {
        let Some(h) = app.vault.host_by_id(&s.host_id).cloned() else { continue };
        if !st.tasks.contains_key(&s.id) {
            st.tasks.insert(s.id.clone(), app.shared.rt.spawn(watch(st.board.clone(), app.shared.ctx.clone(), h, app.vault.clone(), s.clone())));
        }
    }
}

const FILES: [&str; 5] = ["/var/log/nginx/access.log", "/var/log/nginx/error.log", "/var/log/syslog", "/var/log/auth.log", "/var/log/apache2/error.log"];

fn service_kind(k: LogKind) -> Option<Kind> {
    match k {
        LogKind::File => None,
        LogKind::Systemd => Some(Kind::Systemd),
        LogKind::Docker => Some(Kind::Docker),
        LogKind::Pm2 => Some(Kind::Pm2),
    }
}

fn add_form(app: &mut App, ui: &mut egui::Ui) {
    let hosts = app.vault.hosts.clone();
    if !hosts.iter().any(|h| h.id == app.pages.live_logs.new.host_id) {
        app.pages.live_logs.new.host_id = hosts[0].id.clone();
    }
    let n = app.pages.live_logs.new.clone();
    let host = hosts.iter().find(|h| h.id == n.host_id).cloned().unwrap_or_else(|| hosts[0].clone());
    let kind = service_kind(n.kind);
    let (names, loading): (Vec<String>, bool) = match kind {
        None => (FILES.map(String::from).to_vec(), false),
        Some(k) => {
            let hub = app.pages.services.hub.clone();
            let found = hub.hosts.lock().get(&host.id).map(|s| (s.listing.clone(), s.loading, s.error.is_some()));
            let listed = found.as_ref().and_then(|(l, ..)| l.as_ref()).and_then(|l| l.get(k).clone());
            if found.as_ref().is_none_or(|(l, loading, failed)| l.is_none() && !loading && !failed) {
                hub.refresh(&app.shared.rt, ui.ctx(), host.clone(), app.vault.clone(), vec![Kind::Pm2, Kind::Docker, Kind::Systemd]);
            }
            let names = listed.and_then(Result::ok).unwrap_or_default().into_iter().filter(|s| s.running || s.failed).map(|s| s.name).collect();
            (names, found.is_none_or(|f| f.1))
        }
    };
    let (mut add, mut close) = (false, false);
    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let new = &mut app.pages.live_logs.new;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("log-host").selected_text(host.display_name()).show_ui(ui, |ui| {
                for h in &hosts {
                    ui.selectable_value(&mut new.host_id, h.id.clone(), h.display_name());
                }
            }).response.on_hover_text("Server");
            for (k, name) in [(LogKind::File, "File"), (LogKind::Systemd, "systemd"), (LogKind::Docker, "Docker"), (LogKind::Pm2, "pm2")] {
                if ui.selectable_value(&mut new.kind, k, name).changed() {
                    new.name.clear();
                }
            }
            ui.add(kit::field(&mut new.name).hint_text(if new.kind == LogKind::File { "/path/to/file.log" } else { "name" }).desired_width(230.0));
            crate::ui::menu_button(ui, format!("Pick  {}", icon::CARET_DOWN), |ui| {
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    if loading {
                        ui.spinner();
                    } else if names.is_empty() {
                        ui.label(RichText::new("Nothing found").color(pal::MUTED()));
                    }
                    for x in &names {
                        if ui.button(x).clicked() {
                            new.name = x.clone();
                            ui.close();
                        }
                    }
                });
            });
            add = ui.add_enabled(!new.name.trim().is_empty(), kit::primary_button("Add")).clicked();
            close = ui.button("Close").clicked();
        });
    });
    if add {
        let new = &mut app.pages.live_logs.new;
        let s = LogSource { id: crate::model::new_id(), name: new.name.trim().to_string(), on: true, ..new.clone() };
        new.name.clear();
        app.vault.settings.log_sources.push(s);
        app.save();
    }
    if add || close {
        app.pages.live_logs.adding = false;
    }
    ui.add_space(6.0);
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    crate::pages::head(app, ui, "Logs of many servers in one place, as they are written. Burrow stops reading a minute after you leave this page.", |app, ui| {
        if ui.add_enabled(!app.vault.hosts.is_empty(), kit::primary_button("+ Add a log")).clicked() {
            app.pages.live_logs.adding = true;
        }
    });
    if app.pages.live_logs.adding && !app.vault.hosts.is_empty() {
        add_form(app, ui);
    }
    keep_running(app);
    ui.ctx().request_repaint_after(Duration::from_secs(5));
    let sources = app.vault.settings.log_sources.clone();
    if sources.is_empty() {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            kit::big_icon(ui, icon::SCROLL);
            ui.add_space(8.0);
            ui.label(RichText::new("No logs yet").size(17.0).strong().color(pal::TEXT()));
            ui.label(RichText::new("Add a file, a systemd service, a container or a pm2 app from any of your servers.").color(pal::MUTED()));
        });
        return;
    }
    let names: HashMap<String, (String, Color32)> = sources
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let host = app.vault.host_by_id(&s.host_id).map_or("removed server".into(), |h| h.display_name());
            let short = s.name.rsplit('/').next().unwrap_or(&s.name);
            (s.id.clone(), (format!("{host} {short}"), color(i)))
        })
        .collect();
    let links = app.pages.live_logs.board.lock().links.clone();
    let (mut toggle, mut remove) = (None, None);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for s in &sources {
            let (name, color) = &names[&s.id];
            let state = links.get(&s.id).filter(|_| s.on);
            let (note, problem) = match state {
                None if s.on => ("starting".to_string(), false),
                None => ("off".to_string(), false),
                Some(Link::Connecting) => ("connecting".into(), false),
                Some(Link::Live) => ("live".into(), false),
                Some(Link::Waiting(e)) => (format!("{e}. Trying again every 10 seconds."), true),
            };
            egui::Frame::new().fill(pal::CARD()).corner_radius(8.0).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let dot = if problem { icon::WARNING } else if s.on { icon::CIRCLE } else { icon::CIRCLE_DASHED };
                    ui.label(RichText::new(dot).size(12.0).color(if problem { pal::WARN() } else if s.on { *color } else { pal::MUTED() }));
                    if ui.add(egui::Button::new(RichText::new(name).size(12.5).color(if s.on { pal::TEXT() } else { pal::MUTED() })).frame(false)).on_hover_text(format!("{}: {note}. Click to turn it {}.", s.name, if s.on { "off" } else { "on" })).clicked() {
                        toggle = Some(s.id.clone());
                    }
                    if ui.add(egui::Button::new(RichText::new(icon::X).size(11.0).color(pal::MUTED())).frame(false)).on_hover_text("Remove from this page").clicked() {
                        remove = Some(s.id.clone());
                    }
                });
            });
        }
    });
    if toggle.is_some() || remove.is_some() {
        app.vault.settings.log_sources.retain(|s| Some(&s.id) != remove.as_ref());
        if let Some(s) = app.vault.settings.log_sources.iter_mut().find(|s| Some(&s.id) == toggle.as_ref()) {
            s.on = !s.on;
        }
        app.save();
    }
    ui.add_space(4.0);
    let st = &mut app.pages.live_logs;
    ui.horizontal(|ui| {
        ui.add(kit::field(&mut st.filter).hint_text(format!("{}  Filter, e.g. error -health", icon::FUNNEL)).desired_width(260.0)).on_hover_text("Shows lines with all these words. Put - before a word to hide lines with it.");
        let paused = st.frozen.is_some();
        if ui.button(if paused { format!("{}  Go on", icon::PLAY) } else { format!("{}  Pause", icon::PAUSE) }).clicked() {
            st.frozen = if paused { None } else { Some(st.board.lock().lines.iter().cloned().collect()) };
        }
        if ui.button(format!("{}  Clear", icon::ERASER)).clicked() {
            let mut b = st.board.lock();
            b.lines.clear();
            b.version = b.version.wrapping_add(1);
            st.frozen = None;
        }
        if paused {
            ui.label(RichText::new("Paused. New lines wait.").size(12.0).color(pal::WARN()));
        }
    });
    ui.add_space(6.0);
    let board = st.board.clone();
    let filter = st.filter.clone();
    let on: Vec<String> = sources.iter().filter(|s| s.on).map(|s| s.id.clone()).collect();
    let version = board.lock().version;
    let key = (version, st.frozen.is_some(), filter.clone(), on.clone());
    if st.cache_key.as_ref() != Some(&key) {
        let name_of = |id: &str| names.get(id).map_or("", |n| n.0.as_str());
        st.cached = match &st.frozen {
            Some(f) => f.iter().filter(|l| on.iter().any(|id| id == &l.source) && matches(&filter, name_of(&l.source), &l.text)).cloned().collect(),
            None => board.lock().lines.iter().filter(|l| on.iter().any(|id| id == &l.source) && matches(&filter, name_of(&l.source), &l.text)).cloned().collect(),
        };
        st.cache_key = Some(key);
    }
    let shown = &st.cached;
    let widest = on.iter().map(|id| names.get(id).map_or(0, |n| n.0.chars().count())).max().unwrap_or(0).min(26);
    egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(ui.available_height());
        if shown.is_empty() {
            ui.label(RichText::new(if filter.trim().is_empty() { "Waiting for lines." } else { "No lines match the filter." }).color(pal::MUTED()));
            return;
        }
        let font = FontId::monospace(12.0);
        let height = ui.fonts_mut(|f| f.row_height(&font));
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::both().auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, height, shown.len(), |ui, range| {
            for l in &shown[range] {
                let Some((name, color)) = names.get(&l.source) else { continue };
                let mut job = egui::text::LayoutJob::default();
                job.append("\u{2502} ", 0.0, egui::TextFormat::simple(font.clone(), *color));
                let short: String = name.chars().take(widest).collect();
                job.append(&format!("{short:<widest$}  "), 0.0, egui::TextFormat::simple(font.clone(), pal::MUTED()));
                let text = if l.note { pal::WARN() } else { crate::preview::log_color(&l.text) };
                job.append(&l.text, 0.0, egui::TextFormat::simple(font.clone(), text));
                ui.add(egui::Label::new(job).extend());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cleaned_and_filtered() {
        assert_eq!(clean("\u{1b}[31mred\u{1b}[0m\ta\r\n\u{7}"), "red    a");
        assert!(clean(&"x".repeat(9000)).len() < 4100);
        assert!(matches("", "web", "a") && matches("WEB err", "web-1", "Error 5") && !matches("web -health", "web", "GET /health"));
        assert!(matches("-", "a", "a - b") && !matches("db", "web", "a"));
    }

    #[test]
    fn only_the_newest_lines_stay() {
        let mut b = Board::default();
        for i in 0..KEEP + 5 {
            b.push(Line { source: "a".into(), text: i.to_string(), note: false });
        }
        assert_eq!((b.lines.len(), b.lines[0].text.as_str()), (KEEP, "5"));
    }

    #[test]
    fn names_stay_inside_quotes() {
        for kind in [LogKind::File, LogKind::Systemd, LogKind::Docker, LogKind::Pm2] {
            let c = command(&LogSource { kind, name: "a; rm -rf ~".into(), ..Default::default() }, 5);
            assert!(!c.contains("\" a; rm") && c.starts_with("bash -lc '"), "{c}");
        }
    }
}
