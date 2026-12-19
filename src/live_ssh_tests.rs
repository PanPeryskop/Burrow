use crate::ask::Question;
use crate::model::{ForwardKind, Host, PortForward, SshKey, Vault};
use crate::ssh::{self, Progress, SessState};
use crate::transfer;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);

fn setting(name: &str) -> String {
    let dir = std::env::var("BURROW_TEST_SSH").expect("BURROW_TEST_SSH is the folder given to tests/ssh/server.sh");
    std::fs::read_to_string(PathBuf::from(dir).join(name)).unwrap()
}

fn host(user: &str, password: &str) -> Host {
    Host { id: user.into(), label: user.into(), address: "127.0.0.1".into(), port: setting("port").trim().parse().unwrap(), username: user.into(), password: password.into(), ..Default::default() }
}

fn vault() -> Vault {
    let mut v = Vault::default();
    v.keys.push(SshKey { id: "k".into(), name: "test".into(), private_key: setting("id"), ..Default::default() });
    let password = setting("password");
    v.hosts = vec![Host { key_id: "k".into(), ..host("burrow-key", "") }, host("burrow-password", password.trim()), host("burrow-code", password.trim())];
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
        Question::Login { prompt, hidden, .. } => {
            assert!(*hidden && prompt.contains("code"), "{prompt}");
            Some(code())
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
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

fn folder(name: &str) -> PathBuf {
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
