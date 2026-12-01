use crate::model::{Host, Vault};
use crate::ssh::{self, SshHandle};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Pm2,
    Docker,
    Systemd,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pm2 => "pm2",
            Kind::Docker => "Docker",
            Kind::Systemd => "systemd",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    pub status: String,
    pub running: bool,
    pub failed: bool,
    pub cpu: Option<f32>,
    pub mem: Option<u64>,
    pub restarts: Option<u64>,
    pub uptime: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub pm2: Option<std::result::Result<Vec<Service>, String>>,
    pub docker: Option<std::result::Result<Vec<Service>, String>>,
    pub systemd: Option<std::result::Result<Vec<Service>, String>>,
}

impl Listing {
    pub fn get(&self, k: Kind) -> &Option<std::result::Result<Vec<Service>, String>> {
        match k {
            Kind::Pm2 => &self.pm2,
            Kind::Docker => &self.docker,
            Kind::Systemd => &self.systemd,
        }
    }
}

const NOT_INSTALLED: &str = "not installed";
const SUDO: &str = "S=$([ \"$(id -u)\" = 0 ] || echo 'sudo -n');";

fn q(s: &str) -> String {
    ssh::shell_quote(s)
}

async fn run(h: &SshHandle, cmd: &str, secs: u64) -> Result<ssh::ExecResult> {
    ssh::exec(h, &format!("bash -lc {}", q(cmd)), Duration::from_secs(secs), None).await
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn human_age(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

pub fn parse_pm2(json: &str) -> Result<Vec<Service>> {
    let start = json.find('[').ok_or_else(|| anyhow!("pm2 gave no list"))?;
    let v: Value = serde_json::from_str(json[start..].trim())?;
    let now = chrono::Utc::now().timestamp_millis();
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let env = &p["pm2_env"];
            let status = env["status"].as_str().unwrap_or("unknown").to_string();
            let since = env["pm_uptime"].as_i64().unwrap_or(0);
            Service {
                name: p["name"].as_str().unwrap_or("").to_string(),
                running: status == "online",
                failed: status == "errored",
                cpu: p["monit"]["cpu"].as_f64().map(|c| c as f32),
                mem: p["monit"]["memory"].as_u64(),
                restarts: env["restart_time"].as_u64(),
                uptime: if status == "online" && since > 0 { human_age(now - since) } else { String::new() },
                detail: format!("{} · id {}", env["exec_mode"].as_str().unwrap_or("fork").replace("_mode", ""), p["pm_id"]),
                status,
            }
        })
        .collect())
}

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic())?;
    let num: f64 = s[..split].trim().parse().ok()?;
    let mult = match s[split..].trim().to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "kb" | "kib" => 1024.0,
        "mb" | "mib" => 1024.0 * 1024.0,
        "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "tb" | "tib" => 1024.0_f64.powi(4),
        _ => return None,
    };
    Some((num * mult) as u64)
}

pub fn parse_docker(ps: &str, stats: &str) -> Vec<Service> {
    let mut usage: HashMap<String, (Option<f32>, Option<u64>)> = HashMap::new();
    for l in stats.lines().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()) {
        let name = l["Name"].as_str().unwrap_or("").to_string();
        let cpu = l["CPUPerc"].as_str().and_then(|c| c.trim_end_matches('%').parse::<f32>().ok());
        let mem = l["MemUsage"].as_str().and_then(|m| m.split('/').next()).and_then(parse_size);
        usage.insert(name, (cpu, mem));
    }
    ps.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .map(|c| {
            let name = c["Names"].as_str().unwrap_or("").to_string();
            let state = c["State"].as_str().unwrap_or("").to_string();
            let status = c["Status"].as_str().unwrap_or("").to_string();
            let (cpu, mem) = usage.get(&name).cloned().unwrap_or((None, None));
            let up = status.strip_prefix("Up ").map(|s| s.split(" (").next().unwrap_or(s).to_string()).unwrap_or_default();
            Service {
                failed: state == "exited" && !status.contains("(0)") || state == "dead" || status.contains("unhealthy") || state == "restarting",
                running: state == "running",
                cpu,
                mem,
                restarts: None,
                uptime: up,
                detail: c["Image"].as_str().unwrap_or("").to_string(),
                status: if state.is_empty() { status } else { state },
                name,
            }
        })
        .collect()
}

pub fn parse_systemd(text: &str) -> Vec<Service> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let unit = it.next()?;
            let load = it.next()?;
            let active = it.next()?;
            let sub = it.next()?;
            if !unit.ends_with(".service") || load == "not-found" {
                return None;
            }
            let desc: Vec<&str> = it.collect();
            Some(Service {
                name: unit.trim_end_matches(".service").to_string(),
                status: sub.to_string(),
                running: active == "active" && sub == "running",
                failed: active == "failed",
                detail: desc.join(" "),
                ..Default::default()
            })
        })
        .collect()
}

pub async fn fetch(h: &SshHandle, kinds: &[Kind]) -> Listing {
    let want = |k: Kind| kinds.contains(&k);
    let pm2 = async {
        if !want(Kind::Pm2) {
            return None;
        }
        Some(match run(h, "command -v pm2 >/dev/null || { echo __none__; exit 0; }; pm2 jlist 2>/dev/null", 30).await {
            Ok(r) if r.stdout.trim() == "__none__" => Err(NOT_INSTALLED.to_string()),
            Ok(r) => parse_pm2(&r.stdout).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        })
    };
    let docker = async {
        if !want(Kind::Docker) {
            return None;
        }
        let cmd = format!("command -v docker >/dev/null || {{ echo __none__; exit 0; }}; {SUDO} D=docker; docker ps >/dev/null 2>&1 || D=\"$S docker\"; $D ps -a --format '{{{{json .}}}}' 2>&1; echo __stats__; $D stats --no-stream --format '{{{{json .}}}}' 2>/dev/null");
        Some(match run(h, &cmd, 40).await {
            Ok(r) if r.stdout.trim() == "__none__" => Err(NOT_INSTALLED.to_string()),
            Ok(r) => {
                let (ps, stats) = r.stdout.split_once("__stats__").unwrap_or((&r.stdout, ""));
                if ps.contains("permission denied") || ps.contains("a password is required") {
                    Err("Docker needs root or the docker group".to_string())
                } else {
                    Ok(parse_docker(ps, stats))
                }
            }
            Err(e) => Err(e.to_string()),
        })
    };
    let systemd = async {
        if !want(Kind::Systemd) {
            return None;
        }
        Some(match run(h, "command -v systemctl >/dev/null || { echo __none__; exit 0; }; systemctl list-units --type=service --all --no-legend --plain --no-pager", 30).await {
            Ok(r) if r.stdout.trim() == "__none__" => Err(NOT_INSTALLED.to_string()),
            Ok(r) => Ok(parse_systemd(&r.stdout)),
            Err(e) => Err(e.to_string()),
        })
    };
    let (pm2, docker, systemd) = tokio::join!(pm2, docker, systemd);
    Listing { pm2, docker, systemd }
}

pub async fn logs(h: &SshHandle, kind: Kind, name: &str, lines: u32) -> Result<String> {
    let n = q(name);
    let cmd = match kind {
        Kind::Pm2 => format!("pm2 logs {n} --lines {lines} --nostream --raw 2>&1"),
        Kind::Docker => format!("{SUDO} D=docker; docker ps >/dev/null 2>&1 || D=\"$S docker\"; $D logs --tail {lines} {n} 2>&1"),
        Kind::Systemd => format!("{SUDO} journalctl -u {} -n {lines} --no-pager 2>/dev/null || $S journalctl -u {} -n {lines} --no-pager 2>&1", q(&format!("{name}.service")), q(&format!("{name}.service"))),
    };
    let r = run(h, &cmd, 30).await?;
    Ok(r.stdout)
}

pub async fn action(h: &SshHandle, kind: Kind, name: &str, act: &str) -> Result<String> {
    if !matches!(act, "start" | "stop" | "restart") {
        bail!("unknown action {act}");
    }
    let n = q(name);
    let cmd = match kind {
        Kind::Pm2 => format!("pm2 {act} {n} && {{ pm2 save >/dev/null 2>&1; true; }}"),
        Kind::Docker => format!("{SUDO} D=docker; docker ps >/dev/null 2>&1 || D=\"$S docker\"; $D {act} {n}"),
        Kind::Systemd => format!("{SUDO} $S systemctl {act} {}", q(&format!("{name}.service"))),
    };
    let r = run(h, &cmd, 120).await?;
    if r.exit_code != Some(0) {
        let msg = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
        bail!("{}", if msg.contains("password is required") { "This needs root or passwordless sudo on the server" } else { msg });
    }
    Ok(format!("{} {name}: {act} done", kind.label()))
}

#[derive(Default)]
pub struct HostState {
    pub listing: Option<Listing>,
    pub loading: bool,
    pub error: Option<String>,
    pub at: Option<Instant>,
    pub logs: Option<(Kind, String, std::result::Result<String, String>)>,
    pub logs_loading: bool,
    pub busy: Option<String>,
    pub message: Option<(String, bool)>,
}

#[derive(Default, Clone)]
pub struct Hub {
    conns: Arc<Mutex<HashMap<String, Arc<SshHandle>>>>,
    pub hosts: Arc<Mutex<HashMap<String, HostState>>>,
}

impl Hub {
    async fn conn(conns: &Arc<Mutex<HashMap<String, Arc<SshHandle>>>>, host: &Host, vault: &Vault) -> Result<Arc<SshHandle>> {
        if let Some(c) = conns.lock().unwrap().get(&host.id).filter(|c| !c.is_closed()).cloned() {
            return Ok(c);
        }
        let c = Arc::new(ssh::connect(host, vault).await?.handle);
        conns.lock().unwrap().insert(host.id.clone(), c.clone());
        Ok(c)
    }

    pub fn refresh(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, host: Host, vault: Vault, kinds: Vec<Kind>) {
        {
            let mut all = self.hosts.lock().unwrap();
            let st = all.entry(host.id.clone()).or_default();
            if st.loading {
                return;
            }
            st.loading = true;
        }
        let (me, ctx) = (self.clone(), ctx.clone());
        rt.spawn(async move {
            let res = async {
                let c = Self::conn(&me.conns, &host, &vault).await?;
                Ok::<Listing, anyhow::Error>(fetch(&c, &kinds).await)
            }
            .await;
            let mut all = me.hosts.lock().unwrap();
            let st = all.entry(host.id.clone()).or_default();
            st.loading = false;
            st.at = Some(Instant::now());
            match res {
                Ok(mut l) => {
                    if let Some(old) = &st.listing {
                        if l.pm2.is_none() {
                            l.pm2 = old.pm2.clone();
                        }
                        if l.docker.is_none() {
                            l.docker = old.docker.clone();
                        }
                        if l.systemd.is_none() {
                            l.systemd = old.systemd.clone();
                        }
                    }
                    st.listing = Some(l);
                    st.error = None;
                }
                Err(e) => {
                    me.conns.lock().unwrap().remove(&host.id);
                    st.error = Some(e.to_string());
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn load_logs(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, host: Host, vault: Vault, kind: Kind, name: String) {
        {
            let mut all = self.hosts.lock().unwrap();
            let st = all.entry(host.id.clone()).or_default();
            st.logs_loading = true;
            if st.logs.as_ref().is_none_or(|l| l.0 != kind || l.1 != name) {
                st.logs = Some((kind, name.clone(), Ok(String::new())));
            }
        }
        let (me, ctx) = (self.clone(), ctx.clone());
        rt.spawn(async move {
            let res = async {
                let c = Self::conn(&me.conns, &host, &vault).await?;
                logs(&c, kind, &name, 200).await
            }
            .await;
            let mut all = me.hosts.lock().unwrap();
            let st = all.entry(host.id.clone()).or_default();
            st.logs_loading = false;
            if st.logs.as_ref().is_some_and(|l| l.0 == kind && l.1 == name) {
                st.logs = Some((kind, name, res.map_err(|e| e.to_string())));
            }
            ctx.request_repaint();
        });
    }

    pub fn act(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context, host: Host, vault: Vault, job: (Kind, String, &'static str)) {
        let (kind, name, what) = job;
        {
            let mut all = self.hosts.lock().unwrap();
            let st = all.entry(host.id.clone()).or_default();
            st.busy = Some(format!("{what} {name}"));
            st.message = None;
        }
        let (me, ctx2) = (self.clone(), ctx.clone());
        let (rt2, host2, vault2) = (rt.clone(), host.clone(), vault.clone());
        rt.spawn(async move {
            let res = async {
                let c = Self::conn(&me.conns, &host, &vault).await?;
                action(&c, kind, &name, what).await
            }
            .await;
            {
                let mut all = me.hosts.lock().unwrap();
                let st = all.entry(host.id.clone()).or_default();
                st.busy = None;
                st.message = Some(match res {
                    Ok(m) => (m, true),
                    Err(e) => (e.to_string(), false),
                });
            }
            me.refresh(&rt2, &ctx2, host2, vault2, vec![kind]);
            ctx2.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pm2_list() {
        let json = r#"[{"name":"api","pm_id":0,"monit":{"cpu":1.5,"memory":52428800},"pm2_env":{"status":"online","restart_time":3,"pm_uptime":1,"exec_mode":"cluster_mode"}},{"name":"worker","pm_id":1,"monit":{"cpu":0,"memory":0},"pm2_env":{"status":"errored","restart_time":15}}]"#;
        let v = parse_pm2(&format!("some banner\n{json}")).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "api");
        assert!(v[0].running && !v[0].failed);
        assert_eq!(v[0].mem, Some(52428800));
        assert_eq!(v[0].restarts, Some(3));
        assert_eq!(v[0].detail, "cluster · id 0");
        assert!(v[1].failed && !v[1].running);
    }

    #[test]
    fn reads_docker_list() {
        let ps = "{\"Names\":\"web\",\"Image\":\"nginx:1\",\"State\":\"running\",\"Status\":\"Up 3 hours (healthy)\"}\n{\"Names\":\"job\",\"Image\":\"busybox\",\"State\":\"exited\",\"Status\":\"Exited (1) 2 days ago\"}\n";
        let stats = "{\"Name\":\"web\",\"CPUPerc\":\"0.75%\",\"MemUsage\":\"12.5MiB / 1.9GiB\"}\n";
        let v = parse_docker(ps, stats);
        assert_eq!(v[0].uptime, "3 hours");
        assert_eq!(v[0].cpu, Some(0.75));
        assert_eq!(v[0].mem, Some((12.5 * 1024.0 * 1024.0) as u64));
        assert!(v[1].failed && !v[1].running);
    }

    #[test]
    fn reads_systemd_units() {
        let text = "nginx.service loaded active running A high performance web server\nfoo.service loaded failed failed Foo daemon\nbar.service not-found inactive dead bar.service\nssh.socket loaded active listening OpenBSD Secure Shell\n";
        let v = parse_systemd(text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "nginx");
        assert!(v[0].running);
        assert_eq!(v[0].detail, "A high performance web server");
        assert!(v[1].failed);
    }

    #[test]
    fn sizes_and_ages_read_well() {
        assert_eq!(human_bytes(52428800), "50.0 MB");
        assert_eq!(human_age(90_000), "1m");
        assert_eq!(parse_size("1.5GiB"), Some((1.5 * 1024.0 * 1024.0 * 1024.0) as u64));
    }
}
