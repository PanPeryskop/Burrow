use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const MAX: usize = 5000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Entry {
    pub host_id: String,
    pub command: String,
    pub at: String,
    pub count: u32,
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
    dirty: bool,
    changed_at: Option<Instant>,
}

fn path() -> std::path::PathBuf {
    crate::model::data_dir().join("commands.dat")
}

pub fn command_from_line(line: &str) -> Option<String> {
    let t = line.trim();
    let c = crate::danger::strip_prompt(t);
    if c == t || c.is_empty() || c.len() > 2000 || c.contains('\n') {
        return None;
    }
    let lower = c.to_lowercase();
    if lower.ends_with(':') && (lower.contains("password") || lower.contains("passphrase")) {
        return None;
    }
    Some(crate::ai::redact(&c))
}

impl History {
    pub fn load() -> History {
        let entries = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| crate::secure::open(&t).ok())
            .and_then(|j| serde_json::from_str::<Vec<Entry>>(&j).ok())
            .unwrap_or_default();
        History { entries, ..Default::default() }
    }

    pub fn record(&mut self, host_id: &str, line: &str) {
        let Some(command) = command_from_line(line) else { return };
        self.add(host_id, &command);
    }

    pub fn add(&mut self, host_id: &str, command: &str) {
        let mut count = 1;
        if let Some(i) = self.entries.iter().position(|e| e.host_id == host_id && e.command == command) {
            count += self.entries.remove(i).count;
        }
        self.entries.push(Entry { host_id: host_id.to_string(), command: command.to_string(), at: crate::model::now(), count });
        if self.entries.len() > MAX {
            let extra = self.entries.len() - MAX;
            self.entries.drain(..extra);
        }
        self.touch();
    }

    fn touch(&mut self) {
        self.dirty = true;
        self.changed_at = Some(Instant::now());
    }

    pub fn find(&self, host_id: Option<&str>, q: &str) -> Vec<&Entry> {
        let q = q.to_lowercase();
        self.entries.iter().rev().filter(|e| host_id.is_none_or(|h| e.host_id == h) && (q.is_empty() || e.command.to_lowercase().contains(&q))).collect()
    }

    pub fn suggest(&self, host_id: &str, typed: &str) -> Option<String> {
        if typed.trim().len() < 2 || typed.starts_with(' ') {
            return None;
        }
        let fits = |e: &&Entry| e.host_id == host_id && e.command.len() > typed.len() && e.command.starts_with(typed) && !e.command.contains("[hidden]") && !e.command.chars().any(char::is_control);
        self.entries.iter().rev().find(fits).map(|e| e.command.clone())
    }

    pub fn rename_host(&mut self, from: &str, to: &str) {
        for e in self.entries.iter_mut().filter(|e| e.host_id == from) {
            e.host_id = to.to_string();
        }
        self.touch();
    }

    pub fn forget(&mut self, host_id: Option<&str>, command: Option<&str>) {
        self.entries.retain(|e| !(host_id.is_none_or(|h| e.host_id == h) && command.is_none_or(|c| e.command == c)));
        self.touch();
    }

    pub fn tick(&mut self) {
        if self.dirty && self.changed_at.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            self.dirty = false;
            let entries = self.entries.clone();
            let path = path();
            std::thread::spawn(move || {
                if let Ok(j) = serde_json::to_string(&entries) {
                    if let Ok(sealed) = crate::secure::seal(&j) {
                        let _ = crate::secure::write_private_atomic(&path, sealed.as_bytes());
                    }
                }
            });
        }
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if let Ok(j) = serde_json::to_string(&self.entries) {
            if let Ok(sealed) = crate::secure::seal(&j) {
                let _ = crate::secure::write_private_atomic(&path(), sealed.as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_commands_not_prompts() {
        assert_eq!(command_from_line("deploy@web:~/app$ git pull").as_deref(), Some("git pull"));
        assert_eq!(command_from_line("root@db:/# systemctl restart nginx").as_deref(), Some("systemctl restart nginx"));
        assert_eq!(command_from_line("[sudo] password for deploy:"), None);
        assert_eq!(command_from_line("deploy@web:~$ "), None);
        assert_eq!(command_from_line("just some output"), None);
        let mut h = History::default();
        h.add("a", "ls");
        h.add("a", "df -h");
        h.add("a", "ls");
        h.add("b", "ls");
        assert_eq!(h.find(Some("a"), "").iter().map(|e| e.command.as_str()).collect::<Vec<_>>(), ["ls", "df -h"]);
        assert_eq!(h.find(Some("a"), "")[0].count, 2);
        assert_eq!(h.find(None, "DF").len(), 1);
        h.add("a", "deploy --token [hidden]");
        assert_eq!(h.suggest("a", "df").as_deref(), Some("df -h"));
        assert_eq!((h.suggest("b", "df"), h.suggest("a", "d"), h.suggest("a", "dep"), h.suggest("a", "df -h")), (None, None, None, None));
        h.forget(Some("a"), Some("deploy --token [hidden]"));
        h.forget(Some("a"), Some("ls"));
        assert_eq!(h.find(Some("a"), "").len(), 1);
    }
}
