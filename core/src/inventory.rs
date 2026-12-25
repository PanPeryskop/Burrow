use crate::model::{self, Host, Vault};
use crate::ssh::{self, SshHandle};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

pub const KEEP: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub at: String,
    pub os: String,
    pub kernel: String,
    pub uptime: String,
    pub services: Vec<String>,
    pub ports: Vec<String>,
    pub cron: Vec<String>,
    pub users: Vec<String>,
    pub packages: Vec<(String, String)>,
    pub certs: Vec<(String, String)>,
    pub disks: Vec<(String, u32, String)>,
    pub containers: Vec<String>,
    pub pm2: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub area: &'static str,
    pub kind: Kind,
    pub text: String,
}

const SCRIPT: &str = r#"echo @@os; (. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME") || uname -s
echo @@kernel; uname -r
echo @@uptime; uptime -p 2>/dev/null || uptime
echo @@services; systemctl list-units --type=service --state=running --no-legend --plain --no-pager 2>/dev/null | awk '{print $1}' | sed 's/\.service$//'
echo @@ports; if command -v ss >/dev/null 2>&1; then ss -tulnpH 2>/dev/null | awk '{n=""; if (match($7, /"[^"]+"/)) n=substr($7, RSTART+1, RLENGTH-2); print $1" "$5" "n}'; else netstat -tulnp 2>/dev/null | awk 'NR>2 {split($NF,a,"/"); print $1" "$4" "a[2]}'; fi | sort -u
echo @@cron; crontab -l 2>/dev/null | grep -v '^[[:space:]]*#' | grep -v '^[[:space:]]*$'; for f in /etc/cron.d/*; do [ -f "$f" ] && echo "cron.d: $(basename "$f")"; done; systemctl list-timers --all --no-legend --no-pager 2>/dev/null | awk '{for(i=1;i<=NF;i++) if ($i ~ /\.timer$/) {print "timer: "$i; break}}'
echo @@users; awk -F: '($3>=1000 && $3<65534) || $3==0 {print $1}' /etc/passwd
echo @@packages; dpkg-query -W -f='${Package} ${Version}\n' 2>/dev/null || rpm -qa --qf '%{NAME} %{VERSION}-%{RELEASE}\n' 2>/dev/null || apk info -v 2>/dev/null
echo @@certs; for f in /etc/letsencrypt/live/*/cert.pem /var/lib/caddy/.local/share/caddy/certificates/*/*/*.crt "$HOME"/.local/share/caddy/certificates/*/*/*.crt; do [ -r "$f" ] || continue; e=$(openssl x509 -enddate -noout -in "$f" 2>/dev/null | cut -d= -f2); [ -n "$e" ] && echo "$(basename "$(dirname "$f")")|$e"; done
echo @@disks; df -P -x tmpfs -x devtmpfs -x squashfs -x overlay 2>/dev/null | awk 'NR>1 {print $6" "$5" "$2}'
echo @@containers; docker ps --format '{{.Names}} {{.Image}}' 2>/dev/null || sudo -n docker ps --format '{{.Names}} {{.Image}}' 2>/dev/null
echo @@pm2; bash -lc 'pm2 jlist 2>/dev/null' 2>/dev/null
true"#;

fn sections(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cur = String::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("@@") {
            cur = name.trim().to_string();
            out.entry(cur.clone()).or_default();
        } else if !cur.is_empty() && !line.trim().is_empty() {
            out.entry(cur.clone()).or_default().push(line.trim_end().to_string());
        }
    }
    out
}

fn sorted_unique(v: Vec<String>) -> Vec<String> {
    v.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

pub fn parse(text: &str) -> Snapshot {
    let s = sections(text);
    let get = |k: &str| s.get(k).cloned().unwrap_or_default();
    let first = |k: &str| get(k).into_iter().next().unwrap_or_default();
    let packages = get("packages")
        .into_iter()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let name = p.next()?.to_string();
            Some((name, p.next().unwrap_or("").to_string()))
        })
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let certs = get("certs")
        .into_iter()
        .filter_map(|l| l.split_once('|').map(|(a, b)| (a.trim().to_string(), b.split_whitespace().collect::<Vec<_>>().join(" "))))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let disks = get("disks")
        .into_iter()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let mount = p.next()?.to_string();
            let used = p.next()?.trim_end_matches('%').parse().ok()?;
            let size_kb: u64 = p.next()?.parse().ok()?;
            Some((mount, used, crate::services::human_bytes(size_kb * 1024)))
        })
        .collect();
    let pm2_text = get("pm2").join("\n");
    let pm2 = crate::services::parse_pm2(&pm2_text).map(|v| v.into_iter().map(|p| format!("{} ({})", p.name, p.status)).collect()).unwrap_or_default();
    Snapshot {
        at: model::now(),
        os: first("os"),
        kernel: first("kernel"),
        uptime: first("uptime"),
        services: sorted_unique(get("services")),
        ports: sorted_unique(get("ports").into_iter().map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).collect()),
        cron: sorted_unique(get("cron")),
        users: sorted_unique(get("users")),
        packages,
        certs,
        disks,
        containers: sorted_unique(get("containers")),
        pm2: sorted_unique(pm2),
    }
}

pub fn cert_days(expiry: &str) -> Option<i64> {
    Some(crate::clock::days_until(crate::clock::utc(crate::clock::read_openssl(expiry)?)?))
}

fn set_diff(area: &'static str, old: &[String], new: &[String], out: &mut Vec<Change>) {
    let o: BTreeSet<&String> = old.iter().collect();
    let n: BTreeSet<&String> = new.iter().collect();
    for x in n.difference(&o) {
        out.push(Change { area, kind: Kind::Added, text: (*x).clone() });
    }
    for x in o.difference(&n) {
        out.push(Change { area, kind: Kind::Removed, text: (*x).clone() });
    }
}

pub fn diff(old: &Snapshot, new: &Snapshot) -> Vec<Change> {
    let mut out = vec![];
    if old.os != new.os && !old.os.is_empty() {
        out.push(Change { area: "System", kind: Kind::Changed, text: format!("{} → {}", old.os, new.os) });
    }
    if old.kernel != new.kernel && !old.kernel.is_empty() {
        out.push(Change { area: "System", kind: Kind::Changed, text: format!("kernel {} → {}", old.kernel, new.kernel) });
    }
    set_diff("Listening ports", &old.ports, &new.ports, &mut out);
    set_diff("Running services", &old.services, &new.services, &mut out);
    set_diff("Scheduled tasks", &old.cron, &new.cron, &mut out);
    set_diff("Users", &old.users, &new.users, &mut out);
    set_diff("Containers", &old.containers, &new.containers, &mut out);
    set_diff("pm2", &old.pm2, &new.pm2, &mut out);
    let op: BTreeMap<&String, &String> = old.packages.iter().map(|(a, b)| (a, b)).collect();
    let np: BTreeMap<&String, &String> = new.packages.iter().map(|(a, b)| (a, b)).collect();
    for (name, ver) in &np {
        match op.get(name) {
            None => out.push(Change { area: "Packages", kind: Kind::Added, text: format!("{name} {ver}") }),
            Some(v) if v != ver => out.push(Change { area: "Packages", kind: Kind::Changed, text: format!("{name} {v} → {ver}") }),
            _ => {}
        }
    }
    for (name, ver) in &op {
        if !np.contains_key(name) {
            out.push(Change { area: "Packages", kind: Kind::Removed, text: format!("{name} {ver}") });
        }
    }
    let oc: BTreeMap<&String, &String> = old.certs.iter().map(|(a, b)| (a, b)).collect();
    for (name, exp) in &new.certs {
        match oc.get(name) {
            None => out.push(Change { area: "Certificates", kind: Kind::Added, text: format!("{name} until {exp}") }),
            Some(e) if *e != exp => out.push(Change { area: "Certificates", kind: Kind::Changed, text: format!("{name} renewed, now until {exp}") }),
            _ => {}
        }
    }
    for (name, _) in &old.certs {
        if !new.certs.iter().any(|(n, _)| n == name) {
            out.push(Change { area: "Certificates", kind: Kind::Removed, text: name.clone() });
        }
    }
    let od: BTreeMap<&String, u32> = old.disks.iter().map(|(m, u, _)| (m, *u)).collect();
    for (mount, used, size) in &new.disks {
        match od.get(mount) {
            None => out.push(Change { area: "Disks", kind: Kind::Added, text: format!("{mount} ({size}, {used}% used)") }),
            Some(u) if used.abs_diff(*u) >= 5 => out.push(Change { area: "Disks", kind: Kind::Changed, text: format!("{mount} {u}% → {used}% used") }),
            _ => {}
        }
    }
    for (mount, _, _) in &old.disks {
        if !new.disks.iter().any(|(m, _, _)| m == mount) {
            out.push(Change { area: "Disks", kind: Kind::Removed, text: mount.clone() });
        }
    }
    out
}

pub fn versus(a: &Snapshot, b: &Snapshot) -> Vec<Change> {
    let plain = |s: &Snapshot| Snapshot { disks: vec![], certs: vec![], ..s.clone() };
    diff(&plain(a), &plain(b))
}

fn dir() -> PathBuf {
    let d = model::data_dir().join("inventory");
    let _ = std::fs::create_dir_all(&d);
    crate::secure::restrict_dir(&d);
    d
}

fn path(host_id: &str) -> Option<PathBuf> {
    host_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-').then(|| dir().join(format!("{host_id}.json")))
}

pub fn load(host_id: &str) -> Vec<Snapshot> {
    let Some(p) = path(host_id) else { return vec![] };
    std::fs::read_to_string(p).ok().and_then(|t| crate::secure::open(&t).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(host_id: &str, list: &[Snapshot]) -> Result<()> {
    let Some(p) = path(host_id) else { bail!("bad host id") };
    let sealed = crate::secure::seal(&serde_json::to_string(list)?)?;
    crate::secure::write_private(&p, sealed.as_bytes())?;
    Ok(())
}

pub fn rename(from: &str, to: &str) {
    if let (Some(a), Some(b)) = (path(from), path(to)) {
        if a.exists() && !b.exists() {
            let _ = std::fs::rename(a, b);
        }
    }
}

pub fn forget(host_id: &str) {
    if let Some(p) = path(host_id) {
        let _ = std::fs::remove_file(p);
    }
}

pub async fn collect(h: &SshHandle) -> Result<Snapshot> {
    let r = ssh::exec(h, SCRIPT, Duration::from_secs(90), None).await?;
    if !r.stdout.contains("@@os") {
        bail!("the server did not answer the scan: {}", r.stderr.trim());
    }
    Ok(parse(&r.stdout))
}

pub async fn scan(host: &Host, vault: &Vault) -> Result<(Snapshot, Option<Snapshot>)> {
    let c = ssh::connect(host, vault).await?;
    let snap = collect(&c.handle).await?;
    let mut list = load(&host.id);
    let prev = list.last().cloned();
    list.push(snap.clone());
    if list.len() > KEEP {
        let extra = list.len() - KEEP;
        list.drain(..extra);
    }
    save(&host.id, &list)?;
    Ok((snap, prev))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_servers_are_compared_without_their_disks() {
        let a = Snapshot { os: "Ubuntu 24.04".into(), disks: vec![("/".into(), 10, "40 GB".into())], packages: vec![("nginx".into(), "1.24".into()), ("redis".into(), "7".into())], ..Default::default() };
        let b = Snapshot { os: "Debian 12".into(), disks: vec![("/".into(), 90, "80 GB".into())], packages: vec![("nginx".into(), "1.22".into())], certs: vec![("x".into(), "y".into())], ..Default::default() };
        let found: Vec<String> = versus(&a, &b).into_iter().map(|c| c.text).collect();
        assert_eq!(found, ["Ubuntu 24.04 → Debian 12", "nginx 1.24 → 1.22", "redis 7"]);
    }

    const SAMPLE: &str = "@@os\nUbuntu 24.04.1 LTS\n@@kernel\n6.8.0-45-generic\n@@uptime\nup 3 days\n@@services\nnginx\ncron\nssh\n@@ports\ntcp 0.0.0.0:22 sshd\ntcp 0.0.0.0:80 nginx\n@@cron\n0 3 * * * /root/backup.sh\ncron.d: certbot\n@@users\nroot\ndeploy\n@@packages\nnginx 1.24.0-2\nopenssl 3.0.13\n@@certs\nexample.com|Mar  1 12:00:00 2027 GMT\n@@disks\n/ 42% 41152736\n@@containers\nweb nginx:1\n@@pm2\n[{\"name\":\"api\",\"pm_id\":0,\"monit\":{},\"pm2_env\":{\"status\":\"online\"}}]\n";

    #[test]
    fn parses_a_scan() {
        let s = parse(SAMPLE);
        assert_eq!(s.os, "Ubuntu 24.04.1 LTS");
        assert_eq!(s.services, ["cron", "nginx", "ssh"]);
        assert_eq!(s.ports.len(), 2);
        assert_eq!(s.packages[0], ("nginx".to_string(), "1.24.0-2".to_string()));
        assert_eq!(s.certs[0], ("example.com".to_string(), "Mar 1 12:00:00 2027 GMT".to_string()));
        assert_eq!(s.disks[0].0, "/");
        assert_eq!(s.disks[0].1, 42);
        assert_eq!(s.pm2, ["api (online)"]);
        assert!(cert_days(&s.certs[0].1).is_some());
    }

    #[test]
    fn finds_what_changed() {
        let old = parse(SAMPLE);
        let mut new = old.clone();
        new.ports.push("tcp 127.0.0.1:6379 redis-server".into());
        new.services.retain(|s| s != "cron");
        new.packages[0].1 = "1.26.0-1".into();
        new.disks[0].1 = 61;
        let d = diff(&old, &new);
        assert!(d.iter().any(|c| c.area == "Listening ports" && c.kind == Kind::Added && c.text.contains("6379")));
        assert!(d.iter().any(|c| c.area == "Running services" && c.kind == Kind::Removed && c.text == "cron"));
        assert!(d.iter().any(|c| c.area == "Packages" && c.kind == Kind::Changed && c.text.contains("1.24.0-2 → 1.26.0-1")));
        assert!(d.iter().any(|c| c.area == "Disks" && c.text.contains("42% → 61%")));
        assert!(diff(&old, &old).is_empty());
    }
}
