use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{Host, Vault};
use crate::ssh;
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use jiff::civil::DateTime;
use jiff::ToSpan;
use egui::RichText;
use egui_phosphor::regular as icon;
use std::time::Duration;

const OFF: &str = "#burrow-off ";

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Job { on: bool, when: String, command: String },
    Other(String),
}

pub fn split_job(t: &str) -> Option<(String, String)> {
    let t = t.trim();
    if t.starts_with('@') {
        let (w, c) = t.split_once(char::is_whitespace)?;
        return Some((w.to_string(), c.trim().to_string()));
    }
    let mut rest = t;
    let mut fields = vec![];
    for _ in 0..5 {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        fields.push(&rest[..end]);
        rest = &rest[end..];
    }
    let when = fields.join(" ");
    parse_spec(&when)?;
    let cmd = rest.trim();
    (!cmd.is_empty()).then(|| (when, cmd.to_string()))
}

pub fn parse(text: &str) -> Vec<Line> {
    text.lines()
        .map(|l| {
            if let Some(rest) = l.strip_prefix(OFF) {
                if let Some((when, command)) = split_job(rest) {
                    return Line::Job { on: false, when, command };
                }
            }
            if !l.trim_start().starts_with('#') {
                if let Some((when, command)) = split_job(l) {
                    return Line::Job { on: true, when, command };
                }
            }
            Line::Other(l.to_string())
        })
        .collect()
}

pub fn render(lines: &[Line]) -> String {
    let mut s = String::new();
    for l in lines {
        match l {
            Line::Job { on, when, command } => {
                if !on {
                    s.push_str(OFF);
                }
                s.push_str(&format!("{when} {}", command.replace('\n', " ")));
            }
            Line::Other(t) => s.push_str(t),
        }
        s.push('\n');
    }
    s
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn value(s: &str, names: &[&str], base: u32) -> Option<u32> {
    let l = s.to_lowercase();
    if let Some(i) = names.iter().position(|n| *n == l) {
        return Some(i as u32 + base);
    }
    s.parse().ok()
}

fn field(s: &str, lo: u32, hi: u32, names: &[&str], base: u32) -> Option<Vec<bool>> {
    let mut set = vec![false; hi as usize + 1];
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().ok().filter(|x| *x > 0)?),
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, names, base)?, value(b, names, base)?)
        } else {
            let a = value(range, names, base)?;
            (a, if part.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return None;
        }
        let mut x = a;
        while x <= b {
            set[x as usize] = true;
            x = x.saturating_add(step);
        }
    }
    Some(set)
}

pub struct Spec {
    min: Vec<bool>,
    hour: Vec<bool>,
    dom: Vec<bool>,
    mon: Vec<bool>,
    dow: Vec<bool>,
    dom_any: bool,
    dow_any: bool,
}

fn alias(s: &str) -> &str {
    match s {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        x => x,
    }
}

pub fn parse_spec(when: &str) -> Option<Spec> {
    let f: Vec<&str> = alias(when).split_whitespace().collect();
    if f.len() != 5 {
        return None;
    }
    let mut dow = field(f[4], 0, 7, &DAYS, 0)?;
    if dow[7] {
        dow[0] = true;
    }
    Some(Spec {
        min: field(f[0], 0, 59, &[], 0)?,
        hour: field(f[1], 0, 23, &[], 0)?,
        dom: field(f[2], 1, 31, &[], 0)?,
        mon: field(f[3], 1, 12, &MONTHS, 1)?,
        dow,
        dom_any: f[2].starts_with('*'),
        dow_any: f[4].starts_with('*'),
    })
}

impl Spec {
    fn day_ok(&self, t: &DateTime) -> bool {
        if !self.mon[t.month() as usize] {
            return false;
        }
        let d = self.dom[t.day() as usize];
        let w = self.dow[t.weekday().to_sunday_zero_offset() as usize];
        if self.dom_any || self.dow_any { d && w } else { d || w }
    }
}

pub fn next_run(when: &str, from: DateTime) -> Option<DateTime> {
    if when == "@reboot" {
        return None;
    }
    let s = parse_spec(when)?;
    let mut t = from.with().second(0).subsec_nanosecond(0).build().ok()?.checked_add(1.minute()).ok()?;
    let end = from.checked_add(5.years()).ok()?;
    while t < end {
        if !s.day_ok(&t) {
            t = t.date().tomorrow().ok()?.at(0, 0, 0, 0);
            continue;
        }
        if !s.hour[t.hour() as usize] {
            t = t.with().minute(0).build().ok()?.checked_add(1.hour()).ok()?;
            continue;
        }
        if s.min[t.minute() as usize] {
            return Some(t);
        }
        t = t.checked_add(1.minute()).ok()?;
    }
    None
}

fn only(set: &[bool], lo: usize) -> Vec<usize> {
    set.iter().enumerate().skip(lo).filter(|(_, b)| **b).map(|(i, _)| i).collect()
}

fn step_of(f: &str) -> Option<u32> {
    f.strip_prefix("*/").and_then(|x| x.parse().ok())
}

pub fn describe(when: &str) -> String {
    match when {
        "@reboot" => return "When the server starts".into(),
        "@hourly" => return "Every hour".into(),
        "@daily" | "@midnight" => return "Every day at midnight".into(),
        "@weekly" => return "Every Sunday at midnight".into(),
        "@monthly" => return "On the 1st of every month at midnight".into(),
        "@yearly" | "@annually" => return "Every year on 1 January".into(),
        _ => {}
    }
    let Some(s) = parse_spec(when) else { return "Not a valid schedule".into() };
    let f: Vec<&str> = alias(when).split_whitespace().collect();
    let mins = only(&s.min, 0);
    let hours = only(&s.hour, 0);
    let days_any = f[2] == "*" && f[3] == "*" && f[4] == "*";
    if days_any && f[1] == "*" {
        if f[0] == "*" {
            return "Every minute".into();
        }
        if let Some(n) = step_of(f[0]) {
            return format!("Every {n} minutes");
        }
        if mins.len() == 1 {
            return format!("Every hour at {} past", mins[0]);
        }
    }
    if mins.len() != 1 {
        return format!("Custom: {when}");
    }
    let m = mins[0];
    if days_any {
        if let Some(n) = step_of(f[1]) {
            return if m == 0 { format!("Every {n} hours") } else { format!("Every {n} hours at {m} past") };
        }
    }
    if hours.len() > 6 || hours.is_empty() {
        return format!("Custom: {when}");
    }
    let at = hours.iter().map(|h| format!("{h:02}:{m:02}")).collect::<Vec<_>>().join(" and ");
    if days_any {
        return format!("Every day at {at}");
    }
    if f[2] == "*" && f[3] == "*" {
        let d = only(&s.dow, 0).into_iter().filter(|d| *d < 7).collect::<Vec<_>>();
        if d == [1, 2, 3, 4, 5] {
            return format!("Weekdays at {at}");
        }
        if d == [0, 6] {
            return format!("Weekends at {at}");
        }
        let names = d.iter().map(|x| DAY_NAMES[*x]).collect::<Vec<_>>().join(", ");
        return format!("Every {names} at {at}");
    }
    if f[3] == "*" && f[4] == "*" {
        let d = only(&s.dom, 1);
        if d.len() == 1 {
            return format!("On day {} of every month at {at}", d[0]);
        }
    }
    format!("Custom: {when}")
}

pub fn until(from: DateTime, to: DateTime) -> String {
    let m = crate::clock::minutes_between(from, to).max(0);
    if m < 1 {
        "in under a minute".into()
    } else if m < 60 {
        format!("in {m} min")
    } else if m < 48 * 60 {
        let h = m / 60;
        let r = m % 60;
        if r == 0 { format!("in {h} h") } else { format!("in {h} h {r} min") }
    } else {
        format!("in {} days", m / (24 * 60))
    }
}

pub const PRESETS: [(&str, &str); 8] = [
    ("Every 5 minutes", "*/5 * * * *"),
    ("Every 15 minutes", "*/15 * * * *"),
    ("Every hour", "0 * * * *"),
    ("Every day at 03:00", "0 3 * * *"),
    ("Weekdays at 08:00", "0 8 * * 1-5"),
    ("Every Sunday at 04:00", "0 4 * * 0"),
    ("1st of the month at 05:00", "0 5 1 * *"),
    ("When the server starts", "@reboot"),
];

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub now: Option<DateTime>,
    pub zone: String,
    pub raw: String,
    pub lines: Vec<Line>,
}

pub struct CronView {
    pub host: Host,
    pub root: bool,
    pub table: Job<Table>,
    pub raw: String,
    pub saving: String,
    pub lines: Vec<Line>,
    pub loaded: bool,
    pub changed: bool,
    pub save: Job<()>,
    pub run: Job<String>,
    pub edit: Option<(Option<usize>, String, String)>,
    pub delete: Option<usize>,
}

fn who(root: bool) -> &'static str {
    if root {
        "$S crontab -u root"
    } else {
        "crontab"
    }
}

fn parse_table(out: &str) -> Table {
    let (head, body) = out.split_once("@@@\n").unwrap_or((out, ""));
    let head = head.trim();
    let now = DateTime::strptime("%Y-%m-%d %H:%M", head.get(..16).unwrap_or("")).ok();
    Table { now, zone: head.get(17..).unwrap_or("").trim().to_string(), raw: body.to_string(), lines: parse(body) }
}

fn read_cmd(root: bool) -> String {
    let w = who(root);
    format!(
        "{SUDO}export LC_ALL=C; E=$({w} -l 2>&1 >/dev/null); C=$?; \
         if [ $C != 0 ] && ! printf '%s' \"$E\" | grep -qiE 'no crontab|no such file'; then printf 'Could not read the tasks: %s\\n' \"$E\" >&2; exit 9; fi; \
         date '+%Y-%m-%d %H:%M %Z'; echo @@@; {w} -l 2>/dev/null; true"
    )
}

fn load(v: &mut CronView, app: &App) {
    let (h, vault, root) = (v.host.clone(), app.vault.clone(), v.root);
    v.loaded = false;
    v.changed = false;
    v.table.start(&app.shared.rt, &app.shared.ctx, async move {
        Ok(parse_table(&job::sh_ok(&h, &vault, &read_cmd(root), 30).await?))
    });
}

pub fn open(app: &mut App, host: &Host) {
    let mut v = CronView { host: host.clone(), root: false, table: Job::default(), raw: String::new(), saving: String::new(), lines: vec![], loaded: false, changed: false, save: Job::default(), run: Job::default(), edit: None, delete: None };
    load(&mut v, app);
    app.cron = Some(v);
}

async fn save(h: Host, vault: Vault, root: bool, before: String, text: String) -> Result<()> {
    let c = job::connect(&h, &vault).await?;
    let r = ssh::exec(&c.handle, &read_cmd(root), Duration::from_secs(30), None).await?;
    if r.exit_code != Some(0) {
        bail!("{}", r.stderr.trim());
    }
    if parse_table(&r.stdout).raw.trim_end() != before.trim_end() {
        bail!("The tasks were changed on the server in the meantime. Reload them and make your change again.");
    }
    let w = who(root);
    let bak = if root { "~/.crontab-root.burrow-bak" } else { "~/.crontab.burrow-bak" };
    let cmd = format!("{SUDO}(umask 077; {w} -l > {bak} 2>/dev/null); {w} -");
    let r = ssh::exec(&c.handle, &cmd, Duration::from_secs(30), Some(text.as_bytes())).await?;
    if r.exit_code != Some(0) {
        bail!("{}", r.stderr.trim());
    }
    Ok(())
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.cron.take() else { return };
    if !v.loaded {
        if let Some(Ok(t)) = v.table.result() {
            v.lines = t.lines;
            v.raw = t.raw;
            v.loaded = true;
        }
    }
    if let Some(Ok(())) = v.save.result() {
        v.save.reset();
        v.raw = std::mem::take(&mut v.saving);
        v.changed = render(&v.lines).trim_end() != v.raw.trim_end();
        app.toast("Schedule saved", true);
    }
    let mut open = true;
    let now = v.table.result().and_then(|r| r.ok()).and_then(|t| t.now.map(|n| (n, t.zone)));
    egui::Window::new(format!("{}  Scheduled tasks on {}", icon::CALENDAR_DOTS, v.host.display_name()))
        .id(egui::Id::unique("cron-window"))
        .open(&mut open)
        .collapsible(false)
        .pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center())
        .default_size([640.0_f32.min((ctx.content_rect().width() - 40.0).max(320.0)), 460.0_f32.min(ctx.content_rect().height() * 0.75)])
        .max_height(ctx.content_rect().height() * 0.85)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let before = v.root;
                if v.host.username.trim() != "root" {
                    ui.add_enabled_ui(!v.changed && !v.save.running(), |ui| {
                        ui.selectable_value(&mut v.root, false, format!("{}'s tasks", v.host.username)).on_disabled_hover_text("Save or reload first");
                        ui.selectable_value(&mut v.root, true, "root's tasks").on_disabled_hover_text("Save or reload first");
                    });
                }
                if before != v.root {
                    load(&mut v, app);
                }
                if let Some((n, z)) = &now {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("Server time {} {z}", n.strftime("%H:%M"))).size(12.0).color(pal::MUTED()));
                    });
                }
            });
            ui.add_space(6.0);
            if v.table.running() {
                ui.spinner();
                return;
            }
            if let Some(Err(e)) = v.table.result() {
                ui.label(RichText::new(e).color(pal::DANGER()));
                return;
            }
            let jobs: Vec<usize> = v.lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Job { .. })).map(|(i, _)| i).collect();
            if jobs.is_empty() {
                ui.label(RichText::new("Nothing is scheduled here yet.").color(pal::MUTED()));
            }
            egui::ScrollArea::vertical().max_height(320.0_f32.min(ui.ctx().content_rect().height() * 0.45)).auto_shrink([false, true]).show(ui, |ui| {
                for i in jobs {
                    let Line::Job { on, when, command } = v.lines[i].clone() else { continue };
                    kit::card_frame().inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut o = on;
                            if ui.checkbox(&mut o, "").on_hover_text(if on { "Pause this task" } else { "Turn this task back on" }).changed() {
                                v.lines[i] = Line::Job { on: o, when: when.clone(), command: command.clone() };
                                v.changed = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if crate::ui::small_button(ui, icon::TRASH).on_hover_text("Delete").clicked() {
                                    v.delete = Some(i);
                                }
                                if crate::ui::small_button(ui, icon::PENCIL_SIMPLE).on_hover_text("Edit").clicked() {
                                    v.edit = Some((Some(i), when.clone(), command.clone()));
                                }
                                if ui.add_enabled(!v.run.running() && !v.root, egui::Button::new(icon::PLAY).small()).on_hover_text("Run it now and show the output").clicked() {
                                    let (h, vault, cmd) = (v.host.clone(), app.vault.clone(), command.clone());
                                    v.run.start(&app.shared.rt, &app.shared.ctx, async move {
                                        let r = job::sh(&h, &vault, &cmd, 300).await?;
                                        let mut out = format!("{}{}", r.stdout, r.stderr);
                                        if out.trim().is_empty() {
                                            out = "No output.".into();
                                        }
                                        Ok(format!("Exit code {}\n{}", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into()), out.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")))
                                    });
                                }
                                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                    let color = if on { pal::TEXT() } else { pal::MUTED() };
                                    ui.label(RichText::new(describe(&when)).strong().color(color));
                                    let next = now.as_ref().and_then(|(n, _)| next_run(&when, *n).map(|t| (t, *n)));
                                    let sub = match (on, next) {
                                        (false, _) => "Paused".to_string(),
                                        (true, Some((t, n))) => format!("Next run {} ({})", until(n, t), t.strftime("%a %d %b %H:%M")),
                                        (true, None) => when.clone(),
                                    };
                                    ui.label(RichText::new(sub).size(11.5).color(pal::MUTED()));
                                    ui.add(egui::Label::new(RichText::new(&command).monospace().size(12.0).color(color)).truncate());
                                });
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
            });
            if v.run.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Running...");
                    if crate::ui::small_button(ui, "Stop waiting").on_hover_text("The task may keep running on the server").clicked() {
                        v.run.cancel();
                    }
                });
            }
            match v.run.result() {
                Some(Ok(o)) => {
                    egui::ScrollArea::vertical().id_salt("cron-run").max_height(120.0).show(ui, |ui| {
                        ui.label(RichText::new(o).monospace().size(11.5).color(pal::TEXT()));
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                None => {}
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(format!("{}  New task", icon::PLUS)).clicked() {
                    v.edit = Some((None, "0 3 * * *".into(), String::new()));
                }
                let reload = if v.changed { "Discard changes and reload" } else { "Reload" };
                if ui.add_enabled(!v.save.running(), egui::Button::new(format!("{}  {reload}", icon::ARROW_CLOCKWISE))).clicked() {
                    load(&mut v, app);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if v.save.running() {
                        ui.spinner();
                    }
                    if ui.add_enabled(v.changed && !v.save.running(), kit::primary_button("Save")).clicked() {
                        let (h, vault, root, text) = (v.host.clone(), app.vault.clone(), v.root, render(&v.lines));
                        v.saving = text.clone();
                        v.save.start(&app.shared.rt, &app.shared.ctx, save(h, vault, root, v.raw.clone(), text));
                    }
                    if v.changed {
                        ui.label(RichText::new("Not saved yet").size(12.0).color(pal::WARN()));
                    }
                    if let Some(Err(e)) = v.save.result() {
                        ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                    }
                });
            });
        });
    editor(app, ctx, &mut v);
    if let Some(i) = v.delete {
        let mut answer = None;
        crate::changes_page::modal(ctx, "cron-delete", |ui| {
            kit::heading(ui, "Delete task");
            ui.add_space(4.0);
            if let Line::Job { command, .. } = &v.lines[i] {
                ui.add(egui::Label::new(RichText::new(command).monospace()).wrap());
            }
            ui.label("It is removed when you press Save.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(kit::danger_button("Delete")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            v.lines.remove(i);
            v.changed = true;
        }
        if answer.is_some() {
            v.delete = None;
        }
    }
    if open {
        app.cron = Some(v);
    } else {
        v.table.cancel();
        v.save.cancel();
        v.run.cancel();
    }
}

fn editor(app: &mut App, ctx: &egui::Context, v: &mut CronView) {
    let Some((idx, mut when, mut command)) = v.edit.take() else { return };
    let mut done = None;
    let now = v.table.result().and_then(|r| r.ok()).and_then(|t| t.now);
    crate::changes_page::modal(ctx, "cron-editor", |ui| {
        kit::heading(ui, if idx.is_some() { "Edit task" } else { "New task" });
        ui.add_space(4.0);
        ui.label("When");
        ui.horizontal(|ui| {
            ui.add(kit::field(&mut when).desired_width((ui.available_width() - 100.0).clamp(110.0, 180.0)).font(egui::TextStyle::Monospace));
            egui::ComboBox::from_id_salt("cron-presets").selected_text("Pick").show_ui(ui, |ui| {
                for (name, spec) in PRESETS {
                    if ui.selectable_label(when == spec, name).clicked() {
                        when = spec.to_string();
                    }
                }
            });
        });
        let valid = when == "@reboot" || parse_spec(&when).is_some();
        let color = if valid { pal::ACCENT() } else { pal::DANGER() };
        ui.label(RichText::new(describe(&when)).color(color));
        if let (true, Some(n)) = (valid, now) {
            let mut t = n;
            let mut next = vec![];
            for _ in 0..3 {
                match next_run(&when, t) {
                    Some(x) => {
                        next.push(x.strftime("%a %d %b %H:%M").to_string());
                        t = x;
                    }
                    None => break,
                }
            }
            if !next.is_empty() {
                ui.label(RichText::new(format!("Next: {}", next.join(", "))).size(11.5).color(pal::MUTED()));
            }
        }
        ui.label(RichText::new("minute  hour  day  month  weekday   (* means every, */5 every 5th, 1-5 Monday to Friday)").size(11.0).color(pal::MUTED()));
        ui.add_space(6.0);
        ui.label("Command");
        ui.add(egui::TextEdit::singleline(&mut command).code_editor().desired_width(f32::INFINITY).hint_text("cd /srv/app && ./backup.sh >> /var/log/backup.log 2>&1"));
        ui.label(RichText::new("Tasks run without your terminal setup, so use full paths. Add >> file.log 2>&1 to keep the output.").size(11.0).color(pal::MUTED()));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(valid && !command.trim().is_empty(), kit::primary_button("OK")).clicked() {
                done = Some(true);
            }
            if ui.button("Cancel").clicked() {
                done = Some(false);
            }
        });
    });
    match done {
        Some(true) => {
            let line = Line::Job { on: true, when: when.trim().to_string(), command: command.trim().to_string() };
            match idx {
                Some(i) => v.lines[i] = line,
                None => v.lines.push(line),
            }
            v.changed = true;
        }
        Some(false) => {}
        None => v.edit = Some((idx, when, command)),
    }
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime {
        DateTime::strptime("%Y-%m-%d %H:%M", s).unwrap()
    }

    #[test]
    fn keeps_the_text_it_read() {
        let t = parse_table("2026-01-02 03:04 CET\n@@@\n0 3 * * * /srv/a.sh\n");
        assert_eq!((t.raw.as_str(), t.zone.as_str(), t.lines.len()), ("0 3 * * * /srv/a.sh\n", "CET", 1));
        assert!(read_cmd(true).contains("crontab -u root -l") && read_cmd(false).contains("exit 9"));
    }

    #[test]
    fn reads_and_writes_crontabs() {
        let text = "# m h dom mon dow command\nMAILTO=\"\"\n*/5 * * * * /usr/bin/check.sh > /dev/null 2>&1\n#burrow-off 0 3 * * * /srv/backup.sh\n@reboot /srv/start.sh\n# 0 4 * * * old thing\n";
        let l = parse(text);
        assert_eq!(l[0], Line::Other("# m h dom mon dow command".into()));
        assert_eq!(l[1], Line::Other("MAILTO=\"\"".into()));
        assert_eq!(l[2], Line::Job { on: true, when: "*/5 * * * *".into(), command: "/usr/bin/check.sh > /dev/null 2>&1".into() });
        assert_eq!(l[3], Line::Job { on: false, when: "0 3 * * *".into(), command: "/srv/backup.sh".into() });
        assert_eq!(l[4], Line::Job { on: true, when: "@reboot".into(), command: "/srv/start.sh".into() });
        assert_eq!(l[5], Line::Other("# 0 4 * * * old thing".into()));
        assert_eq!(render(&l), text);
    }

    #[test]
    fn says_schedules_in_words() {
        assert_eq!(describe("*/5 * * * *"), "Every 5 minutes");
        assert_eq!(describe("30 * * * *"), "Every hour at 30 past");
        assert_eq!(describe("0 3 * * *"), "Every day at 03:00");
        assert_eq!(describe("15 8,20 * * *"), "Every day at 08:15 and 20:15");
        assert_eq!(describe("0 8 * * 1-5"), "Weekdays at 08:00");
        assert_eq!(describe("0 4 * * sun"), "Every Sunday at 04:00");
        assert_eq!(describe("0 5 1 * *"), "On day 1 of every month at 05:00");
        assert_eq!(describe("0 */6 * * *"), "Every 6 hours");
        assert_eq!(describe("@reboot"), "When the server starts");
        assert_eq!(describe("61 * * * *"), "Not a valid schedule");
    }

    #[test]
    fn finds_the_next_run() {
        let now = at("2026-12-02 10:07");
        assert_eq!(next_run("*/5 * * * *", now), Some(at("2026-12-02 10:10")));
        assert_eq!(next_run("0 3 * * *", now), Some(at("2026-12-03 03:00")));
        assert_eq!(next_run("0 8 * * 1-5", at("2026-12-04 09:00")), Some(at("2026-12-07 08:00")));
        assert_eq!(next_run("0 0 29 2 *", now), Some(at("2028-02-29 00:00")));
        assert_eq!(next_run("0 0 13 * 5", now), Some(at("2026-12-04 00:00")));
        assert_eq!(next_run("0 0 */2 * 5", now), Some(at("2026-12-11 00:00")));
        assert_eq!(next_run("*/4294967295 0 1/4294967295 * *", now), Some(at("2027-01-01 00:00")));
        assert_eq!(next_run("@reboot", now), None);
        assert_eq!(until(now, at("2026-12-02 13:07")), "in 3 h");
    }
}
