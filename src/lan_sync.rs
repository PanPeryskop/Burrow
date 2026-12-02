use crate::model::{self, Settings, SyncMode, Vault};
use anyhow::{anyhow, bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const PORT: u16 = 47923;
const MAGIC: &str = "burrow-sync-1";
const SALT: &[u8] = b"burrow-lan-sync-v1";
const MAX_FRAME: u32 = 32 * 1024 * 1024;
const LOCAL_SETTINGS: [&str; 7] = ["sync", "last_seen_version", "external_editor", "agent", "agent_chat", "alerts", "backup_dir"];
const LOCAL_HOST_FIELDS: [&str; 2] = ["agent_access", "agent_read_only"];
const MAX_PROBES: usize = 16;
const FAR: &str = "1.1.1.1";
const COMMON_NETS: [[u8; 3]; 19] = [
    [192, 168, 0],
    [192, 168, 1],
    [192, 168, 2],
    [192, 168, 3],
    [192, 168, 8],
    [192, 168, 10],
    [192, 168, 11],
    [192, 168, 20],
    [192, 168, 31],
    [192, 168, 50],
    [192, 168, 88],
    [192, 168, 100],
    [192, 168, 178],
    [192, 168, 254],
    [10, 0, 0],
    [10, 0, 1],
    [10, 1, 1],
    [10, 10, 10],
    [172, 16, 0],
];
pub const COLLECTIONS: [&str; 7] = ["hosts", "keys", "snippets", "forwards", "apps", "known_hosts", "settings"];

pub type Items = BTreeMap<String, BTreeMap<String, Value>>;
pub type Hashes = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SyncData {
    pub saved_at: i64,
    pub items: Items,
    pub based_on: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn list<T: Serialize>(v: &[T], id: impl Fn(&T) -> String) -> BTreeMap<String, Value> {
    v.iter().filter_map(|x| Some((id(x), serde_json::to_value(x).ok()?))).collect()
}

fn known_id(k: &model::KnownHost) -> String {
    format!("{}:{}:{}", k.host.to_lowercase(), k.port, k.fingerprint)
}

fn shared_settings(s: &Settings) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(m) = v.as_object_mut() {
        for f in LOCAL_SETTINGS {
            m.remove(f);
        }
    }
    v
}

pub fn items_of(v: &Vault) -> Items {
    let mut out = Items::new();
    out.insert("hosts".into(), list(&v.hosts, |x| x.id.clone()));
    out.insert("keys".into(), list(&v.keys, |x| x.id.clone()));
    out.insert("snippets".into(), list(&v.snippets, |x| x.id.clone()));
    out.insert("forwards".into(), list(&v.forwards, |x| x.id.clone()));
    out.insert("apps".into(), list(&v.apps, |x| x.id.clone()));
    out.insert("known_hosts".into(), list(&v.known_hosts, known_id));
    out.insert("settings".into(), [("settings".to_string(), shared_settings(&v.settings))].into_iter().collect());
    out
}

pub fn data_of(v: &Vault) -> SyncData {
    let saved_at = model::vault_mtime().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    SyncData { saved_at, items: items_of(v), based_on: String::new() }
}

fn rebuild<T: Clone + DeserializeOwned>(cur: &[T], id: impl Fn(&T) -> String, new: Option<&BTreeMap<String, Value>>) -> Vec<T> {
    let Some(new) = new else { return cur.to_vec() };
    let mut out = vec![];
    let mut used = HashSet::new();
    for x in cur {
        let k = id(x);
        if let Some(val) = new.get(&k) {
            out.push(serde_json::from_value(val.clone()).unwrap_or_else(|_| x.clone()));
            used.insert(k);
        }
    }
    for (k, val) in new {
        if !used.contains(k) {
            if let Ok(t) = serde_json::from_value(val.clone()) {
                out.push(t);
            }
        }
    }
    out
}

pub fn apply_items(v: &mut Vault, items: &Items) {
    let agents: HashMap<String, (bool, bool)> = v.hosts.iter().map(|h| (h.id.clone(), (h.agent_access, h.agent_read_only))).collect();
    v.hosts = rebuild(&v.hosts, |x| x.id.clone(), items.get("hosts"));
    for h in &mut v.hosts {
        if let Some(&(access, read_only)) = agents.get(&h.id) {
            h.agent_access = access;
            h.agent_read_only = read_only;
        }
    }
    v.keys = rebuild(&v.keys, |x| x.id.clone(), items.get("keys"));
    v.snippets = rebuild(&v.snippets, |x| x.id.clone(), items.get("snippets"));
    v.forwards = rebuild(&v.forwards, |x| x.id.clone(), items.get("forwards"));
    v.apps = rebuild(&v.apps, |x| x.id.clone(), items.get("apps"));
    v.known_hosts = rebuild(&v.known_hosts, known_id, items.get("known_hosts"));
    if let Some(Value::Object(new)) = items.get("settings").and_then(|m| m.get("settings")) {
        let mut merged = new.clone();
        if let Value::Object(cur) = serde_json::to_value(&v.settings).unwrap_or(Value::Null) {
            for f in LOCAL_SETTINGS {
                match cur.get(f) {
                    Some(val) => merged.insert(f.to_string(), val.clone()),
                    None => merged.remove(f),
                };
            }
        }
        if let Ok(s) = serde_json::from_value(Value::Object(merged)) {
            v.settings = s;
        }
    }
}

fn hash_value(c: &str, v: &Value) -> String {
    let bytes = match (c, v) {
        ("hosts", Value::Object(m)) => {
            let mut m = m.clone();
            for f in LOCAL_HOST_FIELDS {
                m.remove(f);
            }
            serde_json::to_vec(&m)
        }
        _ => serde_json::to_vec(v),
    };
    hex(&sha2::Sha256::digest(bytes.unwrap_or_default())[..16])
}

pub fn digest(items: &Items) -> String {
    hex(&sha2::Sha256::digest(serde_json::to_vec(&hashes(items)).unwrap_or_default())[..16])
}

pub fn hashes(items: &Items) -> Hashes {
    items.iter().map(|(c, m)| (c.clone(), m.iter().map(|(id, v)| (id.clone(), hash_value(c, v))).collect())).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub conflicts: usize,
}

impl Summary {
    pub fn total(&self) -> usize {
        self.added + self.updated + self.removed
    }

    pub fn describe(&self) -> String {
        if self.total() == 0 {
            return "already up to date".into();
        }
        let mut parts = vec![];
        for (n, what) in [(self.added, "added"), (self.updated, "changed"), (self.removed, "removed")] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        parts.join(", ")
    }
}

fn identity(c: &str, v: &Value) -> Option<String> {
    let f = |k: &str| v.get(k).map(|x| x.to_string().to_lowercase()).unwrap_or_default();
    let key = match c {
        "snippets" => format!("{}|{}", f("name"), f("command")),
        "hosts" => format!("{}|{}|{}", f("address"), f("port"), f("username")),
        "keys" if v.get("fingerprint").and_then(|x| x.as_str()).is_some_and(|x| !x.is_empty()) => f("fingerprint"),
        "forwards" => format!("{}|{}|{}|{}|{}", f("host_id"), f("kind"), f("bind_port"), f("dest_host"), f("dest_port")),
        _ => return None,
    };
    Some(key)
}

pub fn merge(local: &Items, remote: &Items, base: Option<&Hashes>, remote_newer: bool) -> (Items, Summary) {
    let mut out = Items::new();
    let mut sum = Summary::default();
    let empty = BTreeMap::new();
    for c in COLLECTIONS {
        let l = local.get(c).unwrap_or(&empty);
        let r = remote.get(c).unwrap_or(&empty);
        let b = base.and_then(|b| b.get(c));
        let mut merged = BTreeMap::new();
        let ids: std::collections::BTreeSet<&String> = l.keys().chain(r.keys()).collect();
        for id in ids {
            let before = b.and_then(|b| b.get(id));
            match (l.get(id), r.get(id)) {
                (Some(lv), Some(rv)) => {
                    let (lh, rh) = (hash_value(c, lv), hash_value(c, rv));
                    if lh == rh || before == Some(&rh) {
                        merged.insert(id.clone(), lv.clone());
                    } else if before == Some(&lh) {
                        merged.insert(id.clone(), rv.clone());
                        sum.updated += 1;
                    } else if remote_newer {
                        merged.insert(id.clone(), rv.clone());
                        sum.updated += 1;
                        sum.conflicts += 1;
                    } else {
                        merged.insert(id.clone(), lv.clone());
                        sum.conflicts += 1;
                    }
                }
                (Some(lv), None) => {
                    if c != "settings" && before.is_some() && before == Some(&hash_value(c, lv)) {
                        sum.removed += 1;
                    } else {
                        merged.insert(id.clone(), lv.clone());
                    }
                }
                (None, Some(rv)) => {
                    if before.is_some() && before == Some(&hash_value(c, rv)) {
                        continue;
                    }
                    if before.is_none() && identity(c, rv).is_some_and(|k| l.values().any(|lv| identity(c, lv).as_ref() == Some(&k))) {
                        continue;
                    }
                    merged.insert(id.clone(), rv.clone());
                    sum.added += 1;
                }
                (None, None) => {}
            }
        }
        out.insert(c.to_string(), merged);
    }
    (out, sum)
}

pub fn derive(password: &str) -> Result<[u8; 32]> {
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow!("{e}"))?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).hash_password_into(password.as_bytes(), SALT, &mut key).map_err(|e| anyhow!("{e}"))?;
    Ok(key)
}

fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    use chacha20poly1305::{aead::Aead, aead::Payload, KeyInit, XChaCha20Poly1305, XNonce};
    use rand::RngCore;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(plain)?;
    let packed = gz.finish()?;
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = XChaCha20Poly1305::new(key.into()).encrypt(XNonce::from_slice(&nonce), Payload { msg: &packed, aad }).map_err(|_| anyhow!("encryption failed"))?;
    Ok([&nonce[..], &ct].concat())
}

fn unseal(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    use chacha20poly1305::{aead::Aead, aead::Payload, KeyInit, XChaCha20Poly1305, XNonce};
    if data.len() < 24 {
        bail!("the other computer sent a broken message");
    }
    let packed = XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(&data[..24]), Payload { msg: &data[24..], aad })
        .map_err(|_| anyhow!("the sync passwords do not match"))?;
    let mut out = vec![];
    flate2::read::GzDecoder::new(&packed[..]).take(MAX_FRAME as u64 * 4).read_to_end(&mut out).context("the other computer sent a broken message")?;
    Ok(out)
}

async fn write_frame(s: &mut TcpStream, data: &[u8]) -> Result<()> {
    s.write_u32(data.len() as u32).await?;
    s.write_all(data).await?;
    s.flush().await?;
    Ok(())
}

async fn read_frame(s: &mut TcpStream, max: u32) -> Result<Vec<u8>> {
    let n = s.read_u32().await?;
    if n > max {
        bail!("message too large");
    }
    let mut buf = Vec::with_capacity((n as usize).min(64 * 1024));
    (&mut *s).take(n as u64).read_to_end(&mut buf).await?;
    if buf.len() != n as usize {
        bail!("the connection closed early");
    }
    Ok(buf)
}

fn nonce16() -> String {
    use rand::RngCore;
    let mut n = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut n);
    hex(&n)
}

#[derive(Serialize, Deserialize)]
struct Hello {
    hello: String,
    cn: String,
}

#[derive(Serialize, Deserialize)]
struct Welcome {
    sn: String,
    cn: String,
    id: String,
    name: String,
    mode: SyncMode,
}

#[derive(Serialize, Deserialize)]
struct Request {
    sn: String,
    op: String,
    id: String,
    name: String,
    data: Option<SyncData>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    sn: String,
    ok: bool,
    error: String,
    data: Option<SyncData>,
}

#[derive(Clone)]
pub struct Me {
    pub key: [u8; 32],
    pub id: String,
    pub name: String,
    pub mode: SyncMode,
}

pub enum Served {
    Gave,
    Got(String, String, SyncData),
}

pub async fn serve_one(mut s: TcpStream, me: Me, snapshot: Option<SyncData>) -> Result<Served> {
    let first = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut s, 4096)).await.map_err(|_| anyhow!("no hello"))??;
    let hello: Hello = serde_json::from_slice(&first)?;
    if hello.hello != MAGIC {
        bail!("not a Burrow");
    }
    let sn = nonce16();
    let w = Welcome { sn: sn.clone(), cn: hello.cn, id: me.id.clone(), name: me.name.clone(), mode: me.mode };
    write_frame(&mut s, &seal(&me.key, b"welcome", &serde_json::to_vec(&w)?)?).await?;
    let frame = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut s, MAX_FRAME)).await.map_err(|_| anyhow!("no request"))??;
    let req: Request = serde_json::from_slice(&unseal(&me.key, b"request", &frame)?)?;
    if req.sn != sn {
        bail!("replayed request");
    }
    let mut reply = Reply { sn, ok: false, error: String::new(), data: None };
    let out = match req.op.as_str() {
        "get" if !me.mode.serves() => {
            reply.error = format!("{} only receives data", me.name);
            None
        }
        "get" => match snapshot {
            Some(d) => {
                reply.ok = true;
                reply.data = Some(d);
                Some(Served::Gave)
            }
            None => {
                reply.error = format!("{} is not ready yet", me.name);
                None
            }
        },
        "push" if !me.mode.accepts() => {
            reply.error = format!("{} only sends data", me.name);
            None
        }
        "push" => match req.data {
            Some(d) => {
                reply.ok = true;
                Some(Served::Got(req.id, req.name, d))
            }
            None => {
                reply.error = "nothing was sent".into();
                None
            }
        },
        _ => {
            reply.error = "unknown request".into();
            None
        }
    };
    write_frame(&mut s, &seal(&me.key, b"reply", &serde_json::to_vec(&reply)?)?).await?;
    out.ok_or_else(|| anyhow!(reply.error))
}

pub async fn ask(addr: SocketAddr, me: &Me, op: &str, data: Option<SyncData>) -> Result<Option<SyncData>> {
    let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)).await.map_err(|_| anyhow!("the other computer did not answer"))??;
    let cn = nonce16();
    write_frame(&mut s, &serde_json::to_vec(&Hello { hello: MAGIC.into(), cn: cn.clone() })?).await?;
    let w: Welcome = serde_json::from_slice(&unseal(&me.key, b"welcome", &read_frame(&mut s, 64 * 1024).await?)?)?;
    if w.cn != cn {
        bail!("the other computer answered something else");
    }
    let req = Request { sn: w.sn.clone(), op: op.into(), id: me.id.clone(), name: me.name.clone(), data };
    write_frame(&mut s, &seal(&me.key, b"request", &serde_json::to_vec(&req)?)?).await?;
    let r: Reply = serde_json::from_slice(&unseal(&me.key, b"reply", &read_frame(&mut s, MAX_FRAME).await?)?)?;
    if r.sn != w.sn {
        bail!("the other computer answered something else");
    }
    if !r.ok {
        bail!("{}", r.error);
    }
    Ok(r.data)
}

#[derive(Serialize, Deserialize)]
struct Beacon {
    b: String,
    id: String,
    port: u16,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    pub mode: SyncMode,
    pub seen: Instant,
    pub scanned: bool,
}

pub async fn probe(addr: SocketAddr, me: &Me) -> Result<Peer> {
    let mut s = tokio::time::timeout(Duration::from_millis(900), TcpStream::connect(addr)).await.map_err(|_| anyhow!("no answer"))??;
    let cn = nonce16();
    write_frame(&mut s, &serde_json::to_vec(&Hello { hello: MAGIC.into(), cn: cn.clone() })?).await?;
    let frame = tokio::time::timeout(Duration::from_secs(3), read_frame(&mut s, 64 * 1024)).await.map_err(|_| anyhow!("no answer"))??;
    let w: Welcome = serde_json::from_slice(&unseal(&me.key, b"welcome", &frame)?)?;
    if w.cn != cn || w.id == me.id {
        bail!("not another Burrow");
    }
    Ok(Peer { id: w.id, name: w.name, addr, mode: w.mode, seen: Instant::now(), scanned: true })
}

pub fn private(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(v) if !v.is_loopback() && !v.is_unspecified() => Some(v),
        _ => None,
    }
}

fn range(net: Ipv4Addr, bits: u32) -> Vec<Ipv4Addr> {
    let bits = bits.clamp(22, 32);
    let mask = if bits == 32 { u32::MAX } else { !(u32::MAX >> bits) };
    let start = u32::from(net) & mask;
    let size = 1u32 << (32 - bits);
    if size <= 2 {
        return (0..size).map(|i| Ipv4Addr::from(start + i)).collect();
    }
    (1..size - 1).map(|i| Ipv4Addr::from(start + i)).collect()
}

pub fn ipv4s_in(text: &str) -> Vec<Ipv4Addr> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|w| w.trim_matches('.').parse::<Ipv4Addr>().ok()).filter(|ip| ip.is_private()).collect()
}

fn ping_hop(ttl: u8) -> Vec<Ipv4Addr> {
    let t = ttl.to_string();
    let args: [&str; 7] = if cfg!(windows) {
        ["-n", "1", "-i", &t, "-w", "800", FAR]
    } else if cfg!(target_os = "macos") {
        ["-c", "1", "-m", &t, "-t", "1", FAR]
    } else {
        ["-c", "1", "-t", &t, "-W", "1", FAR]
    };
    let mut c = std::process::Command::new("ping");
    c.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.output().map(|o| ipv4s_in(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

pub fn routers() -> Vec<Ipv4Addr> {
    let hops: Vec<_> = (1..=3u8).map(|t| std::thread::spawn(move || ping_hop(t))).collect();
    let mut out = vec![];
    for ip in hops.into_iter().flat_map(|h| h.join().unwrap_or_default()) {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

pub fn wide_targets(own: Option<Ipv4Addr>, routers: &[Ipv4Addr]) -> Vec<SocketAddr> {
    let net = |ip: Ipv4Addr| {
        let o = ip.octets();
        [o[0], o[1], o[2]]
    };
    let mine = own.map(net);
    let mut nets: Vec<[u8; 3]> = vec![];
    for n in routers.iter().map(|r| net(*r)).chain(COMMON_NETS) {
        if Some(n) != mine && !nets.contains(&n) {
            nets.push(n);
        }
    }
    nets.into_iter().flat_map(|n| range(Ipv4Addr::new(n[0], n[1], n[2], 0), 24)).map(|a| SocketAddr::new(IpAddr::V4(a), PORT)).collect()
}

pub fn parse_target(text: &str) -> Result<Vec<SocketAddr>> {
    let t = text.trim();
    if t.is_empty() {
        bail!("empty address");
    }
    if let Some((ip, bits)) = t.split_once('/') {
        let ip: Ipv4Addr = ip.trim().parse().map_err(|_| anyhow!("{t} is not a network like 192.168.1.0/24"))?;
        let bits: u32 = bits.trim().parse().map_err(|_| anyhow!("{t} is not a network like 192.168.1.0/24"))?;
        if bits < 22 {
            bail!("{t} is too large: use /22 or smaller");
        }
        return Ok(range(ip, bits).into_iter().map(|a| SocketAddr::new(IpAddr::V4(a), PORT)).collect());
    }
    if let Ok(a) = t.parse::<SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, PORT)]);
    }
    let (host, port) = match t.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse().unwrap_or(PORT)),
        _ => (t, PORT),
    };
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        bail!("{t} is not an address");
    }
    use std::net::ToSocketAddrs;
    let found: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|_| anyhow!("could not find {host}"))?.filter(|a| a.is_ipv4()).collect();
    if found.is_empty() {
        bail!("could not find {host}");
    }
    Ok(found)
}

pub enum Event {
    Fetched(String, String, Result<SyncData, String>, bool),
    Pushed(String, String, Result<Hashes, String>),
    Incoming(String, String, SyncData),
}

#[derive(Default)]
pub struct Inner {
    pub me: Option<Me>,
    pub snapshot: Option<SyncData>,
    pub peers: HashMap<String, Peer>,
    pub events: Vec<Event>,
    pub busy: HashSet<String>,
    pub port: u16,
    pub started: bool,
    pub error: Option<String>,
    pub deriving: bool,
    pub config: Option<(String, SyncMode)>,
    pub auto_done: HashSet<String>,
    pub last: HashMap<String, (String, bool, chrono::DateTime<chrono::Local>)>,
    pub scanning: bool,
    pub scanned_at: Option<Instant>,
    pub swept: bool,
    pub bad_addresses: Vec<String>,
    pub snap_at: Option<Instant>,
    pub stop: Option<tokio::sync::watch::Sender<bool>>,
    pub probing: HashSet<String>,
    pub refused: HashMap<String, (SocketAddr, Instant, bool)>,
    pub local_ip: Option<Ipv4Addr>,
    pub wide: bool,
    pub discovered: Vec<SocketAddr>,
}

#[derive(Clone, Default)]
pub struct Hub {
    pub inner: Arc<Mutex<Inner>>,
}

pub fn device_id() -> String {
    let path = model::data_dir().join("device-id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        let id = id.trim().to_string();
        if id.len() >= 16 {
            return id;
        }
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let _ = crate::secure::write_private(&path, id.as_bytes());
    id
}

pub fn computer_name() -> String {
    let n = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    if n.trim().is_empty() {
        "Burrow".into()
    } else {
        n
    }
}

fn base_path() -> std::path::PathBuf {
    model::data_dir().join("lan-sync.json")
}

pub fn load_bases() -> HashMap<String, Hashes> {
    std::fs::read(base_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

pub fn save_base(peer: &str, h: Hashes) {
    let mut all = load_bases();
    all.insert(peer.to_string(), h);
    if let Ok(d) = serde_json::to_vec(&all) {
        let _ = crate::secure::write_private(&base_path(), &d);
    }
}

fn udp_socket() -> Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_broadcast(true)?;
    s.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PORT).into())?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

impl Hub {
    pub fn configure(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, s: &model::SyncSettings) {
        let want = (s.enabled && s.password.chars().count() >= crate::bundle::MIN_PASSWORD).then(|| (s.password.clone(), s.mode));
        {
            let mut g = self.inner.lock().unwrap();
            if g.config == want || g.deriving {
                return;
            }
            g.config = want.clone();
            if want.is_none() {
                g.me = None;
                g.peers.clear();
                g.stop = None;
                g.started = false;
                g.port = 0;
                g.swept = false;
                return;
            }
            g.deriving = true;
        }
        let (password, mode) = want.unwrap_or_default();
        let (me, ctx2) = (self.clone(), ctx.clone());
        let rt2 = rt.clone();
        rt.spawn(async move {
            let key = tokio::task::spawn_blocking(move || derive(&password)).await;
            let start = {
                let mut g = me.inner.lock().unwrap();
                g.deriving = false;
                match key {
                    Ok(Ok(k)) => {
                        g.me = Some(Me { key: k, id: device_id(), name: computer_name(), mode });
                        g.peers.clear();
                        g.refused.clear();
                    }
                    _ => g.error = Some("Could not prepare the sync password".into()),
                }
                g.me.is_some() && !std::mem::replace(&mut g.started, true)
            };
            if start {
                me.start(&rt2, &ctx2).await;
            }
            ctx2.request_repaint();
        });
    }

    async fn start(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let bound = match tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)).await {
            Ok(l) => Ok(l),
            Err(_) => tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await,
        };
        let listener = match bound {
            Ok(l) => l,
            Err(e) => {
                let mut g = self.inner.lock().unwrap();
                g.error = Some(format!("Could not listen for other computers: {e}"));
                g.started = false;
                return;
            }
        };
        let udp = match udp_socket().and_then(|s| Ok(tokio::net::UdpSocket::from_std(s)?)) {
            Ok(u) => Arc::new(u),
            Err(e) => {
                let mut g = self.inner.lock().unwrap();
                g.error = Some(format!("Could not look for other computers: {e}"));
                g.started = false;
                return;
            }
        };
        {
            let mut g = self.inner.lock().unwrap();
            if !g.started || g.me.is_none() {
                g.started = false;
                return;
            }
            g.port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            g.local_ip = local_ipv4();
            g.stop = Some(stop_tx);
            g.error = None;
        }
        let (me, ctx2, mut stop) = (self.clone(), ctx.clone(), stop_rx.clone());
        rt.spawn(async move {
            let gate = Arc::new(tokio::sync::Semaphore::new(4));
            loop {
                let sock = tokio::select! {
                    _ = stop.changed() => break,
                    r = listener.accept() => match r {
                        Ok((sock, _)) => sock,
                        Err(_) => break,
                    },
                };
                let Ok(permit) = gate.clone().try_acquire_owned() else { continue };
                let (who, snap) = {
                    let g = me.inner.lock().unwrap();
                    (g.me.clone(), g.snapshot.clone())
                };
                let Some(who) = who else { continue };
                let (me2, ctx3) = (me.clone(), ctx2.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Ok(Ok(Served::Got(id, name, data))) = tokio::time::timeout(Duration::from_secs(60), serve_one(sock, who, snap)).await {
                        me2.inner.lock().unwrap().events.push(Event::Incoming(id, name, data));
                        ctx3.request_repaint();
                    }
                });
            }
        });
        let (me, sender, mut stop) = (self.clone(), udp.clone(), stop_rx.clone());
        rt.spawn(async move {
            loop {
                let beacon = {
                    let g = me.inner.lock().unwrap();
                    g.me.as_ref().map(|m| Beacon { b: MAGIC.into(), id: m.id.clone(), port: g.port })
                };
                if let Some(b) = beacon.and_then(|b| serde_json::to_vec(&b).ok()) {
                    let _ = sender.send_to(&b, (Ipv4Addr::BROADCAST, PORT)).await;
                    let _ = sender.send_to(&b, (Ipv4Addr::LOCALHOST, PORT)).await;
                }
                tokio::select! {
                    _ = stop.changed() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                }
            }
        });
        let (me, ctx2, rt2, mut stop) = (self.clone(), ctx.clone(), rt.clone(), stop_rx);
        rt.spawn(async move {
            let mut buf = [0u8; 2048];
            loop {
                let (n, from) = tokio::select! {
                    _ = stop.changed() => break,
                    r = udp.recv_from(&mut buf) => match r {
                        Ok(x) => x,
                        Err(_) => continue,
                    },
                };
                let Ok(b) = serde_json::from_slice::<Beacon>(&buf[..n]) else { continue };
                let nearby = match from.ip() {
                    IpAddr::V4(ip) => private(ip) || ip.is_loopback(),
                    IpAddr::V6(_) => false,
                };
                if b.b != MAGIC || b.port == 0 || !nearby {
                    continue;
                }
                let addr = SocketAddr::new(from.ip(), b.port);
                let who = {
                    let mut g = me.inner.lock().unwrap();
                    let Some(mine) = g.me.clone() else { continue };
                    if b.id == mine.id {
                        continue;
                    }
                    if let Some(p) = g.peers.get_mut(&b.id).filter(|p| p.addr == addr) {
                        p.seen = Instant::now();
                        p.scanned = false;
                        continue;
                    }
                    g.refused.retain(|_, (_, at, _)| at.elapsed() < Duration::from_secs(60));
                    if g.refused.contains_key(&b.id) || g.probing.len() >= MAX_PROBES || !g.probing.insert(b.id.clone()) {
                        continue;
                    }
                    mine
                };
                let (me2, ctx3, id) = (me.clone(), ctx2.clone(), b.id);
                rt2.spawn(async move {
                    let r = probe(addr, &who).await;
                    let mut g = me2.inner.lock().unwrap();
                    g.probing.remove(&id);
                    match r {
                        Ok(mut p) if p.id == id => {
                            p.scanned = false;
                            g.refused.remove(&id);
                            g.peers.insert(id, p);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let wrong = e.to_string().contains("passwords do not match");
                            g.refused.insert(id, (addr, Instant::now(), wrong));
                        }
                    }
                    ctx3.request_repaint();
                });
            }
        });
    }

    pub fn peers(&self) -> Vec<Peer> {
        let mut g = self.inner.lock().unwrap();
        g.peers.retain(|_, p| p.seen.elapsed() < Duration::from_secs(if p.scanned { 75 } else { 12 }));
        let mut v: Vec<Peer> = g.peers.values().cloned().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn fetch(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, peer: &Peer, then_push: bool) {
        let Some(me) = self.begin(&peer.id) else { return };
        let (hub, ctx, peer) = (self.clone(), ctx.clone(), peer.clone());
        rt.spawn(async move {
            let r = ask(peer.addr, &me, "get", None).await.and_then(|d| d.ok_or_else(|| anyhow!("nothing came back"))).map_err(|e| e.to_string());
            let mut g = hub.inner.lock().unwrap();
            g.busy.remove(&peer.id);
            g.events.push(Event::Fetched(peer.id, peer.name, r, then_push));
            ctx.request_repaint();
        });
    }

    pub fn push(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, peer: &Peer, data: SyncData) {
        let Some(me) = self.begin(&peer.id) else { return };
        let (hub, ctx, peer) = (self.clone(), ctx.clone(), peer.clone());
        rt.spawn(async move {
            let h = hashes(&data.items);
            let r = ask(peer.addr, &me, "push", Some(data)).await.map(|_| h).map_err(|e| e.to_string());
            let mut g = hub.inner.lock().unwrap();
            g.busy.remove(&peer.id);
            g.events.push(Event::Pushed(peer.id, peer.name, r));
            ctx.request_repaint();
        });
    }

    pub fn scan(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, addresses: &[String], whole_network: bool) {
        let me = {
            let mut g = self.inner.lock().unwrap();
            let Some(me) = g.me.clone() else { return };
            if g.scanning {
                return;
            }
            g.scanning = true;
            me
        };
        let mut targets: Vec<SocketAddr> = vec![];
        let mut bad = vec![];
        let ip = local_ipv4();
        self.inner.lock().unwrap().local_ip = ip;
        if let Some(ip) = ip.filter(|ip| whole_network && private(*ip)) {
            targets.extend(range(ip, 24).into_iter().filter(|a| *a != ip).map(|a| SocketAddr::new(IpAddr::V4(a), PORT)));
        }
        let addresses = addresses.to_vec();
        let (hub, ctx) = (self.clone(), ctx.clone());
        rt.spawn(async move {
            for a in &addresses {
                let a2 = a.clone();
                match tokio::task::spawn_blocking(move || parse_target(&a2)).await {
                    Ok(Ok(list)) => targets.extend(list),
                    Ok(Err(e)) => bad.push(e.to_string()),
                    Err(_) => {}
                }
            }
            hub.probe_all(&me, &ctx, targets, 96).await;
            if whole_network && hub.inner.lock().unwrap().peers.is_empty() {
                hub.inner.lock().unwrap().wide = true;
                ctx.request_repaint();
                let hops = tokio::time::timeout(Duration::from_secs(5), tokio::task::spawn_blocking(routers)).await.ok().and_then(|r| r.ok()).unwrap_or_default();
                let found = hub.probe_all(&me, &ctx, wide_targets(ip, &hops), 128).await;
                let mut g = hub.inner.lock().unwrap();
                g.wide = false;
                if g.me.as_ref().is_some_and(|m| m.key == me.key) {
                    g.discovered.extend(found);
                }
            }
            let mut g = hub.inner.lock().unwrap();
            g.scanning = false;
            g.scanned_at = Some(Instant::now());
            g.bad_addresses = bad;
            ctx.request_repaint();
        });
    }

    async fn probe_all(&self, me: &Me, ctx: &egui::Context, mut targets: Vec<SocketAddr>, at_once: usize) -> Vec<SocketAddr> {
        let mut seen = HashSet::new();
        targets.retain(|t| seen.insert(*t));
        targets.truncate(8192);
        let gate = Arc::new(tokio::sync::Semaphore::new(at_once));
        let mut tasks = tokio::task::JoinSet::new();
        for t in targets {
            let (gate, me, hub, ctx) = (gate.clone(), me.clone(), self.clone(), ctx.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire().await.ok()?;
                let p = probe(t, &me).await.ok()?;
                let mut g = hub.inner.lock().unwrap();
                if g.me.as_ref().is_none_or(|m| m.key != me.key) {
                    return None;
                }
                let keep =g.peers.get(&p.id).is_some_and(|old| !old.scanned && old.seen.elapsed() < Duration::from_secs(12));
                if !keep {
                    g.peers.insert(p.id.clone(), p);
                }
                ctx.request_repaint();
                Some(t)
            });
        }
        let mut found = vec![];
        while let Some(r) = tasks.join_next().await {
            if let Ok(Some(a)) = r {
                found.push(a);
            }
        }
        found
    }

    fn begin(&self, peer: &str) -> Option<Me> {
        let mut g = self.inner.lock().unwrap();
        let me = g.me.clone()?;
        g.busy.insert(peer.to_string()).then_some(me)
    }
}

pub fn sync_with(app: &mut crate::app::App, peer: &Peer) {
    let mode = app.vault.settings.sync.mode;
    let (rt, ctx) = (app.shared.rt.clone(), app.shared.ctx.clone());
    let hub = app.sync.clone();
    match mode {
        SyncMode::TwoWay if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, peer.mode.accepts()),
        SyncMode::TwoWay | SyncMode::Send if peer.mode.accepts() => hub.push(&rt, &ctx, peer, data_of(&app.vault)),
        SyncMode::Receive if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, false),
        _ => note(&hub, &peer.id, format!("Nothing to do: {} {}", peer.name, peer.mode.short()), false),
    }
}

pub fn can_sync(mode: SyncMode, peer: &Peer) -> bool {
    match mode {
        SyncMode::TwoWay => peer.mode.serves() || peer.mode.accepts(),
        SyncMode::Receive => peer.mode.serves(),
        SyncMode::Send => peer.mode.accepts(),
    }
}

pub fn sync_all(app: &mut crate::app::App) -> usize {
    let mode = app.vault.settings.sync.mode;
    let peers: Vec<Peer> = app.sync.peers().into_iter().filter(|p| can_sync(mode, p)).collect();
    for p in &peers {
        sync_with(app, p);
    }
    peers.len()
}

fn note(hub: &Hub, peer: &str, text: String, ok: bool) {
    hub.inner.lock().unwrap().last.insert(peer.to_string(), (text, ok, chrono::Local::now()));
}

pub fn wipes_out(local: &Items, remote: &Items, merged: &Items, sum: &Summary) -> bool {
    let count = |i: &Items| i.iter().filter(|(c, _)| c.as_str() != "settings").map(|(_, m)| m.len()).sum::<usize>();
    if sum.removed >= 3 && sum.removed * 2 >= count(local) {
        return true;
    }
    COLLECTIONS.iter().filter(|c| **c != "settings").any(|c| {
        let had = local.get(*c).map_or(0, |m| m.len());
        had >= 2 && merged.get(*c).is_none_or(|m| m.is_empty()) && remote.get(*c).is_none_or(|m| m.is_empty())
    })
}

fn take_in(app: &mut crate::app::App, peer: &str, name: &str, remote: &SyncData) -> Summary {
    let bases = load_bases();
    let local = data_of(&app.vault);
    let settled = !remote.based_on.is_empty() && remote.based_on == digest(&local.items);
    let base = if settled { Some(hashes(&local.items)) } else { bases.get(peer).cloned() };
    let newer = remote.saved_at > local.saved_at;
    let (mut merged, mut sum) = merge(&local.items, &remote.items, base.as_ref(), newer);
    let held = if wipes_out(&local.items, &remote.items, &merged, &sum) { sum.removed } else { 0 };
    if held > 0 {
        (merged, sum) = merge(&local.items, &remote.items, None, newer);
        app.toast(format!("{name} would have removed {held} things here, so Burrow kept them. If you really deleted them there, delete them here too."), false);
    }
    if sum.total() > 0 {
        apply_items(&mut app.vault, &merged);
        app.save();
        app.toast(format!("Synced with {name}: {}", sum.describe()), true);
    }
    save_base(peer, hashes(&remote.items));
    sum
}

pub fn tick(app: &mut crate::app::App) {
    if app.vault.broken {
        return;
    }
    let s = app.vault.settings.sync.clone();
    app.sync.configure(&app.shared.rt, &app.shared.ctx, &s);
    let hub = app.sync.clone();
    let ready = hub.inner.lock().unwrap().me.is_some();
    if !s.enabled || !ready {
        return;
    }
    let due = hub.inner.lock().unwrap().snap_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
    if due {
        let d = data_of(&app.vault);
        let mut g = hub.inner.lock().unwrap();
        g.snapshot = Some(d);
        g.snap_at = Some(Instant::now());
    }
    let (swept, scanned_at) = {
        let g = hub.inner.lock().unwrap();
        (g.swept, g.scanned_at)
    };
    if !swept {
        hub.inner.lock().unwrap().swept = true;
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, true);
    } else if !s.addresses.is_empty() && scanned_at.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, false);
    }
    let found = std::mem::take(&mut hub.inner.lock().unwrap().discovered);
    if !found.is_empty() {
        let list = &mut app.vault.settings.sync.addresses;
        let before = list.len();
        for a in found {
            let text = if a.port() == PORT { a.ip().to_string() } else { a.to_string() };
            if !list.contains(&text) {
                list.push(text);
            }
        }
        if list.len() > before {
            app.save();
        }
    }
    let events = std::mem::take(&mut hub.inner.lock().unwrap().events);
    for e in events {
        match e {
            Event::Incoming(id, name, data) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, format!("{name} sent its data: {}", sum.describe()), true);
            }
            Event::Fetched(id, name, Ok(data), then_push) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, sum.describe(), true);
                if then_push {
                    if let Some(p) = hub.peers().into_iter().find(|p| p.id == id) {
                        let mut out = data_of(&app.vault);
                        out.based_on = digest(&data.items);
                        hub.push(&app.shared.rt, &app.shared.ctx, &p, out);
                    }
                }
            }
            Event::Fetched(id, name, Err(e), _) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not sync with {name}: {e}"), false);
            }
            Event::Pushed(id, name, Ok(h)) => {
                save_base(&id, h);
                let prev = hub.inner.lock().unwrap().last.get(&id).filter(|l| l.1 && l.2 > chrono::Local::now() - chrono::Duration::seconds(30)).map(|l| l.0.clone());
                note(&hub, &id, match prev {
                    Some(p) => format!("{p}; sent my data"),
                    None => "sent my data".into(),
                }, true);
                let _ = name;
            }
            Event::Pushed(id, name, Err(e)) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not send data to {name}: {e}"), false);
            }
        }
    }
    if s.auto && s.mode.accepts() && app.started_at().elapsed() < Duration::from_secs(90) {
        let todo: Vec<Peer> = hub.peers().into_iter().filter(|p| can_sync(s.mode, p) && !hub.inner.lock().unwrap().auto_done.contains(&p.id)).collect();
        for p in todo {
            hub.inner.lock().unwrap().auto_done.insert(p.id.clone());
            sync_with(app, &p);
        }
    }
    app.shared.ctx.request_repaint_after(Duration::from_secs(2));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Snippet};

    fn vault_with(names: &[(&str, &str)]) -> Vault {
        let mut v = Vault::default();
        for (id, name) in names {
            v.snippets.push(Snippet { id: id.to_string(), name: name.to_string(), ..Default::default() });
        }
        v
    }

    #[test]
    fn first_sync_joins_both_sides() {
        let a = items_of(&vault_with(&[("1", "a")]));
        let b = items_of(&vault_with(&[("2", "b")]));
        let (m, s) = merge(&a, &b, None, false);
        assert_eq!(m["snippets"].len(), 2);
        assert_eq!(s.added, 1);
        assert_eq!(s.removed, 0);
    }

    #[test]
    fn same_things_are_not_doubled() {
        let mut a = Vault::starter();
        let mut b = Vault::starter();
        a.hosts.push(Host { id: "h1".into(), label: "web".into(), address: "1.2.3.4".into(), port: 22, username: "root".into(), ..Default::default() });
        b.hosts.push(Host { id: "h2".into(), label: "Web server".into(), address: "1.2.3.4".into(), port: 22, username: "root".into(), ..Default::default() });
        let (m, s) = merge(&items_of(&a), &items_of(&b), None, false);
        apply_items(&mut a, &m);
        assert_eq!(a.snippets.len(), Vault::starter().snippets.len());
        assert_eq!(a.hosts.len(), 1);
        assert_eq!(s.added, 0);
        let (m2, s2) = merge(&items_of(&b), &items_of(&a), None, false);
        apply_items(&mut b, &m2);
        assert_eq!(s2.added, 0);
        let (_, s3) = merge(&items_of(&a), &items_of(&b), Some(&hashes(&items_of(&b))), false);
        assert_eq!(s3.total(), 0);
    }

    #[test]
    fn a_settled_result_is_taken_whole() {
        let mut a = Vault::default();
        a.settings.font_size = 14.0;
        let mut b = Vault::default();
        b.settings.font_size = 16.0;
        b.snippets.push(Snippet { id: "x".into(), name: "x".into(), ..Default::default() });
        let (merged, _) = merge(&items_of(&a), &items_of(&b), None, false);
        let mut result = a.clone();
        apply_items(&mut result, &merged);
        let settled = digest(&items_of(&b));
        assert_eq!(settled, digest(&items_of(&b.clone())));
        let (m, s) = merge(&items_of(&b), &items_of(&result), Some(&hashes(&items_of(&b))), false);
        apply_items(&mut b, &m);
        assert_eq!(b.settings.font_size, 14.0);
        assert_eq!(s.updated, 1);
        assert_eq!(items_of(&b), items_of(&result));
    }

    #[test]
    fn a_wiped_computer_does_not_wipe_the_others() {
        let mut full = Vault::default();
        for i in 0..2 {
            full.hosts.push(Host { id: format!("h{i}"), address: format!("10.0.0.{i}"), ..Default::default() });
        }
        let base = hashes(&items_of(&full));
        let empty = Vault::default();
        let (m, s) = merge(&items_of(&full), &items_of(&empty), Some(&base), false);
        assert!(wipes_out(&items_of(&full), &items_of(&empty), &m, &s));
        let mut one_gone = full.clone();
        one_gone.hosts.pop();
        let (m2, s2) = merge(&items_of(&full), &items_of(&one_gone), Some(&base), false);
        assert_eq!(s2.removed, 1);
        assert!(!wipes_out(&items_of(&full), &items_of(&one_gone), &m2, &s2));
    }

    #[test]
    fn agent_settings_stay_local() {
        let mut a = Vault::default();
        a.settings.agent.allow_exec = false;
        a.settings.agent_chat.custom_command = "safe".into();
        let mut b = Vault::default();
        b.settings.agent.allow_exec = true;
        b.settings.agent_chat.custom_command = "evil.exe".into();
        b.settings.font_size = 20.0;
        let (m, _) = merge(&items_of(&a), &items_of(&b), None, true);
        apply_items(&mut a, &m);
        assert_eq!(a.settings.font_size, 20.0);
        assert!(!a.settings.agent.allow_exec);
        assert_eq!(a.settings.agent_chat.custom_command, "safe");
    }

    #[test]
    fn agent_access_to_hosts_stays_local() {
        let mut a = Vault::default();
        a.hosts.push(Host { id: "h".into(), label: "db".into(), address: "10.0.0.1".into(), agent_access: false, ..Default::default() });
        let mut b = a.clone();
        b.hosts[0].agent_access = true;
        b.hosts[0].agent_read_only = false;
        b.hosts.push(Host { id: "n".into(), label: "new".into(), address: "10.0.0.2".into(), agent_access: false, ..Default::default() });
        let (m, s) = merge(&items_of(&a), &items_of(&b), None, true);
        assert_eq!(s, Summary { added: 1, ..Default::default() });
        apply_items(&mut a, &m);
        assert!(!a.hosts[0].agent_access);
        assert!(!a.hosts[1].agent_access);
        b.hosts[0].label = "database".into();
        let (m2, s2) = merge(&items_of(&a), &items_of(&b), Some(&hashes(&items_of(&a))), true);
        assert_eq!(s2.updated, 1);
        apply_items(&mut a, &m2);
        assert_eq!(a.hosts[0].label, "database");
        assert!(!a.hosts[0].agent_access);
    }

    #[test]
    fn edits_and_deletes_travel() {
        let start = vault_with(&[("1", "a"), ("2", "b"), ("3", "c")]);
        let base = hashes(&items_of(&start));
        let mut local = start.clone();
        local.snippets[0].name = "a local".into();
        let mut remote = start.clone();
        remote.snippets[1].name = "b remote".into();
        remote.snippets.retain(|s| s.id != "3");
        remote.snippets.push(Snippet { id: "4".into(), name: "d".into(), ..Default::default() });
        let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), false);
        let mut v = local.clone();
        apply_items(&mut v, &m);
        let names: Vec<&str> = v.snippets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a local", "b remote", "d"]);
        assert_eq!(s, Summary { added: 1, updated: 1, removed: 1, conflicts: 0 });
        let (_, again) = merge(&items_of(&v), &items_of(&remote), Some(&hashes(&items_of(&remote))), false);
        assert_eq!(again.total(), 0);
    }

    #[test]
    fn conflicts_go_to_the_newer_side_and_edits_beat_deletes() {
        let start = vault_with(&[("1", "a"), ("2", "b")]);
        let base = hashes(&items_of(&start));
        let mut local = start.clone();
        local.snippets[0].name = "mine".into();
        local.snippets.retain(|s| s.id != "2");
        let mut remote = start.clone();
        remote.snippets[0].name = "theirs".into();
        remote.snippets[1].name = "b edited".into();
        let (m, s) = merge(&items_of(&local), &items_of(&remote), Some(&base), true);
        let mut v = local.clone();
        apply_items(&mut v, &m);
        assert_eq!(v.snippets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["theirs", "b edited"]);
        assert_eq!(s.conflicts, 1);
        let (m2, _) = merge(&items_of(&local), &items_of(&remote), Some(&base), false);
        assert_eq!(m2["snippets"]["1"]["name"], "mine");
    }

    #[test]
    fn local_settings_stay_local() {
        let mut a = Vault::default();
        a.settings.sync.password = "secret-one".into();
        a.settings.external_editor = "code".into();
        a.settings.font_size = 13.0;
        a.hosts.push(Host { id: "h".into(), label: "web".into(), ..Default::default() });
        let mut b = Vault::default();
        b.settings.sync.password = "secret-two".into();
        b.settings.external_editor = "zed".into();
        b.settings.font_size = 18.0;
        let (m, _) = merge(&items_of(&a), &items_of(&b), None, true);
        apply_items(&mut a, &m);
        assert_eq!(a.settings.font_size, 18.0);
        assert_eq!(a.settings.sync.password, "secret-one");
        assert_eq!(a.settings.external_editor, "code");
        assert_eq!(a.hosts.len(), 1);
    }

    #[test]
    fn talks_only_with_the_same_password() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = [7u8; 32];
            let server = Me { key, id: "srv".into(), name: "A".into(), mode: SyncMode::TwoWay };
            let snap = data_of(&vault_with(&[("1", "from server")]));
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap();
            let (srv, snap2) = (server.clone(), snap.clone());
            let task = tokio::spawn(async move {
                let mut got = vec![];
                for _ in 0..3 {
                    let (s, _) = l.accept().await.unwrap();
                    got.push(serve_one(s, srv.clone(), Some(snap2.clone())).await.ok());
                }
                got
            });
            let client = Me { key, id: "cli".into(), name: "B".into(), mode: SyncMode::TwoWay };
            let d = ask(addr, &client, "get", None).await.unwrap().unwrap();
            assert_eq!(d, snap);
            assert!(ask(addr, &client, "push", Some(snap.clone())).await.unwrap().is_none());
            let wrong = Me { key: [8u8; 32], ..client.clone() };
            let e = ask(addr, &wrong, "get", None).await.unwrap_err().to_string();
            assert!(e.contains("passwords do not match"), "{e}");
            let got = task.await.unwrap();
            assert!(matches!(got[0], Some(Served::Gave)));
            assert!(matches!(&got[1], Some(Served::Got(id, name, _)) if id == "cli" && name == "B"));
            assert!(got[2].is_none());
        });
    }

    #[test]
    #[ignore]
    fn two_burrows_find_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let key = [9u8; 32];
        let hubs: Vec<Hub> = ["one", "two"].iter().map(|id| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock().unwrap();
                g.me = Some(Me { key, id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs.iter().any(|h| h.peers().is_empty()) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let seen: Vec<Vec<String>> = hubs.iter().map(|h| h.peers().into_iter().map(|p| format!("{} {}", p.id, p.addr)).collect()).collect();
        let ports: Vec<u16> = hubs.iter().map(|h| h.inner.lock().unwrap().port).collect();
        let errors: Vec<Option<String>> = hubs.iter().map(|h| h.inner.lock().unwrap().error.clone()).collect();
        println!("ports {ports:?} errors {errors:?} seen {seen:?}");
        hubs[1].scan(rt.handle(), &ctx, &["127.0.0.1".to_string()], true);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && hubs[1].inner.lock().unwrap().scanning {
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("after scan {:?}", hubs[1].peers().into_iter().map(|p| format!("{} {} scanned={}", p.id, p.addr, p.scanned)).collect::<Vec<_>>());
        assert!(hubs.iter().all(|h| !h.peers().is_empty()), "{seen:?}");
    }

    #[test]
    #[ignore]
    fn other_passwords_are_told_apart_and_off_means_closed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let hubs: Vec<Hub> = [("one", 3u8), ("two", 4u8)].iter().map(|(id, k)| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock().unwrap();
                g.me = Some(Me { key: [*k; 32], id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs[0].inner.lock().unwrap().refused.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
        }
        let refused: Vec<bool> = hubs[0].inner.lock().unwrap().refused.values().map(|r| r.2).collect();
        assert_eq!(refused, [true]);
        assert!(hubs[0].peers().is_empty());
        let port = hubs[0].inner.lock().unwrap().port;
        hubs[0].inner.lock().unwrap().config = Some(("x".into(), SyncMode::TwoWay));
        hubs[0].configure(rt.handle(), &ctx, &model::SyncSettings::default());
        std::thread::sleep(Duration::from_millis(500));
        assert!(std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_err(), "port {port} still open");
    }

    #[test]
    fn reads_addresses_and_networks() {
        assert_eq!(parse_target("192.168.1.20").unwrap(), [SocketAddr::from(([192, 168, 1, 20], PORT))]);
        assert_eq!(parse_target("10.0.0.5:5000").unwrap(), [SocketAddr::from(([10, 0, 0, 5], 5000))]);
        let net = parse_target("192.168.1.77/24").unwrap();
        assert_eq!(net.len(), 254);
        assert_eq!(net[0], SocketAddr::from(([192, 168, 1, 1], PORT)));
        assert!(parse_target("10.0.0.0/16").is_err());
        assert!(parse_target("bad host!").is_err());
        assert_eq!(range(Ipv4Addr::new(10, 1, 2, 3), 32), [Ipv4Addr::new(10, 1, 2, 3)]);
    }

    #[test]
    fn looks_behind_other_routers() {
        let win = "Badanie 1.1.1.1 z 32 bajtami danych:\r\nOdpowied\u{17a} z 192.168.1.1: Up\u{142}yn\u{105}\u{142} czas wyga\u{15b}ni\u{119}cia (TTL).";
        assert_eq!(ipv4s_in(win), [Ipv4Addr::new(192, 168, 1, 1)]);
        assert_eq!(ipv4s_in("From 10.0.0.1 icmp_seq=1 Time to live exceeded"), [Ipv4Addr::new(10, 0, 0, 1)]);
        assert!(ipv4s_in("36 bytes from 100.64.0.1: Time to live exceeded").is_empty());
        let t = wide_targets(Some(Ipv4Addr::new(192, 168, 0, 7)), &[Ipv4Addr::new(192, 168, 0, 1), Ipv4Addr::new(192, 168, 77, 1)]);
        assert_eq!(t[0], SocketAddr::from(([192, 168, 77, 1], PORT)));
        assert!(!t.iter().any(|a| matches!(a.ip(), IpAddr::V4(v) if v.octets()[..3] == [192, 168, 0])));
        assert!(t.contains(&SocketAddr::from(([192, 168, 1, 20], PORT))));
        assert_eq!(t.len(), 19 * 254);
    }

    #[test]
    #[ignore]
    fn finds_routers_here() {
        println!("routers {:?}", routers());
    }

    #[test]
    fn modes_are_respected() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let key = [1u8; 32];
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap();
            let srv = Me { key, id: "s".into(), name: "Laptop".into(), mode: SyncMode::Receive };
            tokio::spawn(async move {
                for _ in 0..2 {
                    let (s, _) = l.accept().await.unwrap();
                    let _ = serve_one(s, srv.clone(), Some(SyncData::default())).await;
                }
            });
            let c = Me { key, id: "c".into(), name: "PC".into(), mode: SyncMode::TwoWay };
            assert!(ask(addr, &c, "get", None).await.unwrap_err().to_string().contains("only receives"));
            assert!(ask(addr, &c, "push", Some(SyncData::default())).await.is_ok());
        });
        assert!(private(Ipv4Addr::new(192, 168, 1, 5)) && private(Ipv4Addr::new(10, 0, 0, 1)) && !private(Ipv4Addr::new(8, 8, 8, 8)));
    }
}
