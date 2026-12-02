use crate::model::{Host, Vault};
use crate::ssh::{self, AppEvent, ExecResult};
use anyhow::{bail, Result};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

static EVENTS: OnceLock<Mutex<mpsc::Sender<AppEvent>>> = OnceLock::new();

pub fn set_events(tx: mpsc::Sender<AppEvent>) {
    let _ = EVENTS.set(Mutex::new(tx));
}

pub async fn connect(host: &Host, vault: &Vault) -> Result<ssh::Conn> {
    let c = ssh::connect(host, vault).await?;
    if let (Some(k), Some(tx)) = (c.new_known.clone(), EVENTS.get()) {
        let _ = tx.lock().unwrap().send(AppEvent::Connected { host: host.clone(), known: Some(k), kind: "Server tools", by_agent: false });
    }
    Ok(c)
}

pub enum State<T> {
    Idle,
    Running,
    Done(std::result::Result<T, String>),
}

pub struct Job<T> {
    inner: Arc<Mutex<State<T>>>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Job { inner: Arc::new(Mutex::new(State::Idle)) }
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
        *self.inner.lock().unwrap() = State::Running;
        let (inner, ctx) = (self.inner.clone(), ctx.clone());
        rt.spawn(async move {
            let r = fut.await.map_err(|e| e.to_string());
            *inner.lock().unwrap() = State::Done(r);
            ctx.request_repaint();
        });
    }

    pub fn running(&self) -> bool {
        matches!(*self.inner.lock().unwrap(), State::Running)
    }

    pub fn result(&self) -> Option<std::result::Result<T, String>> {
        match &*self.inner.lock().unwrap() {
            State::Done(r) => Some(r.clone()),
            _ => None,
        }
    }

    pub fn reset(&self) {
        *self.inner.lock().unwrap() = State::Idle;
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
    fn reads_sizes() {
        assert_eq!(super::parse_human("1.5GB"), Some(1_500_000_000));
        assert_eq!(super::parse_human("512kB (40%)"), Some(512_000));
        assert_eq!(super::parse_human("0B"), Some(0));
        assert_eq!(super::parse_human("x"), None);
    }
}
