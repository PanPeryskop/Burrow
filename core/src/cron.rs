use crate::job::{self, SUDO};
use crate::model::{Host, Vault};
use crate::ssh;
use anyhow::{bail, Result};
use jiff::civil::DateTime;
use jiff::ToSpan;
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

fn who(root: bool) -> &'static str {
    if root {
        "$S crontab -u root"
    } else {
        "crontab"
    }
}

pub fn parse_table(out: &str) -> Table {
    let (head, body) = out.split_once("@@@\n").unwrap_or((out, ""));
    let head = head.trim();
    let now = DateTime::strptime("%Y-%m-%d %H:%M", head.get(..16).unwrap_or("")).ok();
    Table { now, zone: head.get(17..).unwrap_or("").trim().to_string(), raw: body.to_string(), lines: parse(body) }
}

pub fn read_cmd(root: bool) -> String {
    let w = who(root);
    format!(
        "{SUDO}export LC_ALL=C; E=$({w} -l 2>&1 >/dev/null); C=$?; \
         if [ $C != 0 ] && ! printf '%s' \"$E\" | grep -qiE 'no crontab|no such file'; then printf 'Could not read the tasks: %s\\n' \"$E\" >&2; exit 9; fi; \
         date '+%Y-%m-%d %H:%M %Z'; echo @@@; {w} -l 2>/dev/null; true"
    )
}

pub async fn save(h: Host, vault: Vault, root: bool, before: String, text: String) -> Result<()> {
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
