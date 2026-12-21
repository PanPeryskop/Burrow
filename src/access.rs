use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{Host, Vault};
use crate::security::{key_blob, parse_authorized, safe_blob, AuthKey, Port};
use crate::ssh::shell_quote;
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Firewall,
    Users,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    Ufw,
    Firewalld,
    #[default]
    Missing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Act {
    #[default]
    Allow,
    Block,
    Limit,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Allow => "Allow",
            Act::Block => "Block",
            Act::Limit => "Slow down",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Act::Allow => "allow",
            Act::Block => "deny",
            Act::Limit => "limit",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub act: Act,
    pub text: String,
    pub note: String,
    pub raw: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub home: String,
    pub shell: String,
    pub admin: bool,
    pub blocked: bool,
    pub keys: Vec<AuthKey>,
}

#[derive(Clone, Debug, Default)]
pub struct Access {
    pub me: String,
    pub sudo: bool,
    pub tool: Tool,
    pub on: bool,
    pub ssh_port: u16,
    pub rules: Vec<Rule>,
    pub ports: Vec<Port>,
    pub users: Vec<User>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewRule {
    pub act: Act,
    pub port: String,
    pub udp: bool,
    pub from: String,
    pub note: String,
}

#[derive(Clone, Debug, Default)]
pub struct NewUser {
    pub name: String,
    pub admin: bool,
    pub key_id: String,
    pub public: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    AddRule(NewRule),
    DropRule(Rule),
    AddUser { name: String, admin: bool, key: String },
    DropUser { name: String, files: bool },
    Admin { name: String, on: bool },
    Block { name: String, on: bool },
    AddKey { name: String, key: String },
    DropKey { name: String, blob: String },
}

const READ_CMD: &str = r#"echo "me=$(id -un)"
{ [ "$(id -u)" = 0 ] || [ -n "$S" ]; } && echo "sudo=yes"
P=${SSH_CONNECTION##* }
echo "port=${P:-$($S sshd -T 2>/dev/null | awk '/^port /{print $2; exit}')}"
if command -v ufw >/dev/null 2>&1; then
  echo "tool=ufw"
  $S ufw status 2>/dev/null | head -1 | grep -q '^Status: active' && echo "on=yes"
  $S ufw show added 2>/dev/null | sed -n 's/^ufw /rule=/p'
elif command -v firewall-cmd >/dev/null 2>&1; then
  echo "tool=firewalld"
  $S firewall-cmd --state >/dev/null 2>&1 && echo "on=yes"
  for p in $($S firewall-cmd --permanent --list-ports 2>/dev/null); do echo "rule=port $p"; done
  for p in $($S firewall-cmd --permanent --list-services 2>/dev/null); do echo "rule=service $p"; done
  $S firewall-cmd --permanent --list-rich-rules 2>/dev/null | sed -n 's/^rule/rule=rich rule/p'
fi
$S ss -ltunpH 2>/dev/null | awk '$5 !~ /^(127\.|\[::1\]|::1|\[::ffff:127)/ {n=split($5,a,":"); p=""; if (match($0,/"[^"]+"/)) p=substr($0,RSTART+1,RLENGTH-2); print "listen=" $1 "|" a[n] "|" p}' | sort -u
getent passwd | awk -F: '$3==0 || ($3>=1000 && $3<60000) {print $1 "|" $3 "|" $6 "|" $7}' | while IFS='|' read -r u i h s; do
  echo "user=$u|$i|$h|$s"
  if [ "$i" = 0 ] || $S sudo -n -l -U "$u" 2>/dev/null | grep -q 'may run'; then echo "admin=$u"; fi
  E=$($S getent shadow "$u" 2>/dev/null | cut -d: -f8)
  [ -n "$E" ] && [ "$E" -le $(( $(date +%s) / 86400 )) ] && echo "blocked=$u"
  $S runuser -u "$u" -- cat "$h/.ssh/authorized_keys" 2>/dev/null | sed "s/^/key=$u|/"
done
true"#;

fn describe(words: &[String]) -> Option<(Act, String, String)> {
    let (mut words, mut note) = (words.to_vec(), String::new());
    if let Some(i) = words.iter().position(|w| w == "comment") {
        note = words.get(i + 1).cloned().unwrap_or_default();
        words.truncate(i);
    }
    let routed = words.first().is_some_and(|w| w == "route");
    let words = &words[usize::from(routed)..];
    let act = match words.first()?.as_str() {
        "allow" => Act::Allow,
        "limit" => Act::Limit,
        "deny" | "reject" => Act::Block,
        _ => return None,
    };
    let rest = words[1..].join(" ");
    let after = |k: &str| words.iter().position(|w| w == k).and_then(|i| words.get(i + 1)).cloned();
    let mut text = if words.len() == 2 {
        words[1].clone()
    } else {
        match (after("port"), after("from"), words.get(1).map(String::as_str) == Some("out")) {
            (Some(port), from, false) if rest.matches("port").count() == 1 && rest.contains("to any port") => {
                let proto = after("proto").map(|p| format!("/{p}")).unwrap_or_default();
                let on = after("on").map(|i| format!(" on {i}")).unwrap_or_default();
                let from = from.filter(|f| f != "any").map(|f| format!(" from {f}")).unwrap_or_default();
                format!("{port}{proto}{from}{on}")
            }
            _ => rest,
        }
    };
    if routed {
        text.push_str(" (passed on)");
    }
    Some((act, text, note))
}

fn rule(tool: Tool, raw: &str) -> Option<Rule> {
    if tool == Tool::Ufw {
        let (act, text, note) = describe(&shell_words::split(raw).ok()?)?;
        return Some(Rule { act, text, note, raw: raw.into() });
    }
    let (kind, value) = raw.split_once(' ')?;
    let act = if kind == "rich" && !value.trim_end().ends_with("accept") { Act::Block } else { Act::Allow };
    let text = match kind {
        "rich" => value.trim_start_matches("rule ").replace('"', ""),
        _ => value.to_string(),
    };
    Some(Rule { act, text, note: String::new(), raw: raw.into() })
}

pub fn parse(out: &str) -> Access {
    let mut a = Access { ssh_port: 22, ..Default::default() };
    for line in out.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k {
            "me" => a.me = v.into(),
            "sudo" => a.sudo = true,
            "port" => a.ssh_port = v.parse().unwrap_or(22),
            "tool" => a.tool = if v == "ufw" { Tool::Ufw } else { Tool::Firewalld },
            "on" => a.on = true,
            "rule" => a.rules.extend(rule(a.tool, v)),
            "listen" => a.ports.extend(Port::parse(v).filter(|p| !a.ports.iter().any(|x| x.udp == p.udp && x.number == p.number))),
            "user" => {
                let p: Vec<&str> = v.splitn(4, '|').collect();
                if let [name, uid, home, shell] = p[..] {
                    a.users.push(User { name: name.into(), uid: uid.parse().unwrap_or(0), home: home.into(), shell: shell.into(), ..Default::default() });
                }
            }
            "admin" | "blocked" => {
                for u in a.users.iter_mut().filter(|u| u.name == v) {
                    u.admin |= k == "admin";
                    u.blocked |= k == "blocked";
                }
            }
            "key" => {
                if let Some((name, line)) = v.split_once('|') {
                    for u in a.users.iter_mut().filter(|u| u.name == name) {
                        u.keys.extend(parse_authorized(line));
                    }
                }
            }
            _ => {}
        }
    }
    a
}

impl NewRule {
    pub fn check(&self) -> Result<()> {
        let parts: Vec<&str> = self.port.trim().split(&['-', ':'][..]).collect();
        let n: Vec<u16> = parts.iter().filter_map(|p| p.parse().ok()).filter(|p| *p > 0).collect();
        if n.len() != parts.len() || n.len() > 2 || (n.len() == 2 && n[0] >= n[1]) {
            bail!("Type a port, like 8080, or a range, like 8000-8010");
        }
        let from = self.from.trim();
        if !from.is_empty() {
            let (ip, size) = from.split_once('/').unwrap_or((from, ""));
            let ip: std::net::IpAddr = ip.parse().map_err(|_| anyhow!("Type an address like 203.0.113.7 or a network like 10.0.0.0/8, or leave it empty"))?;
            let most = if ip.is_ipv4() { 32 } else { 128 };
            if from.contains('/') && !size.parse::<u8>().is_ok_and(|s| s <= most) {
                bail!("The number after / must be between 0 and {most}");
            }
        }
        if self.note.chars().any(|c| c.is_control() || matches!(c, '\'' | '"' | '\\' | '`' | '$')) || self.note.chars().count() > 60 {
            bail!("Keep the note short and without quotes");
        }
        Ok(())
    }

    fn port(&self, range: char) -> String {
        self.port.trim().replace(['-', ':'], &range.to_string())
    }

    fn proto(&self) -> &'static str {
        if self.udp { "udp" } else { "tcp" }
    }

    fn ufw_place(&self) -> String {
        if self.from.trim().is_empty() { format!("{}/{}", self.port(':'), self.proto()) } else { format!("from {} to any port {} proto {}", self.from.trim(), self.port(':'), self.proto()) }
    }

    fn ufw(&self) -> String {
        let place = self.ufw_place();
        let note = if self.note.trim().is_empty() { String::new() } else { format!(" comment {}", shell_quote(self.note.trim())) };
        format!("{} {place}{note}", self.act.verb())
    }

    fn firewalld(&self) -> String {
        let (port, proto, from) = (self.port('-'), self.proto(), self.from.trim());
        if self.act == Act::Allow && from.is_empty() {
            return format!("port={port}/{proto}");
        }
        let family = if from.contains(':') { "ipv6" } else { "ipv4" };
        let source = if from.is_empty() { String::new() } else { format!(" family=\"{family}\" source address=\"{from}\"") };
        let end = if self.act == Act::Block { "drop" } else { "accept" };
        format!("rich-rule='rule{source} port port=\"{port}\" protocol=\"{proto}\" {end}'")
    }
}

const UFW_FILES: &str = "/etc/ufw/user.rules /etc/ufw/user6.rules";
const RELOAD: &str = "$S firewall-cmd --reload >/dev/null";

fn keep_ufw(change: &str) -> String {
    format!("for f in {UFW_FILES}; do $S rm -f $f.burrow; $S cp -p $f $f.burrow || exit 4; done; {change}")
}

fn undo_ufw() -> String {
    format!("for f in {UFW_FILES}; do $S mv -f $f.burrow $f; done; $S ufw reload >/dev/null")
}

pub fn user_name_ok(n: &str) -> bool {
    n.len() <= 32 && n.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn known_name(n: &str) -> Result<String> {
    if n.is_empty() || n.starts_with('-') || n.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | ':' | '\'' | '"')) {
        bail!("Burrow will not touch a user with this name");
    }
    Ok(shell_quote(n))
}

fn sudo_file(name: &str) -> String {
    format!("/etc/sudoers.d/burrow-{}", name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-', "_"))
}

fn make_admin(name: &str) -> Result<String> {
    let (u, file) = (known_name(name)?, sudo_file(name));
    Ok(format!("T=$(mktemp) && printf '%s ALL=(ALL) NOPASSWD: ALL\\n' {u} > \"$T\" && $S visudo -cqf \"$T\" && $S install -m 440 -o root -g root \"$T\" {file}; R=$?; rm -f \"$T\"; [ $R = 0 ]"))
}

fn end_admin(name: &str) -> Result<String> {
    let (u, file) = (known_name(name)?, sudo_file(name));
    Ok(format!("$S rm -f {file}; for g in sudo wheel admin; do id -nG {u} | tr ' ' '\\n' | grep -qx $g && $S gpasswd -d {u} $g >/dev/null; done; if $S sudo -n -l -U {u} 2>/dev/null | grep -q 'may run'; then echo 'This user gets sudo from another rule in /etc/sudoers. Change it there.' >&2; exit 5; fi; true"))
}

fn as_user(name: &str, script: &str) -> Result<String> {
    let u = known_name(name)?;
    Ok(format!("H=$(getent passwd {u} | cut -d: -f6); [ -n \"$H\" ] && $S runuser -u {u} -- sh -c {} sh \"$H\"", shell_quote(&format!("umask 077; cd \"$1\" || exit 3; A=.ssh/authorized_keys; {script}"))))
}

fn add_key(name: &str, key: &str) -> Result<String> {
    let key = key.trim();
    let blob = key_blob(key).filter(|b| safe_blob(b) && !key.contains(['\n', '\r'])).ok_or_else(|| anyhow!("That is not a public key. It looks like: ssh-ed25519 AAAA... name"))?;
    as_user(name, &format!("mkdir -p .ssh; {{ grep -vF '{blob}' $A 2>/dev/null | sed '/^$/d'; echo {}; }} > $A.burrow && mv -f $A.burrow $A", shell_quote(key)))
}

fn drop_key(name: &str, blob: &str) -> Result<String> {
    if !safe_blob(blob) {
        bail!("That key looks odd, so Burrow won't touch it");
    }
    as_user(name, &format!("cp -p $A $A.burrow-bak && {{ grep -vF '{blob}' $A > $A.burrow; [ $? -le 1 ]; }} && mv -f $A.burrow $A"))
}

pub struct Plan {
    pub go: String,
    pub undo: String,
    pub done: String,
}

impl Step {
    pub fn plan(&self, tool: Tool) -> Result<Plan> {
        let (go, undo, done) = match self {
            Step::AddRule(r) => {
                r.check()?;
                let done = "Rule added".to_string();
                match tool {
                    Tool::Ufw if r.act == Act::Block => {
                        let (rule, place) = (r.ufw(), r.ufw_place());
                        (keep_ufw(&format!("for a in allow limit reject deny; do $S ufw delete $a {place} >/dev/null 2>&1; done; $S ufw prepend {rule} >/dev/null 2>&1 || $S ufw insert 1 {rule} >/dev/null 2>&1 || $S ufw {rule}")), undo_ufw(), done)
                    }
                    Tool::Ufw => (keep_ufw(&format!("$S ufw {}", r.ufw())), undo_ufw(), done),
                    Tool::Firewalld if r.act == Act::Limit => bail!("Slowing down guesses works only with ufw"),
                    Tool::Firewalld => {
                        let x = r.firewalld();
                        (format!("$S firewall-cmd --permanent --add-{x} >/dev/null && {RELOAD}"), format!("$S firewall-cmd --permanent --remove-{x} >/dev/null; {RELOAD}"), done)
                    }
                    Tool::Missing => bail!("This server has no firewall yet"),
                }
            }
            Step::DropRule(r) if tool == Tool::Ufw => {
                let mut words = shell_words::split(&r.raw).map_err(|_| anyhow!("Burrow can't read this rule"))?;
                if let Some(i) = words.iter().position(|w| w == "comment") {
                    words.truncate(i);
                }
                let at = usize::from(words.first().is_some_and(|w| w == "route"));
                words.insert(at, "delete".into());
                let args: Vec<String> = words.iter().map(|w| shell_quote(w)).collect();
                (keep_ufw(&format!("$S ufw {}", args.join(" "))), undo_ufw(), "Rule removed".into())
            }
            Step::DropRule(r) => {
                let (kind, value) = r.raw.split_once(' ').ok_or_else(|| anyhow!("Burrow can't read this rule"))?;
                let x = format!("{}={}", if kind == "rich" { "rich-rule" } else { kind }, shell_quote(value));
                (format!("$S firewall-cmd --permanent --remove-{x} >/dev/null && {RELOAD}"), format!("$S firewall-cmd --permanent --add-{x} >/dev/null; {RELOAD}"), "Rule removed".into())
            }
            Step::AddUser { name, admin, key } => {
                if !user_name_ok(name) {
                    bail!("Use small letters, digits, - and _ in the name, starting with a letter");
                }
                let gone = format!("$S rm -f {}; $S userdel -r {name} 2>/dev/null", sudo_file(name));
                let mut rest = vec![add_key(name, key)?];
                if *admin {
                    rest.push(make_admin(name)?);
                }
                let go = format!("if getent passwd {name} >/dev/null; then echo 'A user with this name exists already' >&2; exit 3; fi; $S useradd -m -s /bin/bash {name} || exit 1; ( {} ) || {{ {gone}; exit 1; }}", rest.join(" && "));
                (go, String::new(), format!("Added {name}. They can log in with the chosen key."))
            }
            Step::DropUser { name, files } => {
                let u = known_name(name)?;
                let go = format!("$S userdel {}{u} || exit 1; $S rm -f {}", if *files { "-r " } else { "" }, sudo_file(name));
                (go, String::new(), if *files { format!("Removed {name} and their files") } else { format!("Removed {name}. Their files are still on the server.") })
            }
            Step::Admin { name, on } => {
                if *on { (make_admin(name)?, String::new(), format!("{name} can now use sudo")) } else { (end_admin(name)?, String::new(), format!("{name} can no longer use sudo")) }
            }
            Step::Block { name, on } => {
                let u = known_name(name)?;
                let (yes, no) = (format!("$S usermod -e 1 {u} && {{ $S pkill -KILL -u {u} || true; }}"), format!("$S usermod -e '' {u}"));
                if *on { (yes, String::new(), format!("{name} can't log in any more and was logged out")) } else { (no, String::new(), format!("{name} can log in again")) }
            }
            Step::AddKey { name, key } => (add_key(name, key)?, String::new(), format!("Key added for {name}")),
            Step::DropKey { name, blob } => (drop_key(name, blob)?, String::new(), format!("Key removed. A copy of the old list stays next to it on the server, for {name}.")),
        };
        Ok(Plan { go, undo, done })
    }

    fn touches(&self) -> Option<&str> {
        match self {
            Step::DropUser { name, .. } | Step::Admin { name, on: false } | Step::Block { name, on: true } => Some(name),
            _ => None,
        }
    }
}

pub async fn read(host: Host, vault: Vault) -> Result<Access> {
    let out = job::sh(&host, &vault, &format!("{SUDO}{READ_CMD}"), 40).await?;
    Ok(parse(&out.stdout))
}

pub async fn apply(host: Host, vault: Vault, tool: Tool, step: Step) -> Result<String> {
    if step.touches().is_some_and(|n| n == "root" || n == login_name(&host)) {
        bail!("Burrow logs in as this user, so it won't lock itself out");
    }
    let plan = step.plan(tool)?;
    crate::security::change_safely(&host, &vault, &format!("{SUDO}{}", plan.go), Some(plan.undo.as_str()).filter(|u| !u.is_empty()), Duration::from_secs(60)).await?;
    Ok(plan.done)
}

fn login_name(h: &Host) -> &str {
    let n = h.username.trim();
    if n.is_empty() { "root" } else { n }
}

#[derive(Clone)]
struct Ask {
    title: String,
    text: String,
    button: &'static str,
    step: Step,
}

pub struct View {
    pub host: Host,
    pub tab: Tab,
    pub data: Job<Access>,
    pub shown: Option<Access>,
    pub work: Job<String>,
    pub rule: NewRule,
    pub user: NewUser,
    pub key_for: String,
    pub pasted: String,
    files_too: bool,
    ask: Option<Ask>,
}

impl View {
    pub fn new(host: Host, tab: Tab) -> View {
        View { host, tab, data: Job::default(), shown: None, work: Job::default(), rule: NewRule::default(), user: NewUser::default(), key_for: String::new(), pasted: String::new(), files_too: false, ask: None }
    }
}

pub fn open(app: &mut App, h: &Host, tab: Tab) {
    let v = View::new(h.clone(), tab);
    refresh(&v, app);
    app.pages.access = Some(v);
}

fn refresh(v: &View, app: &App) {
    v.data.start(&app.shared.rt, &app.shared.ctx, read(v.host.clone(), app.vault.clone()));
}

fn look(act: Act) -> (&'static str, egui::Color32) {
    match act {
        Act::Allow => (icon::CHECK_CIRCLE, pal::OK()),
        Act::Block => (icon::PROHIBIT, pal::DANGER()),
        Act::Limit => (icon::HOURGLASS_MEDIUM, pal::WARN()),
    }
}

fn firewall_tab(ui: &mut egui::Ui, v: &mut View, a: &Access, busy: bool) -> Option<Step> {
    let mut step = None;
    if a.tool == Tool::Missing {
        ui.label(RichText::new("This server has no ufw or firewalld. Use \"Turn on the firewall\" in the server's check: Burrow installs ufw and keeps SSH open.").color(pal::MUTED()));
        return None;
    }
    if !a.on {
        ui.label(RichText::new(format!("{}  The firewall is off, so these rules do nothing yet. Turn it on from the server's check on the Security page.", icon::WARNING)).size(12.5).color(pal::WARN()));
    } else {
        ui.label(RichText::new(format!("The firewall is on. SSH uses port {}. After each change Burrow logs in again and takes the change back if it can't. Docker's published ports go around these rules.", a.ssh_port)).size(12.5).color(pal::MUTED()));
    }
    ui.add_space(4.0);
    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("rule-act").width(96.0).selected_text(v.rule.act.label()).show_ui(ui, |ui| {
                for x in [Act::Allow, Act::Block, Act::Limit] {
                    if x != Act::Limit || a.tool == Tool::Ufw {
                        ui.selectable_value(&mut v.rule.act, x, x.label()).on_hover_text(match x {
                            Act::Allow => "Let connections in",
                            Act::Block => "Drop connections",
                            Act::Limit => "Let in, but stop an address that connects more than 6 times in 30 seconds",
                        });
                    }
                }
            });
            ui.add(kit::field(&mut v.rule.port).hint_text("port").desired_width(86.0));
            egui::ComboBox::from_id_salt("rule-proto").width(60.0).selected_text(if v.rule.udp { "UDP" } else { "TCP" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut v.rule.udp, false, "TCP");
                ui.selectable_value(&mut v.rule.udp, true, "UDP");
            });
            ui.add(kit::field(&mut v.rule.from).hint_text("from anyone").desired_width(130.0)).on_hover_text("An address like 203.0.113.7 or a network like 10.0.0.0/8. Empty means everyone.");
            if a.tool == Tool::Ufw {
                ui.add(kit::field(&mut v.rule.note).hint_text("note").desired_width(110.0));
            }
            let problem = v.rule.check().err();
            let r = ui.add_enabled(!busy && a.sudo && problem.is_none(), kit::primary_button("Add"));
            if let Some(p) = problem {
                r.on_disabled_hover_text(p.to_string());
            } else if r.clicked() {
                step = Some(Step::AddRule(v.rule.clone()));
            }
        });
        let shut: Vec<&Port> = a.ports.iter().filter(|p| !a.rules.iter().any(|r| r.text.split(['/', ' ']).next() == Some(p.number.to_string().as_str())) && (p.udp || p.number != a.ssh_port)).take(8).collect();
        if !shut.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Running without a rule:").size(12.0).color(pal::MUTED()));
                for p in shut {
                    if crate::ui::small_button(ui, p.label()).on_hover_text("Fill in this port").clicked() {
                        v.rule.port = p.number.to_string();
                        v.rule.udp = p.udp;
                    }
                }
            });
        }
    });
    ui.add_space(6.0);
    if a.rules.is_empty() {
        ui.label(RichText::new(if a.sudo { "No rules yet." } else { "The rules can't be read without sudo." }).color(pal::MUTED()));
    }
    for r in &a.rules {
        ui.horizontal(|ui| {
            let (mark, color) = look(r.act);
            ui.label(RichText::new(mark).color(color));
            ui.allocate_ui_with_layout(Vec2::new(72.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(72.0);
                ui.label(RichText::new(r.act.label()).color(color));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy && a.sudo, egui::Button::new(RichText::new(icon::TRASH).color(pal::DANGER()))).on_hover_text("Remove this rule").clicked() {
                    v.ask = Some(Ask { title: "Remove this rule?".into(), text: format!("{} {}. If Burrow can't log in afterwards, it puts the rule back.", r.act.label(), r.text), button: "Remove", step: Step::DropRule(r.clone()) });
                }
                if !r.note.is_empty() {
                    ui.label(RichText::new(&r.note).size(12.0).color(pal::MUTED()));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&r.text).monospace().size(12.5).color(pal::TEXT())).truncate()));
            });
        });
        ui.separator();
    }
    step
}

fn users_tab(app: &App, ui: &mut egui::Ui, v: &mut View, a: &Access, busy: bool) -> Option<Step> {
    let mut step = None;
    let can = !busy && a.sudo;
    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("New user").strong().color(pal::TEXT()));
            ui.add(kit::field(&mut v.user.name).hint_text("name").desired_width(104.0));
            let chosen = app.vault.keys.iter().find(|k| k.id == v.user.key_id);
            let other = !v.user.public.trim().is_empty();
            ui.add_enabled_ui(!other, |ui| {
                egui::ComboBox::from_id_salt("user-key").width(120.0).selected_text(chosen.map_or("Pick a key".into(), |k| k.name.clone())).show_ui(ui, |ui| {
                    for k in &app.vault.keys {
                        ui.selectable_value(&mut v.user.key_id, k.id.clone(), &k.name);
                    }
                });
            });
            ui.add(kit::field(&mut v.user.public).hint_text("or paste a public key").desired_width(146.0)).on_hover_text("For someone else: their public key, a line like ssh-ed25519 AAAA...");
            ui.checkbox(&mut v.user.admin, "sudo").on_hover_text("Full control over the server, without typing a password");
            let key = if other { Some(v.user.public.trim().to_string()).filter(|k| key_blob(k).is_some()) } else { chosen.map(|k| k.public_key.clone()) };
            if ui.add_enabled(can && user_name_ok(&v.user.name) && key.is_some(), kit::primary_button("Add")).on_disabled_hover_text("Type a name in small letters and choose the key they log in with").clicked() {
                step = key.map(|key| Step::AddUser { name: v.user.name.clone(), admin: v.user.admin, key });
            }
        });
    });
    ui.add_space(6.0);
    let used = app.vault.keys.iter().find(|k| k.id == v.host.key_id).and_then(|k| key_blob(&k.public_key));
    for u in &a.users {
        let me = u.name == a.me || u.name == login_name(&v.host);
        kit::card_frame().inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let color = if u.blocked { pal::MUTED() } else { pal::TEXT() };
                ui.label(RichText::new(if u.admin { icon::SHIELD_STAR } else { icon::USER }).color(color));
                ui.label(RichText::new(&u.name).strong().color(color));
                let mut facts = vec![];
                if me {
                    facts.push("Burrow logs in as this user");
                }
                if u.uid == 0 {
                    facts.push("full control");
                } else if u.admin {
                    facts.push("can use sudo");
                }
                if u.blocked {
                    facts.push("login blocked");
                } else if u.shell.ends_with("nologin") || u.shell.ends_with("/false") {
                    facts.push("no terminal");
                }
                ui.label(RichText::new(facts.join(" · ")).size(12.0).color(pal::MUTED()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !me && u.uid != 0 {
                        ui.add_enabled_ui(can, |ui| {
                            crate::ui::menu_button(ui, RichText::new(icon::DOTS_THREE).size(16.0), |ui| {
                                if ui.button(if u.admin { "Take sudo away" } else { "Let use sudo" }).clicked() {
                                    let text = if u.admin { "They keep their login but can't change the system any more." } else { "They get full control over the server, without typing a password." };
                                    v.ask = Some(Ask { title: format!("{} {}?", if u.admin { "Take sudo away from" } else { "Give sudo to" }, u.name), text: text.into(), button: if u.admin { "Take away" } else { "Give" }, step: Step::Admin { name: u.name.clone(), on: !u.admin } });
                                    ui.close();
                                }
                                if ui.button(if u.blocked { "Let log in again" } else { "Block login" }).clicked() {
                                    let text = if u.blocked { "Their keys and password work again." } else { "Their keys and password stop working, and everything they run now is stopped. Files stay. You can undo this." };
                                    v.ask = Some(Ask { title: format!("{} {}?", if u.blocked { "Unblock" } else { "Block" }, u.name), text: text.into(), button: if u.blocked { "Unblock" } else { "Block" }, step: Step::Block { name: u.name.clone(), on: !u.blocked } });
                                    ui.close();
                                }
                                if ui.button(RichText::new("Remove user...").color(pal::DANGER())).clicked() {
                                    v.files_too = false;
                                    v.ask = Some(Ask { title: format!("Remove {}?", u.name), text: "This can't be undone. To only stop them from logging in, use Block login.".into(), button: "Remove", step: Step::DropUser { name: u.name.clone(), files: false } });
                                    ui.close();
                                }
                            }).response.on_hover_text("More actions");
                        });
                    }
                    if ui.add_enabled(can, egui::Button::new(format!("{}  Add key", icon::KEY))).clicked() {
                        v.key_for = if v.key_for == u.name { String::new() } else { u.name.clone() };
                    }
                });
            });
            if v.key_for == u.name {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Pick one of yours:").size(12.0).color(pal::MUTED()));
                    for k in &app.vault.keys {
                        let there = key_blob(&k.public_key).is_some_and(|b| u.keys.iter().any(|x| x.blob == b));
                        if ui.add_enabled(can && !there, egui::Button::new(&k.name).small()).clicked() {
                            step = Some(Step::AddKey { name: u.name.clone(), key: k.public_key.clone() });
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(kit::field(&mut v.pasted).hint_text("or paste someone's public key: ssh-ed25519 AAAA...").desired_width((ui.available_width() - 84.0).max(140.0)));
                    if ui.add_enabled(can && key_blob(&v.pasted).is_some(), egui::Button::new("Add")).clicked() {
                        step = Some(Step::AddKey { name: u.name.clone(), key: v.pasted.clone() });
                    }
                });
            }
            for k in &u.keys {
                ui.horizontal(|ui| {
                    let mine = app.vault.keys.iter().find(|x| key_blob(&x.public_key).as_deref() == Some(k.blob.as_str()));
                    let name = match mine {
                        Some(x) => format!("{} (one of your keys)", x.name),
                        None if k.comment.is_empty() => format!("{}...", k.fingerprint.chars().take(24).collect::<String>()),
                        None => k.comment.clone(),
                    };
                    ui.add_space(22.0);
                    ui.label(RichText::new(format!("{}  {name}", icon::KEY)).size(12.5).color(pal::MUTED())).on_hover_text(&k.fingerprint);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if me && used.as_deref() == Some(k.blob.as_str()) {
                            ui.label(RichText::new("Burrow uses it").size(11.5).color(pal::MUTED()));
                        } else if ui.add_enabled(can, egui::Button::new("Remove").small()).clicked() {
                            v.ask = Some(Ask { title: "Remove this key?".into(), text: format!("Whoever holds {name} can no longer log in as {} with it.", u.name), button: "Remove", step: Step::DropKey { name: u.name.clone(), blob: k.blob.clone() } });
                        }
                    });
                });
            }
        });
        ui.add_space(6.0);
    }
    step
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.pages.access.take() else { return };
    let mut error = None;
    match v.data.result() {
        Some(Ok(d)) => v.shown = Some(d),
        Some(Err(e)) => error = Some(e),
        None => {}
    }
    if let Some(r) = v.work.take() {
        match r {
            Ok(m) => {
                app.toast(m, true);
                v.rule = NewRule::default();
                v.user = NewUser::default();
                v.key_for.clear();
                v.pasted.clear();
            }
            Err(e) => app.toast(e, false),
        }
        refresh(&v, app);
    }
    let busy = v.work.running() || v.data.running();
    let room = ctx.content_rect().size() - Vec2::new(40.0, 90.0);
    let (mut open, mut again) = (true, false);
    let mut step: Option<Step> = None;
    egui::Window::new(format!("{}  Who can reach {}", icon::SHIELD_CHECK, v.host.display_name())).id(egui::Id::unique("access-panel")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center() + Vec2::new(0.0, 12.0)).fixed_size([680.0_f32.min(room.x), 460.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.set_min_height(ui.available_height());
        ui.horizontal(|ui| {
            ui.selectable_value(&mut v.tab, Tab::Firewall, "Firewall");
            ui.selectable_value(&mut v.tab, Tab::Users, "Users");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                again = ui.add_enabled(!busy, egui::Button::new(format!("{}  Refresh", icon::ARROW_CLOCKWISE))).clicked();
                if busy {
                    ui.spinner();
                }
            });
        });
        ui.add_space(4.0);
        if let Some(e) = &error {
            ui.label(RichText::new(e).color(pal::DANGER()));
            return;
        }
        let Some(a) = v.shown.clone() else {
            ui.label(RichText::new("Reading the server's settings...").color(pal::MUTED()));
            return;
        };
        if !a.sudo {
            ui.label(RichText::new(format!("{}  {} can't use sudo without a password, so Burrow can only look here.", icon::WARNING, a.me)).size(12.5).color(pal::WARN()));
        }
        egui::ScrollArea::vertical().id_salt(v.tab as u8).auto_shrink([false, false]).show(ui, |ui| {
            step = match v.tab {
                Tab::Firewall => firewall_tab(ui, &mut v, &a, busy),
                Tab::Users => users_tab(app, ui, &mut v, &a, busy),
            };
        });
    });
    if let Some(mut k) = v.ask.take() {
        let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        crate::changes_page::modal(ctx, "access-ask", |ui| {
            kit::heading(ui, &k.title);
            ui.label(RichText::new(&k.text).color(pal::TEXT()));
            if let Step::DropUser { files, .. } = &mut k.step {
                ui.checkbox(&mut v.files_too, "Also delete their home folder and everything in it");
                *files = v.files_too;
            }
            if v.host.production {
                ui.label(RichText::new(format!("{} is a production server.", v.host.display_name())).strong().color(pal::DANGER()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                go = ui.add(kit::danger_button(k.button)).clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        if go {
            step = Some(k.step);
        } else if !close {
            v.ask = Some(k);
        }
    }
    if let Some(s) = step {
        let tool = v.shown.as_ref().map(|a| a.tool).unwrap_or_default();
        v.work.start(&app.shared.rt, ctx, apply(v.host.clone(), app.vault.clone(), tool, s));
    }
    if again {
        refresh(&v, app);
    }
    if open {
        app.pages.access = Some(v);
    } else {
        v.data.cancel();
        v.work.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ anna@laptop";

    #[test]
    fn reads_rules_and_users() {
        let out = format!("me=deploy\nsudo=yes\nport=2222\ntool=ufw\non=yes\nrule=allow 22/tcp\nrule=allow from 10.0.0.0/8 to any port 5432 proto tcp comment 'db it is'\nrule=deny 23\nrule=allow OpenSSH\nrule=limit 2222/tcp\nrule=allow in on eth0 to any port 80\nrule=route allow in on eth0 out on eth1\nlisten=tcp|8080|node\nuser=root|0|/root|/bin/bash\nadmin=root\nuser=anna|1001|/home/anna|/bin/bash\nadmin=anna\nblocked=anna\nkey=anna|{KEY}\nkey=anna|# note\n");
        let a = parse(&out);
        assert_eq!((a.me.as_str(), a.sudo, a.tool, a.on, a.ssh_port, a.ports.len()), ("deploy", true, Tool::Ufw, true, 2222, 1));
        let shown: Vec<(Act, &str, &str)> = a.rules.iter().map(|r| (r.act, r.text.as_str(), r.note.as_str())).collect();
        assert_eq!(shown[..6], [(Act::Allow, "22/tcp", ""), (Act::Allow, "5432/tcp from 10.0.0.0/8", "db it is"), (Act::Block, "23", ""), (Act::Allow, "OpenSSH", ""), (Act::Limit, "2222/tcp", ""), (Act::Allow, "80 on eth0", "")]);
        assert!(shown[6].1.ends_with("(passed on)"));
        assert!(a.users[0].admin && a.users[1].admin && a.users[1].blocked && a.users[1].keys.len() == 1);
        let f = parse("tool=firewalld\nrule=port 8080/tcp\nrule=service ssh\nrule=rich rule family=\"ipv4\" source address=\"10.0.0.0/8\" port port=\"5432\" protocol=\"tcp\" drop\n");
        assert_eq!(f.rules.iter().map(|r| r.act).collect::<Vec<_>>(), [Act::Allow, Act::Allow, Act::Block]);
        assert!(Step::DropRule(f.rules[2].clone()).plan(f.tool).unwrap().go.contains("--remove-rich-rule='rule family=\"ipv4\""));
        assert!(Step::DropRule(f.rules[1].clone()).plan(f.tool).unwrap().undo.contains("--add-service='ssh'"));
    }

    #[test]
    fn rules_are_checked_before_they_reach_the_server() {
        let r = |port: &str, from: &str, note: &str| NewRule { port: port.into(), from: from.into(), note: note.into(), ..Default::default() };
        for ok in [r("80", "", ""), r("8000-8010", "10.0.0.0/8", "web"), r("53", "2001:db8::1", ""), r(" 443 ", " 203.0.113.7 ", "")] {
            assert!(ok.check().is_ok(), "{ok:?}");
        }
        for bad in [r("", "", ""), r("0", "", ""), r("70000", "", ""), r("10-5", "", ""), r("80; reboot", "", ""), r("80", "any; x", ""), r("80", "10.0.0.0/33", ""), r("80", "", "it's")] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert_eq!(r("8000-8010", "10.0.0.0/8", "web").ufw(), "allow from 10.0.0.0/8 to any port 8000:8010 proto tcp comment 'web'");
        assert_eq!(r("80", "", "").firewalld(), "port=80/tcp");
        let drop = Step::DropRule(Rule { act: Act::Allow, text: String::new(), note: String::new(), raw: "route allow in on eth0 comment 'a b'".into() }).plan(Tool::Ufw).unwrap();
        assert!(drop.go.ends_with("$S ufw 'route' 'delete' 'allow' 'in' 'on' 'eth0'"), "{}", drop.go);
    }

    #[test]
    fn a_failed_step_never_removes_a_user() {
        let name = || "anna".to_string();
        let steps = [Step::AddUser { name: name(), admin: true, key: KEY.into() }, Step::DropUser { name: name(), files: true }, Step::Admin { name: name(), on: true }, Step::Admin { name: name(), on: false }, Step::Block { name: name(), on: true }, Step::AddKey { name: name(), key: KEY.into() }];
        for s in steps {
            assert_eq!(s.plan(Tool::Ufw).unwrap().undo, "", "{s:?}");
        }
    }

    #[test]
    fn odd_users_and_keys_are_refused() {
        assert!(user_name_ok("anna") && user_name_ok("_ci-1"));
        for bad in ["", "Anna", "1a", "-r", "a b", "a;b", "root$(x)"] {
            assert!(!user_name_ok(bad), "{bad}");
            assert!(Step::AddUser { name: bad.into(), admin: false, key: KEY.into() }.plan(Tool::Ufw).is_err());
        }
        for bad in ["", "-r", "a b", "a/b", "a'b"] {
            assert!(Step::DropUser { name: bad.into(), files: true }.plan(Tool::Ufw).is_err());
        }
        assert!(Step::AddKey { name: "anna".into(), key: "hello".into() }.plan(Tool::Ufw).is_err());
        assert!(Step::AddKey { name: "anna".into(), key: format!("{KEY}\n{KEY}") }.plan(Tool::Ufw).is_err());
        assert!(Step::DropKey { name: "anna".into(), blob: "a'b".into() }.plan(Tool::Ufw).is_err());
    }

    #[test]
    #[ignore = "needs root in its own network namespace, see tests/ssh/firewall.sh"]
    fn live_firewall_and_users() {
        use crate::live_ssh_tests::{runtime, vault};
        use crate::ssh;
        let v = vault();
        let h = v.host_by_id("burrow-code").unwrap().clone();
        runtime().block_on(async {
            let look = || async { read(h.clone(), v.clone()).await.unwrap() };
            let go = |s: Step| apply(h.clone(), v.clone(), Tool::Ufw, s);
            let a = look().await;
            assert!(a.on && a.sudo && a.tool == Tool::Ufw && a.me == "burrow-code", "{a:?}");
            let before = a.rules.clone();
            go(Step::AddRule(NewRule { port: "8000-8010".into(), from: "10.0.0.0/8".into(), note: "web apps".into(), ..Default::default() })).await.unwrap();
            let added = look().await.rules.into_iter().find(|r| r.note == "web apps").unwrap();
            assert_eq!(added.text, "8000:8010/tcp from 10.0.0.0/8");
            go(Step::DropRule(added)).await.unwrap();
            assert_eq!(look().await.rules, before);
            let ssh = a.ssh_port.to_string();
            assert_eq!(ssh, h.port.to_string());
            let e = go(Step::AddRule(NewRule { act: Act::Block, port: ssh.clone(), ..Default::default() })).await.unwrap_err().to_string();
            assert!(e.contains("put the old setting back"), "{e}");
            assert_eq!(look().await.rules, before);
            go(Step::AddRule(NewRule { port: "9100".into(), ..Default::default() })).await.unwrap();
            go(Step::AddRule(NewRule { act: Act::Block, port: "9100".into(), ..Default::default() })).await.unwrap();
            let blocked = look().await.rules.into_iter().find(|r| r.text == "9100/tcp").unwrap();
            assert_eq!(blocked.act, Act::Block, "a block replaces the rule that let the port in");
            go(Step::DropRule(blocked)).await.unwrap();
            assert_eq!(look().await.rules, before);
            let own = before.iter().find(|r| r.text.starts_with(&ssh)).unwrap().clone();
            assert!(go(Step::DropRule(own)).await.unwrap_err().to_string().contains("put the old setting back"));
            assert_eq!(look().await.rules, before);

            let name = "burrow-new".to_string();
            let public = std::fs::read_to_string(std::path::Path::new(&std::env::var("BURROW_TEST_SSH").unwrap()).join("id.pub")).unwrap();
            go(Step::AddUser { name: name.clone(), admin: true, key: public.clone() }).await.unwrap();
            let user = |a: Access| a.users.into_iter().find(|u| u.name == name);
            let u = user(look().await).unwrap();
            assert!(u.admin && !u.blocked && u.keys.len() == 1, "{u:?}");
            assert!(go(Step::AddUser { name: name.clone(), admin: false, key: public }).await.unwrap_err().to_string().contains("exists already"));
            go(Step::Block { name: name.clone(), on: true }).await.unwrap();
            assert!(user(look().await).unwrap().blocked);
            go(Step::Block { name: name.clone(), on: false }).await.unwrap();
            go(Step::Admin { name: name.clone(), on: false }).await.unwrap();
            go(Step::AddKey { name: name.clone(), key: KEY.into() }).await.unwrap();
            go(Step::DropKey { name: name.clone(), blob: u.keys[0].blob.clone() }).await.unwrap();
            let u = user(look().await).unwrap();
            assert!(!u.admin && !u.blocked && u.keys.len() == 1 && u.keys[0].comment == "anna@laptop", "{u:?}");
            go(Step::DropUser { name: name.clone(), files: true }).await.unwrap();
            assert!(user(look().await).is_none());
            assert!(go(Step::DropUser { name: "burrow-code".into(), files: true }).await.unwrap_err().to_string().contains("lock itself out"));
            assert!(ssh::connect(&h, &v).await.is_ok());
        });
    }
}
