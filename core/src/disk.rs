use crate::job::{self, SUDO};
use crate::ssh::shell_quote;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub bytes: u64,
    pub dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub path: String,
    pub total: u64,
    pub items: Vec<Item>,
    pub fs: Option<(u64, u64)>,
}

#[derive(Clone, Debug)]
pub struct Hint {
    pub title: &'static str,
    pub detail: &'static str,
    pub bytes: u64,
    pub command: String,
}

pub fn norm(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

pub fn parent(path: &str) -> String {
    let p = norm(path);
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

pub fn protected(path: &str) -> bool {
    let p = norm(path);
    let depth = p.split('/').filter(|s| !s.is_empty()).count();
    if depth <= 1 {
        return true;
    }
    let system = ["/proc", "/sys", "/dev", "/run", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"];
    if system.iter().any(|s| p == *s || p.starts_with(&format!("{s}/"))) {
        return true;
    }
    if p.starts_with("/var/lib/") || p.split('/').any(|s| s == ".ssh") {
        return true;
    }
    matches!(parent(&p).as_str(), "/var" | "/var/lib" | "/home")
}

pub fn list_cmd(path: &str) -> String {
    let p = shell_quote(&norm(path));
    format!(
        "{SUDO}cd / ; $S du -x -k -a --max-depth=1 {p} 2>/dev/null | sort -rn | head -80; echo '@@@'; $S find {p} -mindepth 1 -maxdepth 1 -type d -printf '%f\\n' 2>/dev/null; echo '@@@'; df -k -P {p} 2>/dev/null | awk 'NR==2{{print $2\" \"$3}}'"
    )
}

pub fn parse_listing(path: &str, out: &str) -> Listing {
    let path = norm(path);
    let mut sections = out.split("@@@");
    let du = sections.next().unwrap_or("");
    let dirs: Vec<&str> = sections.next().unwrap_or("").lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let fs = sections.next().and_then(|s| {
        let mut it = s.split_whitespace();
        Some((it.next()?.parse::<u64>().ok()? * 1024, it.next()?.parse::<u64>().ok()? * 1024))
    });
    let mut l = Listing { path: path.clone(), fs, ..Default::default() };
    for line in du.lines() {
        let Some((kb, p)) = line.split_once('\t') else { continue };
        let Ok(kb) = kb.trim().parse::<u64>() else { continue };
        let p = norm(p);
        if p == path {
            l.total = kb * 1024;
            continue;
        }
        let name = p.rsplit('/').next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let dir = dirs.contains(&name.as_str());
        l.items.push(Item { name, bytes: kb * 1024, dir });
    }
    l.items.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    l
}

pub const HINTS_CMD: &str = r#"echo "journal $($S du -sk /var/log/journal 2>/dev/null | cut -f1)"
echo "oldlogs $($S find /var/log -type f \( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \) -printf '%s\n' 2>/dev/null | awk '{s+=$1} END {print int(s/1024)}')"
echo "apt $($S du -sk /var/cache/apt/archives 2>/dev/null | cut -f1)"
echo "coredump $($S du -sk /var/lib/systemd/coredump 2>/dev/null | cut -f1)"
echo "usercache $(du -sk ~/.cache 2>/dev/null | cut -f1)"
echo "npm $(du -sk ~/.npm/_cacache 2>/dev/null | cut -f1)"
if command -v docker >/dev/null 2>&1; then $S docker system df --format 'docker|{{.Type}}|{{.Reclaimable}}' 2>/dev/null; fi
true"#;

pub fn parse_hints(out: &str) -> Vec<Hint> {
    let mut v = vec![];
    let mut add = |title, detail, bytes: u64, command: &str, min: u64| {
        if bytes >= min {
            v.push(Hint { title, detail, bytes, command: format!("{SUDO}{command}") });
        }
    };
    const MB: u64 = 1024 * 1024;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("docker|") {
            let mut it = rest.split('|');
            let (kind, size) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let bytes = job::parse_human(size).unwrap_or(0);
            match kind {
                "Images" => add("Unused Docker images", "Images no container uses. Docker downloads them again if you need one.", bytes, "$S docker image prune -af", 100 * MB),
                "Build Cache" => add("Docker build cache", "Leftovers from building images.", bytes, "$S docker builder prune -af", 100 * MB),
                "Containers" => add("Stopped Docker containers", "Containers that are not running. Files stored inside them (not in volumes) are lost.", bytes, "$S docker container prune -f", 100 * MB),
                _ => {}
            }
            continue;
        }
        let Some((key, kb)) = line.split_once(' ') else { continue };
        let bytes = kb.trim().parse::<u64>().unwrap_or(0) * 1024;
        match key {
            "journal" => add("System journal", "Old system logs kept by journald. Burrow keeps the newest 200 MB.", bytes, "$S journalctl --vacuum-size=200M", 300 * MB),
            "oldlogs" => add("Old rotated logs", "Compressed and numbered log files in /var/log that nothing writes to any more.", bytes, r"$S find /var/log -type f \( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \) -delete", 50 * MB),
            "apt" => add("Downloaded packages", "Installers apt keeps after installing updates.", bytes, "$S apt-get clean", 50 * MB),
            "coredump" => add("Crash dumps", "Memory dumps of programs that crashed.", bytes, "$S sh -c 'rm -rf /var/lib/systemd/coredump/*'", 50 * MB),
            "usercache" => add("Your cache folder", "~/.cache: programs rebuild what they need.", bytes, "rm -rf ~/.cache/*", 100 * MB),
            "npm" => add("npm download cache", "npm downloads packages again when it needs them.", bytes, "npm cache clean --force", 100 * MB),
            _ => {}
        }
    }
    v.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_du_output() {
        let out = "5242880\t/var\n4194304\t/var/lib\n1024\t/var/log\n8\t/var/big.iso\n@@@\nlib\nlog\n@@@\n41943040 20971520\n";
        let l = parse_listing("/var/", out);
        assert_eq!(l.total, 5242880 * 1024);
        assert_eq!(l.items[0], Item { name: "lib".into(), bytes: 4194304 * 1024, dir: true });
        assert!(!l.items[2].dir);
        assert_eq!(l.fs, Some((41943040 * 1024, 20971520 * 1024)));
    }

    #[test]
    fn keeps_system_folders_safe() {
        assert!(protected("/"));
        assert!(protected("/var"));
        assert!(protected("/etc/nginx"));
        assert!(protected("/var/lib/docker"));
        assert!(protected("/home/deploy"));
        assert!(!protected("/var/log/nginx"));
        assert!(!protected("/home/deploy/old-backups"));
        assert!(protected("/var/lib/postgresql/16/main"));
        assert!(protected("/home/deploy/.ssh"));
        assert!(protected("/root/.ssh/authorized_keys"));
        assert_eq!(parent("/var/log/"), "/var");
        assert_eq!(norm("/a/./b/../c"), "/a/c");
    }

    #[test]
    fn suggests_cleanups() {
        let out = "journal 2097152\noldlogs 10\napt 204800\nusercache 0\ndocker|Images|1.2GB (60%)\ndocker|Local Volumes|5GB (100%)\n";
        let h = parse_hints(out);
        assert_eq!(h.iter().map(|x| x.title).collect::<Vec<_>>(), ["System journal", "Unused Docker images", "Downloaded packages"]);
        assert!(h[0].command.contains("journalctl --vacuum-size=200M"));
    }
}
