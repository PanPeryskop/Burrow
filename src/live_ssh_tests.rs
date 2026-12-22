use crate::ask::Question;
use crate::model::{ForwardKind, Host, PortForward, SshKey, Vault};
use crate::ssh::{self, Progress, SessState};
use crate::transfer;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub const LIMIT: Duration = Duration::from_secs(20);

fn setting(name: &str) -> String {
    let dir = std::env::var("BURROW_TEST_SSH").expect("BURROW_TEST_SSH is the folder given to tests/ssh/server.sh");
    std::fs::read_to_string(PathBuf::from(dir).join(name)).unwrap()
}

pub fn host(user: &str, password: &str) -> Host {
    Host { id: user.into(), label: user.into(), address: setting("address").trim().into(), port: setting("port").trim().parse().unwrap(), username: user.into(), password: password.into(), ..Default::default() }
}

pub fn vault() -> Vault {
    let mut v = Vault::default();
    v.keys.push(SshKey { id: "k".into(), name: "test".into(), private_key: setting("id"), ..Default::default() });
    let password = setting("password");
    v.hosts = vec![Host { key_id: "k".into(), ..host("burrow-key", "") }, host("burrow-password", password.trim()), host("burrow-code", password.trim())];
    v.hosts.push(Host { key_id: "k".into(), ..host("burrow-deploy", "") });
    v.hosts.push(Host { id: "inner".into(), jump_host: "burrow-key".into(), ..v.hosts[1].clone() });
    v
}

fn code() -> String {
    let out = std::process::Command::new("oathtool").args(["--totp", "-b", setting("totp").trim()]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn answers(q: &Question) -> Option<String> {
    match q {
        Question::NewServer { fingerprint, .. } => (fingerprint.as_str() == setting("fingerprint").trim()).then(String::new),
        Question::Login { prompt, .. } if prompt.contains("sudo") => None,
        Question::Login { prompt, hidden, .. } => {
            assert!(*hidden && prompt.contains("code"), "{prompt}");
            Some(code())
        }
    }
}

pub fn runtime() -> tokio::runtime::Runtime {
    crate::ask::start(&egui::Context::default());
    crate::ask::answer_with(answers);
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "{what} took more than {limit:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

async fn whoami(v: &Vault, id: &str) -> anyhow::Result<String> {
    let c = ssh::connect(v.host_by_id(id).unwrap(), v).await?;
    Ok(ssh::exec(&c.handle, "whoami", LIMIT, None).await?.stdout.trim().to_string())
}

async fn cut_connections(v: &Vault, user: &str) {
    let c = ssh::connect(v.host_by_id(user).unwrap(), v).await.unwrap();
    let _ = ssh::exec(&c.handle, &format!("pkill -9 -u {user}"), Duration::from_secs(5), None).await;
}

pub fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("burrow-live-{name}-{}", crate::model::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn logs_in_with_a_key_a_password_and_a_code() {
    let v = vault();
    runtime().block_on(async {
        assert_eq!(whoami(&v, "burrow-key").await.unwrap(), "burrow-key");
        assert_eq!(whoami(&v, "burrow-password").await.unwrap(), "burrow-password");
        assert_eq!(whoami(&v, "burrow-code").await.unwrap(), "burrow-code");
        assert_eq!(whoami(&v, "inner").await.unwrap(), "burrow-password");
        let mut wrong = v.clone();
        for h in &mut wrong.hosts {
            h.password = "wrong".into();
            h.key_id.clear();
        }
        for h in &v.hosts {
            let refused = tokio::time::timeout(LIMIT, whoami(&wrong, &h.id)).await.expect("a refused login must not hang");
            assert!(refused.is_err(), "{}", h.label);
        }
    });
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_changed_identity_is_refused_before_the_password() {
    let mut v = vault();
    v.known_hosts.push(crate::model::KnownHost { host: "127.0.0.1".into(), port: v.hosts[1].port, fingerprint: "SHA256:other".into(), ..Default::default() });
    let e = runtime().block_on(whoami(&v, "burrow-password")).unwrap_err().to_string();
    assert!(e.starts_with("WARNING"), "{e}");
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn files_and_folders_survive_the_round_trip() {
    let (v, d) = (vault(), folder("files"));
    let big: Vec<u8> = (0..20_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    std::fs::write(d.join("big.bin"), &big).unwrap();
    for i in 0..300 {
        let sub = d.join(format!("tree/d{}", i % 7));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("zażółć {i}.txt")), format!("{i}").repeat(i)).unwrap();
    }
    runtime().block_on(async {
        for user in ["burrow-key", "burrow-code"] {
            let (c, _) = ssh::open_sftp(v.host_by_id(user).unwrap(), &v).await.unwrap();
            let remote = format!("/home/{user}/t{}", crate::model::new_id());
            c.sftp.create_dir(remote.clone()).await.unwrap();
            let p = Progress::default();
            transfer::upload(&c, &d.join("big.bin"), &format!("{remote}/big.bin"), &p).await.unwrap();
            transfer::upload(&c, &d.join("tree"), &format!("{remote}/tree"), &p).await.unwrap();
            let count = ssh::exec(&c.handle, &format!("find {remote}/tree -type f | wc -l"), LIMIT, None).await.unwrap();
            assert_eq!(count.stdout.trim(), "300");
            let back = folder("back");
            transfer::download(&c, &format!("{remote}/big.bin"), &back.join("big.bin"), &p).await.unwrap();
            transfer::download(&c, &format!("{remote}/tree"), &back.join("tree"), &p).await.unwrap();
            assert!(std::fs::read(back.join("big.bin")).unwrap() == big);
            for i in 0..300 {
                let name = format!("tree/d{}/zażółć {i}.txt", i % 7);
                assert_eq!(std::fs::read(d.join(&name)).unwrap(), std::fs::read(back.join(&name)).unwrap(), "{name}");
            }
            ssh::remove_tree(&c, &remote).await.unwrap();
            assert!(ssh::list_dir(&c.sftp, &remote).await.is_err());
            std::fs::remove_dir_all(back).unwrap();
        }
    });
    std::fs::remove_dir_all(d).unwrap();
}

fn echo_server() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || s.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

fn echoes(port: u16) -> bool {
    let talk = || -> std::io::Result<bool> {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"hello")?;
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf)?;
        Ok(&buf == b"hello")
    };
    talk().unwrap_or(false)
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_tunnel_works_and_comes_back_after_a_lost_connection() {
    let (v, rt) = (vault(), runtime());
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let f = PortForward { host_id: "burrow-password".into(), kind: ForwardKind::Local, bind_address: "127.0.0.1".into(), bind_port: free, dest_host: "127.0.0.1".into(), dest_port: echo_server(), ..Default::default() };
    let t = ssh::start_forward(rt.handle(), f, v.clone(), std::sync::mpsc::channel().0, || {}, false);
    until("the tunnel", LIMIT, || echoes(free));
    rt.block_on(cut_connections(&v, "burrow-password"));
    until("noticing the lost connection", LIMIT, || !t.status.lock().starts_with("Active"));
    until("the tunnel after a lost connection", LIMIT, || echoes(free));
    assert!(t.running.load(Ordering::Relaxed));
    t.stop.notify_one();
    until("stopping the tunnel", LIMIT, || !t.running.load(Ordering::Relaxed));
    assert!(!echoes(free));
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_tunnel_opened_to_the_network_answers_other_devices() {
    let (v, rt) = (vault(), runtime());
    let ip = crate::lan_sync::local_ipv4().expect("no network");
    let dest_port = echo_server();
    for (bind, answers) in [("127.0.0.1", false), ("0.0.0.0", true)] {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let f = PortForward { host_id: "burrow-password".into(), bind_address: bind.into(), bind_port: free, dest_host: "127.0.0.1".into(), dest_port, ..Default::default() };
        let t = ssh::start_forward(rt.handle(), f, v.clone(), std::sync::mpsc::channel().0, || {}, false);
        until("the tunnel", LIMIT, || echoes(free));
        assert_eq!(std::net::TcpStream::connect_timeout(&(ip, free).into(), Duration::from_secs(5)).is_ok(), answers, "{bind}");
        t.stop.notify_one();
        until("stopping the tunnel", LIMIT, || !t.running.load(Ordering::Relaxed));
    }
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_remote_tunnel_shows_a_local_port_on_the_server() {
    let (v, rt) = (vault(), runtime());
    for (through, port) in [("burrow-key", 22931), ("inner", 22932)] {
        let f = PortForward { host_id: through.into(), kind: ForwardKind::Remote, bind_address: "127.0.0.1".into(), bind_port: port, dest_host: "localhost".into(), dest_port: echo_server(), ..Default::default() };
        let start = |f: &PortForward| ssh::start_forward(rt.handle(), f.clone(), v.clone(), std::sync::mpsc::channel().0, || {}, false);
        let t = start(&f);
        until("the remote tunnel", LIMIT, || echoes(port));
        let second = start(&f);
        until("the second tunnel", LIMIT, || !second.running.load(Ordering::Relaxed));
        assert!(second.status.lock().contains("refused to listen"), "{}", second.status.lock());
        if through == "burrow-key" {
            rt.block_on(cut_connections(&v, through));
            until("noticing the lost connection", LIMIT, || !t.status.lock().starts_with("Active"));
            until("the remote tunnel after a lost connection", LIMIT, || echoes(port));
        }
        t.stop.notify_one();
        until("stopping the remote tunnel", LIMIT, || !t.running.load(Ordering::Relaxed) && !echoes(port));
    }
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_certificate_logs_in_where_the_key_alone_is_refused() {
    let (mut v, rt) = (vault(), runtime());
    let mut key = ssh::key_from_pem("certified", &setting("cert"), "").unwrap();
    v.keys.push(key.clone());
    let h = Host { key_id: key.id.clone(), ..host("burrow-deploy", "") };
    let login = |v: &Vault, h: &Host| rt.block_on(async { ssh::connect(h, v).await.map(|_| ()).map_err(|e| e.to_string()) });
    assert!(login(&v, &h).unwrap_err().contains("Login refused"));
    let file = PathBuf::from(std::env::var("BURROW_TEST_SSH").unwrap()).join("cert-cert.pub");
    key.certificate = file.to_string_lossy().into();
    crate::ssh_cert::check(&key, &key.certificate).unwrap();
    *v.keys.last_mut().unwrap() = key.clone();
    login(&v, &h).unwrap();
    v.keys.last_mut().unwrap().certificate = setting("cert-cert.pub");
    login(&v, &h).unwrap();
    assert!(login(&v, &Host { key_id: key.id.clone(), ..host("burrow-key", "") }).is_err(), "the certificate names one user");
    v.keys.last_mut().unwrap().certificate = "/missing/file-cert.pub".into();
    assert!(login(&v, &h).unwrap_err().contains("Cannot read the certificate"));
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn planned_changes_wait_for_the_user() {
    use crate::{mcp::Runner, planned};
    use serde_json::json;
    let test = vault();
    let set = |on: bool| {
        Vault::change(|v| {
            v.hosts = if on { test.hosts.iter().map(|h| Host { agent_access: true, ..h.clone() }).collect() } else { vec![] };
            v.keys = if on { test.keys.clone() } else { vec![] };
            v.known_hosts = vec![];
            v.settings.agent.dry_run = on;
            v.settings.agent.confirm = crate::model::ConfirmLevel::Off;
            Ok(())
        })
        .unwrap()
    };
    set(true);
    planned::list().iter().for_each(|i| planned::forget(&i.id));
    runtime().block_on(async {
        let mut agent = Runner::new();
        let there = async |agent: &mut Runner| agent.as_agent("run_command", json!({"host": "burrow-key", "command": "ls"})).await.unwrap().as_str().unwrap().contains("planned.txt");
        let plan = agent.as_agent("write_file", json!({"host": "burrow-key", "path": "/home/burrow-key/planned.txt", "content": "from a plan"})).await.unwrap();
        assert_eq!((plan["planned"].as_bool(), plan["done"].as_bool()), (Some(true), Some(false)), "{plan}");
        agent.as_agent("run_command", json!({"host": "burrow-key", "command": "echo more >> planned.txt"})).await.unwrap();
        agent.as_agent("run_command", json!({"host": "burrow-key", "command": "echo why >&2; exit 3"})).await.unwrap();
        agent.as_agent("delete_path", json!({"host": "burrow-key", "path": "/home/burrow-key/planned.txt"})).await.unwrap();
        assert!(agent.as_agent("run_command", json!({"host": "nobody", "command": "reboot"})).await.is_err());
        assert!(!there(&mut agent).await, "nothing may happen before the user agrees");
        let out = planned::run(planned::list()).await.unwrap();
        assert!(out.done == 2 && out.failed.as_deref().is_some_and(|e| e.contains("exit code: 3") && e.contains("why")), "{out:?}");
        let left = planned::list();
        assert_eq!(left.iter().map(|i| (i.tool.as_str(), i.error.is_empty())).collect::<Vec<_>>(), [("run_command", false), ("delete_path", true)]);
        let text = agent.as_agent("run_command", json!({"host": "burrow-key", "command": "cat planned.txt"})).await.unwrap();
        assert!(text.as_str().unwrap().contains("from a planmore"), "{text}");
        planned::forget(&left[0].id);
        assert_eq!(planned::run(planned::list()).await.unwrap().done, 1);
        assert!(planned::list().is_empty() && !there(&mut agent).await);
    });
    set(false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn the_agent_is_shared_only_when_asked() {
    let (v, rt, d) = (vault(), runtime(), folder("agent"));
    let sock = d.join("agent.sock");
    let mut agent = std::process::Command::new("ssh-agent").arg("-D").arg("-a").arg(&sock).stdout(std::process::Stdio::null()).spawn().unwrap();
    until("the agent", LIMIT, || sock.exists());
    let key = d.join("id");
    std::fs::write(&key, setting("id")).unwrap();
    std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    assert!(std::process::Command::new("ssh-add").arg(&key).env("SSH_AUTH_SOCK", &sock).status().unwrap().success());
    std::env::set_var("SSH_AUTH_SOCK", &sock);
    let list = |share: bool, by_agent: bool| {
        let h = Host { forward_agent: share, ..v.host_by_id("burrow-key").unwrap().clone() };
        let s = ssh::spawn_session(rt.handle(), h, v.clone(), 100, 24, 1000, std::sync::mpsc::channel().0, || {}, by_agent, None, None);
        until("the terminal", LIMIT, || s.state() == SessState::Connected);
        s.send("ssh-add -l; echo $((6*7))-done\n");
        until("the answer", LIMIT, || s.screen_text().contains("42-done"));
        s.screen_text()
    };
    assert!(list(true, false).contains("burrow-test (ED25519)"));
    for text in [list(false, false), list(true, true)] {
        assert!(!text.contains("ED25519") && text.contains("Could not open a connection"), "{text}");
    }
    agent.kill().unwrap();
    agent.wait().unwrap();
    std::env::remove_var("SSH_AUTH_SOCK");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn commands_are_marked_in_every_shell() {
    let (mut v, rt) = (vault(), runtime());
    v.settings.command_blocks = true;
    let open = |name: &str| {
        let h = Host { key_id: "k".into(), ..host(name, "") };
        let s = ssh::spawn_session(rt.handle(), h, v.clone(), 100, 30, 1000, std::sync::mpsc::channel().0, || {}, false, None, None);
        until("the terminal", LIMIT, || s.state() == SessState::Connected);
        s
    };
    for name in setting("shells").split_whitespace().filter(|n| *n != "burrow-sh").chain(["burrow-key"]) {
        let s = open(name);
        until("the prompt", LIMIT, || s.last_output.lock().elapsed() > Duration::from_millis(800) && s.output_bytes.load(Ordering::Relaxed) > 0);
        let ended = |n: usize| s.parser.lock().callbacks().marks.all.iter().filter(|b| b.end.is_some()).count() >= n;
        let clean = "echo \"[$BURROW_ZSH$ZDOTDIR] $(find /tmp -maxdepth 2 -name .zshenv 2>/dev/null | wc -l)\"";
        let last = if name == "burrow-fish" { "echo '[] 0'" } else { clean };
        for (i, cmd) in ["false", "printf 'a\\nb\\n'", last].into_iter().enumerate() {
            s.send(format!("{cmd}\r"));
            until(&format!("{name}: {cmd}\n{}", s.screen_text()), LIMIT, || ended(i + 1));
        }
        let mut p = s.parser.lock();
        let all: Vec<crate::blocks::Block> = p.callbacks().marks.all.iter().cloned().collect();
        assert_eq!(all.len(), 3, "{name}");
        assert_eq!(all.iter().map(|b| b.code).collect::<Vec<_>>(), [Some(1), Some(0), Some(0)], "{name}");
        assert_eq!((all[0].command.as_str(), crate::term::output_of(&mut p, &all[1]).as_str()), ("false", "a\nb"), "{name}");
        assert_eq!(crate::term::output_of(&mut p, &all[2]), "[] 0", "{name}");
        drop(p);
        s.tx.send(ssh::TermCmd::Close).unwrap();
    }
    let s = open("burrow-sh");
    s.send("echo $((6*7))-plain\r");
    until("a shell without marks", LIMIT, || s.screen_text().contains("42-plain"));
    assert!(s.parser.lock().callbacks().marks.all.is_empty());
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_terminal_is_recorded_without_its_secrets() {
    let (v, rt) = (vault(), runtime());
    let s = ssh::spawn_session(rt.handle(), v.host_by_id("burrow-key").unwrap().clone(), v.clone(), 100, 24, 1000, std::sync::mpsc::channel().0, || {}, false, None, None);
    until("the terminal", LIMIT, || s.state() == SessState::Connected);
    until("the prompt", LIMIT, || s.screen_text().contains('$'));
    crate::record::start(&s).unwrap();
    for c in "export API_TOKEN=abcdefgh12345678; echo $((6*7))-recorded\r".chars() {
        s.send(c.to_string());
        std::thread::sleep(Duration::from_millis(5));
    }
    until("the answer", LIMIT, || s.screen_text().contains("42-recorded"));
    s.send("\r");
    std::thread::sleep(Duration::from_millis(300));
    let path = crate::record::stop(&s).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("42-recorded") && text.contains("[hidden]") && !text.contains("abcdefgh12345678"), "{text}");
    let typed: String = text.lines().skip(1).filter_map(|l| serde_json::from_str::<(f64, String, String)>(l).ok()).map(|e| e.2).collect();
    assert!(!typed.contains("abcdefgh"), "{typed}");
    assert!(crate::record::read(&path).is_ok());
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn the_console_gets_the_exit_code_and_the_window_runs_timed_snippets() {
    let mut v = vault();
    let h = v.host_by_id("burrow-key").unwrap().clone();
    let file = format!("/tmp/burrow-console-{}", crate::model::new_id());
    runtime().block_on(async {
        assert_eq!(crate::cli::stream(&h, &v, &format!("echo one > {file}; exit 7")).await.unwrap(), 7);
        assert_eq!(crate::cli::stream(&h, &v, &format!("grep -q one {file}")).await.unwrap(), 0);
        assert!(crate::cli::stream(&h, &v, "kill -9 $$").await.is_err());
        v.known_hosts.extend(ssh::connect(&h, &v).await.unwrap().new_known);
    });
    v.settings.check_updates = false;
    v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
    let mut sn = crate::model::Snippet { name: "look".into(), command: format!("cat {file}"), ..Default::default() };
    sn.timer = crate::timed::Timer { every_hours: 1, hosts: vec![h.id.clone()], ..Default::default() };
    crate::timed::approve(&mut sn);
    let id = sn.id.clone();
    v.snippets = vec![sn];
    let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &v, crate::app::App::new);
    let mut look = |text: &str| {
        crate::timed::run(&mut s.app, Some(&id));
        until("the timed snippet", LIMIT, || {
            s.settle();
            let shown = s.app.pages.timed.shown(&id, &h.id);
            assert!(shown.as_ref().is_none_or(|r| r.is_ok()), "{shown:?}");
            shown.is_some_and(|r| r.unwrap() == text)
        });
    };
    look("one");
    runtime().block_on(crate::cli::stream(&h, &v, &format!("echo two > {file}"))).unwrap();
    look("two");
    runtime().block_on(crate::cli::stream(&h, &v, &format!("rm {file}"))).unwrap();
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh"]
fn a_lost_connection_ends_the_terminal_and_the_transfer() {
    let (v, rt, d) = (vault(), runtime(), folder("cut"));
    let h = v.host_by_id("burrow-key").unwrap().clone();
    let s = ssh::spawn_session(rt.handle(), h.clone(), v.clone(), 80, 24, 1000, std::sync::mpsc::channel().0, || {}, false, None, None);
    until("the terminal", LIMIT, || s.state() == SessState::Connected);
    s.send("echo $((6*7))-ready\n");
    until("the terminal answer", LIMIT, || s.screen_text().contains("42-ready"));

    let huge = d.join("huge.bin");
    std::fs::File::create(&huge).unwrap().set_len(3 << 30).unwrap();
    let result = rt.block_on(async {
        let (c, _) = ssh::open_sftp(&h, &v).await.unwrap();
        let p = Progress::default();
        let cut = async {
            while p.done.load(Ordering::Relaxed) < 10_000_000 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            cut_connections(&v, "burrow-key").await;
        };
        let send = tokio::time::timeout(Duration::from_secs(40), transfer::upload(&c, &huge, "/home/burrow-key/huge.bin", &p));
        tokio::join!(send, cut).0
    });
    assert!(result.expect("a cut transfer must not hang").is_err());
    until("the terminal noticing the lost connection", LIMIT, || matches!(s.state(), SessState::Closed(_)));
    let left = rt.block_on(async {
        let c = ssh::connect(&h, &v).await.unwrap();
        ssh::exec(&c.handle, "test -e huge.bin && echo there; rm -f huge.bin .huge.bin* *.burrow*", LIMIT, None).await.unwrap().stdout
    });
    assert_eq!(left.trim(), "", "a cut upload must not look finished");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh --with-sudo"]
fn root_files_are_edited_with_sudo() {
    use crate::sudo::{self, Saved};
    let v = vault();
    runtime().block_on(async {
        for user in ["burrow-password", "burrow-code"] {
            let (c, _) = ssh::open_sftp(v.host_by_id(user).unwrap(), &v).await.unwrap();
            let path = format!("/etc/burrow-test/it's {user}.conf");
            assert!(sudo::denied(&ssh::write_remote(&c, &path, b"x").await.unwrap_err().to_string()));
            assert!(matches!(sudo::write(&c, &path, b"one\n", None).await.unwrap(), Saved::Done(Some(_))));
            sudo::run(&c, "chmod 640 \"$1\" && chown root:daemon \"$1\" && touch -d '2020-01-02 03:04:05' \"$1\"", &[&path]).await.unwrap();
            let (data, stamp) = sudo::read(&c, &path).await.unwrap();
            assert_eq!(data, b"one\n");
            let new = "zażółć\n".repeat(50_000);
            assert!(matches!(sudo::write(&c, &path, new.as_bytes(), stamp).await.unwrap(), Saved::Done(Some(_))));
            assert_eq!(sudo::write(&c, &path, b"late", stamp).await.unwrap(), Saved::Changed);
            assert_eq!(sudo::read(&c, &path).await.unwrap().0, new.as_bytes());
            let owner = sudo::run(&c, "stat -c '%U:%G %a' \"$1\"; ls /tmp/tmp.* 2>/dev/null; rm -f \"$1\"", &[&path]).await.unwrap();
            assert_eq!(owner.stdout.trim(), "root:daemon 640");
            assert!(sudo::read(&c, "/etc").await.is_err());
            assert!(sudo::write(&c, "/etc/sudoers.d/burrow-broken", b"this is not a rule\n", None).await.is_err());
        }
        let mut other = v.host_by_id("burrow-password").unwrap().clone();
        let (c, _) = ssh::open_sftp(&other, &v).await.unwrap();
        other.password = "wrong".into();
        sudo::forget();
        let c = ssh::SftpConn { host: other, handle: c.handle, sftp: c.sftp };
        assert!(sudo::read(&c, "/etc/shadow").await.is_err());
        let (c, _) = ssh::open_sftp(v.host_by_id("burrow-key").unwrap(), &v).await.unwrap();
        assert!(sudo::read(&c, "/etc/shadow").await.is_err());
    });
}
