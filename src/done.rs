pub use burrow_core::done::*;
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

fn finished(s: &TermSession) -> bool {
    if s.last_output.lock().elapsed() < Duration::from_millis(700) {
        return false;
    }
    let p = s.parser.lock();
    !p.screen().alternate_screen() && at_prompt(&crate::term::input_line(p.screen()))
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
