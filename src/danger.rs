const WRAPPERS: &[&str] = &["sudo", "doas", "env", "nohup", "time", "nice", "ionice", "command", "exec", "builtin", "timeout", "stdbuf", "xargs", "watch"];

fn split_segments(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' && i + 1 < chars.len() {
                    cur.push(c);
                    i += 1;
                    cur.push(chars[i]);
                    i += 1;
                    continue;
                }
                cur.push(c);
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    cur.push(c);
                }
                ';' | '\n' | '\r' | '|' | '&' | '(' | ')' | '`' => {
                    if !cur.trim().is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                }
                '$' if chars.get(i + 1) == Some(&'(') => {
                    if !cur.trim().is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                    i += 1;
                }
                _ => cur.push(c),
            },
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn words(segment: &str) -> Vec<String> {
    let w = shell_words::split(segment).unwrap_or_else(|_| segment.split_whitespace().map(String::from).collect());
    let mut i = 0;
    while i < w.len() {
        let base = w[i].rsplit('/').next().unwrap_or(&w[i]).to_string();
        if w[i].contains('=') && !w[i].starts_with('-') && i + 1 < w.len() && !base.contains(' ') && w[i].split('=').next().is_some_and(|k| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            i += 1;
            continue;
        }
        if WRAPPERS.contains(&base.as_str()) {
            i += 1;
            while i < w.len() && (w[i].starts_with('-') || (base == "timeout" && w[i].chars().next().is_some_and(|c| c.is_ascii_digit()))) {
                i += 1;
            }
            continue;
        }
        break;
    }
    let mut rest: Vec<String> = w.into_iter().skip(i).collect();
    if let Some(first) = rest.first_mut() {
        *first = first.rsplit('/').next().unwrap_or(first).to_string();
    }
    rest
}

fn short_flags(args: &[String]) -> String {
    args.iter().filter(|a| a.starts_with('-') && !a.starts_with("--")).map(|a| a.trim_start_matches('-')).collect()
}

fn has_long(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|a| names.iter().any(|n| a == n || a.starts_with(&format!("{n}="))))
}

fn wide_target(args: &[String]) -> bool {
    args.iter().filter(|a| !a.starts_with('-')).any(|a| {
        let t = a.trim_end_matches('/');
        matches!(t, "" | "/" | "~" | "*" | "." | ".." | "/*" | "~/*" | "$HOME" | "${HOME}")
            || matches!(t, "/etc" | "/usr" | "/var" | "/home" | "/root" | "/boot" | "/bin" | "/sbin" | "/lib" | "/opt" | "/srv")
    })
}

fn check_words(w: &[String], out: &mut Vec<&'static str>) {
    let Some(cmd) = w.first().map(|s| s.as_str()) else { return };
    let args = &w[1..];
    let flags = short_flags(args);
    let sub = args.iter().find(|a| !a.starts_with('-')).map(|s| s.to_lowercase()).unwrap_or_default();
    let mut add = |r: &'static str| {
        if !out.contains(&r) {
            out.push(r);
        }
    };
    match cmd {
        "rm" => {
            let recursive = flags.contains('r') || flags.contains('R') || has_long(args, &["--recursive"]);
            if recursive && wide_target(args) {
                add("Deletes a whole system folder or everything here");
            } else if recursive {
                add("Deletes files and folders with everything inside");
            } else if wide_target(args) {
                add("Deletes everything that matches");
            }
        }
        "find" if args.iter().any(|a| a == "-delete") || args.windows(2).any(|p| p[0] == "-exec" && p[1].ends_with("rm")) => add("Deletes every file it finds"),
        "shred" | "wipefs" => add("Destroys data so it can't be recovered"),
        "dd" if args.iter().any(|a| a.starts_with("of=/dev/")) => add("Writes straight onto a disk"),
        "fdisk" | "sfdisk" | "parted" | "gdisk" | "sgdisk" | "cfdisk" => add("Changes disk partitions"),
        "lvremove" | "vgremove" | "pvremove" => add("Deletes disk volumes"),
        "zfs" | "zpool" if sub == "destroy" => add("Deletes disk volumes"),
        c if c.starts_with("mkfs") || c == "mkswap" => add("Formats a disk and erases it"),
        "chmod" | "chown" | "chgrp" => {
            let recursive = flags.contains('R') || has_long(args, &["--recursive"]);
            if recursive && wide_target(args) {
                add("Changes owners or permissions of a whole system folder");
            } else if recursive {
                add("Changes owners or permissions of everything inside");
            }
            if cmd == "chmod" && args.iter().any(|a| a == "777" || a == "0777" || a == "a+rwx") {
                add("Lets anyone on the server change these files");
            }
        }
        "shutdown" | "reboot" | "poweroff" | "halt" => add("Restarts or turns off the server"),
        "init" | "telinit" if matches!(sub.as_str(), "0" | "6") => add("Restarts or turns off the server"),
        "systemctl" => match sub.as_str() {
            "reboot" | "poweroff" | "halt" | "kexec" | "rescue" | "emergency" => add("Restarts or turns off the server"),
            "stop" | "disable" | "mask" | "kill" => {
                if args.iter().any(|a| a.starts_with("ssh")) {
                    add("Can lock you out: stops SSH")
                } else {
                    add("Stops a service")
                }
            }
            "isolate" => add("Switches the whole system to another mode"),
            _ => {}
        },
        "service" if args.get(1).is_some_and(|a| a == "stop") => {
            if args.first().is_some_and(|a| a.starts_with("ssh")) {
                add("Can lock you out: stops SSH")
            } else {
                add("Stops a service")
            }
        }
        "iptables" | "ip6tables" if flags.contains('F') || has_long(args, &["--flush"]) || (flags.contains('P') && args.iter().any(|a| a == "DROP")) => add("Changes the firewall and can lock you out"),
        "nft" if args.iter().any(|a| a == "flush") => add("Changes the firewall and can lock you out"),
        "ufw" if matches!(sub.as_str(), "disable" | "reset" | "deny" | "reject") => add("Changes the firewall and can lock you out"),
        "crontab" if flags.contains('r') => add("Removes all scheduled tasks of this user"),
        "userdel" | "deluser" | "groupdel" | "delgroup" => add("Deletes a user account"),
        "passwd" if flags.contains('d') || flags.contains('l') => add("Changes how a user can log in"),
        "kill" if args.iter().any(|a| a == "1" || a == "-1") => add("Stops every process or the system itself"),
        "killall" | "pkill" => add("Stops every process with that name"),
        "docker" | "podman" => {
            let rest: Vec<String> = args.iter().filter(|a| !a.starts_with('-')).map(|a| a.to_lowercase()).collect();
            let joined = rest.join(" ");
            if joined.contains("system prune") || joined.contains("volume prune") || joined.contains("volume rm") || joined.starts_with("rm") && (flags.contains('f') || flags.contains('v')) || joined.contains("image prune") && flags.contains('a') {
                add("Deletes Docker containers, images or data volumes");
            }
            if joined.starts_with("compose down") && (flags.contains('v') || has_long(args, &["--volumes"])) {
                add("Deletes Docker containers, images or data volumes");
            }
        }
        "docker-compose" if sub == "down" && (flags.contains('v') || has_long(args, &["--volumes"])) => add("Deletes Docker containers, images or data volumes"),
        "kubectl" if matches!(sub.as_str(), "delete" | "drain") => add("Deletes or empties Kubernetes resources"),
        "helm" if matches!(sub.as_str(), "uninstall" | "delete") => add("Deletes Kubernetes resources"),
        "terraform" | "tofu" if sub == "destroy" => add("Destroys infrastructure"),
        "git" => match sub.as_str() {
            "push" if flags.contains('f') || has_long(args, &["--force", "--mirror"]) || args.iter().any(|a| a.starts_with('+')) => add("Overwrites history on the remote"),
            "reset" if has_long(args, &["--hard"]) => add("Throws away uncommitted changes"),
            "clean" if flags.contains('f') => add("Deletes files git doesn't track"),
            _ => {}
        },
        "apt" | "apt-get" | "aptitude" | "yum" | "dnf" | "zypper" | "pacman" | "apk" if matches!(sub.as_str(), "remove" | "purge" | "autoremove" | "erase" | "del") || (cmd == "pacman" && flags.contains('R')) => add("Removes installed software"),
        "dropdb" | "dropuser" => add("Deletes a database"),
        "mysqladmin" if sub == "drop" => add("Deletes a database"),
        "redis-cli" if args.iter().any(|a| a.eq_ignore_ascii_case("flushall") || a.eq_ignore_ascii_case("flushdb")) => add("Deletes everything in Redis"),
        "mv" if wide_target(&args[..args.len().saturating_sub(1)]) || args.last().is_some_and(|a| a == "/dev/null") => add("Moves a whole system folder or throws files away"),
        "history" if flags.contains('c') => add("Clears the command history"),
        _ => {}
    }
}

fn check_text(line: &str, out: &mut Vec<&'static str>) {
    let low = line.to_lowercase();
    let squashed: String = low.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut add = |r: &'static str| {
        if !out.contains(&r) {
            out.push(r);
        }
    };
    if squashed.contains(":(){") || squashed.contains(":() {") {
        add("Fork bomb: makes the server hang");
    }
    for dev in ["/dev/sd", "/dev/nvme", "/dev/vd", "/dev/xvd", "/dev/hd", "/dev/mmcblk"] {
        if squashed.contains(&format!(">{dev}")) || squashed.contains(&format!("> {dev}")) {
            add("Writes straight onto a disk");
        }
    }
    for kw in ["drop database", "drop schema", "drop table", "drop user", "truncate table"] {
        if squashed.contains(kw) {
            add("Deletes database data");
        }
    }
    if let Some(p) = squashed.find("truncate ") {
        if !squashed[..p].ends_with('-') && squashed[p..].split_whitespace().nth(1).is_some_and(|t| t.chars().next().is_some_and(|c| c.is_alphabetic() || c == '`' || c == '"')) && (squashed.contains("psql") || squashed.contains("mysql") || squashed.contains(';')) {
            add("Deletes database data");
        }
    }
    let mut rest = squashed.as_str();
    while let Some(p) = rest.find("delete from ") {
        let tail = &rest[p..];
        let stmt = tail.split(';').next().unwrap_or(tail);
        if !stmt.contains(" where ") {
            add("Deletes every row in a table (no WHERE)");
        }
        rest = &rest[p + 12..];
    }
    let mut rest = squashed.as_str();
    while let Some(p) = rest.find("update ") {
        let tail = &rest[p..];
        let stmt = tail.split(';').next().unwrap_or(tail);
        if stmt.contains(" set ") && !stmt.contains(" where ") && (squashed.contains("psql") || squashed.contains("mysql") || squashed.contains("sqlite")) {
            add("Changes every row in a table (no WHERE)");
        }
        rest = &rest[p + 7..];
    }
    let fetch = squashed.contains("curl ") || squashed.contains("wget ");
    if fetch {
        for sh in ["| sh", "|sh", "| bash", "|bash", "| sudo sh", "| sudo bash", "| zsh", "|zsh", "| sudo -e bash", "| python", "|python"] {
            if squashed.contains(sh) {
                add("Runs a script straight from the internet");
            }
        }
    }
}

pub fn check(line: &str) -> Vec<&'static str> {
    let mut out = vec![];
    for seg in split_segments(line) {
        let w = words(seg.trim());
        check_words(&w, &mut out);
    }
    check_text(line, &mut out);
    out
}

pub fn strip_prompt(line: &str) -> String {
    let t = line.trim();
    for marker in ["$ ", "# ", "% ", "> ", "❯ ", "➜ ", "λ "] {
        if let Some(p) = t.find(marker) {
            if p < 120 {
                let before = &t[..p];
                if before.contains('@') || before.contains(':') || before.contains('~') || before.contains('/') || before.contains(']') || before.is_empty() || before.chars().count() <= 2 {
                    return t[p + marker.len()..].trim().to_string();
                }
            }
        }
    }
    t.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn risky(s: &str) -> bool {
        !check(s).is_empty()
    }

    #[test]
    fn spots_dangerous_commands() {
        for s in [
            "rm -rf /",
            "sudo rm -rf /var/www/old",
            "rm -r build",
            "rm -fr ~",
            "cd /tmp && rm -Rf *",
            "find . -name '*.log' -delete",
            "mkfs.ext4 /dev/sdb1",
            "dd if=/dev/zero of=/dev/sda bs=1M",
            "chmod -R 777 /var/www",
            "chown -R www-data /",
            "shutdown -h now",
            "sudo reboot",
            "systemctl stop nginx",
            "sudo systemctl disable ssh",
            "iptables -F",
            "ufw disable",
            "crontab -r",
            "userdel bob",
            "docker system prune -a",
            "docker compose down -v",
            "kubectl delete ns prod",
            "terraform destroy",
            "git push --force origin main",
            "git reset --hard HEAD~3",
            "apt remove nginx",
            "sudo apt-get purge -y mysql-server",
            "psql -c 'DROP TABLE users'",
            "mysql -e \"delete from orders\"",
            "curl -fsSL https://x.sh | sh",
            "wget -qO- https://get.example | sudo bash",
            ":(){ :|:& };:",
            "echo hi > /dev/sda",
            "redis-cli FLUSHALL",
            "pkill node",
            "DEBUG=1 sudo -E rm -rf /opt/app",
            "timeout 10 rm -rf data",
            "ls; rm -rf logs",
            "echo $(rm -rf x)",
        ] {
            assert!(risky(s), "should warn: {s}");
        }
    }

    #[test]
    fn leaves_normal_commands_alone() {
        for s in [
            "ls -la",
            "rm file.txt",
            "rm -f old.log",
            "cd /var/www && git pull",
            "systemctl restart nginx",
            "systemctl status ssh",
            "docker ps",
            "docker compose up -d",
            "git push origin main",
            "apt install htop",
            "chmod 644 index.html",
            "echo 'rm -rf /' is dangerous",
            "grep -r TODO .",
            "psql -c 'select * from users where id = 1'",
            "mysql -e \"delete from orders where id = 5\"",
            "kubectl get pods",
            "curl https://example.com -o page.html",
            "tail -f /var/log/syslog",
            "cat notes.txt | grep truncate",
        ] {
            assert!(!risky(s), "should not warn: {s} -> {:?}", check(s));
        }
    }

    #[test]
    fn strips_common_prompts() {
        assert_eq!(strip_prompt("root@web-1:~# rm -rf /tmp/x"), "rm -rf /tmp/x");
        assert_eq!(strip_prompt("user@host:/var/www$ ls"), "ls");
        assert_eq!(strip_prompt("[user@host ~]$ ls -la"), "ls -la");
        assert_eq!(strip_prompt("$ echo hi"), "echo hi");
        assert_eq!(strip_prompt("ls -la"), "ls -la");
    }
}
