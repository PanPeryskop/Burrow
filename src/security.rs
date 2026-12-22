use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{Host, SshKey, Vault};
use crate::ssh;
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::RichText;
use egui_phosphor::regular as icon;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub password_login: Option<bool>,
    pub root_login: Option<String>,
    pub ssh_port: u16,
    pub firewall: String,
    pub fail2ban: String,
    pub auto_updates: String,
    pub manager: String,
    pub updates: u32,
    pub security_updates: u32,
    pub reboot: bool,
    pub sudo: bool,
    pub keys: u32,
    pub ports: Vec<Port>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub udp: bool,
    pub number: u16,
    pub program: String,
    pub open: bool,
}

const PRIVATE_PORTS: [u16; 20] = [1433, 1521, 2049, 2375, 2379, 3306, 5432, 5672, 5984, 6379, 7000, 8086, 9042, 9092, 9200, 9300, 11211, 15672, 27017, 33060];

impl Port {
    pub fn parse(v: &str) -> Option<Port> {
        let mut it = v.splitn(3, '|');
        let udp = it.next()? == "udp";
        let number: u16 = it.next()?.parse().ok()?;
        let program = it.next().unwrap_or("").to_string();
        let private = PRIVATE_PORTS.contains(&number) || (udp && (number == 68 || number == 546 || number == 5353 || number >= 32768));
        Some(Port { udp, number, program, open: !private })
    }

    pub fn label(&self) -> String {
        let program = if self.program.is_empty() { String::new() } else { format!("  {}", self.program) };
        format!("{}{}{program}", self.number, if self.udp { " (UDP)" } else { "" })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub ok: bool,
    pub critical: bool,
    pub title: String,
    pub detail: String,
    pub fix: Option<Fix>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    KeysOnly,
    NoRootPassword,
    Firewall,
    Fail2ban,
    AutoUpdates,
    Update,
    Reboot,
}

impl Fix {
    pub fn label(self) -> &'static str {
        match self {
            Fix::KeysOnly => "Allow only keys",
            Fix::NoRootPassword => "Block root passwords",
            Fix::Firewall => "Enable firewall",
            Fix::Fail2ban => "Install fail2ban",
            Fix::AutoUpdates => "Enable auto-updates",
            Fix::Update => "Install updates",
            Fix::Reboot => "Restart server",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Fix::KeysOnly => "Burrow turns off password logins for SSH, then checks it can still log in with your key. If it can't, it puts the old setting back.",
            Fix::NoRootPassword => "root can still log in with a key, but not with a password. Burrow checks it can still log in afterwards and puts the old setting back if not.",
            Fix::Firewall => "Burrow installs ufw if needed, keeps SSH and the ports you tick below reachable, and blocks the rest. Ports published by Docker stay open, because Docker goes around this firewall. If it can't log in afterwards, it turns the firewall off again.",
            Fix::Fail2ban => "fail2ban blocks addresses that keep guessing passwords.",
            Fix::AutoUpdates => "The server installs security updates by itself every day.",
            Fix::Update => "Installs all waiting updates. Services may restart for a moment.",
            Fix::Reboot => "The server restarts. Everything on it stops for a minute or two.",
        }
    }
}

const CHECK_CMD: &str = r#"C=$($S sshd -T 2>/dev/null)
if [ -n "$C" ]; then
  echo "pass=$(echo "$C" | awk '/^passwordauthentication /{print $2; exit}')"
  echo "kbd=$(echo "$C" | awk '/^(kbdinteractiveauthentication|challengeresponseauthentication) /{print $2; exit}')"
  echo "root=$(echo "$C" | awk '/^permitrootlogin /{print $2; exit}')"
  echo "port=$(echo "$C" | awk '/^port /{print $2; exit}')"
fi
if command -v ufw >/dev/null 2>&1; then echo "ufw=$($S ufw status 2>/dev/null | head -1 | awk '{print $2}')"; else echo "ufw=missing"; fi
if command -v fail2ban-client >/dev/null 2>&1; then echo "f2b=$(systemctl is-active fail2ban 2>/dev/null)"; else echo "f2b=missing"; fi
if command -v apt-get >/dev/null 2>&1; then
  echo "pm=apt"
  if grep -qs 'Unattended-Upgrade "1"' /etc/apt/apt.conf.d/20auto-upgrades && dpkg -s unattended-upgrades >/dev/null 2>&1; then echo "auto=on"; else echo "auto=off"; fi
  L=$(apt list --upgradable 2>/dev/null | grep upgradable)
  echo "updates=$(printf '%s' "$L" | grep -c .)"
  echo "security=$(printf '%s' "$L" | grep -ci -- -security)"
elif command -v dnf >/dev/null 2>&1; then
  echo "pm=dnf"
  echo "updates=$(dnf -q check-update 2>/dev/null | grep -cE '^[a-zA-Z0-9]')"
fi
[ -f /var/run/reboot-required ] && echo "reboot=yes"
{ [ "$(id -u)" = 0 ] || [ -n "$S" ]; } && echo "sudo=yes"
$S ss -ltunpH 2>/dev/null | awk '$5 !~ /^(127\.|\[::1\]|::1|\[::ffff:127)/ {n=split($5,a,":"); p=""; if (match($0,/"[^"]+"/)) p=substr($0,RSTART+1,RLENGTH-2); print "listen=" $1 "|" a[n] "|" p}' | sort -u
echo "keys=$(grep -cE '(^| )(ssh-|ecdsa-|sk-)' ~/.ssh/authorized_keys 2>/dev/null || echo 0)"
true"#;

pub fn parse_report(out: &str) -> Report {
    let mut r = Report { ssh_port: 22, ..Default::default() };
    for line in out.lines() {
        let Some((k, v)) = line.trim().split_once('=') else { continue };
        let v = v.trim();
        match k {
            "pass" => r.password_login = Some(v == "yes" || r.password_login == Some(true)),
            "kbd" if v == "yes" => r.password_login = Some(true),
            "root" => r.root_login = Some(v.to_string()),
            "port" => r.ssh_port = v.parse().unwrap_or(22),
            "ufw" => r.firewall = v.to_string(),
            "f2b" => r.fail2ban = v.to_string(),
            "pm" => r.manager = v.to_string(),
            "auto" => r.auto_updates = v.to_string(),
            "updates" => r.updates = v.parse().unwrap_or(0),
            "security" => r.security_updates = v.parse().unwrap_or(0),
            "reboot" => r.reboot = v == "yes",
            "sudo" => r.sudo = v == "yes",
            "listen" => {
                if let Some(p) = Port::parse(v).filter(|p| !r.ports.iter().any(|x| x.udp == p.udp && x.number == p.number)) {
                    r.ports.push(p);
                }
            }
            "keys" => r.keys = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    r
}

pub fn uses_key(h: &Host) -> bool {
    !h.key_id.is_empty() || h.use_agent
}

pub fn findings(r: &Report, h: &Host) -> Vec<Finding> {
    let mut v = vec![];
    let f = |ok: bool, critical: bool, title: &str, detail: &str, fix: Option<Fix>| Finding { ok, critical: !ok && critical, title: title.into(), detail: detail.into(), fix: if ok { None } else { fix } };
    let apt = r.manager == "apt";
    match r.password_login {
        Some(on) => {
            let can = uses_key(h) && r.keys > 0;
            let detail = if on && !can { "Log in with a key first (Security > Keys > Install on server), then Burrow can turn passwords off." } else { "Anyone who guesses a password could get in. Keys can't be guessed." };
            v.push(f(!on, true, if on { "Logging in with a password is allowed" } else { "Only keys can log in" }, detail, can.then_some(Fix::KeysOnly)));
        }
        None => v.push(Finding { ok: false, critical: true, title: "Could not read the SSH settings".into(), detail: "Burrow needs sudo without a password to read them.".into(), fix: None }),
    }
    if let Some(root) = &r.root_login {
        let open = root == "yes";
        let can = !(h.username == "root" && !uses_key(h));
        let detail = if can { "The root account is the one attackers try first." } else { "The root account is the one attackers try first. Burrow logs in as root with a password, so add a key first, then it can turn this off." };
        v.push(f(!open, true, if open { "root can log in with a password" } else { "root can't log in with a password" }, detail, can.then_some(Fix::NoRootPassword)));
    }
    let fw_on = r.firewall == "active";
    v.push(f(fw_on, true, if fw_on { "The firewall is on" } else { "The firewall is off" }, "A firewall keeps ports you didn't mean to open unreachable.", apt.then_some(Fix::Firewall)));
    let f2b = r.fail2ban == "active";
    v.push(f(f2b, true, if f2b { "fail2ban is running" } else { "Nothing blocks password guessing" }, "fail2ban bans addresses that keep trying wrong passwords.", apt.then_some(Fix::Fail2ban)));
    if apt {
        let on = r.auto_updates == "on";
        v.push(f(on, false, if on { "Security updates install by themselves" } else { "Security updates don't install by themselves" }, "Most break-ins use holes that already have a fix.", Some(Fix::AutoUpdates)));
    }
    if !r.manager.is_empty() {
        let n = r.updates;
        let title = match (n, r.security_updates) {
            (0, _) => "No updates waiting".to_string(),
            (n, 0) => format!("{n} updates waiting"),
            (n, s) => format!("{n} updates waiting, {s} of them for security"),
        };
        v.push(f(n == 0, r.security_updates > 0, &title, "Updates fix bugs and security holes.", Some(Fix::Update)));
    }
    if r.reboot {
        v.push(f(false, false, "The server needs a restart", "Some updates only take effect after a restart.", Some(Fix::Reboot)));
    }
    if !r.sudo {
        for x in v.iter_mut() {
            x.fix = None;
        }
        v.push(Finding { ok: false, critical: false, title: "Burrow can't fix things on this server".into(), detail: format!("{} can't use sudo without a password. Fix things in a terminal, or allow passwordless sudo for this user.", h.username), fix: None });
    }
    v
}

fn fix_cmd(fix: Fix, r: &Report) -> String {
    let apt = "$S env DEBIAN_FRONTEND=noninteractive apt-get";
    let body = match fix {
        Fix::KeysOnly => "grep -qsE '^[[:space:]]*Include[[:space:]]+/etc/ssh/sshd_config.d' /etc/ssh/sshd_config || { echo 'This server does not read /etc/ssh/sshd_config.d' >&2; exit 3; }; printf 'PasswordAuthentication no\\nKbdInteractiveAuthentication no\\n' | $S tee /etc/ssh/sshd_config.d/10-burrow-keys.conf >/dev/null && $S sshd -t && { $S sshd -T 2>/dev/null | grep -qi '^passwordauthentication no' || { $S rm -f /etc/ssh/sshd_config.d/10-burrow-keys.conf; echo 'Another setting in /etc/ssh still allows passwords, so nothing was changed. Look for PasswordAuthentication yes in /etc/ssh/sshd_config and /etc/ssh/sshd_config.d' >&2; exit 4; }; } && { $S systemctl reload ssh 2>/dev/null || $S systemctl reload sshd; }".to_string(),
        Fix::NoRootPassword => "grep -qsE '^[[:space:]]*Include[[:space:]]+/etc/ssh/sshd_config.d' /etc/ssh/sshd_config || { echo 'This server does not read /etc/ssh/sshd_config.d' >&2; exit 3; }; printf 'PermitRootLogin prohibit-password\\n' | $S tee /etc/ssh/sshd_config.d/10-burrow-root.conf >/dev/null && $S sshd -t && { $S sshd -T 2>/dev/null | grep -qiE '^permitrootlogin (prohibit-password|without-password|no)' || { $S rm -f /etc/ssh/sshd_config.d/10-burrow-root.conf; echo 'Another setting in /etc/ssh still lets root use a password, so nothing was changed. Look for PermitRootLogin yes in /etc/ssh/sshd_config and /etc/ssh/sshd_config.d' >&2; exit 4; }; } && { $S systemctl reload ssh 2>/dev/null || $S systemctl reload sshd; }".to_string(),
        Fix::Firewall => {
            let mut rules: Vec<String> = r.ports.iter().filter(|p| p.open && (p.udp || p.number != r.ssh_port)).map(|p| format!("$S ufw allow {}/{} >/dev/null", p.number, if p.udp { "udp" } else { "tcp" })).collect();
            rules.push(format!("$S ufw allow {}/tcp >/dev/null && $S ufw --force enable", r.ssh_port));
            format!("command -v ufw >/dev/null 2>&1 || {apt} install -y -q ufw >/dev/null; {}", rules.join("; "))
        }
        Fix::Fail2ban => format!("{apt} install -y -q fail2ban && $S systemctl enable --now fail2ban"),
        Fix::AutoUpdates => format!("{apt} install -y -q unattended-upgrades && printf 'APT::Periodic::Update-Package-Lists \"1\";\\nAPT::Periodic::Unattended-Upgrade \"1\";\\n' | $S tee /etc/apt/apt.conf.d/20auto-upgrades >/dev/null"),
        Fix::Update => update_cmd(&r.manager),
        Fix::Reboot => "$S systemctl reboot || $S reboot".to_string(),
    };
    format!("{SUDO}{body}")
}

pub fn update_cmd(manager: &str) -> String {
    if manager == "dnf" {
        "$S dnf -y upgrade".into()
    } else {
        "$S env DEBIAN_FRONTEND=noninteractive apt-get update -q >/dev/null && $S env DEBIAN_FRONTEND=noninteractive apt-get -y -q -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold upgrade".into()
    }
}

fn undo_cmd(fix: Fix) -> Option<&'static str> {
    match fix {
        Fix::KeysOnly => Some("$S rm -f /etc/ssh/sshd_config.d/10-burrow-keys.conf; $S systemctl reload ssh 2>/dev/null || $S systemctl reload sshd"),
        Fix::NoRootPassword => Some("$S rm -f /etc/ssh/sshd_config.d/10-burrow-root.conf; $S systemctl reload ssh 2>/dev/null || $S systemctl reload sshd"),
        Fix::Firewall => Some("$S ufw --force disable"),
        _ => None,
    }
}

pub fn upgraded(out: &str) -> Option<u32> {
    for line in out.lines() {
        if let Some(i) = line.find(" upgraded,") {
            return line[..i].trim().rsplit(' ').next()?.parse().ok();
        }
        if line.trim() == "Nothing to do." || line.contains("Nothing to do.") {
            return Some(0);
        }
    }
    None
}

pub async fn check(host: Host, vault: Vault) -> Result<Report> {
    let out = job::sh(&host, &vault, &format!("{SUDO}{CHECK_CMD}"), 60).await?;
    Ok(parse_report(&out.stdout))
}

pub async fn change_safely(host: &Host, vault: &Vault, cmd: &str, undo: Option<&str>, wait: Duration) -> Result<ssh::ExecResult> {
    let c = job::connect(host, vault).await?;
    let out = ssh::exec(&c.handle, cmd, wait, None).await?;
    let back = || async {
        if let Some(undo) = undo {
            let _ = ssh::exec(&c.handle, &format!("{SUDO}{undo}"), Duration::from_secs(60), None).await;
        }
    };
    if out.exit_code != Some(0) {
        back().await;
        let e = if out.stderr.trim().is_empty() { out.stdout.trim().to_string() } else { out.stderr.trim().to_string() };
        bail!("{}", if e.is_empty() { "The server refused the change without saying why".into() } else { e.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n") });
    }
    if undo.is_some() {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Err(e) = tokio::time::timeout(Duration::from_secs(25), ssh::connect(host, vault)).await.map_err(|_| anyhow!("timed out")).and_then(|r| r) {
            back().await;
            bail!("Burrow could not log in again after the change ({e}), so it put the old setting back.");
        }
    }
    Ok(out)
}

pub async fn apply(host: Host, vault: Vault, fix: Fix, r: Report) -> Result<String> {
    if fix == Fix::Firewall && r.ports.is_empty() {
        bail!("Burrow could not list the open ports, so it did not turn the firewall on. Check the server again first.");
    }
    if fix == Fix::Reboot {
        let c = job::connect(&host, &vault).await?;
        let _ = ssh::exec(&c.handle, &fix_cmd(fix, &r), Duration::from_secs(60), None).await;
        return Ok("The server is restarting.".into());
    }
    let out = change_safely(&host, &vault, &fix_cmd(fix, &r), undo_cmd(fix), Duration::from_secs(1800)).await?;
    Ok(match fix {
        Fix::Update => match upgraded(&out.stdout) {
            Some(0) => "Everything was already up to date.".into(),
            Some(n) => format!("Installed {n} updates."),
            None => "Updates installed.".into(),
        },
        _ => "Done.".into(),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthKey {
    pub line: String,
    pub blob: String,
    pub kind: String,
    pub comment: String,
    pub fingerprint: String,
}

pub fn parse_authorized(text: &str) -> Vec<AuthKey> {
    let mut v = vec![];
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        let Some(i) = words.iter().position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-")) else { continue };
        let Some(blob) = words.get(i + 1) else { continue };
        let key_text = format!("{} {}", words[i], blob);
        let fingerprint = russh::keys::PublicKey::from_openssh(&key_text).map(|k| k.fingerprint(russh::keys::HashAlg::Sha256).to_string()).unwrap_or_default();
        v.push(AuthKey { line: t.to_string(), blob: blob.to_string(), kind: words[i].to_string(), comment: words[i + 2..].join(" "), fingerprint });
    }
    v
}

pub fn key_blob(public_key: &str) -> Option<String> {
    let words: Vec<&str> = public_key.split_whitespace().collect();
    let i = words.iter().position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-"))?;
    words.get(i + 1).map(|s| s.to_string())
}

pub fn safe_blob(b: &str) -> bool {
    !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}

pub fn remove_key_cmd(blob: &str) -> Result<String> {
    if !safe_blob(blob) {
        bail!("That key looks odd, so Burrow won't touch it");
    }
    Ok(format!("umask 077; F=$(readlink -f ~/.ssh/authorized_keys) && cp -p \"$F\" \"$F.burrow-bak\" && {{ grep -vF '{blob}' \"$F\" > \"$F.burrow-new\"; [ $? -le 1 ]; }} && chmod 600 \"$F.burrow-new\" && mv -f \"$F.burrow-new\" \"$F\""))
}

pub async fn read_keys(host: Host, vault: Vault) -> Result<Vec<AuthKey>> {
    let out = job::sh(&host, &vault, "cat ~/.ssh/authorized_keys 2>/dev/null; true", 30).await?;
    Ok(parse_authorized(&out.stdout))
}

#[derive(Clone, Debug)]
pub struct Rotated {
    pub host_id: String,
    pub result: std::result::Result<(), String>,
}

pub async fn rotate(hosts: Vec<Host>, vault: Vault, old: SshKey) -> Result<Vec<Rotated>> {
    let old_blob = key_blob(&old.public_key).ok_or_else(|| anyhow!("The old key has no public part"))?;
    let kind = old.public_key.split_whitespace().next().unwrap_or("ssh-ed25519");
    let kind = if kind.contains("rsa") { "rsa" } else if kind.contains("ecdsa") { "ecdsa" } else { "ed25519" };
    let name = format!("{} {}", old.name, crate::clock::text("%Y-%m-%d"));
    let new = tokio::task::spawn_blocking(move || ssh::generate_key(&name, kind)).await??;
    Vault::change(|v| {
        v.keys.push(new.clone());
        Ok(())
    })?;
    let mut cur = vault.clone();
    cur.keys.push(new.clone());
    let mut out = vec![];
    for h in hosts {
        let r: Result<()> = async {
            let c = job::connect(&h, &cur).await?;
            let r = ssh::install_public_key(&c.handle, &new.public_key).await?;
            if r.exit_code != Some(0) {
                bail!("Could not add the new key: {}", r.stderr.trim());
            }
            let mut h2 = h.clone();
            h2.key_id = new.id.clone();
            let c2 = tokio::time::timeout(Duration::from_secs(25), ssh::key_only(ssh::connect(&h2, &cur))).await.map_err(|_| anyhow!("The new key did not work in time, so the old one stays"))?.map_err(|e| anyhow!("The new key did not work, so the old one stays: {e}"))?;
            Vault::change(|v| {
                if !v.keys.iter().any(|k| k.id == new.id) {
                    v.keys.push(new.clone());
                }
                if let Some(x) = v.hosts.iter_mut().find(|x| x.id == h.id && x.key_id == old.id) {
                    x.key_id = new.id.clone();
                }
                Ok(())
            })?;
            if let Some(x) = cur.hosts.iter_mut().find(|x| x.id == h.id) {
                x.key_id = new.id.clone();
            }
            let r = ssh::exec(&c2.handle, &remove_key_cmd(&old_blob)?, Duration::from_secs(20), None).await?;
            if r.exit_code != Some(0) {
                bail!("The new key works, but the old one could not be removed: {}", r.stderr.trim());
            }
            Ok(())
        }
        .await;
        out.push(Rotated { host_id: h.id.clone(), result: r.map_err(|e| e.to_string()) });
    }
    Ok(out)
}

#[derive(Default)]
pub struct SecurityState {
    filter: String,
    order: Option<(std::time::Instant, String, usize, Vec<usize>)>,
    opened: std::collections::HashSet<String>,
    pub reports: HashMap<String, Job<Report>>,
    last: HashMap<String, std::result::Result<Report, String>>,
    pub fixing: HashMap<String, (Fix, Job<String>)>,
    pub confirm: Option<(String, Fix, Report)>,
    pub keys: HashMap<String, Job<Vec<AuthKey>>>,
    pub remove: Option<(String, AuthKey)>,
    pub removing: Option<(String, Job<String>)>,
    pub update_all: Option<Job<Vec<(String, std::result::Result<String, String>)>>>,
    pub confirm_all: bool,
    pub stop_updates: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub rotate: Option<String>,
    pub rotating: Option<Job<Vec<Rotated>>>,
}

fn host_of(app: &App, id: &str) -> Option<Host> {
    app.vault.host_by_id(id).cloned()
}

fn start_check(app: &mut App, id: &str) {
    let Some(h) = host_of(app, id) else { return };
    let vault = app.vault.clone();
    recheck(app, id).start(&app.shared.rt, &app.shared.ctx, check(h, vault));
}

fn recheck(app: &mut App, id: &str) -> Job<Report> {
    let st = &mut app.pages.security;
    let job = st.reports.entry(id.to_string()).or_default().clone();
    if let Some(r) = job.result() {
        st.last.insert(id.to_string(), r);
    }
    job
}

fn latest(app: &App, id: &str) -> Option<std::result::Result<Report, String>> {
    let st = &app.pages.security;
    let job = st.reports.get(id)?;
    job.result().or_else(|| st.last.get(id).filter(|_| job.running()).cloned())
}

fn problems(app: &App, h: &Host) -> Option<(usize, bool)> {
    let r = latest(app, &h.id)?.ok()?;
    let list = findings(&r, h);
    Some((list.iter().filter(|f| !f.ok).count(), list.iter().any(|f| f.critical)))
}

fn in_order(app: &mut App) -> Vec<usize> {
    let (filter, count) = (app.pages.security.filter.clone(), app.vault.hosts.len());
    if let Some((at, f, n, list)) = &app.pages.security.order {
        if at.elapsed() < Duration::from_secs(1) && *f == filter && *n == count {
            return list.clone();
        }
    }
    let rank = |h: &Host| match (problems(app, h), latest(app, &h.id)) {
        (Some((n, critical)), _) if n > 0 => !critical as u8,
        (_, Some(Err(_))) => 2,
        (Some(_), _) => 4,
        _ => 3,
    };
    let mut list: Vec<(u8, usize)> = app.vault.hosts.iter().enumerate().filter(|(_, h)| h.matches(&filter)).map(|(i, h)| (rank(h), i)).collect();
    list.sort();
    let list: Vec<usize> = list.into_iter().map(|x| x.1).collect();
    app.pages.security.order = Some((std::time::Instant::now(), filter, count, list.clone()));
    list
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    {
        crate::pages::head(app, ui, "Checks how each server is protected and fixes what's missing in one click. Burrow makes sure it can still log in after every change.", |app, ui| {
            let busy = app.pages.security.update_all.as_ref().is_some_and(|j| j.running());
            let check = ui.add_enabled(!app.vault.hosts.is_empty(), kit::primary_button(&format!("{}  Check all", icon::SHIELD_CHECK))).clicked();
            if ui.add_enabled(!busy && !app.vault.hosts.is_empty(), egui::Button::new("Update all servers...")).clicked() {
                app.pages.security.confirm_all = true;
            }
            if check {
                let ids: Vec<String> = app.vault.hosts.iter().map(|h| h.id.clone()).collect();
                for id in ids {
                    start_check(app, &id);
                }
            }
        });
    }
    let count = app.vault.hosts.len();
    let mut check_ids = vec![];
    let mut read_keys_for = None;
    let mut manage = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        update_all_ui(app, ui);
        keys_card(app, ui);
        ui.add_space(8.0);
        if count > 5 {
            ui.add(kit::field(&mut app.pages.security.filter).hint_text("\u{E30C} Find a server").desired_width(260.0));
            ui.add_space(6.0);
        }
        for i in in_order(app) {
            let Some(id) = app.vault.hosts.get(i).map(|h| egui::Id::unique(("security-card", &h.id))) else { continue };
            kit::only_near(ui, id, |ui| {
                let h = &app.vault.hosts[i].clone();
                let job = app.pages.security.reports.get(&h.id).cloned();
                let mut fine = false;
                kit::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        kit::avatar(ui, &h.initials(), kit::host_color(h), 28.0);
                        ui.label(RichText::new(h.display_name()).strong().color(pal::TEXT()));
                        if h.production {
                            kit::prod_badge(ui);
                        }
                        let narrow = ui.available_width() < 700.0;
                        let named = |mark: &str, text: &str| if narrow { mark.to_string() } else { format!("{mark}  {text}") };
                        let summary = problems(app, h).map(|p| p.0);
                        fine = summary == Some(0);
                        match summary {
                            Some(0) => {
                                ui.label(RichText::new(format!("{}  All good", icon::CHECK_CIRCLE)).color(pal::OK()));
                            }
                            Some(n) => {
                                ui.label(RichText::new(format!("{}  {n} to look at", icon::WARNING)).color(pal::WARN()));
                            }
                            None => {}
                        }
                        if fine {
                            let open = app.pages.security.opened.contains(&h.id);
                            if ui.link(if open { "Hide details" } else { "Show details" }).clicked() && !app.pages.security.opened.remove(&h.id) {
                                app.pages.security.opened.insert(h.id.clone());
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let running = job.as_ref().is_some_and(|j| j.running());
                            if running {
                                ui.spinner();
                            } else if ui.button(if job.is_some() { "Check again" } else { "Check" }).clicked() {
                                check_ids.push(h.id.clone());
                            }
                            if ui.button(named(icon::USERS, "Users")).on_hover_text("Users, sudo and SSH keys on this server").clicked() {
                                manage = Some((h.clone(), crate::access::Tab::Users));
                            }
                            if ui.button(named(icon::WALL, "Firewall")).on_hover_text("See, add and remove firewall rules").clicked() {
                                manage = Some((h.clone(), crate::access::Tab::Firewall));
                            }
                            if ui.button(named(icon::KEY, "My keys")).on_hover_text("Keys that can log in as the user Burrow uses. Works without sudo.").clicked() {
                                read_keys_for = Some(h.id.clone());
                            }
                        });
                    });
                    if let Some(Err(e)) = latest(app, &h.id) {
                        ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
                    }
                    if let Some(Ok(r)) = latest(app, &h.id).filter(|_| !fine || app.pages.security.opened.contains(&h.id)) {
                        findings_ui(app, ui, h, &r);
                    }
                    authorized_ui(app, ui, h);
                });
            });
            ui.add_space(6.0);
        }
        if count == 0 {
            ui.label(RichText::new("Add a server first.").color(pal::MUTED()));
        }
    });
    for id in check_ids {
        start_check(app, &id);
    }
    if let Some((h, tab)) = manage {
        crate::access::open(app, &h, tab);
    }
    if let Some(id) = read_keys_for {
        if let Some(h) = host_of(app, &id) {
            let vault = app.vault.clone();
            let job = app.pages.security.keys.entry(id).or_default().clone();
            job.start(&app.shared.rt, &app.shared.ctx, read_keys(h, vault));
        }
    }
    dialogs(app, ui.ctx());
}

fn findings_ui(app: &mut App, ui: &mut egui::Ui, h: &Host, r: &Report) {
    let fixing = app.pages.security.fixing.get(&h.id).cloned();
    let busy = fixing.as_ref().is_some_and(|(_, j)| j.running()) || app.pages.security.reports.get(&h.id).is_some_and(|j| j.running());
    for f in findings(r, h) {
        ui.horizontal(|ui| {
            let (mark, color) = if f.ok {
                (icon::CHECK_CIRCLE, pal::OK())
            } else if f.critical {
                (icon::SHIELD_WARNING, pal::DANGER())
            } else {
                (icon::WARNING, pal::WARN())
            };
            ui.label(RichText::new(mark).color(color));
            ui.vertical(|ui| {
                ui.label(RichText::new(&f.title).color(pal::TEXT()));
                if !f.ok {
                    ui.label(RichText::new(&f.detail).size(11.5).color(pal::MUTED()));
                }
            });
            if let Some(fix) = f.fix {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(fix.label()).min_size(egui::Vec2::new(152.0, 26.0))).clicked() {
                        app.pages.security.confirm = Some((h.id.clone(), fix, r.clone()));
                    }
                });
            }
        });
    }
    if let Some((fix, j)) = fixing {
        if j.running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{}...", fix.label())).color(pal::ACCENT()));
            });
        }
        match j.result() {
            Some(Ok(m)) => {
                ui.label(RichText::new(format!("{}: {m}", fix.label())).size(12.5).color(pal::OK()));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("{}: {e}", fix.label())).size(12.5).color(pal::DANGER()));
            }
            None => {}
        }
    }
}

fn authorized_ui(app: &mut App, ui: &mut egui::Ui, h: &Host) {
    let Some(job) = app.pages.security.keys.get(&h.id).cloned() else { return };
    ui.add_space(4.0);
    ui.label(RichText::new("Keys that can log in as this user").strong().size(12.5).color(pal::TEXT()));
    if job.running() {
        ui.spinner();
        return;
    }
    match job.result() {
        Some(Err(e)) => {
            ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
        }
        Some(Ok(list)) => {
            if list.is_empty() {
                ui.label(RichText::new("No keys: only passwords work for this user.").size(12.0).color(pal::MUTED()));
            }
            let used = app.vault.keys.iter().find(|k| k.id == h.key_id).and_then(|k| key_blob(&k.public_key));
            for k in list {
                let known = app.vault.keys.iter().find(|x| key_blob(&x.public_key).as_deref() == Some(k.blob.as_str()));
                ui.horizontal(|ui| {
                    let (text, color) = match known {
                        Some(x) => (format!("{}  {} (one of your keys)", icon::KEY, x.name), pal::TEXT()),
                        None => (format!("{}  Unknown key {}", icon::QUESTION, if k.comment.is_empty() { k.kind.clone() } else { k.comment.clone() }), pal::WARN()),
                    };
                    ui.label(RichText::new(text).size(12.5).color(color)).on_hover_text(&k.fingerprint);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if used.as_deref() == Some(k.blob.as_str()) {
                            ui.label(RichText::new("Burrow logs in with this one").size(11.5).color(pal::MUTED()));
                        } else if crate::ui::small_button(ui, "Remove").clicked() {
                            app.pages.security.remove = Some((h.id.clone(), k.clone()));
                        }
                    });
                });
            }
        }
        None => {}
    }
    if let Some((hid, job)) = &app.pages.security.removing {
        if *hid == h.id {
            match job.result() {
                Some(Ok(m)) => {
                    ui.label(RichText::new(m).size(12.0).color(pal::OK()));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
                None => {}
            }
        }
    }
}

fn keys_card(app: &mut App, ui: &mut egui::Ui) {
    if app.vault.keys.is_empty() {
        return;
    }
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(format!("{}  Replace a key everywhere", icon::KEY)).strong().color(pal::TEXT()));
        ui.label(RichText::new("If a key may have leaked or is old, Burrow makes a new one, puts it on every server that uses the old key, checks it works and only then removes the old one.").size(12.0).color(pal::MUTED()));
        for k in app.vault.keys.clone() {
            let users = app.vault.hosts.iter().filter(|h| h.key_id == k.id).count();
            if users == 0 {
                continue;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}  used by {users} server{}", k.name, if users == 1 { "" } else { "s" })).color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = app.pages.security.rotating.as_ref().is_some_and(|j| j.running());
                    if ui.add_enabled(!busy, egui::Button::new("Replace")).clicked() {
                        app.pages.security.rotate = Some(k.id.clone());
                    }
                });
            });
        }
        if let Some(job) = &app.pages.security.rotating {
            if job.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Replacing the key on each server...");
                });
            }
            match job.result() {
                Some(Ok(list)) => {
                    for r in list {
                        let name = app.vault.host_by_id(&r.host_id).map(|h| h.display_name()).unwrap_or_default();
                        match r.result {
                            Ok(()) => ui.label(RichText::new(format!("{}  {name}: new key in use, old key removed", icon::CHECK_CIRCLE)).size(12.5).color(pal::OK())),
                            Err(e) => ui.label(RichText::new(format!("{}  {name}: {e}", icon::WARNING)).size(12.5).color(pal::DANGER())),
                        };
                    }
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
                None => {}
            }
        }
    });
}

fn update_all_ui(app: &mut App, ui: &mut egui::Ui) {
    let Some(job) = app.pages.security.update_all.clone() else { return };
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Updating all servers").strong().color(pal::TEXT()));
            if job.running() {
                ui.spinner();
                ui.label(RichText::new("one at a time, production servers last").size(12.0).color(pal::MUTED()));
                if crate::ui::small_button(ui, "Stop").on_hover_text("Servers that were not started yet are left alone").clicked() {
                    app.pages.security.stop_updates.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !job.running() && crate::ui::small_button(ui, icon::X).clicked() {
                    app.pages.security.update_all = None;
                }
            });
        });
        if let Some(r) = job.result() {
            match r {
                Ok(list) => {
                    for (name, res) in list {
                        match res {
                            Ok(m) => ui.label(RichText::new(format!("{}  {name}: {m}", icon::CHECK_CIRCLE)).size(12.5).color(pal::OK())),
                            Err(e) => ui.label(RichText::new(format!("{}  {name}: {e}", icon::WARNING)).size(12.5).color(pal::DANGER())),
                        };
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(pal::DANGER()));
                }
            }
        }
    });
    ui.add_space(8.0);
}

pub async fn update_all(mut hosts: Vec<Host>, vault: Vault, stop: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Result<Vec<(String, std::result::Result<String, String>)>> {
    hosts.sort_by_key(|h| h.production);
    let mut out: Vec<(String, std::result::Result<String, String>)> = vec![];
    let mut halted: Option<String> = None;
    for h in hosts {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            halted.get_or_insert_with(|| "you stopped the updates".into());
        }
        if let Some(why) = &halted {
            out.push((h.display_name(), Err(format!("not updated, because {why}"))));
            continue;
        }
        let ready: Result<Report> = async {
            let rep = check(h.clone(), vault.clone()).await?;
            if !rep.sudo {
                bail!("skipped: it needs sudo without a password");
            }
            if rep.manager.is_empty() {
                bail!("skipped: Burrow updates only apt and dnf systems");
            }
            Ok(rep)
        }
        .await;
        let rep = match ready {
            Ok(r) => r,
            Err(e) => {
                out.push((h.display_name(), Err(e.to_string())));
                continue;
            }
        };
        let r: Result<String> = async {
            let msg = apply(h.clone(), vault.clone(), Fix::Update, rep).await?;
            let after = check(h.clone(), vault.clone()).await.map_err(|e| anyhow!("{msg} But the server does not answer any more: {e}"))?;
            Ok(if after.reboot { format!("{msg} It needs a restart.") } else { msg })
        }
        .await;
        if r.is_err() {
            halted = Some(format!("the update of {} failed", h.display_name()));
        }
        out.push((h.display_name(), r.map_err(|e| e.to_string())));
    }
    Ok(out)
}

fn dialogs(app: &mut App, ctx: &egui::Context) {
    if let Some((id, fix, mut report)) = app.pages.security.confirm.take() {
        let Some(h) = host_of(app, &id) else { return };
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-fix", |ui| {
            kit::heading(ui, &format!("{} on {}", fix.label(), h.display_name()));
            ui.add_space(4.0);
            ui.label(fix.explain());
            if fix == Fix::Firewall {
                ui.add_space(6.0);
                ui.label(RichText::new("Keep reachable from outside:").strong().color(pal::TEXT()));
                ui.label(RichText::new(format!("{} (SSH, always)", report.ssh_port)).color(pal::MUTED()));
                let ssh_port = report.ssh_port;
                for p in report.ports.iter_mut().filter(|p| p.udp || p.number != ssh_port) {
                    let label = p.label();
                    ui.checkbox(&mut p.open, label);
                }
                ui.label(RichText::new("Databases and other internal services start unticked.").size(12.0).color(pal::MUTED()));
            }
            if h.production {
                ui.label(RichText::new("This is a production server.").color(pal::DANGER()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button(fix.label())).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            let report = report.clone();
            let job: Job<String> = Job::default();
            let vault = app.vault.clone();
            let (h2, v2, check_job) = (h.clone(), vault.clone(), recheck(app, &id));
            let (rt, ctx2) = (app.shared.rt.clone(), app.shared.ctx.clone());
            job.start(&app.shared.rt, &app.shared.ctx, async move {
                let r = apply(h2.clone(), v2.clone(), fix, report).await;
                if fix != Fix::Reboot {
                    check_job.start(&rt, &ctx2, check(h2, v2));
                }
                r
            });
            app.pages.security.fixing.insert(id.clone(), (fix, job));
        }
        if answer.is_none() {
            app.pages.security.confirm = Some((id, fix, report));
        }
    }
    if let Some((id, key)) = app.pages.security.remove.clone() {
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-remove-key", |ui| {
            kit::heading(ui, "Remove key");
            ui.add_space(4.0);
            ui.label(format!("Whoever has this key can no longer log in. Burrow keeps a copy of the old list in ~/.ssh/authorized_keys.burrow-bak.\n\n{} {}", key.kind, key.comment));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::danger_button("Remove")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            if let Some(h) = host_of(app, &id) {
                let vault = app.vault.clone();
                let list_job = app.pages.security.keys.entry(id.clone()).or_default().clone();
                let (rt, ctx2) = (app.shared.rt.clone(), app.shared.ctx.clone());
                let job = Job::default();
                job.start(&app.shared.rt, &app.shared.ctx, async move {
                    job::sh_ok(&h, &vault, &remove_key_cmd(&key.blob)?, 30).await?;
                    list_job.start(&rt, &ctx2, read_keys(h, vault));
                    Ok("Key removed.".to_string())
                });
                app.pages.security.removing = Some((id, job));
            }
        }
        if answer.is_some() {
            app.pages.security.remove = None;
        }
    }
    if app.pages.security.confirm_all {
        let mut answer = None;
        crate::changes_page::modal(ctx, "security-update-all", |ui| {
            kit::heading(ui, "Update all servers");
            ui.add_space(4.0);
            let prod = app.vault.hosts.iter().filter(|h| h.production).count();
            ui.label(format!("Burrow installs waiting updates on all {} servers, one at a time{}. It stops at the first server where something goes wrong. Services may restart for a moment. Servers that need a restart are only marked, not restarted.", app.vault.hosts.len(), if prod > 0 { format!(", the {prod} production ones last") } else { String::new() }));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Update all")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            let job = Job::default();
            app.pages.security.stop_updates = Default::default();
            job.start(&app.shared.rt, &app.shared.ctx, update_all(app.vault.hosts.clone(), app.vault.clone(), app.pages.security.stop_updates.clone()));
            app.pages.security.update_all = Some(job);
        }
        if answer.is_some() {
            app.pages.security.confirm_all = false;
        }
    }
    if let Some(old_id) = app.pages.security.rotate.clone() {
        let mut answer = None;
        let old = app.vault.keys.iter().find(|k| k.id == old_id).cloned();
        let users: Vec<Host> = app.vault.hosts.iter().filter(|h| h.key_id == old_id).cloned().collect();
        crate::changes_page::modal(ctx, "security-replace-key", |ui| {
            kit::heading(ui, "Replace key");
            ui.add_space(4.0);
            ui.label(format!("Burrow creates a new key and puts it on {} server{}: {}. Where the new key works, the old one is removed from the server and Burrow switches to the new key. The old key stays under Security > Keys until you delete it.", users.len(), if users.len() == 1 { "" } else { "s" }, users.iter().map(|h| h.display_name()).collect::<Vec<_>>().join(", ")));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Replace")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            if let Some(old) = old {
                app.save_now();
                let job = Job::default();
                job.start(&app.shared.rt, &app.shared.ctx, rotate(users, app.vault.clone(), old));
                app.pages.security.rotating = Some(job);
            }
        }
        if answer.is_some() {
            app.pages.security.rotate = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_security_report() {
        let out = "pass=yes\nroot=yes\nport=2222\nufw=inactive\nf2b=missing\npm=apt\nauto=off\nupdates=12\nsecurity=3\nreboot=yes\nsudo=yes\nkeys=1\n";
        let r = parse_report(out);
        assert_eq!(r.ssh_port, 2222);
        let h = Host { username: "deploy".into(), key_id: "k".into(), ..Default::default() };
        let f = findings(&r, &h);
        let fixes: Vec<Fix> = f.iter().filter_map(|x| x.fix).collect();
        assert_eq!(fixes, [Fix::KeysOnly, Fix::NoRootPassword, Fix::Firewall, Fix::Fail2ban, Fix::AutoUpdates, Fix::Update, Fix::Reboot]);
        assert!(f.iter().any(|x| x.title == "12 updates waiting, 3 of them for security"));
        let pw = Host { username: "root".into(), ..Default::default() };
        let f = findings(&r, &pw);
        assert!(!f.iter().any(|x| x.fix == Some(Fix::KeysOnly) || x.fix == Some(Fix::NoRootPassword)));
        assert!(fix_cmd(Fix::Firewall, &r).contains("ufw allow 2222/tcp"));
        let r = parse_report("port=22\nlisten=tcp|22|sshd\nlisten=tcp|443|caddy\nlisten=tcp|5432|postgres\nlisten=udp|68|dhclient\nlisten=udp|51820|\nlisten=tcp|443|caddy\n");
        assert_eq!(r.ports.iter().filter(|p| p.open).map(|p| p.number).collect::<Vec<_>>(), [22, 443]);
        let cmd = fix_cmd(Fix::Firewall, &r);
        assert!(cmd.contains("ufw allow 443/tcp") && cmd.contains("ufw allow 22/tcp") && !cmd.contains("5432"));
        assert_eq!(parse_report("pass=no\nkbd=yes\n").password_login, Some(true));
        assert_eq!(parse_report("kbd=yes\npass=no\n").password_login, Some(true));
        assert_eq!(parse_report("pass=no\nkbd=no\n").password_login, Some(false));
        let nosudo = parse_report("pass=no\nufw=active\nf2b=active\npm=apt\nauto=on\nupdates=0\n");
        assert!(findings(&nosudo, &h).iter().all(|x| x.fix.is_none()));
    }

    #[test]
    fn reads_authorized_keys() {
        let k = ssh::generate_key("me@laptop", "ed25519").unwrap();
        let text = format!("# comment\n{}\ncommand=\"echo hi\",no-pty {} other key\n", k.public_key, k.public_key.split_whitespace().take(2).collect::<Vec<_>>().join(" "));
        let list = parse_authorized(&text);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].fingerprint, k.fingerprint);
        assert_eq!(list[1].comment, "other key");
        assert_eq!(key_blob(&k.public_key).as_deref(), Some(list[0].blob.as_str()));
        assert!(remove_key_cmd("abc'; rm -rf ~").is_err());
        assert!(remove_key_cmd(&list[0].blob).unwrap().contains("grep -vF"));
    }

    #[test]
    fn counts_upgrades() {
        assert_eq!(upgraded("Reading...\n7 upgraded, 0 newly installed, 0 to remove and 2 not upgraded.\n"), Some(7));
        assert_eq!(upgraded("Nothing to do.\nComplete!"), Some(0));
        assert_eq!(upgraded("whatever"), None);
    }

    #[test]
    fn turning_passwords_off_is_checked() {
        for (fix, word) in [(Fix::KeysOnly, "passwordauthentication no"), (Fix::NoRootPassword, "permitrootlogin")] {
            let c = fix_cmd(fix, &Report::default());
            assert!(c.contains("sshd -T") && c.contains(word), "{c}");
        }
    }

    #[test]
    fn a_server_stays_in_place_while_it_is_checked_again() {
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &crate::ui_tests::vault(), App::new);
        s.app.page = crate::app::Page::Security;
        let bad = Report { password_login: Some(true), manager: "apt".into(), sudo: true, ..Default::default() };
        let job = recheck(&mut s.app, "h7");
        job.start(&s.app.shared.rt, &s.app.shared.ctx, async move { Ok(bad) });
        while job.running() {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.settle();
        let before = (s.need("server-7").y, s.need("to look at").y, s.need("server-1").y);
        recheck(&mut s.app, "h7").start(&s.app.shared.rt, &s.app.shared.ctx, std::future::pending());
        s.app.pages.security.order = None;
        s.settle();
        assert_eq!((s.need("server-7").y, s.need("to look at").y, s.need("server-1").y), before);
        s.click(s.need(Fix::Fail2ban.label()));
        assert!(s.app.pages.security.confirm.is_none());
    }

    #[test]
    fn servers_with_problems_come_first() {
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &crate::ui_tests::vault(), App::new);
        s.app.page = crate::app::Page::Security;
        let bad = Report { password_login: Some(true), ..Default::default() };
        let job: Job<Report> = Job::default();
        job.start(&s.app.shared.rt, &s.app.shared.ctx, async move { Ok(bad) });
        while job.running() {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.app.pages.security.reports.insert("h7".into(), job);
        s.settle();
        let y = |s: &crate::ui_tests::Screen<App>, t: &str| s.need(t).y;
        assert!(y(&s, "server-7") < y(&s, "server-1"));
        s.app.pages.security.filter = "server-11".into();
        s.settle();
        s.need("server-11");
        assert!(s.find("server-7").is_none());
    }
}
