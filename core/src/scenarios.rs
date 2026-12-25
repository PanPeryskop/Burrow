use crate::model::{self, Host};
use crate::ssh::ExecResult;
use anyhow::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;

pub const STEP_LIMIT: u64 = 30 * 60;

const KEEP_OUTPUT: usize = 200_000;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Check {
    #[default]
    Works,
    Contains,
    Lacks,
    Anything,
}

impl Check {
    pub const ALL: [Check; 4] = [Check::Works, Check::Contains, Check::Lacks, Check::Anything];

    pub fn label(self) -> &'static str {
        match self {
            Check::Works => "the command succeeds",
            Check::Contains => "the output contains",
            Check::Lacks => "the output does not contain",
            Check::Anything => "always",
        }
    }

    pub fn needs_text(self) -> bool {
        matches!(self, Check::Contains | Check::Lacks)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Step {
    pub name: String,
    pub command: String,
    pub check: Check,
    pub text: String,
    pub ask: bool,
    pub go_on: bool,
}

impl Step {
    pub fn title(&self, n: usize) -> String {
        let name = self.name.trim();
        let short = if name.is_empty() { self.command.lines().next().unwrap_or("").trim() } else { name };
        format!("{}. {}", n + 1, short)
    }

    pub fn risks(&self) -> Vec<&'static str> {
        crate::danger::check(&self.command)
    }

    pub fn stops_to_ask(&self) -> bool {
        self.ask || !self.risks().is_empty()
    }

    fn verdict(&self, r: &ExecResult) -> std::result::Result<(), String> {
        if r.timed_out {
            return Err(format!("It took longer than {} minutes", STEP_LIMIT / 60));
        }
        let has = || r.stdout.contains(&self.text) || r.stderr.contains(&self.text);
        match self.check {
            Check::Works if r.exit_code != Some(0) => Err(format!("Exit code {}", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into()))),
            Check::Contains if !has() => Err(format!("The output does not contain \"{}\"", self.text)),
            Check::Lacks if has() => Err(format!("The output contains \"{}\"", self.text)),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Scenario {
    pub id: String,
    pub name: String,
    pub description: String,
    pub steps: Vec<Step>,
}

impl Default for Scenario {
    fn default() -> Self {
        Scenario { id: model::new_id(), name: String::new(), description: String::new(), steps: vec![] }
    }
}

impl Scenario {
    pub fn params(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = vec![];
        for (name, default) in self.steps.iter().flat_map(|s| model::snippet_params(&s.command).into_iter().chain(model::snippet_params(&s.text))) {
            match out.iter_mut().find(|(n, _)| *n == name) {
                Some((_, d)) if d.is_empty() => *d = default,
                Some(_) => {}
                None => out.push((name, default)),
            }
        }
        out
    }

    pub fn filled(&self, values: &[(String, String)]) -> Vec<Step> {
        self.steps.iter().map(|s| Step { command: model::fill_snippet(&s.command, values), text: model::fill_snippet(&s.text, values), ..s.clone() }).collect()
    }

    pub fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("Give the scenario a name".into());
        }
        if self.steps.is_empty() {
            return Some("Add at least one step".into());
        }
        for (n, s) in self.steps.iter().enumerate() {
            if s.command.trim().is_empty() {
                return Some(format!("Step {} has no command", n + 1));
            }
            if s.check.needs_text() && s.text.trim().is_empty() {
                return Some(format!("Step {}: write the text to look for in the output", n + 1));
            }
        }
        None
    }
}

fn fenced(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}sh\n{}\n{fence}\n", text.trim_end())
}

pub fn markdown(s: &Scenario) -> String {
    let mut out = format!("# {}\n\n", s.name.trim());
    if !s.description.trim().is_empty() {
        out.push_str(&format!("{}\n\n", s.description.trim()));
    }
    let params = s.params();
    if !params.is_empty() {
        out.push_str("## Values to fill in\n\n");
        for (name, default) in &params {
            let usual = if default.is_empty() { String::new() } else { format!(" (usually `{default}`)") };
            out.push_str(&format!("- `{{{{{name}}}}}`{usual}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Steps\n\n");
    for (n, step) in s.steps.iter().enumerate() {
        let name = step.name.trim();
        out.push_str(&format!("### {}. {}\n\n", n + 1, if name.is_empty() { "Run this" } else { name }));
        let risks = step.risks();
        if !risks.is_empty() {
            out.push_str(&format!("**Careful: {}.** Check before you run it.\n\n", risks.join(", ")));
        } else if step.ask {
            out.push_str("Stop here and check that you want to go on.\n\n");
        }
        let names: Vec<(String, String)> = params.iter().map(|(n, _)| (n.clone(), format!("{{{{{n}}}}}"))).collect();
        out.push_str(&fenced(&model::fill_snippet(&step.command, &names)));
        out.push('\n');
        let good = match step.check {
            Check::Works => "It worked when the command ends without an error.".to_string(),
            Check::Contains => format!("It worked when the output contains `{}`.", model::fill_snippet(&step.text, &names)),
            Check::Lacks => format!("It worked when the output does not contain `{}`.", model::fill_snippet(&step.text, &names)),
            Check::Anything => "The result does not matter.".to_string(),
        };
        let then = match (step.check, step.go_on) {
            (Check::Anything, _) => "",
            (_, true) => " If it did not, go on anyway.",
            (_, false) => " If it did not, stop.",
        };
        out.push_str(&format!("{good}{then}\n\n"));
    }
    out.trim_end().to_string() + "\n"
}

#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    Waiting,
    Asking,
    Running,
    Passed,
    Failed(String),
    Skipped,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub now: Now,
    pub output: String,
    pub secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Run,
    Skip,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Done { failed: usize },
    Stopped(String),
}

pub struct Live {
    pub name: String,
    pub hosts: Vec<(String, bool)>,
    pub steps: Vec<Step>,
    pub rows: Vec<Vec<Row>>,
    pub end: Option<End>,
    pub answer: Option<oneshot::Sender<Answer>>,
}

impl Live {
    pub fn new(name: String, hosts: &[Host], steps: Vec<Step>) -> Live {
        let blank = vec![Row { now: Now::Waiting, output: String::new(), secs: 0 }; steps.len()];
        Live { name, hosts: hosts.iter().map(|h| (h.display_name(), h.production)).collect(), rows: vec![blank; hosts.len()], steps, end: None, answer: None }
    }

    pub fn asking(&self) -> Option<(usize, usize)> {
        self.rows.iter().enumerate().find_map(|(h, r)| r.iter().position(|x| x.now == Now::Asking).map(|s| (h, s)))
    }
}

pub type Answered = Pin<Box<dyn Future<Output = Result<ExecResult>> + Send>>;

fn clip(text: String) -> String {
    if text.len() <= KEEP_OUTPUT {
        return text;
    }
    let mut from = text.len() - KEEP_OUTPUT;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    format!("[only the end is shown]\n{}", &text[from..])
}

pub async fn play(live: Arc<Mutex<Live>>, exec: impl Fn(usize, String) -> Answered, changed: impl Fn()) {
    let (hosts, steps) = {
        let l = live.lock();
        (l.hosts.len(), l.steps.clone())
    };
    let mut failed = 0;
    for h in 0..hosts {
        for (n, step) in steps.iter().enumerate() {
            if step.stops_to_ask() {
                let (tx, rx) = oneshot::channel();
                {
                    let mut l = live.lock();
                    l.rows[h][n].now = Now::Asking;
                    l.answer = Some(tx);
                }
                changed();
                match rx.await.unwrap_or(Answer::Stop) {
                    Answer::Run => {}
                    Answer::Skip => {
                        live.lock().rows[h][n].now = Now::Skipped;
                        continue;
                    }
                    Answer::Stop => {
                        let mut l = live.lock();
                        l.rows[h][n].now = Now::Waiting;
                        l.end = Some(End::Stopped(format!("You stopped before step {}", n + 1)));
                        drop(l);
                        return changed();
                    }
                }
            }
            live.lock().rows[h][n].now = Now::Running;
            changed();
            let from = Instant::now();
            let (output, verdict) = match exec(h, step.command.clone()).await {
                Ok(r) => {
                    let verdict = step.verdict(&r);
                    (clip(format!("{}{}", r.stdout, r.stderr)), verdict)
                }
                Err(e) => (String::new(), Err(e.to_string())),
            };
            let bad = verdict.is_err();
            let mut l = live.lock();
            l.rows[h][n] = Row { now: verdict.map_or_else(Now::Failed, |_| Now::Passed), output, secs: from.elapsed().as_secs() };
            if bad {
                failed += 1;
                if !step.go_on {
                    let host = l.hosts[h].0.clone();
                    l.end = Some(End::Stopped(format!("Step {} did not work on {host}, nothing after it was run", n + 1)));
                    drop(l);
                    return changed();
                }
            }
            drop(l);
            changed();
        }
    }
    live.lock().end = Some(End::Done { failed });
    changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(command: &str) -> Step {
        Step { command: command.into(), ..Default::default() }
    }

    fn live(steps: Vec<Step>, hosts: usize) -> Arc<Mutex<Live>> {
        let hosts: Vec<Host> = (0..hosts).map(|n| Host { label: format!("web-{n}"), ..Default::default() }).collect();
        Arc::new(Mutex::new(Live::new("Test".into(), &hosts, steps)))
    }

    fn answers(ran: Arc<Mutex<Vec<String>>>) -> impl Fn(usize, String) -> Answered {
        move |h, cmd| {
            ran.lock().push(format!("{h}:{cmd}"));
            Box::pin(async move {
                let code = if cmd.starts_with("fail") { 1 } else { 0 };
                Ok(ExecResult { stdout: format!("said {cmd}"), exit_code: Some(code), ..Default::default() })
            })
        }
    }

    fn play_now(l: &Arc<Mutex<Live>>, pick: Option<Answer>) -> Vec<String> {
        let ran = Arc::new(Mutex::new(vec![]));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let other = l.clone();
        rt.block_on(play(l.clone(), answers(ran.clone()), move || {
            let mut l = other.lock();
            if l.asking().is_some() {
                if let (Some(tx), Some(a)) = (l.answer.take(), pick) {
                    let _ = tx.send(a);
                }
            }
        }));
        let out = ran.lock().clone();
        out
    }

    #[test]
    fn a_failed_step_stops_everything_after_it() {
        let l = live(vec![step("one"), step("fail two"), step("three")], 2);
        assert_eq!(play_now(&l, None), ["0:one", "0:fail two"]);
        assert!(matches!(&l.lock().end, Some(End::Stopped(why)) if why.contains("web-0")));
        assert_eq!(l.lock().rows[1][0].now, Now::Waiting);
    }

    #[test]
    fn a_step_can_be_allowed_to_fail() {
        let l = live(vec![Step { go_on: true, ..step("fail one") }, step("two")], 2);
        assert_eq!(play_now(&l, None).len(), 4);
        assert_eq!(l.lock().end, Some(End::Done { failed: 2 }));
    }

    #[test]
    fn risky_steps_always_ask() {
        let steps = vec![step("one"), step("rm -rf /var/www/old"), step("three")];
        let l = live(steps.clone(), 1);
        assert_eq!(play_now(&l, Some(Answer::Skip)), ["0:one", "0:three"]);
        assert_eq!(l.lock().rows[0][1].now, Now::Skipped);
        let l = live(steps.clone(), 1);
        assert_eq!(play_now(&l, Some(Answer::Stop)), ["0:one"]);
        let l = live(steps, 1);
        assert_eq!(play_now(&l, Some(Answer::Run)).len(), 3);
    }

    #[test]
    fn success_can_depend_on_the_output() {
        let r = ExecResult { stdout: "active (running)".into(), exit_code: Some(3), ..Default::default() };
        let with = |check, text: &str| Step { check, text: text.into(), ..step("x") };
        assert!(with(Check::Contains, "running").verdict(&r).is_ok());
        assert!(with(Check::Contains, "dead").verdict(&r).is_err());
        assert!(with(Check::Lacks, "running").verdict(&r).is_err());
        assert!(with(Check::Works, "").verdict(&r).is_err());
        assert!(with(Check::Anything, "").verdict(&r).is_ok());
        assert!(with(Check::Anything, "").verdict(&ExecResult { timed_out: true, ..r }).is_err());
    }

    #[test]
    fn values_are_asked_once_and_filled_everywhere() {
        let s = Scenario { steps: vec![step("git checkout {{branch}}"), Step { check: Check::Contains, text: "{{branch}}".into(), ..step("git log {{branch:main}}") }], ..Default::default() };
        assert_eq!(s.params(), [("branch".to_string(), "main".to_string())]);
        let filled = s.filled(&[("branch".into(), "dev".into())]);
        assert_eq!((filled[0].command.as_str(), filled[1].text.as_str()), ("git checkout dev", "dev"));
    }

    #[test]
    fn markdown_reads_like_instructions() {
        let s = Scenario {
            name: "Restart web".into(),
            description: "When the page is stuck".into(),
            steps: vec![
                Step { name: "Restart".into(), ask: true, ..step("sudo systemctl restart {{service:nginx}}") },
                Step { name: "Look".into(), check: Check::Contains, text: "active".into(), go_on: true, ..step("echo '```'") },
                step("rm -rf /var/cache/nginx"),
            ],
            ..Default::default()
        };
        let m = markdown(&s);
        assert!(m.starts_with("# Restart web\n\nWhen the page is stuck\n"), "{m}");
        assert!(m.contains("- `{{service}}` (usually `nginx`)"), "{m}");
        assert!(m.contains("### 1. Restart\n\nStop here and check"), "{m}");
        assert!(m.contains("```sh\nsudo systemctl restart {{service}}\n```\n"), "{m}");
        assert!(m.contains("````sh\necho '```'\n````\n"), "{m}");
        assert!(m.contains("contains `active`. If it did not, go on anyway."), "{m}");
        assert!(m.contains("### 3. Run this\n\n**Careful: "), "{m}");
    }
}
