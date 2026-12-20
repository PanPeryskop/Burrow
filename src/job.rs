use crate::model::{Host, Vault};
use crate::ssh::{self, AppEvent, ExecResult, SshHandle};
use anyhow::{bail, Result};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

static EVENTS: OnceLock<Mutex<mpsc::Sender<AppEvent>>> = OnceLock::new();

pub fn set_events(tx: mpsc::Sender<AppEvent>) {
    let _ = EVENTS.set(Mutex::new(tx));
}

pub struct Link {
    pub handle: Arc<SshHandle>,
}

static LINKS: OnceLock<Mutex<HashMap<String, (Arc<SshHandle>, Instant)>>> = OnceLock::new();
const LINK_IDLE: Duration = Duration::from_secs(300);
const LINK_SHARE: usize = 6;

pub async fn connect(host: &Host, vault: &Vault) -> Result<Link> {
    let key = format!("{}|{}", ssh::login_key(host), vault.host_by_id(&host.jump_host).map(ssh::login_key).unwrap_or_default());
    let links = LINKS.get_or_init(Default::default);
    {
        let mut all = links.lock();
        all.retain(|_, (h, used)| !h.is_closed() && (Arc::strong_count(h) > 1 || used.elapsed() < LINK_IDLE));
        if let Some((h, used)) = all.get_mut(&key).filter(|(h, _)| Arc::strong_count(h) < LINK_SHARE) {
            *used = Instant::now();
            return Ok(Link { handle: h.clone() });
        }
    }
    let c = ssh::connect(host, vault).await?;
    if let (Some(k), Some(tx)) = (c.new_known, EVENTS.get()) {
        let _ = tx.lock().send(AppEvent::Connected { host: host.clone(), known: Some(k), kind: "Server tools", by_agent: false });
    }
    let handle = Arc::new(c.handle);
    links.lock().insert(key, (handle.clone(), Instant::now()));
    Ok(Link { handle })
}

pub fn drop_idle_links() {
    if let Some(links) = LINKS.get() {
        links.lock().retain(|_, (h, used)| !h.is_closed() && (Arc::strong_count(h) > 1 || used.elapsed() < LINK_IDLE));
    }
}

pub enum State<T> {
    Idle,
    Running,
    Done(std::result::Result<T, String>),
}

struct Slot<T> {
    state: State<T>,
    round: u64,
    task: Option<tokio::task::AbortHandle>,
}

pub struct Job<T> {
    inner: Arc<Mutex<Slot<T>>>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Job { inner: Arc::new(Mutex::new(Slot { state: State::Idle, round: 0, task: None })) }
    }
}

impl<T> Clone for Job<T> {
    fn clone(&self) -> Self {
        Job { inner: self.inner.clone() }
    }
}

impl<T: Clone + Send + 'static> Job<T> {
    pub fn start<F>(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, fut: F)
    where
        F: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        let mut slot = self.inner.lock();
        if let Some(t) = slot.task.take() {
            t.abort();
        }
        slot.round += 1;
        slot.state = State::Running;
        let (inner, ctx, round) = (self.inner.clone(), ctx.clone(), slot.round);
        let task = rt.spawn(async move {
            let r = fut.await.map_err(|e| e.to_string());
            let mut slot = inner.lock();
            if slot.round == round {
                slot.state = State::Done(r);
                slot.task = None;
            }
            drop(slot);
            ctx.request_repaint();
        });
        slot.task = Some(task.abort_handle());
    }

    pub fn cancel(&self) {
        let mut slot = self.inner.lock();
        if let Some(t) = slot.task.take() {
            t.abort();
        }
        if matches!(slot.state, State::Running) {
            slot.round += 1;
            slot.state = State::Done(Err("Stopped.".into()));
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.inner.lock().state, State::Running)
    }

    pub fn take(&self) -> Option<std::result::Result<T, String>> {
        let mut slot = self.inner.lock();
        match std::mem::replace(&mut slot.state, State::Idle) {
            State::Done(r) => Some(r),
            other => {
                slot.state = other;
                None
            }
        }
    }

    pub fn result(&self) -> Option<std::result::Result<T, String>> {
        match &self.inner.lock().state {
            State::Done(r) => Some(r.clone()),
            _ => None,
        }
    }

    pub fn reset(&self) {
        let mut slot = self.inner.lock();
        if let Some(t) = slot.task.take() {
            t.abort();
        }
        slot.round += 1;
        slot.state = State::Idle;
    }
}

pub const SUDO: &str = "S=''; if [ \"$(id -u)\" != 0 ] && sudo -n true 2>/dev/null; then S='sudo -n'; fi; ";

pub async fn sh(host: &Host, vault: &Vault, cmd: &str, secs: u64) -> Result<ExecResult> {
    let c = connect(host, vault).await?;
    let r = ssh::exec(&c.handle, cmd, Duration::from_secs(secs), None).await?;
    if r.timed_out {
        bail!("The server took longer than {secs} seconds to answer");
    }
    Ok(r)
}

pub async fn sh_ok(host: &Host, vault: &Vault, cmd: &str, secs: u64) -> Result<String> {
    let r = sh(host, vault, cmd, secs).await?;
    if r.exit_code != Some(0) {
        let err = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
        let last: Vec<&str> = err.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        bail!("{}", if last.is_empty() { format!("Exit code {}", r.exit_code.map(|c| c.to_string()).unwrap_or("?".into())) } else { last.join("\n") });
    }
    Ok(r.stdout)
}

pub fn human(bytes: u64) -> String {
    crate::files::human_size(bytes)
}

pub fn parse_human(s: &str) -> Option<u64> {
    let t = s.trim();
    let n: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v: f64 = n.parse().ok()?;
    let unit = t[n.len()..].trim().to_uppercase();
    let m = match unit.chars().next() {
        Some('K') => 1e3,
        Some('M') => 1e6,
        Some('G') => 1e9,
        Some('T') => 1e12,
        _ => 1.0,
    };
    Some((v * m) as u64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn late_results_do_not_replace_newer_ones() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let job: super::Job<u32> = Default::default();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        job.start(rt.handle(), &ctx, async move {
            let _ = rx.await;
            Ok(1)
        });
        job.start(rt.handle(), &ctx, async { Ok(2) });
        while job.running() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(job.result(), Some(Ok(2)));
        job.start(rt.handle(), &ctx, std::future::pending());
        job.cancel();
        assert!(!job.running() && job.result().unwrap().is_err());
    }

    #[test]
    fn reads_sizes() {
        assert_eq!(super::parse_human("1.5GB"), Some(1_500_000_000));
        assert_eq!(super::parse_human("512kB (40%)"), Some(512_000));
        assert_eq!(super::parse_human("0B"), Some(0));
        assert_eq!(super::parse_human("x"), None);
    }
}
