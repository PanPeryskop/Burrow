use crate::model::{self, Snippet};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEEP_OUTPUT: usize = 64 * 1024;

pub const LIMIT: Duration = Duration::from_secs(300);

pub const CHOICES: [u32; 6] = [1, 3, 6, 12, 24, 168];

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
    pub at: String,
    pub output: Option<String>,
    pub changed_at: String,
    pub before: String,
    pub error: String,
}

pub type Results = BTreeMap<String, Last>;

pub struct Finished {
    pub key: String,
    pub title: String,
    pub result: Result<String, String>,
}

#[derive(Default)]
pub struct State {
    pub results: Option<Results>,
    pub running: Arc<Mutex<HashSet<String>>>,
    pub done: Arc<Mutex<Vec<Finished>>>,
    pub checked_at: Option<Instant>,
    pub open: Option<String>,
}

impl State {
    #[cfg(any(test, feature = "testing"))]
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

pub fn key(snippet: &str, host: &str) -> String {
    format!("{snippet}|{host}")
}

pub fn file() -> PathBuf {
    model::data_dir().join("timed-snippets.json")
}

pub fn load() -> Results {
    std::fs::read_to_string(file()).ok().and_then(|t| crate::secure::open(&t).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn printed(r: crate::ssh::ExecResult) -> Result<String, String> {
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

pub const AT_ONCE: usize = 4;

pub static TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(AT_ONCE);

pub fn save(r: &Results) -> anyhow::Result<()> {
    let sealed = crate::secure::seal(&serde_json::to_string(r)?)?;
    crate::secure::write_private_atomic(&file(), sealed.as_bytes())?;
    Ok(())
}

pub fn due(last: Option<&Last>, every_hours: u32, now: jiff::civil::DateTime) -> bool {
    let Some(l) = last else { return true };
    match crate::clock::read(&l.at) {
        Some(t) => {
            let passed = crate::clock::minutes_between(t, now);
            passed < 0 || passed >= every_hours as i64 * 60 - 1
        }
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vault;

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
}
