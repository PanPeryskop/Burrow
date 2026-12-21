use crate::app::{App, Tab};
use crate::ssh::{SessState, TermSession};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub struct Running {
    command: String,
    since: Instant,
}

#[derive(Default)]
pub struct Watch {
    running: HashMap<u64, Running>,
}

pub fn at_prompt(line: &str) -> bool {
    let t = line.trim_end();
    let mut last = t.chars().rev();
    if last.next() == last.next() {
        return false;
    }
    t.ends_with(['$', '#', '%', '>', '❯', '➜', 'λ']) && crate::danger::strip_prompt(&format!("{t} x")) == "x"
}

fn finished(s: &TermSession) -> bool {
    if s.last_output.lock().elapsed() < Duration::from_millis(700) {
        return false;
    }
    let p = s.parser.lock();
    !p.screen().alternate_screen() && at_prompt(&crate::term::input_line(p.screen()))
}

pub fn lasted(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

impl Watch {
    pub fn waits(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn started(&mut self, session: u64, line: &str) {
        if let Some(command) = crate::cmd_history::command_from_line(line) {
            self.running.insert(session, Running { command, since: Instant::now() });
        }
    }
}

pub fn tick(app: &mut App, ctx: &egui::Context) {
    if app.done.running.is_empty() {
        return;
    }
    let (tell, after) = (app.vault.settings.tell_when_done, Duration::from_secs(app.vault.settings.done_after_secs.max(5) as u64));
    let focused = ctx.input(|i| i.focused);
    let seen: Vec<u64> = match app.tabs.get(app.active) {
        Some(Tab::Term(p)) => p.ids(),
        _ => vec![],
    };
    let mut ended = vec![];
    app.done.running.retain(|id, r| match app.shared.session(*id) {
        Some(s) if matches!(s.state(), SessState::Connected | SessState::Connecting) => {
            let over = finished(&s);
            if over && tell && r.since.elapsed() >= after && !(focused && seen.contains(id)) {
                ended.push((s.host.display_name(), r.command.clone(), r.since.elapsed()));
            }
            !over
        }
        _ => false,
    });
    for (host, command, time) in ended {
        let short: String = command.chars().take(80).collect();
        let text = format!("{short}\nfinished after {}", lasted(time));
        if focused {
            app.toast(format!("{host}: {text}"), true);
        } else {
            crate::alerts::notify(&host, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_the_shell_waits_again() {
        for yes in ["deploy@web:~/app$ ", "root@db:/#", "[root@db ~]# ", "❯ ", "~ ❯", "$ ", "web-01% ", "sh-5.1$ "] {
            assert!(at_prompt(yes), "{yes}");
        }
        for no in ["deploy@web:~$ make build", "Compiling 45%", "Progress: [####", "Is this ok [y/N]: ", "", "Password:", "total 100%", "45%"] {
            assert!(!at_prompt(no), "{no}");
        }
        assert_eq!(lasted(Duration::from_secs(45)), "45 s");
        assert_eq!(lasted(Duration::from_secs(192)), "3 min 12 s");
        assert_eq!(lasted(Duration::from_secs(3720)), "1 h 2 min");
    }
}
