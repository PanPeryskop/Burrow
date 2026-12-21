use crate::model::{Host, KnownHost, Vault};
use crate::ssh::{SessState, TermSession};
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Seen {
    pub connections: Arc<AtomicUsize>,
    pub typed: Arc<parking_lot::Mutex<Vec<u8>>>,
    pub commands: Arc<parking_lot::Mutex<Vec<String>>>,
    pub signals: Arc<parking_lot::Mutex<Vec<String>>>,
}

struct Handler(Seen);

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(Auth::Accept)
    }

    async fn channel_open_session(&mut self, _channel: Channel<Msg>, reply: server::ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).to_string();
        self.0.commands.lock().push(command.clone());
        session.channel_success(channel)?;
        if command == "wait forever" {
            return Ok(());
        }
        let handle = session.handle();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = handle.data(channel, format!("ran {command}\n").into_bytes()).await;
            let _ = handle.exit_status_request(channel, 0).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    async fn signal(&mut self, channel: ChannelId, signal: russh::Sig, session: &mut Session) -> Result<(), Self::Error> {
        self.0.signals.lock().push(format!("{signal:?}"));
        session.close(channel)?;
        Ok(())
    }

    async fn channel_open_direct_tcpip(&mut self, channel: Channel<Msg>, host: &str, port: u32, _from: &str, _from_port: u32, reply: server::ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        let mut far = tokio::net::TcpStream::connect((host.to_string(), port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move { tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut far).await });
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        self.0.typed.lock().extend_from_slice(data);
        if data.starts_with(b"exit") {
            session.exit_status_request(channel, 0)?;
            session.data(channel, b"the last line\r\n".to_vec())?;
            session.close(channel)?;
        }
        Ok(())
    }
}

pub async fn serve() -> (KnownHost, Seen) {
    let seen = Seen::default();
    let key = russh::keys::PrivateKey::random(&mut russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng), russh::keys::Algorithm::Ed25519).unwrap();
    let fingerprint = key.public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
    let config = Arc::new(server::Config { keys: vec![key], ..Default::default() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = seen.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            shared.connections.fetch_add(1, Ordering::SeqCst);
            let (config, seen) = (config.clone(), shared.clone());
            tokio::spawn(async move {
                if let Ok(running) = server::run_stream(config, socket, Handler(seen)).await {
                    let _ = running.await;
                }
            });
        }
    });
    (KnownHost { host: "127.0.0.1".into(), port, fingerprint, ..Default::default() }, seen)
}

struct Open {
    session: Arc<TermSession>,
    seen: Seen,
    _rt: tokio::runtime::Runtime,
}

fn open() -> Open {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (known, seen) = rt.block_on(serve());
    let host = Host { address: known.host.clone(), port: known.port, username: "u".into(), password: "p".into(), ..Default::default() };
    let mut vault = Vault { hosts: vec![host.clone()], known_hosts: vec![known], ..Default::default() };
    vault.settings.command_blocks = false;
    let (events, _) = std::sync::mpsc::channel();
    let session = crate::ssh::spawn_session(rt.handle(), host, vault, 120, 32, 100, events, || {}, false, None, None);
    Open { session, seen, _rt: rt }
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "{what} took too long");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn everything_typed_while_connecting_arrives_over_one_connection() {
    let t = open();
    wait("connecting", || t.seen.connections.load(Ordering::SeqCst) > 0);
    for text in ["first\r", "second\r", "third\r"] {
        t.session.send(text);
    }
    wait("logging in", || t.session.state() == SessState::Connected);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(String::from_utf8_lossy(&t.seen.typed.lock()), "first\rsecond\rthird\r");
    assert_eq!(t.seen.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn closing_stops_a_terminal_that_is_still_connecting() {
    let t = open();
    t.session.send("uptime\r");
    let _ = t.session.tx.send(crate::ssh::TermCmd::Close);
    wait("closing", || matches!(t.session.state(), SessState::Closed(_)));
    assert!(t.seen.typed.lock().is_empty());
}

#[test]
fn output_sent_after_the_exit_code_is_shown() {
    let t = open();
    wait("logging in", || t.session.state() == SessState::Connected);
    t.session.send("exit\r");
    wait("ending", || matches!(t.session.state(), SessState::Closed(_)));
    assert!(t.session.text_with_scrollback(50).contains("the last line"));
    assert_eq!(t.session.state(), SessState::Closed("Shell exited with code 0".into()));
}

#[test]
fn a_command_that_takes_too_long_is_stopped_on_the_server() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (known, seen) = rt.block_on(serve());
    let host = Host { address: known.host.clone(), port: known.port, username: "u".into(), password: "p".into(), ..Default::default() };
    let vault = Vault { hosts: vec![host.clone()], known_hosts: vec![known], ..Default::default() };
    let r = rt.block_on(async {
        let c = crate::ssh::connect(&host, &vault).await.unwrap();
        crate::ssh::exec(&c.handle, "wait forever", Duration::from_millis(200), None).await.unwrap()
    });
    assert!(r.timed_out);
    assert_eq!(*seen.signals.lock(), ["TERM"]);
}
