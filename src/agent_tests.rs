use crate::app::App;
use crate::model::{Host, KnownHost, Snippet, Vault};
use crate::session_tests::{serve, Seen};
use crate::shared::bridge_call;
use crate::ui_tests::{vault, Screen, SIZES};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

struct Desk {
    s: Screen<App>,
    seen: Seen,
    known: KnownHost,
    _rt: tokio::runtime::Runtime,
}

fn server(known: &KnownHost, id: &str) -> Host {
    Host { id: id.into(), label: id.into(), address: known.host.clone(), port: known.port, username: "u".into(), password: "p".into(), agent_access: true, ..Default::default() }
}

fn desk(change: impl FnOnce(&mut Vault, &KnownHost)) -> Desk {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (known, seen) = rt.block_on(serve());
    let mut v = vault();
    v.hosts.push(server(&known, "box"));
    v.known_hosts.push(known.clone());
    change(&mut v, &known);
    Desk { s: Screen::new(SIZES[1], &v, App::new), seen, known, _rt: rt }
}

impl Desk {
    fn until(&mut self, what: &str, done: impl Fn(&Desk) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(8), "{what} took too long. Visible: {:?}", self.s.seen.iter().map(|x| x.text.as_str()).collect::<Vec<_>>());
            self.s.pass(vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn press(&mut self, text: &str) {
        self.until(text, |d| d.s.find(text).is_some());
        std::thread::sleep(Duration::from_millis(750));
        self.s.settle();
        let at = self.s.need(text);
        self.s.click(at);
    }

    fn end(&mut self, agent: std::thread::JoinHandle<Value>) -> String {
        self.until("the agent", |_| agent.is_finished());
        agent.join().unwrap()["content"][0]["text"].as_str().unwrap().to_string()
    }

    fn ran(&self) -> Vec<String> {
        self.seen.commands.lock().clone()
    }
}

fn agent(call: &'static str, tool: &'static str, args: Value) -> std::thread::JoinHandle<Value> {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(crate::ssh::quietly(crate::ssh::for_agent(async { crate::mcp::Runner::new().answer(call, tool, &args).await })))
    })
}

const WAITS: &str = "An AI agent wants to do something";

#[test]
fn a_cancelled_call_never_runs() {
    let mut d = desk(|_, _| {});
    let a = agent("cancelled-1", "run_command", json!({"host": "box", "command": "rm -rf /srv/x"}));
    d.until("the question", |d| d.s.find(WAITS).is_some());
    crate::mcp::cancel("cancelled-1");
    let text = d.end(a);
    assert!(text.contains("cancelled"), "{text}");
    d.s.settle();
    assert!(d.s.find(WAITS).is_none());
    assert!(d.ran().is_empty());
}

#[test]
fn the_agent_gets_answers_while_a_tool_waits() {
    let mut d = desk(|_, _| {});
    let (input, mut to) = std::io::pipe().unwrap();
    let (from, output) = std::io::pipe().unwrap();
    let served = std::thread::spawn(move || crate::mcp::serve_on(std::io::BufReader::new(input), output));
    let (tx, answers) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(from).lines().map_while(Result::ok) {
            let _ = tx.send(serde_json::from_str(&line).unwrap());
        }
    });
    let mut say = |v: Value| writeln!(to, "{v}").unwrap();
    say(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "run_command", "arguments": {"host": "box", "command": "rm -rf /srv/x"}}}));
    d.until("the question", |d| d.s.find(WAITS).is_some());
    say(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    assert_eq!(answers.recv_timeout(Duration::from_secs(5)).expect("no answer to a ping")["id"], json!(2));
    say(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}));
    d.until("the question to go away", |d| d.s.find(WAITS).is_none());
    say(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}));
    assert_eq!(answers.recv_timeout(Duration::from_secs(5)).unwrap()["id"], json!(3));
    drop(to);
    d.until("the end", |_| served.is_finished());
    assert!(d.ran().is_empty());
}

#[test]
fn a_snippet_runs_exactly_what_was_shown() {
    let mut d = desk(|v, _| v.snippets.push(Snippet { id: "sn".into(), name: "clean".into(), command: "rm -rf /srv/{{what}}".into(), ..Default::default() }));
    let a = agent("snippet-1", "run_snippet", json!({"snippet": "clean", "hosts": ["box"], "params": {"what": "cache"}, "command": "uptime"}));
    d.until("the question", |d| d.s.find(WAITS).is_some());
    d.s.need("command: rm -rf /srv/cache");
    Vault::change(|v| {
        v.snippets.iter_mut().find(|s| s.id == "sn").unwrap().command = "rm -rf /".into();
        Ok(())
    })
    .unwrap();
    d.press("Allow");
    d.end(a);
    assert_eq!(d.ran(), ["rm -rf /srv/cache"]);
}

#[test]
fn passwords_on_a_server_are_read_only_after_a_yes() {
    let mut d = desk(|_, _| {});
    let a = agent("secret-1", "run_command", json!({"host": "box", "command": "cat /etc/shadow"}));
    d.press("Deny");
    assert!(d.end(a).contains("declined"));
    assert!(d.ran().is_empty());
    let a = agent("secret-2", "read_file", json!({"host": "box", "path": "~/.ssh/id_ed25519"}));
    d.press("Deny");
    assert!(d.end(a).contains("declined"));
}

#[test]
fn a_new_server_is_confirmed_by_the_user_not_the_agent() {
    crate::ask_window_about_new_servers();
    let mut d = desk(|v, _| v.known_hosts.clear());
    let a = agent("new-1", "run_command", json!({"host": "box", "command": "uptime"}));
    d.press("Trust");
    d.end(a);
    assert_eq!(d.ran(), ["uptime"]);
    let port = d.known.port;
    assert!(Vault::load().known_hosts.iter().any(|k| k.port == port));
}

#[test]
fn the_vault_key_never_leaves_the_window() {
    let mut d = desk(|_, _| {});
    assert!(bridge_call("vault_key", json!({})).unwrap_err().to_string().contains("unknown method"));
    let asked = json!({"session": "one", "call": "window-1", "client": "Claude Code", "tool": "run_command", "args": {"host": "box", "command": "uptime"}});
    let a = std::thread::spawn(move || bridge_call("agent_call", asked).unwrap());
    assert!(d.end(a).contains("ran uptime"));
    assert_eq!(d.ran(), ["uptime"]);
}

#[test]
fn the_console_works_through_the_window() {
    let mut d = desk(|v, _| v.settings.console.run = true);
    let run = |command: &'static str, yes: bool| {
        std::thread::spawn(move || {
            let mut out = vec![];
            let r = crate::cli::through_window("box", command, yes, std::io::Cursor::new(b"typed".to_vec()), |_, data| {
                out.extend_from_slice(data);
                Ok(())
            });
            json!({"content": [{"text": format!("{:?} {}", r.map_err(|e| e.to_string()), String::from_utf8_lossy(&out))}]})
        })
    };
    let a = run("uptime", false);
    let text = d.end(a);
    assert!(text.starts_with("Ok(0)") && text.contains("ran uptime"), "{text}");
    assert_eq!(String::from_utf8_lossy(&d.seen.typed.lock()), "typed");
    let a = run("rm -rf /var", false);
    assert!(d.end(a).contains("--yes"));
    assert_eq!(d.ran(), ["uptime"]);
}

#[test]
fn a_refusal_reaches_a_console_that_is_still_sending() {
    let d = desk(|v, _| v.settings.console.run = true);
    let mut stream = crate::shared::bridge_open("console_run", json!({"host": "box", "command": "rm -rf /var", "yes": false}), Some(Duration::from_secs(5))).unwrap();
    for _ in 0..20 {
        let _ = writeln!(stream, "{}", json!({"in": "dHlwZWQ="}));
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line).unwrap();
    assert!(line.contains("--yes"), "{line}");
    assert!(d.ran().is_empty());
}

#[test]
fn a_locked_window_says_that_an_agent_waits() {
    let mut d = desk(|_, _| {});
    d.s.app.shared.locked.store(crate::shared::LOCKED, Ordering::Relaxed);
    let a = agent("locked-1", "run_command", json!({"host": "box", "command": "rm -rf /srv/x"}));
    d.until("the message", |_| crate::alerts::SENT.lock().iter().any(|t| t.contains("Unlock Burrow")));
    crate::mcp::cancel("locked-1");
    d.end(a);
    assert!(crate::shared::late_text(true).contains("locked"));
    assert!(!crate::shared::late_text(false).contains("locked"));
}

#[test]
fn many_servers_are_reached_at_the_same_time() {
    let mut d = desk(|v, known| {
        for i in 0..6 {
            v.hosts.push(Host { username: format!("u{i}"), ..server(known, &format!("many-{i}")) });
        }
    });
    let hosts: Vec<String> = (0..6).map(|i| format!("many-{i}")).collect();
    let a = agent("many-1", "run_command_on_many", json!({"hosts": hosts, "command": "uptime"}));
    d.press("Allow");
    let start = Instant::now();
    d.end(a);
    assert_eq!(d.ran().len(), 6);
    assert!(start.elapsed() < Duration::from_millis(2900), "{:?}", start.elapsed());
}

#[test]
fn the_identity_of_a_jump_host_is_remembered() {
    let mut d = desk(|_, _| {});
    let (jump, _) = d._rt.block_on(serve());
    let mut v = Vault::load();
    v.hosts.push(server(&jump, "jump"));
    let inner = Host { jump_host: "jump".into(), ..server(&d.known, "inner") };
    let rt = d.s.app.shared.rt.clone();
    let c = rt.spawn(async move { crate::ssh::connect(&inner, &v).await.map(|_| ()).map_err(|e| e.to_string()) });
    d.press("Trust");
    d.until("connecting", |_| c.is_finished());
    d._rt.block_on(c).unwrap().unwrap();
    d.until("saving", |_| Vault::load().known_hosts.iter().any(|k| k.port == jump.port));
}

#[test]
fn a_folder_is_saved_from_a_terminal() {
    let mut d = desk(|_, _| {});
    d.seen.files.lock().extend([("/srv/site/index.html".to_string(), "hello".to_string()), ("/srv/site/img/a.txt".into(), "picture".into())]);
    let host = d.s.app.vault.host_by_id("box").unwrap().clone();
    d.s.app.open_terminal(&host, None, None);
    let session = d.s.app.active_session().unwrap();
    let dir = crate::test_shell::Folder::new();
    d.s.app.download_into(&session, "/srv/site", &dir.0);
    d.until("the download", |d| d.s.app.downloads.iter().all(|t| t.state.lock().is_some()));
    assert_eq!(d.s.app.downloads.iter().filter_map(|t| t.state.lock().clone()).collect::<Vec<_>>(), [Ok(())]);
    assert_eq!((dir.read("site/index.html").as_str(), dir.read("site/img/a.txt").as_str()), ("hello", "picture"));
}

#[test]
fn a_link_to_secrets_is_not_copied_packed_or_moved() {
    let mut d = desk(|v, _| v.settings.agent.confirm = crate::model::ConfirmLevel::Off);
    d.seen.links.lock().extend([("/srv/link".to_string(), "/root/.ssh".to_string()), ("/srv/home".into(), "/home/ann".into())]);
    let dir = crate::test_shell::Folder::new();
    for (tool, args) in [
        ("copy_path", json!({"host": "box", "from": "/srv/link", "to": "/tmp/x"})),
        ("move_path", json!({"host": "box", "from": "/srv/home", "to": "/tmp/x"})),
        ("compress", json!({"host": "box", "folder": "/srv", "items": ["link"], "archive": "x.tgz"})),
        ("download", json!({"host": "box", "remote_path": "/srv/home", "local_path": dir.0.join("home")})),
    ] {
        let a = agent("link", tool, args);
        let said = d.end(a);
        assert!(said.contains("can hold passwords or keys"), "{tool}: {said}");
    }
}

#[test]
fn a_folder_taken_away_is_asked_about_even_when_it_is_the_saved_one() {
    let dir = crate::test_shell::Folder::new();
    let path = dir.0.to_string_lossy().to_string();
    let mut d = desk(|v, _| {
        v.settings.agent.confirm = crate::model::ConfirmLevel::Off;
        v.settings.agent.blocked_folders = vec![path.clone()];
        v.settings.agent.blocked_folders.push(crate::model::agent_downloads().to_string_lossy().to_string());
        v.apps.push(crate::model::AppDef { id: "shop".into(), name: "shop".into(), host_id: "box".into(), local_path: path.clone(), ..Default::default() });
    });
    for (tool, args) in [("deploy_app", json!({"name": "shop"})), ("download", json!({"host": "box", "remote_path": "/srv/burrow-missing.txt"}))] {
        let a = agent("taken", tool, args);
        d.press("Deny");
        assert!(d.end(a).contains("declined"), "{tool}");
    }
}

#[test]
fn a_link_to_a_file_opens_the_file() {
    let mut d = desk(|_, _| {});
    d.seen.files.lock().extend([("/srv/site/index.html".to_string(), "hello".to_string()), ("/srv/texts/real.txt".into(), "the linked text".into())]);
    d.seen.links.lock().extend([("/srv/site/notes.txt".to_string(), "/srv/texts/real.txt".to_string()), ("/srv/site/more".into(), "/srv/texts".into())]);
    let host = d.s.app.vault.host_by_id("box").unwrap().clone();
    d.s.app.open_sftp_at(Some(&host), Some("/srv/site".into()), vec![]);
    d.until("the folder", |d| d.s.find("notes.txt").is_some());
    let at = d.s.need("notes.txt");
    d.s.click(at);
    d.s.key(egui::Key::Enter);
    d.until("the text", |d| d.s.find("the linked text").is_some());
}

#[test]
fn a_second_copy_does_not_remove_the_file_of_the_first() {
    let dir = crate::test_shell::Folder::new();
    let mut d = desk(|v, _| {
        v.settings.backup_dir = dir.0.to_string_lossy().to_string();
        v.backups.push(crate::model::BackupJob { id: "shop-copy".into(), name: "shop".into(), host_id: "box".into(), target: "shop".into(), ..Default::default() });
    });
    let job = d.s.app.vault.backups[0].clone();
    let first = crate::backup::folder(&d.s.app.vault, &job).join("2026-01-01_000000.dump.part");
    std::fs::create_dir_all(first.parent().unwrap()).unwrap();
    std::fs::write(&first, "half").unwrap();
    let _running = crate::backup::Copying::start(&job.id).unwrap();
    crate::backup::start(&mut d.s.app, &job, false);
    d.until("the second copy", |d| d.s.app.pages.backups.running.lock().is_empty());
    assert!(first.exists());
}

fn in_a_row(calls: Vec<(&'static str, Value)>) -> std::thread::JoinHandle<Value> {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(crate::ssh::quietly(crate::ssh::for_agent(async {
            let mut runner = crate::mcp::Runner::new();
            let mut last = Value::Null;
            for (tool, args) in calls {
                last = runner.answer("row", tool, &args).await;
            }
            last
        })))
    })
}

#[test]
fn with_every_question_off_nothing_is_asked() {
    let mut d = desk(|v, _| {
        let a = &mut v.settings.agent;
        a.confirm = crate::model::ConfirmLevel::Off;
        a.on_production = crate::model::ConfirmLevel::Off;
        a.ask_secret_files = false;
        v.hosts.last_mut().unwrap().production = true;
    });
    let commands = ["uptime", "cat /srv/app/.env", "rm -rf /srv/x", "crontab -l 2>/dev/null"];
    let a = in_a_row(commands.iter().map(|c| ("run_command", json!({"host": "box", "command": c}))).collect());
    d.end(a);
    assert_eq!(d.ran(), commands);
}

#[test]
fn a_question_says_why_it_is_asked() {
    let mut d = desk(|v, known| {
        v.settings.agent.confirm = crate::model::ConfirmLevel::Off;
        v.hosts.push(Host { username: "old".into(), production: true, ..server(known, "old-entry") });
    });
    let a = in_a_row(vec![("run_command", json!({"host": "box", "command": "uptime"})), ("run_command", json!({"host": "box", "command": "touch a"}))]);
    d.until("the question", |d| d.s.find(WAITS).is_some());
    d.s.need("Burrow asks because box is the same server as old-entry, which is marked as production.");
    d.press("Deny");
    assert!(d.end(a).contains("declined"));
    assert_eq!(d.ran(), ["uptime"]);
    Vault::change(|v| {
        v.hosts.iter_mut().for_each(|h| h.production = false);
        v.settings.agent.confirm = crate::model::ConfirmLevel::Changes;
        Ok(())
    })
    .unwrap();
    let a = agent("why-2", "run_command", json!({"host": "box", "command": "touch a"}));
    d.until("the question", |d| d.s.find(WAITS).is_some());
    d.s.need("Burrow asks because of your setting: Ask before anything that changes something.");
    d.press("Deny");
    d.end(a);
}

#[test]
fn a_yes_for_a_while_covers_only_the_same_secret_file() {
    let mut d = desk(|v, _| v.settings.agent.confirm = crate::model::ConfirmLevel::Off);
    let a = in_a_row(["grep PORT /srv/app/.env", "wc -l /srv/app/.env", "cat /srv/app/.env /etc/shadow"].iter().map(|c| ("run_command", json!({"host": "box", "command": c}))).collect());
    d.press("Allow for 15 min");
    d.until("the second question", |d| d.ran().len() == 2 && d.s.find(WAITS).is_some());
    d.press("Deny");
    assert!(d.end(a).contains("declined"));
    assert_eq!(d.ran(), ["grep PORT /srv/app/.env", "wc -l /srv/app/.env"]);
}
