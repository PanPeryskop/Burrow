//! SSH plumbing shared by the window and the MCP server: connecting and
//! authenticating, running commands, interactive shells, SFTP and port forwarding.

use crate::model::{now, ForwardKind, Host, KnownHost, PortForward, SshKey, Vault};
use anyhow::{anyhow, bail, Context, Result};
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::client::AuthResult;
use russh::{ChannelMsg, MethodSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// ---------- Connecting ----------

#[derive(Clone, Debug)]
pub struct SeenKey {
    pub key_type: String,
    pub fingerprint: String,
}

pub struct ClientHandler {
    expected: Option<Vec<String>>,
    seen: Arc<Mutex<Option<SeenKey>>>,
    banner: Arc<Mutex<String>>,
    open_login: bool,
    /// The jump host session this connection is tunnelled through. The handler
    /// lives exactly as long as this session, so the jump connection stays open
    /// while needed and closes with it.
    _jump: Option<Handle<ClientHandler>>,
    reverse: Option<Arc<Reverse>>,
    agent: bool,
}

#[cfg(windows)]
async fn local_agent() -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    const BUSY: i32 = 231;
    let mut tries = 0;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(r"\\.\pipe\openssh-ssh-agent") {
            Err(e) if e.raw_os_error() == Some(BUSY) && tries < 20 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            r => return r,
        }
    }
}

#[cfg(not(windows))]
async fn local_agent() -> std::io::Result<tokio::net::UnixStream> {
    let path = std::env::var_os("SSH_AUTH_SOCK").ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    tokio::net::UnixStream::connect(path).await
}

async fn refuse(reply: client::ChannelOpenHandle) -> Result<(), russh::Error> {
    reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
    Ok(())
}

pub struct Reverse {
    host: String,
    port: u16,
    connections: Arc<AtomicUsize>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(to) = self.reverse.clone() else {
            return refuse(reply).await;
        };
        tokio::spawn(async move {
            let _count = Counted::new(to.connections.clone());
            let dial = tokio::net::TcpStream::connect((to.host.as_str(), to.port));
            match tokio::time::timeout(Duration::from_secs(10), dial).await {
                Ok(Ok(mut sock)) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                }
                _ => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(&mut self, channel: russh::Channel<client::Msg>, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        if !self.agent {
            return refuse(reply).await;
        }
        tokio::spawn(async move {
            match local_agent().await {
                Ok(mut agent) => {
                    reply.accept().await;
                    let _ = tokio::io::copy_bidirectional(&mut agent, &mut channel.into_stream()).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn server_channel_open_forwarded_streamlocal(&mut self, _channel: russh::Channel<client::Msg>, _path: &str, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        refuse(reply).await
    }

    async fn server_channel_open_session(&mut self, _channel: russh::Channel<client::Msg>, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        refuse(reply).await
    }

    async fn server_channel_open_direct_tcpip(&mut self, _channel: russh::Channel<client::Msg>, _host: &str, _port: u32, _from: &str, _from_port: u32, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        refuse(reply).await
    }

    async fn server_channel_open_direct_streamlocal(&mut self, _channel: russh::Channel<client::Msg>, _path: &str, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        refuse(reply).await
    }

    async fn server_channel_open_x11(&mut self, _channel: russh::Channel<client::Msg>, _from: &str, _from_port: u32, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        refuse(reply).await
    }

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = key.public_key();
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock() = Some(SeenKey {
            key_type: key.algorithm().to_string(),
            fingerprint: fp.clone(),
        });
        Ok(match &self.expected {
            Some(list) => list.contains(&fp),
            None => true,
        })
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        let mut seen = self.banner.lock();
        if let (true, Some(url)) = (self.open_login, tailscale_login_url(banner)) {
            if !seen.contains(&url) {
                crate::files::open_with_system(&url);
            }
        }
        if seen.len() < 64 * 1024 {
            seen.push_str(banner);
        }
        Ok(())
    }
}

static QUIET_EVERYWHERE: AtomicBool = AtomicBool::new(false);
static AGENT_PROCESS: AtomicBool = AtomicBool::new(false);

tokio::task_local! {
    static QUIET: bool;
    static KEY_ONLY: bool;
    static REVERSE: Option<Arc<Reverse>>;
    static AGENT: bool;
    static FOR_AGENT: bool;
}

pub fn quiet_everywhere() {
    QUIET_EVERYWHERE.store(true, Ordering::Relaxed);
}

pub async fn quietly<F: std::future::Future>(f: F) -> F::Output {
    QUIET.scope(true, f).await
}

pub async fn for_agent<F: std::future::Future>(f: F) -> F::Output {
    FOR_AGENT.scope(true, f).await
}

pub fn agent_process() {
    AGENT_PROCESS.store(true, Ordering::Relaxed);
    quiet_everywhere();
}

pub async fn key_only<F: std::future::Future>(f: F) -> F::Output {
    KEY_ONLY.scope(true, f).await
}

fn quiet() -> bool {
    QUIET_EVERYWHERE.load(Ordering::Relaxed) || QUIET.try_with(|q| *q).unwrap_or(false)
}

fn tailscale_ip(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(v) => v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64,
        std::net::IpAddr::V6(v) => v.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

fn tailscale_name(address: &str) -> bool {
    let a = address.trim().trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
    match a.parse::<std::net::IpAddr>() {
        Ok(ip) => tailscale_ip(ip),
        Err(_) => a.ends_with(".ts.net"),
    }
}

fn tailscale_login_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| w.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()))
        .find(|w| {
            w.starts_with("https://login.tailscale.com/a/")
                && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_/.:".contains(c))
        })
        .map(str::to_string)
}

pub type SshHandle = Handle<ClientHandler>;

pub struct Conn {
    pub handle: SshHandle,
    /// Set when this server was seen for the first time (trust on first use).
    pub new_known: Option<KnownHost>,
}

pub fn key_from_private(name: &str, k: &PrivateKey, passphrase: &str) -> Result<SshKey> {
    let pem = k
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .map_err(|e| anyhow!("{e}"))?
        .to_string();
    Ok(SshKey {
        name: name.into(),
        private_key: pem,
        passphrase: passphrase.into(),
        public_key: k.public_key().to_openssh().map_err(|e| anyhow!("{e}"))?,
        fingerprint: k.fingerprint(HashAlg::Sha256).to_string(),
        ..Default::default()
    })
}

pub fn key_from_pem(name: &str, pem: &str, passphrase: &str) -> Result<SshKey> {
    let pass = if passphrase.is_empty() { None } else { Some(passphrase) };
    let k = russh::keys::decode_secret_key(pem, pass)
        .map_err(|e| anyhow!("Could not read the private key: {e}"))?;
    if k.algorithm().to_string().starts_with("sk-") {
        bail!("This key lives on a security key (FIDO2). Add it to your SSH agent with ssh-add, then turn on \"Also try my SSH agent\" in the server's settings.");
    }
    let mut out = key_from_private(name, &k, passphrase)?;
    // keep the original (possibly encrypted) text exactly as given
    out.private_key = pem.to_string();
    Ok(out)
}

pub fn generate_key(name: &str, kind: &str) -> Result<SshKey> {
    use russh::keys::{Algorithm, EcdsaCurve};
    let alg = match kind.to_lowercase().as_str() {
        "rsa" => Algorithm::Rsa { hash: None },
        "ecdsa" => Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
        _ => Algorithm::Ed25519,
    };
    let mut k = PrivateKey::random(&mut russh::keys::ssh_key::rand_core::UnwrapErr(getrandom::SysRng), alg)
        .map_err(|e| anyhow!("key generation failed: {e}"))?;
    k.set_comment(name);
    key_from_private(name, &k, "")
}

fn default_key_files() -> Vec<std::path::PathBuf> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|f| home.join(".ssh").join(f))
        .filter(|p| p.exists())
        .collect()
}

async fn try_none(handle: &mut SshHandle, user: &str, banner: &Mutex<String>, tailscale: bool, quiet: bool) -> Result<bool> {
    let wait = if tailscale && !quiet { 120 } else { 15 };
    match tokio::time::timeout(Duration::from_secs(wait), handle.authenticate_none(user)).await {
        Ok(r) => Ok(r?.success()),
        Err(_) => match tailscale.then(|| tailscale_login_url(&banner.lock())).flatten() {
            Some(url) if quiet => bail!("Tailscale is waiting for you to approve this login: {url} Approve it or connect to this server from Burrow, then try again."),
            Some(url) => bail!("Tailscale is waiting for you to approve this login. Open {url}, approve it and connect again."),
            None if wait >= 60 => bail!("The server did not answer the login in {} minutes", wait / 60),
            None => bail!("The server did not answer the login in {wait} seconds"),
        },
    }
}

const LOGIN_WAIT: Duration = Duration::from_secs(30);

async fn within<T, E: Into<anyhow::Error>>(f: impl std::future::Future<Output = std::result::Result<T, E>>) -> Result<T> {
    match tokio::time::timeout(LOGIN_WAIT, f).await {
        Ok(r) => r.map_err(Into::into),
        Err(_) => bail!("The server did not answer the login in {} seconds", LOGIN_WAIT.as_secs()),
    }
}

fn partial(r: &AuthResult) -> bool {
    matches!(r, AuthResult::Failure { partial_success: true, .. })
}

async fn try_certified(handle: &mut SshHandle, user: &str, key: PrivateKey, cert: Option<russh::keys::Certificate>) -> Result<AuthResult> {
    let usable = cert.filter(|c| crate::ssh_cert::info(c).problem(crate::ssh_cert::now()).is_none());
    if let Some(c) = usable {
        let hash = within(handle.best_supported_rsa_hash()).await?.flatten();
        let r = within(handle.authenticate_openssh_cert(user, PrivateKeyWithHashAlg::new(Arc::new(key.clone()), hash), c)).await?;
        if r.success() || partial(&r) {
            return Ok(r);
        }
    }
    try_key(handle, user, key).await
}

async fn try_key(handle: &mut SshHandle, user: &str, key: PrivateKey) -> Result<AuthResult> {
    let hash = within(handle.best_supported_rsa_hash()).await?.flatten();
    within(handle.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))).await
}

#[cfg(windows)]
async fn try_agent(handle: &mut SshHandle, user: &str) -> Result<AuthResult> {
    use russh::keys::agent::client::AgentClient;
    if let Ok(mut agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        let r = agent_auth(handle, user, &mut agent).await?;
        if r.success() || partial(&r) {
            return Ok(r);
        }
    }
    match AgentClient::connect_pageant().await {
        Ok(mut agent) => agent_auth(handle, user, &mut agent).await,
        Err(_) => Ok(AuthResult::Failure { remaining_methods: MethodSet::empty(), partial_success: false }),
    }
}

#[cfg(not(windows))]
async fn try_agent(handle: &mut SshHandle, user: &str) -> Result<AuthResult> {
    use russh::keys::agent::client::AgentClient;
    match AgentClient::connect_env().await {
        Ok(mut agent) => agent_auth(handle, user, &mut agent).await,
        Err(_) => Ok(AuthResult::Failure { remaining_methods: MethodSet::empty(), partial_success: false }),
    }
}

async fn agent_auth<S>(
    handle: &mut SshHandle,
    user: &str,
    agent: &mut russh::keys::agent::client::AgentClient<S>,
) -> Result<AuthResult>
where
    S: russh::keys::agent::client::AgentStream + Send + Unpin + 'static,
{
    use russh::keys::agent::AgentIdentity;
    let mut last = AuthResult::Failure { remaining_methods: MethodSet::empty(), partial_success: false };
    let ids = match tokio::time::timeout(LOGIN_WAIT, agent.request_identities()).await {
        Ok(Ok(i)) => i,
        _ => return Ok(last),
    };
    let rsa = within(handle.best_supported_rsa_hash()).await?.flatten();
    for id in ids {
        let touch = match &id {
            AgentIdentity::PublicKey { key, .. } => key.algorithm().to_string().starts_with("sk-"),
            AgentIdentity::Certificate { certificate, .. } => certificate.algorithm().to_string().starts_with("sk-"),
        };
        let _hint = touch.then(crate::ask::touching);
        let r = match id {
            AgentIdentity::PublicKey { key, .. } => {
                let hash = if key.algorithm().is_rsa() { rsa } else { None };
                tokio::time::timeout(LOGIN_WAIT, handle.authenticate_publickey_with(user, key, hash, agent)).await
            }
            AgentIdentity::Certificate { certificate, .. } => {
                let hash = if certificate.algorithm().is_rsa() { rsa } else { None };
                tokio::time::timeout(LOGIN_WAIT, handle.authenticate_certificate_with(user, certificate, hash, agent)).await
            }
        };
        if let Ok(Ok(r)) = r {
            if r.success() || partial(&r) {
                return Ok(r);
            }
            last = r;
        }
    }
    Ok(last)
}

fn wants_password(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    p.contains("password") && !["one-time", "one time", "otp", "token", "code", "verification"].iter().any(|w| p.contains(w))
}

async fn try_questions(handle: &mut SshHandle, user: &str, server: &str, password: &str, may_ask: bool) -> Result<bool> {
    use russh::client::KeyboardInteractiveAuthResponse as K;
    let mut r = within(handle.authenticate_keyboard_interactive_start(user, None)).await?;
    let mut used = false;
    for _ in 0..6 {
        let (instructions, prompts) = match r {
            K::Success => return Ok(true),
            K::Failure { .. } => return Ok(false),
            K::InfoRequest { instructions, prompts, .. } => (instructions, prompts),
        };
        let mut answers = vec![];
        for p in &prompts {
            if wants_password(&p.prompt) && !password.is_empty() && !used {
                used = true;
                answers.push(password.to_string());
                continue;
            }
            if !may_ask {
                if wants_password(&p.prompt) {
                    return Ok(false);
                }
                bail!("{server} asks for \"{}\". Connect to it from a Burrow terminal, where you can answer.", p.prompt.trim());
            }
            let q = crate::ask::Question::Login { server: server.into(), instructions: instructions.clone(), prompt: p.prompt.clone(), hidden: !p.echo };
            match crate::ask::ask(q).await {
                Some(t) => answers.push(t),
                None => bail!("Login cancelled"),
            }
        }
        r = within(handle.authenticate_keyboard_interactive_respond(answers)).await?;
    }
    Ok(false)
}

async fn check_identity(address: &str, port: u16, seen: &SeenKey, has_password: bool) -> Result<()> {
    let server = if port == 22 { address.to_string() } else { format!("{address}:{port}") };
    if AGENT_PROCESS.load(Ordering::Relaxed) || FOR_AGENT.try_with(|a| *a).unwrap_or(false) {
        let q = serde_json::json!({"server": server, "key_type": seen.key_type, "fingerprint": seen.fingerprint});
        let reply = tokio::task::spawn_blocking(move || crate::shared::bridge_call("confirm_identity", q)).await?;
        let reply = reply.map_err(|_| anyhow!("{server} is new to Burrow and only the user can confirm its identity ({}). Ask them to open the Burrow window and try again.", seen.fingerprint))?;
        if reply["trusted"].as_bool() != Some(true) {
            bail!("The user did not confirm the identity of {server}, so nothing was sent to it");
        }
        return Ok(());
    }
    if QUIET_EVERYWHERE.load(Ordering::Relaxed) {
        if has_password {
            bail!("{server} is new and would get a saved password. The user has to connect to it once from Burrow to confirm its identity ({}).", seen.fingerprint);
        }
        return Ok(());
    }
    if !crate::ask::ready() {
        return Ok(());
    }
    if quiet() {
        bail!("Connect to {server} once from the Servers page first, to confirm its identity");
    }
    let q = crate::ask::Question::NewServer { server: server.clone(), key_type: seen.key_type.clone(), fingerprint: seen.fingerprint.clone() };
    match crate::ask::ask(q).await {
        Some(_) => Ok(()),
        None => bail!("{server} was not confirmed, so nothing was sent to it"),
    }
}

pub async fn connect(host: &Host, vault: &Vault) -> Result<Conn> {
    connect_via(host, vault, 0).await
}

type ConnFuture<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Conn>> + Send + 'a>>;

/// Connect, going through the host's jump host first when it has one (ProxyJump).
fn connect_via<'a>(host: &'a Host, vault: &'a Vault, depth: u8) -> ConnFuture<'a> {
    Box::pin(connect_inner(host, vault, depth))
}

async fn remember_server(k: KnownHost) {
    let _ = tokio::task::spawn_blocking(move || {
        Vault::change(|v| {
            if !v.known_hosts.iter().any(|x| x.host == k.host && x.port == k.port) {
                v.known_hosts.push(k);
            }
            Ok(())
        })
    })
    .await;
}

async fn connect_inner(host: &Host, vault: &Vault, depth: u8) -> Result<Conn> {
    if host.address.trim().is_empty() {
        bail!("This server has no address yet");
    }
    // Known hosts are saved with the trimmed address, so look them up the same way;
    // otherwise an address with stray spaces would skip the identity check every time.
    let address = host.address.trim();
    let expected = vault
        .known_hosts
        .iter()
        .filter(|k| k.host.eq_ignore_ascii_case(address) && k.port == host.port)
        .map(|k| k.fingerprint.clone())
        .collect::<Vec<_>>();
    let expected = if expected.is_empty() { None } else { Some(expected) };
    let jump = if host.jump_host.trim().is_empty() {
        None
    } else {
        if depth >= 3 {
            bail!("Too many jump hosts in a row (3 at most)");
        }
        let j = vault
            .host_by_id(&host.jump_host)
            .or_else(|| vault.find_host(&host.jump_host))
            .cloned()
            .ok_or_else(|| anyhow!("The jump host set for {} no longer exists", host.display_name()))?;
        if j.id == host.id {
            bail!("A host can't use itself as its jump host");
        }
        let c = REVERSE
            .scope(None, AGENT.scope(false, connect_via(&j, vault, depth + 1)))
            .await
            .map_err(|e| anyhow!("Jump host {}: {e}", j.display_name()))?;
        if let Some(k) = c.new_known {
            remember_server(k).await;
        }
        Some(c.handle)
    };
    let seen = Arc::new(Mutex::new(None));
    let banner = Arc::new(Mutex::new(String::new()));
    let quiet = quiet();
    let tailscale = Arc::new(AtomicBool::new(jump.is_some() && tailscale_name(address)));
    let config = client::Config {
        inactivity_timeout: None,
        keepalive_interval: if host.keepalive_secs > 0 {
            Some(Duration::from_secs(host.keepalive_secs as u64))
        } else {
            None
        },
        keepalive_max: 4,
        ..Default::default()
    };
    let addr = (address.to_string(), host.port);
    let (expected2, seen2, banner2, ts2) = (expected.clone(), seen.clone(), banner.clone(), tailscale.clone());
    let res = tokio::time::timeout(Duration::from_secs(15), async move {
        match jump {
            Some(jump) => {
                // Tunnel to the target through the jump host (like ssh -J).
                let ch = jump
                    .channel_open_direct_tcpip(addr.0.clone(), addr.1 as u32, "127.0.0.1", 0)
                    .await?;
                let open_login = !quiet && ts2.load(Ordering::Relaxed);
                let handler = ClientHandler { expected: expected2, seen: seen2, banner: banner2, open_login, _jump: Some(jump), reverse: REVERSE.try_with(|r| r.clone()).ok().flatten(), agent: AGENT.try_with(|a| *a).unwrap_or(false) };
                client::connect_stream(Arc::new(config), ch.into_stream(), handler).await
            }
            None => {
                // russh's own `connect` leaves Nagle's algorithm on, which holds back
                // each keystroke until the previous packet is ACKed (tens to hundreds
                // of ms of typing lag). Interactive SSH needs TCP_NODELAY, as OpenSSH sets.
                let sock = tokio::net::TcpStream::connect(addr).await.map_err(russh::Error::from)?;
                let _ = sock.set_nodelay(true);
                let ts = sock.peer_addr().is_ok_and(|a| tailscale_ip(a.ip()));
                ts2.store(ts, Ordering::Relaxed);
                let handler = ClientHandler { expected: expected2, seen: seen2, banner: banner2, open_login: ts && !quiet, _jump: None, reverse: REVERSE.try_with(|r| r.clone()).ok().flatten(), agent: AGENT.try_with(|a| *a).unwrap_or(false) };
                client::connect_stream(Arc::new(config), sock, handler).await
            }
        }
    })
    .await;
    let seen_key = seen.lock().clone();
    let mut handle = match res {
        Err(_) => bail!("Timed out reaching {}:{} (15 s)", host.address, host.port),
        Ok(Err(e)) => {
            if let (Some(exp), Some(s)) = (&expected, &seen_key) {
                if !exp.contains(&s.fingerprint) {
                    bail!(
                        "WARNING: the server's identity changed!\nSaved fingerprint: {}\nServer now shows: {}\nThis can mean someone is intercepting the connection. If you rebuilt the server, remove it under Security > Known servers and connect again.",
                        exp.join(", "),
                        s.fingerprint
                    );
                }
            }
            return Err(anyhow!("Could not connect to {}:{}: {e}", host.address, host.port));
        }
        Ok(Ok(h)) => h,
    };

    let user = if host.username.trim().is_empty() {
        "root".to_string()
    } else {
        host.username.trim().to_string()
    };
    let key_only = KEY_ONLY.try_with(|k| *k).unwrap_or(false) && depth == 0;
    if let (None, Some(s)) = (&expected, &seen_key) {
        check_identity(address, host.port, s, !host.password.is_empty()).await?;
    }
    let mut tried: Vec<&str> = vec![];
    let mut half = false;
    let mut cert_problem: Option<String> = None;
    let mut ok = !key_only && try_none(&mut handle, &user, &banner, tailscale.load(Ordering::Relaxed), quiet).await?;

    if !ok && !host.key_id.is_empty() {
        tried.push("saved key");
        let k = vault
            .keys
            .iter()
            .find(|k| k.id == host.key_id)
            .ok_or_else(|| anyhow!("The key chosen for this server was deleted"))?;
        let pass = if k.passphrase.is_empty() { None } else { Some(k.passphrase.as_str()) };
        let pk = russh::keys::decode_secret_key(&k.private_key, pass)
            .map_err(|e| anyhow!("Could not unlock key '{}': {e}", k.name))?;
        let cert = crate::ssh_cert::load(&k.certificate);
        cert_problem = match &cert {
            Ok(Some(c)) => crate::ssh_cert::info(c).problem(crate::ssh_cert::now()),
            Ok(None) => None,
            Err(e) => Some(e.to_string()),
        };
        let r = try_certified(&mut handle, &user, pk, cert.ok().flatten()).await?;
        ok = r.success();
        half = partial(&r);
    }
    if key_only && !ok {
        bail!("{} does not accept this key{}", host.address, if half { " on its own" } else { "" });
    }
    if !ok && !half && host.use_agent {
        tried.push("SSH agent");
        if let Ok(r) = try_agent(&mut handle, &user).await {
            ok = r.success();
            half = partial(&r);
        }
    }
    if !ok && !host.password.is_empty() {
        tried.push("password");
        let r = within(handle.authenticate_password(&user, &host.password)).await?;
        ok = r.success();
        half |= partial(&r);
    }
    if !ok && !half && host.key_id.is_empty() && host.password.is_empty() {
        tried.push("keys in ~/.ssh");
        for p in default_key_files() {
            if let Ok(pk) = russh::keys::load_secret_key(&p, None) {
                let cert = crate::ssh_cert::load(&crate::ssh_cert::beside(&p).to_string_lossy()).ok().flatten();
                if let Ok(r) = try_certified(&mut handle, &user, pk, cert).await {
                    ok = r.success();
                    half = partial(&r);
                    if ok || half {
                        break;
                    }
                }
            }
        }
        if !ok && !half && !host.use_agent {
            tried.push("SSH agent");
            if let Ok(r) = try_agent(&mut handle, &user).await {
                ok = r.success();
                half = partial(&r);
            }
        }
    }
    let may_ask = !quiet && crate::ask::ready();
    if !ok && (half || may_ask || !host.password.is_empty()) {
        tried.push("questions from the server");
        match try_questions(&mut handle, &user, host.display_name().as_str(), &host.password, may_ask).await {
            Ok(v) => ok = v,
            Err(e) if half || e.to_string().contains("asks for") || e.to_string().contains("cancelled") => return Err(e),
            Err(_) => {}
        }
    }
    if !ok {
        if tried.is_empty() {
            bail!("No way to log in: add a password or a key to this server");
        }
        bail!(
            "Login refused for {user}@{} (tried: {}). {}Check the username, password or key.",
            host.address,
            tried.join(", "),
            cert_problem.map(|p| format!("{p}. ")).unwrap_or_default()
        );
    }
    let new_known = if expected.is_none() {
        seen_key.map(|s| KnownHost {
            host: address.to_string(),
            port: host.port,
            key_type: s.key_type,
            fingerprint: s.fingerprint,
            added: now(),
        })
    } else {
        None
    };
    Ok(Conn { handle, new_known })
}

// ---------- Running commands ----------

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<u32>,
    pub timed_out: bool,
}

pub async fn exec(handle: &SshHandle, cmd: &str, timeout: Duration, stdin: Option<&[u8]>) -> Result<ExecResult> {
    let mut ch = handle.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    let mut writer = ch.make_writer();
    let input = stdin.map(|s| s.to_vec());
    let send = async move {
        if let Some(input) = input {
            let _ = writer.write_all(&input).await;
        }
        let _ = writer.shutdown().await;
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut code = None;
    let mut cut = false;
    let keep = |buf: &mut Vec<u8>, data: &[u8], cut: &mut bool| {
        let room = MAX_OUTPUT.saturating_sub(buf.len());
        if data.len() > room {
            *cut = true;
        }
        buf.extend_from_slice(&data[..data.len().min(room)]);
    };
    let read = async {
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => keep(&mut out, &data, &mut cut),
                ChannelMsg::ExtendedData { data, .. } => keep(&mut err, &data, &mut cut),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
    };
    let timed_out = tokio::time::timeout(timeout, async { tokio::join!(send, read) }).await.is_err();
    if timed_out {
        let _ = ch.signal(russh::Sig::TERM).await;
        let gone = async { while ch.wait().await.is_some_and(|m| !matches!(m, ChannelMsg::Close)) {} };
        if tokio::time::timeout(Duration::from_secs(2), gone).await.is_err() {
            let _ = ch.signal(russh::Sig::KILL).await;
        }
        let _ = ch.close().await;
    }
    let mut stdout = String::from_utf8_lossy(&out).to_string();
    if cut {
        stdout.push_str(&format!("\n[output cut at {} MB]", MAX_OUTPUT / (1024 * 1024)));
    }
    Ok(ExecResult {
        stdout,
        stderr: String::from_utf8_lossy(&err).to_string(),
        exit_code: code,
        timed_out,
    })
}

pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn operand(s: &str) -> String {
    if s.starts_with('-') {
        shell_quote(&format!("./{s}"))
    } else {
        shell_quote(s)
    }
}

pub async fn install_public_key(handle: &SshHandle, public_key: &str) -> Result<ExecResult> {
    let k = shell_quote(public_key.trim());
    let cmd = format!(
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && (grep -qxF {k} ~/.ssh/authorized_keys || echo {k} >> ~/.ssh/authorized_keys) && chmod 600 ~/.ssh/authorized_keys && echo installed"
    );
    exec(handle, &cmd, Duration::from_secs(20), None).await
}

// ---------- Interactive terminal sessions ----------

#[derive(Clone, Debug, PartialEq)]
pub enum SessState {
    Connecting,
    Connected,
    Closed(String),
}

pub enum TermCmd {
    Data(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// Events sessions and forwards send back to the window (so it can save them).
pub enum AppEvent {
    Connected { host: Host, known: Option<KnownHost>, kind: &'static str, by_agent: bool },
    Toast(String, bool),
}

pub struct TermSession {
    pub id: u64,
    pub host: Host,
    pub parser: Mutex<crate::term::Parser>,
    pub tx: tokio::sync::mpsc::UnboundedSender<TermCmd>,
    pub state: Mutex<SessState>,
    pub by_agent: bool,
    pub output_bytes: AtomicU64,
    pub last_output: Mutex<std::time::Instant>,
    pub started: String,
    pub local: Option<crate::local::LocalSpec>,
    pub tmux: Option<String>,
    pub observer: Mutex<crate::term::Observer>,
    pub recorder: Mutex<Option<crate::record::Recorder>>,
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

pub fn next_session_id() -> u64 {
    NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
}

impl TermSession {
    pub fn send(&self, data: impl Into<Vec<u8>>) {
        let _ = self.tx.send(TermCmd::Data(data.into()));
    }
    pub fn state(&self) -> SessState {
        self.state.lock().clone()
    }
    pub fn feed(&self, data: &[u8]) -> Vec<u8> {
        let mut p = self.parser.lock();
        if let Some(r) = self.recorder.lock().as_ref() {
            r.output(data, p.screen().alternate_screen());
        }
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| p.process(data))).is_ok();
        if !ok {
            let (rows, cols) = p.screen().size();
            *p = crate::term::parser(rows.get(), cols.get(), p.screen().scrollback_capacity());
            p.process(b"\x1b[33m[The screen could not be drawn and was cleared. The session is still running.]\x1b[0m\r\n");
        }
        crate::term::replies(data, p.screen())
    }
    pub fn screen_text(&self) -> String {
        self.parser.lock().screen().contents()
    }
    pub fn cwd(&self) -> Option<String> {
        let (osc, fresh) = {
            let o = self.observer.lock();
            (o.cwd.clone(), o.since_osc <= 1)
        };
        if let (Some(c), true) = (&osc, fresh) {
            return Some(c.clone());
        }
        let p = self.parser.lock();
        let screen = p.screen();
        let cols = screen.size().1.get();
        let (row, _) = screen.cursor_position();
        let lines: Vec<String> = screen.rows(0, cols).take(row as usize + 1).collect();
        lines.iter().rev().find_map(|l| crate::term::prompt_cwd(l)).or(osc)
    }
    /// Screen text including up to `extra` lines of scrollback above it.
    pub fn text_with_scrollback(&self, extra: usize) -> String {
        let mut p = self.parser.lock();
        let rows = p.screen().size().0.get();
        let keep = p.screen().scrollback();
        let mut lines: Vec<String> = vec![];
        // walk scrollback pages from oldest to newest
        let mut off = extra;
        while off > 0 {
            p.screen_mut().set_scrollback(off);
            let actual = p.screen().scrollback();
            if actual < off {
                off = actual;
                if off == 0 {
                    break;
                }
                continue;
            }
            let page = p.screen().contents();
            let take = (rows as usize).min(off);
            lines.extend(page.lines().take(take).map(|s| s.to_string()));
            off -= take;
        }
        p.screen_mut().set_scrollback(0);
        let mut s = lines.join("\n");
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&p.screen().contents());
        p.screen_mut().set_scrollback(keep);
        s
    }
}

const LAST_OUTPUT: std::time::Duration = std::time::Duration::from_secs(2);

async fn marked_shell(handle: &SshHandle, wanted: bool) -> Option<String> {
    if !wanted {
        return None;
    }
    let shell = exec(handle, crate::blocks::ASK_SHELL, std::time::Duration::from_secs(6), None).await.ok()?;
    crate::blocks::start_script(&shell.stdout)
}

pub fn spawn_session(
    rt: &tokio::runtime::Handle,
    host: Host,
    vault: Vault,
    cols: u16,
    rows: u16,
    scrollback: usize,
    events: std::sync::mpsc::Sender<AppEvent>,
    repaint: impl Fn() + Send + Sync + 'static,
    by_agent: bool,
    tmux: Option<String>,
    carry: Option<crate::term::Parser>,
) -> Arc<TermSession> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let sess = Arc::new(TermSession {
        id: next_session_id(),
        host: host.clone(),
        parser: Mutex::new(carry.unwrap_or_else(|| crate::term::parser(rows, cols, scrollback))),
        tx,
        state: Mutex::new(SessState::Connecting),
        by_agent,
        output_bytes: AtomicU64::new(0),
        last_output: Mutex::new(std::time::Instant::now()),
        started: now(),
        local: None,
        tmux: tmux.clone(),
        observer: Default::default(),
        recorder: Default::default(),
    });
    let s = sess.clone();
    rt.spawn(async move {
        let print = |text: &str| {
            s.feed(text.replace('\n', "\r\n").as_bytes());
        };
        print(&format!("\x1b[90mConnecting to {} …\x1b[0m\n", host.target()));
        repaint();
        let share_agent = host.forward_agent && !by_agent;
        let connecting = AGENT.scope(share_agent, connect(&host, &vault));
        tokio::pin!(connecting);
        let mut early: Vec<u8> = vec![];
        let conn = loop {
            tokio::select! {
                biased;
                cmd = rx.recv() => match cmd {
                    Some(TermCmd::Data(b)) => early.extend(b),
                    Some(TermCmd::Resize(..)) => {}
                    Some(TermCmd::Close) | None => {
                        *s.state.lock() = SessState::Closed("Session closed".to_string());
                        repaint();
                        return;
                    }
                },
                res = &mut connecting => match res {
                    Ok(c) => break c,
                    Err(e) => {
                        print(&format!("\x1b[31m{e}\x1b[0m\n\n\x1b[90mPress Enter or click Reconnect to try again.\x1b[0m\n"));
                        *s.state.lock() = SessState::Closed(e.to_string());
                        repaint();
                        return;
                    }
                }
            }
        };
        if let Some(k) = &conn.new_known {
            print(&format!(
                "\x1b[90mNew server, identity saved: {} {}\x1b[0m\n",
                k.key_type, k.fingerprint
            ));
        }
        let _ = events.send(AppEvent::Connected {
            host: host.clone(),
            known: conn.new_known.clone(),
            kind: "Terminal",
            by_agent,
        });
        let res: Result<String> = async {
            let mut ch = conn.handle.channel_open_session().await?;
            let (r, c) = s.parser.lock().screen().size();
            if share_agent {
                if local_agent().await.is_ok() {
                    ch.agent_forward(false).await?;
                } else {
                    print("\x1b[33mAgent forwarding is on, but no SSH agent runs on this computer.\x1b[0m\n");
                }
            }
            ch.request_pty(false, "xterm-256color", c.get() as u32, r.get() as u32, 0, 0, &[])
                .await?;
            match &tmux {
                Some(name) => ch.exec(false, crate::persist::start_script(Some(name.as_str()).filter(|n| !n.is_empty()))).await?,
                None => match marked_shell(&conn.handle, vault.settings.command_blocks && !by_agent).await {
                    Some(script) => ch.exec(false, script).await?,
                    None => ch.request_shell(false).await?,
                },
            }
            *s.state.lock() = SessState::Connected;
            if !host.startup_snippet.is_empty() && tmux.is_none() {
                if let Some(sn) = vault.find_snippet(&host.startup_snippet) {
                    let mut cmd = sn.command.clone();
                    cmd.push('\n');
                    ch.data(cmd.as_bytes()).await?;
                }
            }
            if !early.is_empty() {
                ch.data(&early[..]).await?;
            }
            repaint();
            let mut ending: Option<(String, tokio::time::Instant)> = None;
            loop {
                let limit = ending.as_ref().map_or_else(tokio::time::Instant::now, |e| e.1);
                tokio::select! {
                    _ = tokio::time::sleep_until(limit), if ending.is_some() => return Ok(ending.map(|e| e.0).unwrap_or_default()),
                    cmd = rx.recv() => match cmd {
                        Some(TermCmd::Data(_)) if ending.is_some() => {}
                        Some(TermCmd::Data(b)) => { ch.data(&b[..]).await?; }
                        Some(TermCmd::Resize(c, r)) => { let _ = ch.window_change(c as u32, r as u32, 0, 0).await; }
                        Some(TermCmd::Close) | None => { let _ = ch.close().await; return Ok("Session closed".to_string()); }
                    },
                    msg = ch.wait() => match msg {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                            let reply = s.feed(&data);
                            s.observer.lock().feed(&data);
                            if !reply.is_empty() {
                                ch.data(&reply[..]).await?;
                            }
                            s.output_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                            *s.last_output.lock() = std::time::Instant::now();
                            repaint();
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            ending = Some((format!("Shell exited with code {exit_status}"), tokio::time::Instant::now() + LAST_OUTPUT));
                        }
                        Some(ChannelMsg::Eof) if ending.is_none() => {
                            ending = Some(("Connection closed".to_string(), tokio::time::Instant::now() + LAST_OUTPUT));
                        }
                        Some(ChannelMsg::Close) | None => return Ok(ending.map_or_else(|| "Connection closed".to_string(), |e| e.0)),
                        _ => {}
                    }
                }
            }
        }
        .await;
        let why = match res {
            Ok(w) => w,
            Err(e) => format!("Connection lost: {e}"),
        };
        print(&format!("\n\x1b[90m[{why}. Press Enter or click Reconnect]\x1b[0m\n"));
        *s.state.lock() = SessState::Closed(why);
        repaint();
    });
    sess
}

// ---------- SFTP ----------

pub struct SftpConn {
    pub host: Host,
    pub handle: SshHandle,
    pub sftp: russh_sftp::client::SftpSession,
}

pub async fn open_sftp(host: &Host, vault: &Vault) -> Result<(SftpConn, Option<KnownHost>)> {
    let conn = connect(host, vault).await?;
    let ch = conn.handle.channel_open_session().await?;
    ch.request_subsystem(true, "sftp").await?;
    let sftp = russh_sftp::client::SftpSession::new(ch.into_stream())
        .await
        .context("The server does not offer file transfer (SFTP)")?;
    Ok((SftpConn { host: host.clone(), handle: conn.handle, sftp }, conn.new_known))
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: String,
    pub permissions: String,
}

fn fmt_time(secs: Option<u32>) -> String {
    secs.map(|t| crate::clock::minute_of(t as i64)).unwrap_or_default()
}

fn fmt_perm(p: Option<u32>) -> String {
    let Some(p) = p else { return String::new() };
    let mut s = String::new();
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        s.push(if p & (1 << (8 - i)) != 0 { c } else { '-' });
    }
    s
}

pub async fn list_dir(sftp: &russh_sftp::client::SftpSession, path: &str) -> Result<Vec<RemoteEntry>> {
    let mut v: Vec<RemoteEntry> = sftp
        .read_dir(path)
        .await
        .map_err(|e| anyhow!("Cannot open {path}: {e}"))?
        .map(|e| {
            let m = e.metadata();
            RemoteEntry {
                name: e.file_name(),
                is_dir: m.is_dir(),
                is_link: m.is_symlink(),
                size: m.size.unwrap_or(0),
                modified: fmt_time(m.mtime),
                permissions: fmt_perm(m.permissions),
            }
        })
        .filter(|e| e.name != "." && e.name != "..")
        .collect();
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent_remote(dir: &str) -> String {
    let t = dir.trim_end_matches('/');
    match t.rsplit_once('/') {
        Some(("", _)) | None => "/".into(),
        Some((p, _)) => p.into(),
    }
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub files: AtomicUsize,
    pub cancel: AtomicBool,
}

pub async fn copy_stream<R, W>(mut r: R, mut w: W, prog: &Progress) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if prog.cancel.load(Ordering::Relaxed) {
            bail!("Cancelled");
        }
        let n = r.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n]).await?;
        prog.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    w.flush().await?;
    w.shutdown().await?;
    Ok(())
}

fn upload_children(dir: &std::path::Path) -> Result<Vec<std::fs::DirEntry>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir)?.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            let p = e.path();
            if p.is_dir() || crate::model::touches_data_dir(&p) {
                continue;
            }
        }
        out.push(e);
    }
    Ok(out)
}

/// Upload a local file or whole folder.
pub async fn upload(sftp: &russh_sftp::client::SftpSession, local: &std::path::Path, remote: &str, prog: &Progress) -> Result<()> {
    let mut stack = vec![(local.to_path_buf(), remote.to_string())];
    // count size first for a meaningful progress bar
    let mut total = 0u64;
    let mut scan = vec![local.to_path_buf()];
    while let Some(p) = scan.pop() {
        if p.is_dir() {
            for e in upload_children(&p)? {
                scan.push(e.path());
            }
        } else {
            total += std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        }
    }
    prog.total.fetch_add(total, Ordering::Relaxed);
    while let Some((l, r)) = stack.pop() {
        if l.is_dir() {
            let _ = sftp.create_dir(r.clone()).await;
            for e in upload_children(&l)? {
                let name = e.file_name().to_string_lossy().to_string();
                stack.push((e.path(), join_remote(&r, &name)));
            }
        } else {
            let f = tokio::fs::File::open(&l).await?;
            let rf = sftp.create(r.clone()).await.map_err(|e| anyhow!("Cannot write {r}: {e}"))?;
            copy_stream(f, rf, prog).await?;
            prog.files.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// A file name that came from the server, checked before it is used on this computer.
/// A hostile server could otherwise send names like `..\..\Startup\x.bat` or `C:\x`
/// and make a folder download write files outside the destination folder.
pub fn safe_local_name(name: &str) -> Result<&str> {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':', '\0'])
        || (cfg!(windows) && (reserved || name.ends_with(['.', ' ']) || name.contains(['<', '>', '"', '|', '?', '*'])))
    {
        bail!("Refusing unsafe file name from server: {name:?}");
    }
    Ok(name)
}

/// Download a remote file or whole folder.
pub async fn download(sftp: &russh_sftp::client::SftpSession, remote: &str, local: &std::path::Path, prog: &Progress) -> Result<()> {
    let mut stack = vec![(remote.to_string(), local.to_path_buf())];
    while let Some((r, l)) = stack.pop() {
        let meta = sftp.metadata(r.clone()).await.map_err(|e| anyhow!("Cannot read {r}: {e}"))?;
        if meta.is_dir() {
            std::fs::create_dir_all(&l)?;
            for e in list_dir(sftp, &r).await? {
                let name = safe_local_name(&e.name)?;
                let child = join_remote(&r, &e.name);
                if e.is_link && sftp.metadata(child.clone()).await.map(|m| m.is_dir()).unwrap_or(true) {
                    continue;
                }
                stack.push((child, l.join(name)));
            }
        } else {
            prog.total.fetch_add(meta.size.unwrap_or(0), Ordering::Relaxed);
            let rf = sftp.open(r.clone()).await?;
            let f = tokio::fs::File::create(&l).await?;
            copy_stream(rf, f, prog).await?;
            prog.files.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

async fn put_file(conn: &SftpConn, path: &str, data: &[u8], fresh: bool) -> Result<()> {
    use russh_sftp::protocol::{FileAttributes, OpenFlags};
    use tokio::io::AsyncWriteExt;
    let cannot = |e: String| anyhow!("Cannot write {path}: {e}");
    let mut f = if fresh {
        let attrs = FileAttributes { permissions: Some(0o600), ..FileAttributes::empty() };
        conn.sftp.open_with_flags_and_attributes(path.to_string(), OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE, attrs).await
    } else {
        conn.sftp.create(path.to_string()).await
    }
    .map_err(|e| cannot(e.to_string()))?;
    f.write_all(data).await.map_err(|e| cannot(e.to_string()))?;
    f.shutdown().await.map_err(|e| cannot(e.to_string()))?;
    let size = conn.sftp.metadata(path.to_string()).await.ok().and_then(|m| m.size);
    if size.is_some_and(|s| s != data.len() as u64) {
        bail!("Cannot write {path}: only {} of {} bytes arrived", size.unwrap_or(0), data.len());
    }
    Ok(())
}

pub async fn write_remote(conn: &SftpConn, path: &str, data: &[u8]) -> Result<()> {
    let Ok(meta) = conn.sftp.metadata(path.to_string()).await else { return put_file(conn, path, data, false).await };
    if meta.is_dir() {
        bail!("{path} is a folder");
    }
    let real = conn.sftp.canonicalize(path.to_string()).await.unwrap_or_else(|_| path.to_string());
    let name = real.rsplit('/').next().unwrap_or("file");
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut staged = join_remote(&parent_remote(&real), &format!(".{name}.burrow-{}", &id[..8]));
    if let Err(e) = put_file(conn, &staged, data, true).await {
        let _ = conn.sftp.remove_file(staged.clone()).await;
        if e.to_string().contains("arrived") {
            return Err(e);
        }
        staged = format!("/tmp/.burrow-{id}");
        if let Err(e) = put_file(conn, &staged, data, true).await {
            let _ = conn.sftp.remove_file(staged.clone()).await;
            return Err(e);
        }
    }
    let cmd = format!("P={}; R={}; {}", shell_quote(&staged), shell_quote(&real), crate::transfer::pour_cmd());
    match exec(&conn.handle, &cmd, Duration::from_secs(120), None).await {
        Ok(r) if r.exit_code == Some(0) => Ok(()),
        Ok(r) if r.stdout.contains("BROKEN") => bail!("Cannot write {path}: {}. The old version is on the server in {staged}.old and the new one in {staged}", r.stderr.trim()),
        Ok(r) if r.stderr.contains("ermission denied") || r.stderr.contains("No space") || r.stderr.contains("ead-only") => {
            let _ = conn.sftp.remove_file(staged).await;
            bail!("Cannot write {path}: {}", r.stderr.trim())
        }
        _ if conn.handle.is_closed() => bail!("The connection was lost while saving {path}. The new content is on the server in {staged}"),
        _ => {
            put_file(conn, path, data, false).await.map_err(|e| anyhow!("{e}. The new content is on the server in {staged}"))?;
            let _ = conn.sftp.remove_file(staged).await;
            Ok(())
        }
    }
}

pub async fn remove_tree(conn: &SftpConn, path: &str) -> Result<()> {
    let clean = path.trim_end_matches('/');
    if clean.is_empty() || matches!(clean, "~" | "." | "..") || clean.ends_with("/..") || clean.ends_with("/.") {
        bail!("Refusing to delete {path}");
    }
    let meta = conn.sftp.symlink_metadata(path.to_string()).await.map_err(|e| anyhow!("Cannot delete {path}: {e}"))?;
    if !meta.is_dir() {
        return conn.sftp.remove_file(path.to_string()).await.map_err(|e| anyhow!("Cannot delete {path}: {e}"));
    }
    let r = exec(&conn.handle, &format!("rm -rf -- {}", shell_quote(path)), Duration::from_secs(600), None).await;
    match r {
        Ok(r) if r.exit_code == Some(0) => Ok(()),
        Ok(r) if r.stderr.contains("ermission denied") => bail!("Cannot delete {path}: {}", r.stderr.lines().next().unwrap_or("permission denied")),
        _ => remove_recursive(&conn.sftp, path).await,
    }
}

pub async fn remove_recursive(sftp: &russh_sftp::client::SftpSession, path: &str) -> Result<()> {
    let meta = sftp.symlink_metadata(path.to_string()).await?;
    if meta.is_dir() {
        for e in list_dir(sftp, path).await? {
            Box::pin(remove_recursive(sftp, &join_remote(path, &e.name))).await?;
        }
        sftp.remove_dir(path.to_string()).await?;
    } else {
        sftp.remove_file(path.to_string()).await?;
    }
    Ok(())
}

// ---------- Port forwarding ----------

pub struct ActiveForward {
    pub forward: PortForward,
    pub stop: Arc<tokio::sync::Notify>,
    pub status: Arc<Mutex<String>>,
    pub running: Arc<AtomicBool>,
    pub connections: Arc<AtomicUsize>,
}

pub fn start_forward(
    rt: &tokio::runtime::Handle,
    fwd: PortForward,
    vault: Vault,
    events: std::sync::mpsc::Sender<AppEvent>,
    repaint: impl Fn() + Send + Sync + 'static,
    by_agent: bool,
) -> ActiveForward {
    let stop = Arc::new(tokio::sync::Notify::new());
    let status = Arc::new(Mutex::new("Starting…".to_string()));
    let running = Arc::new(AtomicBool::new(true));
    let connections = Arc::new(AtomicUsize::new(0));
    let af = ActiveForward {
        forward: fwd.clone(),
        stop: stop.clone(),
        status: status.clone(),
        running: running.clone(),
        connections: connections.clone(),
    };
    rt.spawn(async move {
        let res = run_forward(&fwd, &vault, &events, &repaint, by_agent, &stop, &status, &connections).await;
        running.store(false, Ordering::Relaxed);
        *status.lock() = match res {
            Ok(()) => "Stopped".into(),
            Err(e) => {
                let msg = format!("Tunnel “{}” failed: {e}", fwd.name);
                let _ = events.send(AppEvent::Toast(msg, false));
                format!("Failed: {e}")
            }
        };
        repaint();
    });
    af
}

#[allow(clippy::too_many_arguments)]
async fn run_forward(
    fwd: &PortForward,
    vault: &Vault,
    events: &std::sync::mpsc::Sender<AppEvent>,
    repaint: &(impl Fn() + Send + Sync),
    by_agent: bool,
    stop: &tokio::sync::Notify,
    status: &Mutex<String>,
    connections: &Arc<AtomicUsize>,
) -> Result<()> {
    let mut host = vault.host_by_id(&fwd.host_id).cloned().ok_or_else(|| anyhow!("Pick a server for this tunnel"))?;
    if host.keepalive_secs == 0 {
        host.keepalive_secs = 30;
    }
    *status.lock() = format!("Connecting to {}...", host.display_name());
    repaint();
    let listener = match fwd.kind {
        ForwardKind::Remote => None,
        _ => Some(tokio::net::TcpListener::bind((fwd.bind_address.as_str(), fwd.bind_port)).await.map_err(|e| anyhow!("Cannot listen on {}:{}: {e}", fwd.bind_address, fwd.bind_port))?),
    };
    let conn = tokio::select! {
        _ = stop.notified() => return Ok(()),
        c = connect_for(&host, vault, fwd, connections) => c?,
    };
    let mut vault = vault.clone();
    if let Some(k) = &conn.new_known {
        vault.known_hosts.push(k.clone());
    }
    let _ = events.send(AppEvent::Connected { host: host.clone(), known: conn.new_known.clone(), kind: "Port forward", by_agent });
    let mut handle = Arc::new(conn.handle);
    let mut open = tokio::task::JoinSet::new();
    loop {
        *status.lock() = format!("Active · {}", fwd.describe());
        repaint();
        let mut beat = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = stop.notified() => return Ok(()),
                _ = beat.tick() => {
                    while open.try_join_next().is_some() {}
                    if handle.is_closed() {
                        break;
                    }
                }
                acc = accept(&listener) => {
                    let (sock, peer) = match acc {
                        Ok(a) => a,
                        Err(e) => {
                            *status.lock() = format!("Active · {} · one connection was not accepted: {e}", fwd.describe());
                            repaint();
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            continue;
                        }
                    };
                    let (handle, fwd, connections) = (handle.clone(), fwd.clone(), connections.clone());
                    open.spawn(async move {
                        let _count = Counted::new(connections);
                        let _ = pump(handle, sock, peer, &fwd).await;
                    });
                }
            }
        }
        open.abort_all();
        let mut wait = 2;
        handle = loop {
            *status.lock() = format!("Connection lost, trying again in {wait} s");
            repaint();
            tokio::select! {
                _ = stop.notified() => return Ok(()),
                _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
            }
            *status.lock() = format!("Reconnecting to {}...", host.display_name());
            repaint();
            let again = tokio::select! {
                _ = stop.notified() => return Ok(()),
                c = quietly(connect_for(&host, &vault, fwd, connections)) => c,
            };
            match again {
                Ok(c) => break Arc::new(c.handle),
                Err(e) if e.to_string().starts_with("WARNING") || e.to_string().starts_with("Login refused") => return Err(e),
                Err(_) => wait = (wait * 2).min(60),
            }
        };
    }
}

async fn accept(listener: &Option<tokio::net::TcpListener>) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
    match listener {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

async fn connect_for(host: &Host, vault: &Vault, fwd: &PortForward, connections: &Arc<AtomicUsize>) -> Result<Conn> {
    if fwd.kind != ForwardKind::Remote {
        return connect(host, vault).await;
    }
    let to = Arc::new(Reverse { host: fwd.dest_host.trim().to_string(), port: fwd.dest_port, connections: connections.clone() });
    let c = REVERSE.scope(Some(to), connect(host, vault)).await?;
    c.handle
        .tcpip_forward(fwd.bind_address.trim(), fwd.bind_port as u32)
        .await
        .map_err(|_| anyhow!("{} refused to listen on {}:{}. The port may be in use there, or AllowTcpForwarding is off in its SSH settings", host.display_name(), fwd.bind_address, fwd.bind_port))?;
    Ok(c)
}

struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(n: Arc<AtomicUsize>) -> Counted {
        n.fetch_add(1, Ordering::Relaxed);
        Counted(n)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn pump(
    handle: Arc<SshHandle>,
    mut sock: tokio::net::TcpStream,
    peer: std::net::SocketAddr,
    fwd: &PortForward,
) -> Result<()> {
    let (dest_host, dest_port) = match fwd.kind {
        ForwardKind::Local => (fwd.dest_host.clone(), fwd.dest_port),
        ForwardKind::Dynamic => socks5_handshake(&mut sock).await?,
        ForwardKind::Remote => return Ok(()),
    };
    let ch = handle
        .channel_open_direct_tcpip(dest_host, dest_port as u32, peer.ip().to_string(), peer.port() as u32)
        .await;
    if fwd.kind == ForwardKind::Dynamic {
        let code = if ch.is_ok() { 0u8 } else { 5u8 };
        sock.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    }
    let mut stream = ch?.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
    Ok(())
}

async fn socks5_handshake(s: &mut tokio::net::TcpStream) -> Result<(String, u16)> {
    let ver = s.read_u8().await?;
    if ver != 5 {
        bail!("only SOCKS5 is supported");
    }
    let n = s.read_u8().await? as usize;
    let mut m = vec![0u8; n];
    s.read_exact(&mut m).await?;
    s.write_all(&[5, 0]).await?;
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr).await?;
    if hdr[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        bail!("only CONNECT is supported");
    }
    let host = match hdr[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let l = s.read_u8().await? as usize;
            let mut d = vec![0u8; l];
            s.read_exact(&mut d).await?;
            String::from_utf8_lossy(&d).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => bail!("bad address type"),
    };
    let port = s.read_u16().await?;
    Ok((host, port))
}

pub fn login_key(h: &Host) -> String {
    use sha2::Digest;
    let parts = [&h.id, &h.address, &h.port.to_string(), &h.username, &h.password, &h.key_id, &h.jump_host, &h.use_agent.to_string()].map(|s| s.as_str()).join("\n");
    sha2::Sha256::digest(parts)[..12].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_password_never_answers_a_code_prompt() {
        for p in ["Password: ", "root@web's password:", "Current password:"] {
            assert!(super::wants_password(p), "{p}");
        }
        for p in ["Verification code: ", "One-time password (OTP): ", "Enter your token password", "Duo passcode"] {
            assert!(!super::wants_password(p), "{p}");
        }
    }

    #[test]
    fn tailscale_login_link_is_found_only_when_safe() {
        let banner = "# Tailscale SSH requires an additional check.\n# To authenticate, visit: https://login.tailscale.com/a/l47292ea2d949c\n";
        assert_eq!(super::tailscale_login_url(banner).as_deref(), Some("https://login.tailscale.com/a/l47292ea2d949c"));
        assert_eq!(super::tailscale_login_url("visit https://login.tailscale.com/a/abc123.").as_deref(), Some("https://login.tailscale.com/a/abc123"));
        assert_eq!(super::tailscale_login_url("visit https://evil.example/a/abc"), None);
        assert_eq!(super::tailscale_login_url("https://login.tailscale.com/a/x\"&calc"), None);
        assert_eq!(super::tailscale_login_url("Welcome to Ubuntu"), None);
    }

    #[test]
    fn opens_tailscale_links_only_for_tailnet_hosts() {
        for a in ["100.64.0.1", "100.101.102.103", "100.127.255.254", "fd7a:115c:a1e0::1", "[fd7a:115c:a1e0:ab12::5]", "web.tail1234.ts.net", "WEB.TAIL1234.TS.NET."] {
            assert!(super::tailscale_name(a), "{a}");
        }
        for a in ["100.63.255.255", "100.128.0.1", "10.0.0.5", "192.168.1.10", "evil.example", "ts.net.evil.example", "fd7a:115c:a1e1::1", "myts.net"] {
            assert!(!super::tailscale_name(a), "{a}");
        }
        assert!(super::tailscale_ip("::ffff:100.100.1.1".parse().unwrap()));
    }

    #[test]
    fn background_work_is_quiet() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert!(!super::quiet());
        assert!(rt.block_on(super::quietly(async { super::quiet() })));
        assert!(!super::quiet());
    }

    #[test]
    fn operands_never_look_like_options() {
        assert_eq!(super::operand("-rf"), "'./-rf'");
        assert_eq!(super::operand("a b"), "'a b'");
        assert_eq!(super::operand("it's"), r"'it'\''s'");
    }

    #[test]
    fn unsafe_server_names_are_refused() {
        for bad in ["", ".", "..", "a/b", r"..\x.bat", "C:x", "a\0b"] {
            assert!(super::safe_local_name(bad).is_err(), "{bad:?}");
        }
        assert!(super::safe_local_name("report.pdf").is_ok());
        if cfg!(windows) {
            for bad in ["CON", "nul.txt", "COM1", "x.", "a|b"] {
                assert!(super::safe_local_name(bad).is_err(), "{bad:?}");
            }
        }
    }
}
