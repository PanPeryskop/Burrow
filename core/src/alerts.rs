use crate::history;
use crate::model::{AlertSettings, Host, Vault};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub key: String,
    pub text: String,
    #[serde(default)]
    pub near: bool,
}

#[derive(Default)]
pub struct Status {
    pub checking: bool,
    pub last: Option<String>,
    pub problems: Vec<Problem>,
}

const STATUS_CMD: &str = r#"df -P -k 2>/dev/null | awk 'NR>1 && $1 !~ /^(tmpfs|devtmpfs|overlay|udev|none|shm)$/ && $1 !~ /^\/dev\/loop/ && $6 !~ /^\/(snap|boot\/efi)/ {gsub("%","",$5); print "disk|"$6"|"$5}'
systemctl --failed --no-legend --plain 2>/dev/null | awk '{print "failed|"$1}'
docker ps -a --format 'docker|{{.Names}}|{{.Status}}' 2>/dev/null
command -v pm2 >/dev/null 2>&1 && echo "pm2|$(pm2 jlist 2>/dev/null | tr -d '\n')"
true"#;

pub fn parse_status(host: &Host, out: &str, a: &AlertSettings) -> Vec<Problem> {
    let name = host.display_name();
    let id = &host.id;
    let mut v = vec![];
    for line in out.lines() {
        let (kind, rest) = line.split_once('|').unwrap_or((line, ""));
        match kind {
            "disk" if a.disk => {
                let Some((mount, pct)) = rest.rsplit_once('|') else { continue };
                if let Ok(p) = pct.trim().parse::<u32>() {
                    if p + DISK_CALM > a.disk_percent {
                        v.push(Problem { key: format!("disk:{id}:{mount}"), text: format!("{name}: disk {mount} is {p}% full"), near: p < a.disk_percent });
                    }
                }
            }
            "failed" if a.services => {
                let unit = rest;
                v.push(Problem { key: format!("failed:{id}:{unit}"), text: format!("{name}: {unit} failed"), near: false });
            }
            "docker" if a.services => {
                let Some((cname, status)) = rest.split_once('|') else { continue };
                let code = status.strip_prefix("Exited (").and_then(|r| r.split(')').next()).and_then(|c| c.parse::<i32>().ok());
                if status.starts_with("Restarting") {
                    v.push(Problem { key: format!("docker:{id}:{cname}"), text: format!("{name}: container {cname} keeps restarting"), near: false });
                } else if code.is_some_and(|c| ![0, 130, 137, 143].contains(&c)) {
                    v.push(Problem { key: format!("docker:{id}:{cname}"), text: format!("{name}: container {cname} stopped with an error"), near: false });
                }
            }
            "pm2" if a.services => {
                if let Ok(list) = crate::services::parse_pm2(rest) {
                    for s in list.into_iter().filter(|s| s.failed) {
                        v.push(Problem { key: format!("pm2:{id}:{}", s.name), text: format!("{name}: pm2 app {} is {}", s.name, s.status), near: false });
                    }
                }
            }
            _ => {}
        }
    }
    v
}

fn read_stats(out: &str) -> Option<(history::Sample, u64)> {
    history::parse(&out.lines().find_map(|l| l.strip_prefix("stats|"))?.replace('|', "\n"))
}

async fn check_host(host: Host, vault: Vault, a: AlertSettings) -> Vec<Problem> {
    let cmd = format!("echo \"stats|$( {{ {}; }} 2>/dev/null | tr '\\n' '|')\"; {STATUS_CMD}", history::STATS_CMD);
    let r = tokio::time::timeout(Duration::from_secs(45), crate::ssh::quietly(crate::job::sh(&host, &vault, &cmd, 30))).await;
    match r {
        Ok(Ok(out)) => {
            if let Some((s, _)) = read_stats(&out.stdout) {
                let hid = host.id.clone();
                let _ = tokio::task::spawn_blocking(move || history::record(&hid, &s)).await;
            }
            parse_status(&host, &out.stdout, &a)
        }
        Ok(Err(e)) if a.down => vec![Problem { key: format!("down:{}", host.id), text: format!("{} does not answer: {}", host.display_name(), first_line(&e.to_string())), near: false }],
        Err(_) if a.down => vec![Problem { key: format!("down:{}", host.id), text: format!("{} does not answer", host.display_name()), near: false }],
        _ => vec![],
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(120).collect()
}

pub fn check_site(domain: String) -> Option<Problem> {
    let url = format!("https://{domain}/");
    match ureq::get(&url).timeout(Duration::from_secs(12)).call() {
        Ok(_) => None,
        Err(ureq::Error::Status(code, _)) if code < 500 => None,
        Err(ureq::Error::Status(code, _)) => Some(Problem { key: format!("app:{domain}"), text: format!("{domain} answers with error {code}"), near: false }),
        Err(e) => Some(Problem { key: format!("app:{domain}"), text: format!("{domain} does not open: {}", first_line(&e.to_string())), near: false }),
    }
}

pub const UNCHECKED: &str = "could not be checked";

const DISK_CALM: u32 = 3;

fn cert_unchecked(domain: &str, why: &str) -> Option<Problem> {
    Some(Problem { key: format!("cert:{domain}"), text: format!("Certificate of {domain} {UNCHECKED}: {}", first_line(why)), near: false })
}

fn settled(mut now: Vec<Problem>, before: &[Problem]) -> Vec<Problem> {
    now.retain(|p| !p.near || before.iter().any(|b| b.key == p.key));
    now
}

fn own_network(address: &str, port: u16) -> bool {
    use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
    let private = |ip: IpAddr| match ip.to_canonical() {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local() || a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]),
        IpAddr::V6(a) => a.is_loopback() || matches!(a.segments()[0] & 0xfe00, 0xfc00 | 0xfe00),
    };
    let reached = |to: std::net::SocketAddr| {
        let here = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let from = UdpSocket::bind(here).and_then(|s| s.connect(to).and_then(|_| s.local_addr()));
        from.is_ok_and(|a| !a.ip().is_loopback() || to.ip().is_loopback())
    };
    (address.trim(), port).to_socket_addrs().is_ok_and(|mut all| all.any(|a| private(a.ip()) && reached(a)))
}

fn first_hop<'a>(v: &'a Vault, host: &'a Host) -> &'a Host {
    let mut h = host;
    for _ in 0..3 {
        match v.host_by_id(&h.jump_host).or_else(|| v.find_host(&h.jump_host)).filter(|_| !h.jump_host.trim().is_empty()) {
            Some(j) => h = j,
            None => break,
        }
    }
    h
}

fn without_own_outage(found: Vec<Problem>, before: &[Problem], online: bool, near: &[String]) -> Vec<Problem> {
    if online {
        return found;
    }
    let mut now: Vec<Problem> = found.into_iter().filter(|p| p.key.strip_prefix("down:").is_some_and(|id| near.iter().any(|n| n == id))).collect();
    let kept: Vec<Problem> = before.iter().filter(|b| b.key != "offline" && !now.iter().any(|p| p.key == b.key)).cloned().collect();
    now.extend(kept);
    now.push(Problem { key: "offline".into(), text: "This computer seems to have no internet, so servers and sites outside your network could not be checked".into(), near: false });
    now
}

fn online() -> bool {
    use std::net::ToSocketAddrs;
    ["github.com:443", "1.1.1.1:443"].iter().filter_map(|a| a.to_socket_addrs().ok()).flatten().take(4).any(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(4)).is_ok())
}

fn check_cert(domain: String) -> Option<Problem> {
    let (expires, problem) = match crate::certs::check(&domain) {
        Ok(c) => c,
        Err(e) => return cert_unchecked(&domain, &e.to_string()),
    };
    let days = crate::clock::days_until(expires);
    if let Some(p) = problem {
        return Some(Problem { key: format!("cert:{domain}"), text: format!("Certificate of {domain}: {p}"), near: false });
    }
    (days < crate::certs::WARN_DAYS).then(|| Problem {
        key: format!("cert:{domain}"),
        text: if days < 0 { format!("Certificate of {domain} has expired") } else { format!("Certificate of {domain} expires in {days} days") },
        near: false,
    })
}

pub async fn check_all(v: &Vault, certs: bool, before: &[Problem]) -> Vec<Problem> {
    let a = v.settings.alerts.clone();
    let gate = Arc::new(tokio::sync::Semaphore::new(8));
    let mut tasks = tokio::task::JoinSet::new();
    for h in v.hosts.iter().filter(|h| !a.skip_hosts.contains(&h.id)).cloned() {
        let (gate, vault, a) = (gate.clone(), v.clone(), a.clone());
        tasks.spawn(async move {
            let _p = gate.acquire().await.ok();
            check_host(h, vault, a).await
        });
    }
    if a.apps {
        let mut seen = vec![];
        for app in &v.apps {
            let d = app.domain.trim().to_lowercase();
            if !d.is_empty() && !seen.contains(&d) && !a.skip_hosts.contains(&app.host_id) {
                seen.push(d.clone());
                tasks.spawn(async move { tokio::task::spawn_blocking(move || check_site(d)).await.ok().flatten().into_iter().collect() });
            }
        }
    }
    if certs && a.certs {
        for d in crate::certs::domains(v) {
            tasks.spawn(async move { tokio::task::spawn_blocking(move || check_cert(d)).await.ok().flatten().into_iter().collect() });
        }
    }
    let mut out = vec![];
    while let Some(r) = tasks.join_next().await {
        out.extend(r.unwrap_or_default());
    }
    let hosts = v.hosts.iter().filter(|h| !a.skip_hosts.contains(&h.id)).count();
    let down = out.iter().filter(|p| p.key.starts_with("down:")).count();
    let closed = out.iter().any(|p| p.key.starts_with("app:")) && hosts == 0;
    if closed || hosts > 0 && down == hosts {
        let hops: Vec<(String, String, u16)> = v.hosts.iter().map(|h| (h.id.clone(), first_hop(v, h))).map(|(id, h)| (id, h.address.clone(), h.port)).collect();
        let (reached, near) = tokio::task::spawn_blocking(move || match online() {
            true => (true, vec![]),
            false => (false, hops.into_iter().filter(|(_, address, port)| own_network(address, *port)).map(|(id, _, _)| id).collect()),
        })
        .await
        .unwrap_or((true, vec![]));
        out = without_own_outage(out, before, reached, &near);
    }
    let sites: Vec<String> = out.iter().filter_map(|p| p.key.strip_prefix("app:").map(String::from)).collect();
    out.retain(|p| !(p.text.contains(UNCHECKED) && p.key.strip_prefix("cert:").is_some_and(|d| sites.iter().any(|s| s == d))));
    out = settled(out, before);
    out.retain(|p| !a.ignore.contains(&p.key));
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

pub fn news(before: &[Problem], now: &[Problem]) -> (Vec<Problem>, Vec<Problem>) {
    let fresh = now.iter().filter(|p| !before.iter().any(|b| b.key == p.key)).cloned().collect();
    let back = before.iter().filter(|b| b.key.starts_with("down:") && !now.iter().any(|p| p.key == b.key)).cloned().collect();
    (fresh, back)
}

fn seen_path() -> std::path::PathBuf {
    crate::model::data_dir().join("alerts.json")
}

pub fn last_problems() -> Vec<Problem> {
    std::fs::read_to_string(seen_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

#[derive(Default)]
pub struct Memory {
    certs_at: Option<Instant>,
    cert_problems: Vec<Problem>,
    down_before: Vec<String>,
}

impl Memory {
    pub fn unsure(&self, shown: &[Problem]) -> bool {
        self.down_before.iter().any(|k| !shown.iter().any(|p| p.key == *k))
    }
}

pub struct Round {
    pub problems: Vec<Problem>,
    pub messages: Vec<(String, String)>,
}

pub async fn round(v: &Vault, kicked: bool, memory: &mut Memory) -> Round {
    let certs = memory.certs_at.is_none_or(|t| t.elapsed() > Duration::from_secs(12 * 3600));
    let before = last_problems();
    let mut now = check_all(v, certs, &before).await;
    if certs {
        let again = now.iter().any(|p| p.key == "offline" || p.text.contains(UNCHECKED));
        memory.certs_at = (!again).then(Instant::now);
        memory.cert_problems = now.iter().filter(|p| p.key.starts_with("cert:")).cloned().collect();
    } else {
        now.extend(memory.cert_problems.iter().filter(|c| !now.iter().any(|p| p.key == c.key)).cloned().collect::<Vec<_>>());
    }
    let down_now: Vec<String> = now.iter().filter(|p| p.key.starts_with("down:")).map(|p| p.key.clone()).collect();
    if !kicked {
        now.retain(|p| !p.key.starts_with("down:") || memory.down_before.contains(&p.key));
    }
    memory.down_before = down_now;
    let (fresh, back) = news(&before, &now);
    let mut messages = vec![];
    match fresh.len() {
        0 => {}
        1 => messages.push(("Burrow: something needs attention".to_string(), fresh[0].text.clone())),
        n => messages.push((format!("Burrow: {n} things need attention"), fresh.iter().take(4).map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n"))),
    }
    for b in back {
        messages.push(("Burrow: back online".to_string(), b.text.split(" does not answer").next().map(|n| format!("{n} answers again")).unwrap_or_default()));
    }
    if let Ok(j) = serde_json::to_string(&now) {
        let _ = std::fs::write(seen_path(), j);
    }
    Round { problems: now, messages }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_is_read_from_a_check() {
        let (s, up) = super::read_stats("stats|0.42|4|80 20|500 100|123|\ndisk|/|20\n").unwrap();
        assert!(s.cpus == 4 && s.mem == (80, 20) && s.disk == (500, 100) && up == 123);
        assert!(super::read_stats("disk|/|20").is_none());
    }

    #[test]
    fn turns_status_into_problems() {
        let host = Host { id: "h".into(), label: "web".into(), ..Default::default() };
        let a = AlertSettings::default();
        let out = "disk|/|93\ndisk|/data|40\nfailed|nginx.service\ndocker|db|Exited (1) 2 hours ago\ndocker|old|Exited (0) 3 days ago\ndocker|cache|Restarting (1) 5 seconds ago\npm2|[]\n";
        let p = parse_status(&host, out, &a);
        let texts: Vec<&str> = p.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["web: disk / is 93% full", "web: nginx.service failed", "web: container db stopped with an error", "web: container cache keeps restarting"]);
        let quiet = AlertSettings { disk: false, services: false, ..Default::default() };
        assert!(parse_status(&host, out, &quiet).is_empty());
    }

    #[test]
    fn tells_new_problems_and_recoveries() {
        let p = |k: &str| Problem { key: k.into(), text: format!("{k} does not answer"), near: false };
        let (fresh, back) = news(&[p("down:a"), p("disk:b:/")], &[p("disk:b:/"), p("failed:c:x")]);
        assert_eq!(fresh, [p("failed:c:x")]);
        assert_eq!(back, [p("down:a")]);
    }

    #[test]
    fn a_disk_near_the_limit_is_reported_once() {
        let host = Host { id: "h".into(), label: "web".into(), ..Default::default() };
        let a = AlertSettings::default();
        let limit = a.disk_percent;
        let mut before: Vec<Problem> = vec![];
        let mut told = 0;
        for p in [limit - 1, limit, limit - 1, limit, limit - 2, limit] {
            let now = settled(parse_status(&host, &format!("disk|/|{p}\n"), &a), &before);
            told += news(&before, &now).0.len();
            before = now;
        }
        assert_eq!(told, 1);
        assert!(settled(parse_status(&host, &format!("disk|/|{}\n", limit - 3), &a), &before).is_empty());
    }

    #[test]
    fn servers_in_the_own_network_are_reported_without_internet() {
        let p = |k: &str| Problem { key: k.into(), text: format!("{k} does not answer"), near: false };
        let own = |now: &[Problem]| now.iter().map(|p| p.key.clone()).collect::<Vec<_>>();
        let now = without_own_outage(vec![p("down:nas"), p("down:web"), p("app:x.com")], &[], false, &["nas".into()]);
        assert_eq!(own(&now), ["down:nas", "offline"]);
        assert!(own_network("127.0.0.1", 22));
        assert!(!own_network("203.0.113.5", 22));
        assert!(!own_network("no-such-name.invalid", 22));
    }

    #[test]
    fn no_internet_here_is_one_problem_not_many() {
        let p = |k: &str| Problem { key: k.into(), text: format!("{k} does not answer"), near: false };
        let before = [p("down:b")];
        let now = without_own_outage(vec![p("down:a"), p("down:b"), p("app:x.com"), p("cert:y.com")], &before, false, &[]);
        let keys: Vec<&str> = now.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["down:b", "offline"]);
        assert!(news(&before, &now).1.is_empty());
        assert_eq!(without_own_outage(vec![p("down:a")], &[], true, &[]), [p("down:a")]);
    }

    #[test]
    fn a_certificate_that_cannot_be_checked_is_shown() {
        let p = cert_unchecked("x.com", "connection refused").unwrap();
        assert_eq!(p.key, "cert:x.com");
        assert!(p.text.contains("could not be checked") && p.text.contains("connection refused"));
    }
}
