use crate::model::{Host, KnownHost, Vault};
use crate::ssh::{SessState, TermSession};
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Seen {
    pub connections: Arc<AtomicUsize>,
    pub typed: Arc<parking_lot::Mutex<Vec<u8>>>,
    pub commands: Arc<parking_lot::Mutex<Vec<String>>>,
    pub signals: Arc<parking_lot::Mutex<Vec<String>>>,
    pub files: Arc<parking_lot::Mutex<BTreeMap<String, String>>>,
    pub links: Arc<parking_lot::Mutex<BTreeMap<String, String>>>,
}

struct Handler(Seen, Vec<Channel<Msg>>);

struct Files {
    seen: Seen,
    listed: Vec<String>,
}

impl Files {
    fn attrs(&self, path: &str) -> Result<FileAttributes, StatusCode> {
        let real = self.seen.links.lock().get(path).cloned();
        let path = real.as_deref().unwrap_or(path);
        let files = self.seen.files.lock();
        let kind = |mode: u32, size: u64| FileAttributes { size: Some(size), permissions: Some(mode), ..FileAttributes::empty() };
        match files.get(path) {
            Some(text) => Ok(kind(0o100644, text.len() as u64)),
            None if files.keys().any(|k| k.starts_with(&format!("{}/", path.trim_end_matches('/')))) => Ok(kind(0o040755, 0)),
            None => Err(StatusCode::NoSuchFile),
        }
    }
}

fn name_of(handle: &SftpHandle) -> String {
    String::from_utf8_lossy(handle.as_bytes()).to_string()
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = path.to_string();
        let real = self.seen.links.lock().get(&path).cloned().unwrap_or(path);
        Ok(Name { id, files: vec![File::dummy(real)] })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: self.attrs(&path.to_string())? })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        Ok(Attrs { id, attrs: self.attrs(&name_of(&handle))? })
    }

    async fn open(&mut self, id: u32, path: SftpString, _flags: OpenFlags, _attrs: FileAttributes) -> Result<Handle, StatusCode> {
        let real = self.seen.links.lock().get(&path.to_string()).cloned().unwrap_or(path.to_string());
        self.attrs(&real).map(|_| Handle { id, handle: real.into() })
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusCode> {
        let text = self.seen.files.lock().get(&name_of(&handle)).cloned().ok_or(StatusCode::Failure)?;
        let data: Vec<u8> = text.bytes().skip(offset as usize).take(len as usize).collect();
        if data.is_empty() { Err(StatusCode::Eof) } else { Ok(Data { id, data }) }
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        self.listed.clear();
        Ok(Handle { id, handle: path.into() })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let dir = format!("{}/", name_of(&handle).trim_end_matches('/'));
        if self.listed.contains(&dir) {
            return Err(StatusCode::Eof);
        }
        self.listed.push(dir.clone());
        let mut names: Vec<String> = self.seen.files.lock().keys().filter_map(|k| k.strip_prefix(&dir)?.split('/').next().map(String::from)).collect();
        names.dedup();
        let mut files = names.into_iter().map(|n| Ok(File::new(n.clone(), self.attrs(&format!("{dir}{n}"))?))).collect::<Result<Vec<_>, StatusCode>>()?;
        files.extend(self.seen.links.lock().keys().filter_map(|k| k.strip_prefix(&dir)).map(|n| File::new(n, FileAttributes { size: Some(9), permissions: Some(0o120777), ..FileAttributes::empty() })));
        Ok(Name { id, files })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, StatusCode> {
        Ok(Status { id, status_code: StatusCode::Ok, error_message: String::new(), language_tag: String::new() })
    }
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(Auth::Accept)
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: server::ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        self.1.push(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, _name: &str, session: &mut Session) -> Result<(), Self::Error> {
        let Some(at) = self.1.iter().position(|c| c.id() == id) else { return session.channel_failure(id) };
        let stream = self.1.remove(at).into_stream();
        session.channel_success(id)?;
        tokio::spawn(russh_sftp::server::run(stream, Files { seen: self.0.clone(), listed: vec![] }));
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
                if let Ok(running) = server::run_stream(config, socket, Handler(seen, vec![])).await {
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
