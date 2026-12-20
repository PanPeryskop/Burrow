use crate::app::App;
use crate::job::Job;
use crate::model::{self, Host, Vault};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Context, Result};
use egui::RichText;
use egui_phosphor::regular as icon;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    SshConfig,
    Putty,
    WinScp,
    Tailscale,
    File,
}

impl Source {
    pub const ALL: [Source; 5] = [Source::SshConfig, Source::Putty, Source::WinScp, Source::Tailscale, Source::File];

    pub fn label(self) -> &'static str {
        match self {
            Source::SshConfig => "~/.ssh/config",
            Source::Putty => "PuTTY",
            Source::WinScp => "WinSCP",
            Source::Tailscale => "Tailscale",
            Source::File => "A file (Termius CSV, Ansible)…",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub group: String,
    pub tags: Vec<String>,
    pub key_file: String,
    pub jump: String,
    pub forward_agent: bool,
}

impl Found {
    fn target(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        let port = if self.port == 22 { String::new() } else { format!(":{}", self.port) };
        format!("{user}{}{port}", self.address)
    }

    fn good(&self) -> bool {
        let clean = |s: &str| !s.chars().any(|c| c.is_control());
        !self.address.is_empty() && !self.address.starts_with('-') && !self.address.contains(char::is_whitespace) && self.port > 0 && clean(&self.address) && clean(&self.user) && clean(&self.name)
    }

    fn host(&self) -> Host {
        Host {
            label: self.name.clone(),
            address: self.address.clone(),
            port: self.port,
            username: self.user.clone(),
            password: self.password.clone(),
            group: self.group.clone(),
            tags: self.tags.clone(),
            forward_agent: self.forward_agent,
            ..Default::default()
        }
    }
}

fn home(path: &str) -> PathBuf {
    let path = path.trim_matches('"');
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("%d/")) {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(path),
    }
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect())
}

fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.to_lowercase().chars().collect(), text.to_lowercase().chars().collect());
    let mut row = vec![false; t.len() + 1];
    row[0] = true;
    for c in p {
        let mut next = vec![false; t.len() + 1];
        next[0] = c == '*' && row[0];
        for i in 0..t.len() {
            next[i + 1] = match c {
                '*' => next[i] || row[i + 1],
                '?' => row[i],
                c => row[i] && c == t[i],
            };
        }
        row = next;
    }
    row[t.len()]
}

fn config_words(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if !quoted && c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

struct Block {
    patterns: Option<Vec<String>>,
    options: Vec<(String, String)>,
}

fn config_blocks(text: &str, include: &dyn Fn(&str) -> Vec<String>, depth: u8, blocks: &mut Vec<Block>) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(at) = line.find(|c: char| c.is_whitespace() || c == '=') else { continue };
        let key = line[..at].to_lowercase();
        let rest = line[at..].trim_start().trim_start_matches('=').trim();
        match key.as_str() {
            "host" => blocks.push(Block { patterns: Some(config_words(rest)), options: vec![] }),
            "match" => blocks.push(Block { patterns: if rest.eq_ignore_ascii_case("all") { Some(vec!["*".into()]) } else { None }, options: vec![] }),
            "include" if depth < 8 => {
                let around = blocks.last().map(|b| b.patterns.clone());
                for t in config_words(rest).iter().flat_map(|p| include(p)) {
                    config_blocks(&t, include, depth + 1, blocks);
                    blocks.push(Block { patterns: around.clone().unwrap_or_else(|| Some(vec!["*".into()])), options: vec![] });
                }
            }
            _ => {
                if blocks.is_empty() {
                    blocks.push(Block { patterns: Some(vec!["*".into()]), options: vec![] });
                }
                blocks.last_mut().unwrap().options.push((key, rest.trim_matches('"').to_string()));
            }
        }
    }
}

pub fn ssh_config(text: &str, include: &dyn Fn(&str) -> Vec<String>) -> Vec<Found> {
    let mut blocks = vec![];
    config_blocks(text, include, 0, &mut blocks);
    let mut names: Vec<String> = vec![];
    for n in blocks.iter().filter_map(|b| b.patterns.as_ref()).flatten() {
        if !n.contains(['*', '?', '!']) && !names.contains(n) {
            names.push(n.clone());
        }
    }
    names
        .into_iter()
        .map(|name| {
            let mut opts: HashMap<&str, &str> = HashMap::new();
            for b in &blocks {
                let Some(p) = &b.patterns else { continue };
                let no = p.iter().filter_map(|p| p.strip_prefix('!')).any(|p| glob(p, &name));
                if !no && p.iter().any(|p| !p.starts_with('!') && glob(p, &name)) {
                    for (k, v) in &b.options {
                        opts.entry(k).or_insert(v);
                    }
                }
            }
            let get = |k: &str| opts.get(k).copied().unwrap_or("").to_string();
            let jump = get("proxyjump");
            Found {
                address: match get("hostname") {
                    h if h.is_empty() => name.clone(),
                    h => h.replace("%h", &name),
                },
                port: get("port").parse().unwrap_or(22),
                user: get("user"),
                key_file: get("identityfile"),
                jump: if jump.eq_ignore_ascii_case("none") { String::new() } else { jump.split(',').next_back().unwrap_or("").trim().to_string() },
                forward_agent: get("forwardagent").eq_ignore_ascii_case("yes"),
                name,
                ..Default::default()
            }
        })
        .collect()
}

fn read_includes(dir: &Path) -> impl Fn(&str) -> Vec<String> + '_ {
    move |pattern: &str| {
        let p = home(pattern);
        let p = if p.is_absolute() { p } else { dir.join(p) };
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !name.contains(['*', '?']) {
            return std::fs::read_to_string(&p).into_iter().collect();
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(p.parent().unwrap_or(dir)).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| f.file_name().is_some_and(|n| glob(&name, &n.to_string_lossy()))).collect();
        files.sort();
        files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect()
    }
}

type Sections = Vec<(String, HashMap<String, String>)>;

#[cfg(any(windows, test))]
fn registry(text: &str, root: &str) -> Sections {
    let mut out: Sections = vec![];
    for line in text.lines() {
        if line.starts_with("HKEY") {
            let name = line.trim_end().get(root.len()..).filter(|_| line.to_lowercase().starts_with(&root.to_lowercase())).unwrap_or("").trim_start_matches('\\');
            out.push((unescape(name), HashMap::new()));
        } else if let Some((_, values)) = out.last_mut() {
            let line = line.trim_start();
            let Some(at) = line.find("    REG_") else { continue };
            let (kind, value) = line[at + 4..].split_once("    ").unwrap_or((&line[at + 4..], ""));
            let value = if kind == "REG_DWORD" { u32::from_str_radix(value.trim().trim_start_matches("0x"), 16).map(|n| n.to_string()).unwrap_or_default() } else { value.trim_end_matches('\r').to_string() };
            values.insert(line[..at].to_string(), value);
        }
    }
    out.retain(|(n, _)| !n.is_empty());
    out
}

fn ini(text: &str) -> Sections {
    let mut out: Sections = vec![];
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((unescape(name), HashMap::new()));
        } else if let (Some((k, v)), Some((_, values))) = (line.split_once('='), out.last_mut()) {
            values.insert(k.trim().into(), v.trim().into());
        }
    }
    out
}

fn putty(all: Sections) -> Vec<Found> {
    all.into_iter()
        .filter(|(name, v)| name != "Default Settings" && v.get("Protocol").is_none_or(|p| p == "ssh"))
        .filter_map(|(name, v)| {
            let get = |k: &str| v.get(k).cloned().unwrap_or_default();
            let full = get("HostName");
            let (user, address) = full.rsplit_once('@').map(|(u, a)| (u.to_string(), a.to_string())).unwrap_or((get("UserName"), full.clone()));
            let found = Found { name, address, user, port: get("PortNumber").parse().unwrap_or(22), key_file: get("PublicKeyFile"), forward_agent: get("AgentFwd") == "1", ..Default::default() };
            (!found.address.is_empty()).then_some(found)
        })
        .collect()
}

fn winscp(all: Sections) -> Vec<Found> {
    all.into_iter()
        .filter(|(name, v)| name != "Default Settings" && v.get("FSProtocol").and_then(|p| p.parse::<u32>().ok()).is_none_or(|p| p <= 2))
        .filter_map(|(name, v)| {
            let get = |k: &str| unescape(v.get(k).map(String::as_str).unwrap_or(""));
            let (group, name) = name.rsplit_once('/').map(|(g, n)| (g.to_string(), n.to_string())).unwrap_or((String::new(), name));
            let found = Found { name, group, address: get("HostName"), user: get("UserName"), port: get("PortNumber").parse().unwrap_or(22), key_file: get("PublicKeyFile"), ..Default::default() };
            (!found.address.is_empty()).then_some(found)
        })
        .collect()
}

pub fn tailscale(text: &str) -> Result<Vec<Found>> {
    let v: Value = serde_json::from_str(text).context("Tailscale answered something Burrow cannot read")?;
    if v["BackendState"].as_str().is_some_and(|s| s != "Running") {
        bail!("Tailscale is not connected. Turn it on and try again.");
    }
    let mut out: Vec<Found> = v["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|p| !matches!(p["OS"].as_str(), Some("iOS" | "android" | "tvOS")) && !p["ShareeNode"].as_bool().unwrap_or(false))
        .filter_map(|p| {
            let dns = p["DNSName"].as_str().unwrap_or("").trim_end_matches('.').to_string();
            let ip = p["TailscaleIPs"][0].as_str().unwrap_or("").to_string();
            let name = dns.split('.').next().filter(|n| !n.is_empty()).or(p["HostName"].as_str()).unwrap_or("").to_string();
            let mut tags = vec!["tailscale".to_string()];
            tags.extend(p["OS"].as_str().filter(|o| !o.is_empty()).map(str::to_lowercase));
            let address = if dns.is_empty() { ip } else { dns };
            (!address.is_empty()).then(|| Found { name, address, port: 22, tags, group: "Tailscale".into(), ..Default::default() })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or("");
    let sep = [',', ';', '\t'].into_iter().max_by_key(|s| first.matches(*s).count()).unwrap_or(',');
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell).trim_end_matches('\r').to_string());
                rows.push(std::mem::take(&mut row));
            }
            c if c == sep && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    rows
}

pub fn csv(text: &str) -> Result<Vec<Found>> {
    let rows = csv_rows(text);
    let head: Vec<String> = rows.first().map(|r| r.iter().map(|c| c.trim().to_lowercase()).collect()).unwrap_or_default();
    let col = |names: &[&str]| names.iter().find_map(|n| head.iter().position(|h| h == n));
    let address = col(&["hostname/ip", "address", "hostname", "host", "ip"]).ok_or_else(|| anyhow!("The first line of the file has to name the columns, and one of them has to be address, hostname or ip"))?;
    let cols = [col(&["label", "name", "title"]), col(&["port"]), col(&["username", "user", "login"]), col(&["password"]), col(&["groups", "group", "folder"]), col(&["tags"]), col(&["protocol"])];
    Ok(rows[1..]
        .iter()
        .filter_map(|r| {
            let get = |c: Option<usize>| c.and_then(|c| r.get(c)).map(|s| s.trim().to_string()).unwrap_or_default();
            let [label, port, user, password, group, tags, protocol] = cols.map(get);
            let address = get(Some(address));
            if address.is_empty() || !(protocol.is_empty() || protocol.eq_ignore_ascii_case("ssh") || protocol.eq_ignore_ascii_case("sftp")) {
                return None;
            }
            let tags = tags.split([',', ';']).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
            Some(Found { name: if label.is_empty() { address.clone() } else { label }, address, user, password, group, tags, port: port.parse().unwrap_or(22), ..Default::default() })
        })
        .collect())
}

#[derive(Default)]
struct Inventory {
    hosts: BTreeMap<String, Map<String, Value>>,
    order: Vec<String>,
    groups: BTreeMap<String, Group>,
}

#[derive(Default, Clone)]
struct Group {
    hosts: Vec<String>,
    children: Vec<String>,
    vars: Map<String, Value>,
}

fn ranges(name: &str) -> Vec<String> {
    let Some((before, rest)) = name.split_once('[') else { return vec![name.to_string()] };
    let Some((range, after)) = rest.split_once(']') else { return vec![name.to_string()] };
    let parts: Vec<&str> = range.split(':').collect();
    let Some((from, to)) = parts.first().zip(parts.get(1)) else { return vec![name.to_string()] };
    let step = parts.get(2).and_then(|s| s.parse().ok()).filter(|s| *s > 0).unwrap_or(1);
    let middle: Vec<String> = match (from.parse::<usize>(), to.parse::<usize>()) {
        (Ok(a), Ok(b)) if b >= a && (b - a) / step < 1000 => (a..=b).step_by(step).map(|n| format!("{n:0w$}", w = if from.starts_with('0') { from.len() } else { 0 })).collect(),
        _ => match (from.bytes().next(), to.bytes().next()) {
            (Some(a), Some(b)) if from.len() == 1 && to.len() == 1 && a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => (a..=b).step_by(step).map(|c| (c as char).to_string()).collect(),
            _ => return vec![name.to_string()],
        },
    };
    middle.iter().flat_map(|m| ranges(after).into_iter().map(move |a| format!("{before}{m}{a}"))).take(5000).collect()
}

impl Inventory {
    fn host(&mut self, group: &str, name: &str, vars: Map<String, Value>) {
        for n in ranges(name) {
            if !self.hosts.contains_key(&n) {
                self.order.push(n.clone());
            }
            self.hosts.entry(n.clone()).or_default().extend(vars.clone());
            let g = self.groups.entry(group.into()).or_default();
            if !g.hosts.contains(&n) {
                g.hosts.push(n);
            }
        }
    }

    fn from_ini(text: &str) -> Inventory {
        let mut inv = Inventory::default();
        let mut section = ("ungrouped".to_string(), String::new());
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';'])) {
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
                section = s.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((s.to_string(), String::new()));
                inv.groups.entry(section.0.clone()).or_default();
                continue;
            }
            match section.1.as_str() {
                "children" => inv.groups.entry(section.0.clone()).or_default().children.push(line.to_string()),
                "vars" => {
                    if let Some((k, v)) = line.split_once('=') {
                        inv.groups.entry(section.0.clone()).or_default().vars.insert(k.trim().into(), v.trim().trim_matches(['"', '\'']).into());
                    }
                }
                _ => {
                    let words = shell_words::split(line).unwrap_or_else(|_| line.split_whitespace().map(String::from).collect());
                    let words: Vec<String> = words.into_iter().take_while(|w| !w.starts_with('#')).collect();
                    let Some(name) = words.first() else { continue };
                    let vars = words[1..].iter().filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_string(), v.into())).collect();
                    inv.host(&section.0, name, vars);
                }
            }
        }
        inv
    }

    fn from_tree(v: &Value) -> Inventory {
        fn walk(inv: &mut Inventory, name: &str, g: &Value, depth: u8) {
            if depth > 20 {
                return;
            }
            inv.groups.entry(name.into()).or_default();
            for (h, vars) in g["hosts"].as_object().into_iter().flatten() {
                inv.host(name, h, vars.as_object().cloned().unwrap_or_default());
            }
            inv.groups.entry(name.into()).or_default().vars.extend(g["vars"].as_object().cloned().unwrap_or_default());
            for (c, child) in g["children"].as_object().into_iter().flatten() {
                inv.groups.entry(name.into()).or_default().children.push(c.clone());
                walk(inv, c, child, depth + 1);
            }
        }
        let mut inv = Inventory::default();
        for (name, g) in v.as_object().into_iter().flatten() {
            walk(&mut inv, name, g, 0);
        }
        inv
    }

    fn from_list(v: &Value) -> Inventory {
        let mut inv = Inventory::default();
        let texts = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() };
        for (name, g) in v.as_object().into_iter().flatten().filter(|(n, _)| *n != "_meta") {
            let hosts = if g.is_array() { texts(g) } else { texts(&g["hosts"]) };
            for h in hosts {
                let vars = v["_meta"]["hostvars"][&h].as_object().cloned().unwrap_or_default();
                inv.host(name, &h, vars);
            }
            let e = inv.groups.entry(name.clone()).or_default();
            e.children = texts(&g["children"]);
            e.vars = g["vars"].as_object().cloned().unwrap_or_default();
        }
        inv
    }

    fn above(&self, group: &str, out: &mut Vec<String>) {
        if out.iter().any(|g| g == group) {
            return;
        }
        out.push(group.to_string());
        for (p, g) in &self.groups {
            if g.children.iter().any(|c| c == group) {
                self.above(p, out);
            }
        }
    }

    fn found(&self) -> Vec<Found> {
        self.order
            .iter()
            .map(|name| {
                let mut groups = vec![];
                for (g, _) in self.groups.iter().filter(|(_, g)| g.hosts.contains(name)) {
                    self.above(g, &mut groups);
                }
                let var = |keys: &[&str]| -> String {
                    let own = &self.hosts[name];
                    let all = std::iter::once(own).chain(groups.iter().map(|g| &self.groups[g].vars)).chain(self.groups.get("all").map(|g| &g.vars));
                    all.into_iter()
                        .find_map(|vars| keys.iter().find_map(|k| vars.get(*k)))
                        .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
                        .filter(|v| !v.contains("{{") && !v.starts_with("$ANSIBLE_VAULT"))
                        .unwrap_or_default()
                };
                let mut named: Vec<String> = groups.iter().filter(|g| *g != "all" && *g != "ungrouped").cloned().collect();
                let group = if named.is_empty() { String::new() } else { named.remove(0) };
                let (name, inline_port) = name.rsplit_once(':').and_then(|(n, p)| Some((n, p.parse::<u16>().ok()?))).filter(|(n, _)| !n.contains(':')).map(|(n, p)| (n.to_string(), Some(p))).unwrap_or((name.clone(), None));
                let address = var(&["ansible_host", "ansible_ssh_host"]);
                Found {
                    address: if address.is_empty() { name.clone() } else { address },
                    port: var(&["ansible_port", "ansible_ssh_port"]).parse().ok().or(inline_port).unwrap_or(22),
                    user: var(&["ansible_user", "ansible_ssh_user"]),
                    password: var(&["ansible_password", "ansible_ssh_pass", "ansible_ssh_password"]),
                    key_file: var(&["ansible_ssh_private_key_file", "ansible_private_key_file"]),
                    name,
                    group,
                    tags: named,
                    ..Default::default()
                }
            })
            .filter(|f| f.address != "localhost" && f.address != "127.0.0.1")
            .collect()
    }
}

fn yaml_value(t: &str) -> Value {
    let t = t.trim();
    if let Some(q) = t.chars().next().filter(|c| *c == '"' || *c == '\'') {
        return t[1..].split(q).next().unwrap_or("").into();
    }
    let t = t.split(" #").next().unwrap_or("").trim();
    if t.is_empty() || t == "~" || t == "null" || t == "{}" { Value::Null } else { t.into() }
}

pub fn yaml_tree(text: &str) -> Value {
    let lines: Vec<(usize, &str)> = text.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.starts_with("---") && !l.starts_with("...")).map(|l| (l.len() - l.trim_start().len(), l.trim())).collect();
    fn read(lines: &[(usize, &str)], at: &mut usize, depth: u8) -> Value {
        let mut out = Map::new();
        let Some(&(level, _)) = lines.get(*at) else { return Value::Null };
        while let Some(&(indent, line)) = lines.get(*at) {
            if indent < level {
                break;
            }
            *at += 1;
            if indent > level || line.starts_with("- ") {
                continue;
            }
            let quoted = line.chars().next().filter(|c| *c == '"' || *c == '\'');
            let split = match quoted {
                Some(q) => line[1..].find(q).and_then(|i| line[i + 2..].strip_prefix(':').map(|v| (line[1..i + 1].to_string(), v))),
                None => line.split_once(": ").map(|(k, v)| (k.to_string(), v)).or_else(|| line.strip_suffix(':').map(|k| (k.to_string(), ""))),
            };
            let Some((key, value)) = split else { continue };
            let value = yaml_value(value);
            let deeper = lines.get(*at).is_some_and(|(i, _)| *i > level);
            out.insert(key.trim().to_string(), if value.is_null() && deeper && depth < 40 { read(lines, at, depth + 1) } else { value });
        }
        Value::Object(out)
    }
    read(&lines, &mut 0, 0)
}

pub fn file(name: &str, text: &str) -> Result<Vec<Found>> {
    let lower = name.to_lowercase();
    let found = if lower.ends_with(".csv") || lower.ends_with(".tsv") {
        csv(text)?
    } else if text.trim_start().starts_with('{') {
        let v: Value = serde_json::from_str(text).context("This JSON file is not complete")?;
        if v["_meta"].is_object() || v.as_object().is_some_and(|m| m.values().any(|g| g["hosts"].is_array())) { Inventory::from_list(&v).found() } else { Inventory::from_tree(&v).found() }
    } else if lower.ends_with(".yml") || lower.ends_with(".yaml") {
        Inventory::from_tree(&yaml_tree(text)).found()
    } else {
        Inventory::from_ini(text).found()
    };
    if found.is_empty() {
        bail!("No servers found in this file. Burrow reads CSV files with a line of column names, and Ansible inventories (INI, YAML or JSON).");
    }
    Ok(found)
}

fn output(program: &str, args: &[&str]) -> Result<String> {
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(windows)]
fn sessions(path: &str) -> Sections {
    output("reg", &["query", &format!(r"HKCU\{path}"), "/s"]).map(|t| registry(&t, &format!(r"HKEY_CURRENT_USER\{path}"))).unwrap_or_default()
}

#[cfg(not(windows))]
fn sessions(_path: &str) -> Sections {
    vec![]
}

fn putty_files() -> Sections {
    let dir = dirs::home_dir().unwrap_or_default().join(".putty").join("sessions");
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            Some((unescape(&e.file_name().to_string_lossy()), text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()))
        })
        .collect()
}

fn tailscale_status() -> Result<String> {
    let places: &[&str] = if cfg!(windows) { &["tailscale", r"C:\Program Files\Tailscale\tailscale.exe"] } else { &["tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale", "/usr/local/bin/tailscale"] };
    for p in places {
        match output(p, &["status", "--json"]) {
            Err(e) if e.downcast_ref::<std::io::Error>().is_some() => continue,
            r => return r,
        }
    }
    bail!("Tailscale is not installed on this computer")
}

pub fn look(source: Source, path: Option<PathBuf>) -> Result<Vec<Found>> {
    let mut found = match source {
        Source::SshConfig => {
            let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
            let file = dir.join("config");
            let text = std::fs::read_to_string(&file).map_err(|_| anyhow!("There is no {}", file.display()))?;
            let found = ssh_config(&text, &read_includes(&dir));
            found
        }
        Source::Putty => {
            let mut all = sessions(r"Software\SimonTatham\PuTTY\Sessions");
            all.extend(putty_files());
            putty(all)
        }
        Source::WinScp => {
            let root = r"Software\Martin Prikryl\WinSCP 2\Sessions";
            let mut all = sessions(root);
            let ini_file = dirs::config_dir().unwrap_or_default().join("WinSCP.ini");
            if let Ok(t) = std::fs::read_to_string(ini_file) {
                all.extend(ini(&t).into_iter().filter_map(|(n, v)| Some((n.strip_prefix("Sessions\\")?.to_string(), v))));
            }
            winscp(all)
        }
        Source::Tailscale => tailscale(&tailscale_status()?)?,
        Source::File => {
            let p = path.ok_or_else(|| anyhow!("No file"))?;
            if std::fs::metadata(&p)?.len() > 20_000_000 {
                bail!("This file is too big to be a list of servers");
            }
            file(&p.to_string_lossy(), &String::from_utf8_lossy(&std::fs::read(&p)?))?
        }
    };
    found.retain(Found::good);
    if found.is_empty() {
        bail!("No SSH servers found in {}", source.label());
    }
    Ok(found)
}

fn saved(v: &Vault, f: &Found) -> bool {
    let h = f.host();
    v.hosts.iter().any(|x| model::same_address(x, &h) && (f.user.is_empty() || x.username == f.user))
}

pub fn add(v: &mut Vault, list: &[Found]) -> (usize, Vec<String>) {
    let mut notes = vec![];
    let mut added: Vec<(String, &Found)> = vec![];
    for f in list {
        let mut h = f.host();
        if !f.key_file.is_empty() {
            let path = home(&unescape(&f.key_file));
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|pem| match v.keys.iter().find(|k| k.private_key == pem) {
                Some(k) => Ok(k.id.clone()),
                None => {
                    let k = crate::ssh::key_from_pem(&name, &pem, "")?;
                    v.keys.push(k);
                    Ok(v.keys[v.keys.len() - 1].id.clone())
                }
            }) {
                Ok(id) => h.key_id = id,
                Err(_) => {
                    let note = format!("{}: add the key {name} yourself on the Keys page", f.name);
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                }
            }
        }
        model::limit_like(&v.hosts, &mut h);
        added.push((h.id.clone(), f));
        v.hosts.push(h);
    }
    for (id, f) in &added {
        if f.jump.is_empty() {
            continue;
        }
        let name = f.jump.rsplit_once('@').map(|(_, h)| h).unwrap_or(&f.jump).trim_start_matches("ssh://");
        let name = name.split(':').next().unwrap_or(name);
        match v.find_host(&f.jump).or_else(|| v.find_host(name)).map(|h| h.id.clone()).filter(|j| j != id) {
            Some(j) => v.hosts.iter_mut().filter(|h| h.id == *id).for_each(|h| h.jump_host = j.clone()),
            None => notes.push(format!("{}: it connects through {}, which is not in Burrow", f.name, f.jump)),
        }
    }
    (added.len(), notes)
}

fn alias(name: &str, used: &mut HashSet<String>) -> String {
    let t: String = name.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let t = t.trim_matches('-');
    let base = if t.is_empty() { "server".to_string() } else { t.to_lowercase() };
    let mut out = base.clone();
    let mut n = 2;
    while !used.insert(out.clone()) {
        out = format!("{base}-{n}");
        n += 1;
    }
    out
}

pub fn export(v: &Vault, key_files: &HashMap<String, String>) -> (String, Vec<String>) {
    let clean = |s: &str| !s.is_empty() && !s.starts_with('-') && !s.contains(|c: char| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '%' | '$' | '`'));
    let mut used = HashSet::new();
    let mut notes = vec![];
    let names: HashMap<&str, String> = v.hosts.iter().filter(|h| clean(h.address.trim())).map(|h| (h.id.as_str(), alias(&h.display_name(), &mut used))).collect();
    let mut out = String::from("# Written by Burrow. Export again to refresh it, changes made here are lost.\n");
    for h in &v.hosts {
        let Some(name) = names.get(h.id.as_str()) else {
            notes.push(format!("{} was left out, ssh cannot read its address", h.display_name()));
            continue;
        };
        out.push_str(&format!("\nHost {name}\n    HostName {}\n", h.address.trim().trim_matches(['[', ']'])));
        if clean(h.username.trim()) {
            out.push_str(&format!("    User {}\n", h.username.trim()));
        }
        if h.port != 22 {
            out.push_str(&format!("    Port {}\n", h.port));
        }
        if let Some(j) = names.get(h.jump_host.as_str()) {
            out.push_str(&format!("    ProxyJump {j}\n"));
        }
        if h.forward_agent {
            out.push_str("    ForwardAgent yes\n");
        }
        if let Some(k) = v.keys.iter().find(|k| k.id == h.key_id) {
            match k.public_key.split_whitespace().nth(1).and_then(|b| key_files.get(b)) {
                Some(f) => out.push_str(&format!("    IdentityFile \"{f}\"\n")),
                None => notes.push(format!("{name} uses the key \"{}\", which is only in Burrow. Save it in ~/.ssh and export again, or add it to your SSH agent.", k.name)),
            }
        }
    }
    (out, notes)
}

fn key_files(dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(name) = e.file_name().to_str().and_then(|n| n.strip_suffix(".pub")).map(String::from) else { continue };
        if let (true, Some(blob)) = (dir.join(&name).exists(), std::fs::read_to_string(e.path()).ok().and_then(|t| t.split_whitespace().nth(1).map(String::from))) {
            out.insert(blob, format!("~/.ssh/{name}"));
        }
    }
    out
}

const OWN_FILE: &str = "burrow.conf";

pub fn write_export(dir: &Path, text: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    crate::secure::write_private(&dir.join(OWN_FILE), text.as_bytes())?;
    let config = dir.join("config");
    let old = match std::fs::read_to_string(&config) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("Cannot read {}", config.display())),
    };
    if old.lines().any(|l| config_words(l) == ["Include", OWN_FILE]) {
        return Ok(());
    }
    if !old.is_empty() {
        let copy = dir.join("config.before-burrow");
        if !copy.exists() {
            std::fs::copy(&config, copy)?;
        }
    }
    let tmp = dir.join("config.burrow-tmp");
    let end = if old.contains("\r\n") { "\r\n" } else { "\n" };
    crate::secure::write_private(&tmp, format!("Include {OWN_FILE}{end}{end}{old}").as_bytes())?;
    std::fs::rename(&tmp, std::fs::canonicalize(&config).unwrap_or(config))?;
    Ok(())
}

struct Choice {
    found: Found,
    on: bool,
    saved: bool,
}

#[derive(Default)]
pub struct State {
    import: Option<(Source, Vec<Choice>)>,
    looking: Option<(Source, Job<Vec<Found>>)>,
    group: String,
    export: Option<(String, Vec<String>)>,
}

pub fn start(app: &mut App, source: Source) {
    let job = Job::default();
    if source == Source::File {
        let fut = rfd::AsyncFileDialog::new().pick_file();
        job.start(&app.shared.rt, &app.shared.ctx, async move {
            let Some(h) = fut.await else { return Ok(vec![]) };
            let path = Some(h.path().to_path_buf());
            tokio::task::spawn_blocking(move || look(source, path)).await?
        });
    } else {
        job.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || look(source, None)).await? });
    }
    app.pages.imports = State { looking: Some((source, job)), ..Default::default() };
}

pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    for s in Source::ALL {
        if ui.button(format!("From {}", if s == Source::File { "a file (Termius CSV, Ansible)…" } else { s.label() })).clicked() {
            ui.close();
            start(app, s);
        }
    }
}

pub fn start_export(app: &mut App) {
    let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
    app.pages.imports.export = Some(export(&app.vault, &key_files(&dir)));
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if let Some((source, job)) = app.pages.imports.looking.take() {
        match job.take() {
            None => {
                let mut stop = false;
                crate::changes_page::modal(ctx, "import", |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking for servers");
                        stop = ui.button("Cancel").clicked();
                    });
                });
                if !stop {
                    app.pages.imports.looking = Some((source, job));
                }
            }
            Some(Err(e)) => app.toast(e, false),
            Some(Ok(found)) => {
                let list = found.into_iter().map(|f| (saved(&app.vault, &f), f)).map(|(saved, found)| Choice { found, on: !saved, saved }).collect();
                app.pages.imports.import = Some((source, list));
            }
        }
    }
    import_window(app, ctx);
    export_window(app, ctx);
}

fn import_window(app: &mut App, ctx: &egui::Context) {
    let Some((source, mut list)) = app.pages.imports.import.take() else { return };
    let mut answer = None;
    let groups = app.vault.groups();
    let group = &mut app.pages.imports.group;
    crate::changes_page::modal(ctx, "import", |ui| {
        let on = list.iter().filter(|c| c.on).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new(if list.len() == 1 { "1 server found".to_string() } else { format!("{} servers found", list.len()) }).strong().size(16.0).color(pal::TEXT()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link("None").clicked() {
                    list.iter_mut().for_each(|c| c.on = false);
                }
                if ui.link("All").clicked() {
                    list.iter_mut().for_each(|c| c.on = true);
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("import-list").max_height((ctx.content_rect().height() * 0.85 - 235.0).clamp(120.0, 420.0)).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 22.0;
            for c in list.iter_mut() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut c.on, "");
                    ui.add(egui::Label::new(RichText::new(&c.found.name).color(pal::TEXT())).truncate());
                    let mut about = if c.found.target() == c.found.name { String::new() } else { c.found.target() };
                    if c.saved {
                        about.push_str("  ·  already saved");
                    }
                    ui.add(egui::Label::new(RichText::new(about).size(12.0).color(pal::MUTED())).truncate());
                });
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Put them in a group");
            ui.add(kit::field(group).hint_text("as they were").desired_width(180.0));
            if !groups.is_empty() {
                crate::ui::menu_button(ui, icon::CARET_DOWN, |ui| {
                    for g in &groups {
                        if ui.button(g).clicked() {
                            *group = g.clone();
                            ui.close();
                        }
                    }
                }).response.on_hover_text("Pick a group");
            }
        });
        let hint = match source {
            Source::Putty | Source::WinScp => "Keys are copied too. Passwords stay in the other program, type them when you connect.",
            Source::File => "Passwords written in the file are copied too. Delete the file afterwards if you do not need it.",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label(RichText::new(hint).size(12.0).color(pal::MUTED()));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(on > 0, kit::primary_button(&if on == 1 { "Import 1 server".to_string() } else { format!("Import {on} servers") })).clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    });
    match answer {
        None => app.pages.imports.import = Some((source, list)),
        Some(false) => {}
        Some(true) => {
            let group = app.pages.imports.group.trim().to_string();
            let picked: Vec<Found> = list.into_iter().filter(|c| c.on).map(|c| Found { group: if group.is_empty() { c.found.group.clone() } else { group.clone() }, ..c.found }).collect();
            let (n, notes) = add(&mut app.vault, &picked);
            app.save();
            app.toast(if n == 1 { "Imported 1 server".to_string() } else { format!("Imported {n} servers") }, true);
            for note in notes.iter().take(3) {
                app.toast(note.clone(), false);
            }
            if notes.len() > 3 {
                app.toast(format!("{} more servers need a key or a jump server", notes.len() - 3), false);
            }
        }
    }
}

fn export_window(app: &mut App, ctx: &egui::Context) {
    let Some((text, notes)) = app.pages.imports.export.take() else { return };
    let mut close = false;
    crate::changes_page::modal(ctx, "export-ssh", |ui| {
        ui.label(RichText::new("Let the normal ssh command know these servers").strong().size(16.0).color(pal::TEXT()));
        ui.label(RichText::new(format!("Burrow writes them to ~/.ssh/{OWN_FILE} and adds one line to ~/.ssh/config. Passwords and private keys are not written.")).size(12.5).color(pal::MUTED()));
        ui.add_space(6.0);
        egui::Frame::new().fill(pal::TOP()).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("export-text").max_height((ctx.content_rect().height() * 0.85 - 275.0).clamp(100.0, 320.0)).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text.trim_end()).monospace().size(12.0).color(pal::TEXT())).wrap());
            });
        });
        if !notes.is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("export-notes").max_height(70.0).auto_shrink([false, true]).show(ui, |ui| {
                for n in &notes {
                    ui.add(egui::Label::new(RichText::new(n).size(12.0).color(pal::WARN())).wrap());
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(kit::primary_button("Write the file")).clicked() {
                close = true;
                let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
                match write_export(&dir, &text) {
                    Ok(()) => app.toast("Done. Try ssh and the name of a server in any console.", true),
                    Err(e) => app.toast(format!("{e:#}"), false),
                }
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(text.clone());
                app.toast("Copied", true);
            }
            close |= ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if !close {
        app.pages.imports.export = Some((text, notes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(f: &[Found]) -> Vec<String> {
        f.iter().map(|f| format!("{} {} [{}]", f.name, f.target(), f.group)).collect()
    }

    #[test]
    fn ssh_config_follows_the_rules_of_ssh() {
        let text = "User everyone\nInclude extra/*\nHost web web-2\n  HostName=10.0.0.1\n  Port 2222\nHost db\n  HostName db.example.com\n  User postgres\n  ProxyJump admin@web:22\n  IdentityFile \"~/my keys/id\"\nHost *.lan !bad.lan\n  Port 22\nMatch exec \"true\"\n  User hacker\nHost web*\n  ForwardAgent yes\n";
        let f = ssh_config(text, &|p| if p == "extra/*" { vec!["Host extra\n  HostName %h.example.com\n  User me\n".into()] } else { vec![] });
        assert_eq!(lines(&f), ["extra everyone@extra.example.com []", "web everyone@10.0.0.1:2222 []", "web-2 everyone@10.0.0.1:2222 []", "db everyone@db.example.com []"]);
        assert_eq!((f[3].jump.as_str(), f[3].key_file.as_str()), ("admin@web:22", "~/my keys/id"));
        assert!(f[1].forward_agent && !f[3].forward_agent);
        assert!(ssh_config("Host a\nInclude x", &|_| vec!["Include x\n".into()]).len() == 1);
    }

    #[test]
    fn putty_and_winscp_sessions_are_read() {
        let root = r"HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions";
        let text = format!("\r\n{root}\\Default%20Settings\r\n    HostName    REG_SZ    \r\n\r\n{root}\\My%20web%20%C4%85\r\n    HostName    REG_SZ    root@10.0.0.1\r\n    PortNumber    REG_DWORD    0x8ae\r\n    Protocol    REG_SZ    ssh\r\n    PublicKeyFile    REG_SZ    C:\\my keys\\a.ppk\r\n\r\n{root}\\modem\r\n    HostName    REG_SZ    COM1\r\n    Protocol    REG_SZ    serial\r\n");
        let f = putty(registry(&text, root));
        assert_eq!(lines(&f), ["My web ą root@10.0.0.1:2222 []"]);
        assert_eq!(f[0].key_file, r"C:\my keys\a.ppk");
        let f = winscp(ini("[Sessions\\x]\n[shop/web%201]\nHostName=web.example.com\nUserName=deploy\nPortNumber=2022\n[ftp]\nHostName=f\nFSProtocol=5\n"));
        assert_eq!(lines(&f), ["web 1 deploy@web.example.com:2022 [shop]"]);
    }

    #[test]
    fn tailscale_shows_computers_and_skips_phones() {
        let t = r#"{"BackendState":"Running","Peer":{"a":{"HostName":"Web","DNSName":"web.tail1.ts.net.","OS":"linux","TailscaleIPs":["100.1.1.1"]},"b":{"HostName":"Phone","DNSName":"phone.tail1.ts.net.","OS":"iOS","TailscaleIPs":["100.1.1.2"]},"c":{"HostName":"old","DNSName":"","OS":"","TailscaleIPs":["100.1.1.3"]}}}"#;
        assert_eq!(lines(&tailscale(t).unwrap()), ["old 100.1.1.3 [Tailscale]", "web web.tail1.ts.net [Tailscale]"]);
        assert!(tailscale(r#"{"BackendState":"Stopped","Peer":null}"#).is_err());
        assert!(tailscale("no").is_err());
    }

    #[test]
    fn csv_columns_are_found_by_name() {
        let t = "\u{feff}Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password\r\nShop,\"Web, main\",\"a,b\",10.0.0.1,ssh,2222,root,\"p\"\"1\"\r\n,,,10.0.0.2,ssh,,,\r\n,old,,10.0.0.3,telnet,23,,\r\n\r\n";
        let f = file("x.csv", t).unwrap();
        assert_eq!(lines(&f), ["Web, main root@10.0.0.1:2222 [Shop]", "10.0.0.2 10.0.0.2 []"]);
        assert_eq!((f[0].password.as_str(), f[0].tags.len()), ("p\"1", 2));
        assert_eq!(lines(&file("x.csv", "name;ip\nweb;1.2.3.4\n").unwrap()), ["web 1.2.3.4 []"]);
        assert!(file("x.csv", "a,b\n1,2\n").is_err());
    }

    #[test]
    fn ansible_inventories_give_the_same_servers() {
        let ini = "# all\nalone ansible_host=10.0.0.9\n[web]\nweb[01:02].example.com ansible_port=2222\n[db]\ndb.example.com:2022 ansible_user=postgres # main\n[shop:children]\nweb\ndb\n[shop:vars]\nansible_user=deploy\nansible_ssh_private_key_file=~/.ssh/shop\n";
        let f = file("hosts", ini).unwrap();
        assert_eq!(lines(&f), ["alone 10.0.0.9 []", "web01.example.com deploy@web01.example.com:2222 [web]", "web02.example.com deploy@web02.example.com:2222 [web]", "db.example.com postgres@db.example.com:2022 [db]"]);
        assert_eq!((f[1].key_file.as_str(), f[1].tags.clone()), ("~/.ssh/shop", vec!["shop".to_string()]));
        let yaml = "---\nall:\n  hosts:\n    alone:\n      ansible_host: 10.0.0.9\n  children:\n    shop:\n      vars:\n        ansible_user: deploy # everyone\n      children:\n        web:\n          hosts:\n            \"web[01:02].example.com\":\n              ansible_port: 2222\n        db:\n          hosts:\n            db.example.com: { }\n";
        let f = file("hosts.yml", yaml).unwrap();
        assert_eq!(lines(&f), ["alone 10.0.0.9 []", "web01.example.com deploy@web01.example.com:2222 [web]", "web02.example.com deploy@web02.example.com:2222 [web]", "db.example.com deploy@db.example.com [db]"]);
        let json = r#"{"_meta":{"hostvars":{"a":{"ansible_host":"10.0.0.1","ansible_port":2222,"ansible_password":"{{ secret }}"}}},"all":{"children":["web"]},"web":{"hosts":["a","localhost"]}}"#;
        let f = file("x.json", json).unwrap();
        assert_eq!(lines(&f), ["a 10.0.0.1:2222 [web]"]);
        assert_eq!(f[0].password, "");
    }

    #[test]
    fn strange_files_do_not_break_it() {
        for t in ["", "[", "[a:vars", "a:\n b:\n  - c\n d", "{\"a\":1}", "\"", "x[1:", "x[1:99999999999]", "'a", "all:\n\thosts:\n"] {
            for n in ["a", "a.yml", "a.csv", "a.json"] {
                let _ = file(n, t);
            }
            ssh_config(t, &|_| vec![]);
        }
        assert_eq!(ranges("x[a:c]y[1:2]").len(), 6);
        assert!(!Found { name: "a".into(), address: "-oProxyCommand=x".into(), port: 22, ..Default::default() }.good());
    }

    #[test]
    fn servers_are_added_with_their_key_and_jump_server() {
        let dir = std::env::temp_dir().join(format!("burrow-imports-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crate::ssh::generate_key("k", "ed25519").unwrap();
        std::fs::write(dir.join("id"), &key.private_key).unwrap();
        let text = format!("Host web\n  HostName 10.0.0.1\n  IdentityFile {}\nHost db\n  HostName 10.0.0.2\n  ProxyJump web\n  IdentityFile /missing\n", dir.join("id").display());
        let found = ssh_config(&text, &|_| vec![]);
        let mut v = Vault::default();
        let (n, notes) = add(&mut v, &found);
        assert_eq!((n, notes.len(), v.keys.len()), (2, 1, 1));
        assert_eq!((v.hosts[0].key_id.as_str(), v.hosts[1].jump_host.as_str()), (v.keys[0].id.as_str(), v.hosts[0].id.as_str()));
        assert!(saved(&v, &found[0]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exported_servers_come_back_the_same() {
        let mut v = Vault::default();
        let key = crate::ssh::generate_key("k", "ed25519").unwrap();
        v.hosts = vec![
            Host { label: "Shop web".into(), address: "10.0.0.1".into(), port: 2222, username: "deploy".into(), key_id: key.id.clone(), password: "secret".into(), ..Default::default() },
            Host { label: "shop web".into(), address: "10.0.0.2".into(), forward_agent: true, ..Default::default() },
            Host { label: "bad".into(), address: "x\nProxyCommand calc".into(), ..Default::default() },
        ];
        v.hosts[1].jump_host = v.hosts[0].id.clone();
        let blob = key.public_key.split_whitespace().nth(1).unwrap().to_string();
        v.keys.push(key);
        let (text, notes) = export(&v, &HashMap::new());
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(!text.contains("secret") && !text.contains("ProxyCommand"));
        let (text, _) = export(&v, &[(blob, "~/.ssh/shop key".to_string())].into());
        let f = ssh_config(&text, &|_| vec![]);
        assert_eq!(lines(&f), ["shop-web deploy@10.0.0.1:2222 []", "shop-web-2 10.0.0.2 []"]);
        assert_eq!((f[0].key_file.as_str(), f[1].jump.as_str(), f[1].forward_agent), ("~/.ssh/shop key", "shop-web", true));
    }

    #[test]
    fn the_own_ssh_config_gets_one_line() {
        let dir = std::env::temp_dir().join(format!("burrow-export-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config"), "Host mine\r\n  Port 1\r\n").unwrap();
        for _ in 0..2 {
            write_export(&dir, "Host web\n").unwrap();
        }
        assert_eq!(std::fs::read_to_string(dir.join("config")).unwrap(), "Include burrow.conf\r\n\r\nHost mine\r\n  Port 1\r\n");
        assert_eq!(std::fs::read_to_string(dir.join("config.before-burrow")).unwrap(), "Host mine\r\n  Port 1\r\n");
        assert_eq!(std::fs::read_to_string(dir.join("burrow.conf")).unwrap(), "Host web\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
