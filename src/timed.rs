use crate::app::App;
use crate::model::{self, Host, Snippet, Vault};
use crate::ui::pal;
use egui::RichText;
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEEP_OUTPUT: usize = 64 * 1024;
const LIMIT: Duration = Duration::from_secs(300);
const AT_ONCE: usize = 4;
pub const CHOICES: [u32; 6] = [1, 3, 6, 12, 24, 168];

static TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(AT_ONCE);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Timer {
    pub every_hours: u32,
    pub hosts: Vec<String>,
    pub command: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Last {
    at: String,
    output: Option<String>,
    changed_at: String,
    before: String,
    error: String,
}

type Results = BTreeMap<String, Last>;

struct Finished {
    key: String,
    title: String,
    result: Result<String, String>,
}

#[derive(Default)]
pub struct State {
    results: Option<Results>,
    running: Arc<Mutex<HashSet<String>>>,
    done: Arc<Mutex<Vec<Finished>>>,
    checked_at: Option<Instant>,
    open: Option<String>,
}

impl State {
    #[cfg(test)]
    pub fn shown(&self, snippet: &str, host: &str) -> Option<Result<String, String>> {
        let l = self.results.as_ref()?.get(&key(snippet, host))?;
        Some(if l.error.is_empty() { Ok(l.output.clone().unwrap_or_default()) } else { Err(l.error.clone()) })
    }
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Off,
    Ready(String),
    Changed,
}

pub fn every(h: u32) -> String {
    match h {
        1 => "Every hour".into(),
        24 => "Every day".into(),
        168 => "Every week".into(),
        h => format!("Every {h} hours"),
    }
}

pub fn ready_command(s: &Snippet) -> Result<String, String> {
    if s.command.trim().is_empty() {
        return Err("Write a command first".into());
    }
    let values = model::snippet_params(&s.command);
    if let Some((name, _)) = values.iter().find(|(_, d)| d.is_empty()) {
        return Err(format!("Nobody is there to type a value for {name}. Give it a default, like {{{{{name}:value}}}}"));
    }
    Ok(s.for_exec(&model::fill_snippet(&s.command, &values)))
}

pub fn plan(s: &Snippet) -> Plan {
    if s.timer.every_hours == 0 || s.timer.hosts.is_empty() {
        return Plan::Off;
    }
    match ready_command(s) {
        Ok(c) if c == s.timer.command => Plan::Ready(c),
        _ => Plan::Changed,
    }
}

fn key(snippet: &str, host: &str) -> String {
    format!("{snippet}|{host}")
}

fn file() -> PathBuf {
    model::data_dir().join("timed-snippets.json")
}

fn load() -> Results {
    std::fs::read_to_string(file()).ok().and_then(|t| crate::secure::open(&t).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(r: &Results) -> anyhow::Result<()> {
    let sealed = crate::secure::seal(&serde_json::to_string(r)?)?;
    crate::secure::write_private_atomic(&file(), sealed.as_bytes())?;
    Ok(())
}

fn due(last: Option<&Last>, every_hours: u32, now: jiff::civil::DateTime) -> bool {
    let Some(l) = last else { return true };
    match crate::clock::read(&l.at) {
        Some(t) => {
            let passed = crate::clock::minutes_between(t, now);
            passed < 0 || passed >= every_hours as i64 * 60 - 1
        }
        None => true,
    }
}

fn note(last: &mut Last, result: Result<String, String>, at: String) -> bool {
    last.at = at.clone();
    match result {
        Err(e) => {
            last.error = e;
            false
        }
        Ok(out) => {
            last.error.clear();
            let changed = last.output.as_ref().is_some_and(|o| *o != out);
            if changed {
                last.before = last.output.take().unwrap_or_default();
                last.changed_at = at;
            }
            last.output = Some(out);
            changed
        }
    }
}

fn jobs(v: &Vault, results: &Results, now: jiff::civil::DateTime, wanted: Option<&str>) -> Vec<(Snippet, Host, String)> {
    let mut out = vec![];
    for s in &v.snippets {
        let Plan::Ready(cmd) = plan(s) else { continue };
        for h in s.timer.hosts.iter().filter_map(|id| v.host_by_id(id)) {
            let time = match wanted {
                Some(id) => id == s.id,
                None => due(results.get(&key(&s.id, &h.id)), s.timer.every_hours, now),
            };
            if time {
                out.push((s.clone(), h.clone(), cmd.clone()));
            }
        }
    }
    out
}

fn printed(r: crate::ssh::ExecResult) -> Result<String, String> {
    if r.timed_out {
        return Err(format!("It took longer than {} minutes", LIMIT.as_secs() / 60));
    }
    let mut out = format!("{}{}", r.stdout, r.stderr).trim_end().to_string();
    if out.len() > KEEP_OUTPUT {
        let mut to = KEEP_OUTPUT;
        while !out.is_char_boundary(to) {
            to -= 1;
        }
        out.truncate(to);
        out.push_str("\n[only the start is kept]");
    }
    if r.exit_code != Some(0) {
        out.push_str(&format!("\n[exit code {}]", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into())));
    }
    Ok(out.trim_start_matches('\n').to_string())
}

pub fn run(app: &mut App, wanted: Option<&str>) {
    let now = crate::clock::now();
    let results = app.pages.timed.results.get_or_insert_with(load);
    for (s, h, cmd) in jobs(&app.vault, results, now, wanted) {
        let st = &app.pages.timed;
        let key = key(&s.id, &h.id);
        if !st.running.lock().insert(key.clone()) {
            continue;
        }
        let (running, done, ctx, vault) = (st.running.clone(), st.done.clone(), app.shared.ctx.clone(), app.vault.clone());
        let title = format!("{} on {}", s.name, h.display_name());
        app.shared.rt.spawn(async move {
            let _turn = TURNS.acquire().await;
            let work = async {
                let link = crate::job::connect(&h, &vault).await?;
                crate::ssh::exec(&link.handle, &cmd, LIMIT, None).await
            };
            let result = crate::ssh::quietly(work).await.map_err(|e| e.to_string()).and_then(printed);
            running.lock().remove(&key);
            done.lock().push(Finished { key, title, result });
            ctx.request_repaint();
        });
    }
}

pub fn tick(app: &mut App) {
    let finished: Vec<Finished> = std::mem::take(&mut *app.pages.timed.done.lock());
    if !finished.is_empty() {
        let mut changed = vec![];
        let results = app.pages.timed.results.get_or_insert_with(load);
        for f in finished {
            if note(results.entry(f.key).or_default(), f.result, model::now()) {
                changed.push(f.title);
            }
        }
        let known: HashSet<String> = app.vault.snippets.iter().flat_map(|s| s.timer.hosts.iter().map(|h| key(&s.id, h))).collect();
        results.retain(|k, _| known.contains(k));
        if let Err(e) = save(results) {
            app.toast(format!("Could not save the results of timed snippets: {e}"), false);
        }
        for title in changed {
            app.toast(format!("{title}: the output changed"), true);
            crate::alerts::notify("Burrow: the output changed", &title);
        }
    }
    if app.pages.timed.checked_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) || app.started_at().elapsed() < Duration::from_secs(20) {
        return;
    }
    app.pages.timed.checked_at = Some(Instant::now());
    if app.vault.snippets.iter().any(|s| s.timer.every_hours > 0) {
        run(app, None);
    }
}

pub fn editor(ui: &mut egui::Ui, s: &mut Snippet, hosts: &[Host]) {
    let mut on = s.timer.every_hours > 0;
    if ui.checkbox(&mut on, "Run by itself while Burrow is open, and tell me when the output changes").changed() {
        s.timer.every_hours = if on { 6 } else { 0 };
    }
    if !on {
        return;
    }
    ui.indent("timer", |ui| {
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("timer-every").width(140.0).selected_text(every(s.timer.every_hours)).show_ui(ui, |ui| {
                for h in CHOICES {
                    ui.selectable_value(&mut s.timer.every_hours, h, every(h));
                }
            });
            s.timer.hosts.retain(|id| hosts.iter().any(|h| h.id == *id));
            let text = match s.timer.hosts.len() {
                0 => "On which servers?".to_string(),
                1 => hosts.iter().find(|h| h.id == s.timer.hosts[0]).map(|h| h.display_name()).unwrap_or_default(),
                n => format!("{n} servers"),
            };
            crate::ui::menu_button(ui, format!("{text}  {}", icon::CARET_DOWN), |ui| {
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for h in hosts {
                        let mut on = s.timer.hosts.contains(&h.id);
                        if ui.checkbox(&mut on, h.display_name()).changed() {
                            if on {
                                s.timer.hosts.push(h.id.clone());
                            } else {
                                s.timer.hosts.retain(|x| *x != h.id);
                            }
                        }
                    }
                });
            });
        });
        ui.label(RichText::new("Best for commands that print the same thing until something is different, like docker ps --format '{{.Names}} {{.State}}'. With the time or load in it, every run looks changed.").size(11.5).color(pal::MUTED()));
        if let Err(e) = ready_command(s) {
            ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
        }
        let risks = crate::danger::check(&s.command);
        if !risks.is_empty() {
            ui.label(RichText::new(format!("{}  This can do damage and would run without asking: {}", icon::WARNING, risks.join(", "))).size(12.5).color(pal::WARN()));
        }
    });
}

pub fn problem(s: &Snippet) -> Option<String> {
    if s.timer.every_hours == 0 {
        return None;
    }
    if s.timer.hosts.is_empty() {
        return Some("Choose a server to run it on".into());
    }
    ready_command(s).err()
}

pub fn approve(s: &mut Snippet) {
    if s.timer.every_hours == 0 {
        s.timer = Timer::default();
    } else if let Ok(c) = ready_command(s) {
        s.timer.command = c;
    }
}

pub fn badge(app: &mut App, ui: &mut egui::Ui, s: &Snippet) {
    let (text, color) = match plan(s) {
        Plan::Off => return,
        Plan::Changed => (format!("{}  Paused, the command was changed", icon::WARNING), pal::WARN()),
        Plan::Ready(_) => {
            let results = app.pages.timed.results.get_or_insert_with(load);
            let bad = s.timer.hosts.iter().filter(|h| results.get(&key(&s.id, h)).is_some_and(|l| !l.error.is_empty())).count();
            match bad {
                0 => (format!("{}  {}", icon::CLOCK, every(s.timer.every_hours)), pal::ACCENT()),
                _ => (format!("{}  {}, last time it did not work", icon::CLOCK, every(s.timer.every_hours)), pal::WARN()),
            }
        }
    };
    if ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).sense(egui::Sense::click()).truncate()).on_hover_text("See what it printed").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        app.pages.timed.open = Some(s.id.clone());
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(s) = app.pages.timed.open.clone().and_then(|id| app.vault.find_snippet(&id).cloned()) else {
        app.pages.timed.open = None;
        return;
    };
    let busy: HashSet<String> = app.pages.timed.running.lock().clone();
    let results = app.pages.timed.results.get_or_insert_with(load).clone();
    let (mut close, mut now) = (false, false);
    crate::changes_page::modal(ctx, "timed", |ui| {
        ui.label(RichText::new(&s.name).strong().size(16.0).color(pal::TEXT()));
        ui.label(RichText::new(every(s.timer.every_hours)).size(12.5).color(pal::MUTED()));
        if plan(&s) == Plan::Changed {
            ui.label(RichText::new("The command is not the one you turned this on for, so it waits. Open the snippet, read it and save it to go on.").size(12.5).color(pal::WARN()));
        }
        ui.add_space(6.0);
        for h in s.timer.hosts.iter().filter_map(|id| app.vault.host_by_id(id)) {
            let k = key(&s.id, &h.id);
            let last = results.get(&k);
            ui.horizontal(|ui| {
                ui.label(RichText::new(h.display_name()).strong().color(pal::TEXT()));
                if busy.contains(&k) {
                    ui.spinner();
                }
                let text = match last {
                    None => "not run yet".to_string(),
                    Some(l) if l.changed_at.is_empty() => format!("{}  ·  no changes so far", l.at),
                    Some(l) => format!("{}  ·  changed {}", l.at, l.changed_at),
                };
                ui.label(RichText::new(text).size(11.5).color(pal::MUTED()));
            });
            let Some(l) = last else { continue };
            if !l.error.is_empty() {
                ui.add(egui::Label::new(RichText::new(&l.error).size(12.5).color(pal::DANGER())).wrap());
            }
            if let Some(out) = &l.output {
                let shown = if l.changed_at.is_empty() {
                    out.lines().map(|t| (pal::TEXT(), t.to_string())).collect::<Vec<_>>()
                } else {
                    crate::undo::compact_diff(&crate::undo::line_diff(&l.before, out), 2)
                        .into_iter()
                        .map(|x| match x {
                            Some(('+', t)) => (pal::OK(), format!("+ {t}")),
                            Some(('-', t)) => (pal::DANGER(), format!("- {t}")),
                            Some((_, t)) => (pal::MUTED(), format!("  {t}")),
                            None => (pal::MUTED(), "  …".to_string()),
                        })
                        .collect()
                };
                egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().id_salt(("timed-out", &k)).max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for (color, text) in shown.iter().take(400) {
                            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(*color)).wrap());
                        }
                    });
                });
            }
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            now = ui.add_enabled(matches!(plan(&s), Plan::Ready(_)) && busy.is_empty(), egui::Button::new("Run now")).clicked();
            close = ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if now {
        run(app, Some(&s.id));
    }
    if close {
        app.pages.timed.open = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(command: &str) -> Snippet {
        let mut s = Snippet { command: command.into(), timer: Timer { every_hours: 6, hosts: vec!["h".into()], ..Default::default() }, ..Default::default() };
        approve(&mut s);
        s
    }

    fn at(text: &str) -> jiff::civil::DateTime {
        crate::clock::read(text).unwrap()
    }

    #[test]
    fn nothing_runs_by_itself_until_turned_on() {
        assert_eq!(plan(&Snippet { command: "uptime".into(), ..Default::default() }), Plan::Off);
        assert_eq!(plan(&timed("df -h")), Plan::Ready("df -h".into()));
        assert!(Vault::starter().snippets.iter().all(|s| plan(s) == Plan::Off));
    }

    #[test]
    fn a_changed_command_waits_for_the_user() {
        let mut s = timed("docker ps");
        s.command = "rm -rf /srv".into();
        assert_eq!(plan(&s), Plan::Changed);
        let v = Vault { snippets: vec![s], hosts: vec![Host { id: "h".into(), ..Default::default() }], ..Default::default() };
        assert!(jobs(&v, &Results::new(), at("2026-01-02 12:00:00"), None).is_empty());
        assert!(jobs(&v, &Results::new(), at("2026-01-02 12:00:00"), Some(&v.snippets[0].id)).is_empty());
    }

    #[test]
    fn values_without_a_default_cannot_run_alone() {
        assert!(problem(&timed("systemctl status {{name}}")).unwrap().contains("{{name:value}}"));
        assert_eq!(plan(&timed("systemctl status {{name:nginx}}")), Plan::Ready("systemctl status nginx".into()));
    }

    #[test]
    fn only_a_snippet_saved_here_keeps_its_timer() {
        use crate::{bundle, lan_sync};
        let here = Vault { snippets: vec![timed("docker ps")], ..Default::default() };
        let mut there = Vault::default();
        lan_sync::apply_items(&mut there, &lan_sync::items_of(&here));
        assert_eq!(plan(&there.snippets[0]), Plan::Off);
        there.snippets[0].command = "docker ps; id".into();
        let mut back = here.clone();
        lan_sync::apply_items(&mut back, &lan_sync::items_of(&there));
        assert_eq!(plan(&back.snippets[0]), Plan::Changed);
        let parts: HashSet<bundle::Part> = [bundle::Part::Snippets].into();
        let mut other = Vault::default();
        bundle::apply(&mut other, bundle::collect(&here, &parts), &parts, true).unwrap();
        assert_eq!(plan(&other.snippets[0]), Plan::Off);
    }

    #[test]
    fn runs_again_after_the_chosen_time() {
        let last = Last { at: "2026-01-02 12:00:00".into(), ..Default::default() };
        assert!(due(None, 6, at("2026-01-02 12:00:00")));
        assert!(!due(Some(&last), 6, at("2026-01-02 17:00:00")));
        assert!(due(Some(&last), 6, at("2026-01-02 18:00:00")));
        assert!(due(Some(&last), 6, at("2026-01-01 18:00:00")));
    }

    #[test]
    fn only_a_different_output_is_news() {
        let mut l = Last::default();
        assert!(!note(&mut l, Ok("a".into()), "1".into()));
        assert!(!note(&mut l, Ok("a".into()), "2".into()));
        assert!(!note(&mut l, Err("no connection".into()), "3".into()));
        assert!(!note(&mut l, Ok("a".into()), "4".into()));
        assert!(l.error.is_empty());
        assert!(note(&mut l, Ok("b".into()), "5".into()));
        assert_eq!((l.before.as_str(), l.output.as_deref(), l.changed_at.as_str()), ("a", Some("b"), "5"));
    }
}
