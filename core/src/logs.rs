use crate::job::{self, SUDO};
use crate::model::{Host, LogKind, LogSource, Vault};
use crate::services::Kind;
use crate::ssh::shell_quote as q;
use anyhow::{bail, Result};
use russh::ChannelMsg;
use std::time::Duration;

const LONGEST: usize = 4000;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub source: String,
    pub text: String,
    pub note: bool,
}

pub fn command(s: &LogSource, lines: u32) -> String {
    let n = q(s.name.trim());
    let (ask, run) = match s.kind {
        LogKind::File => (format!("[ -r {n} ]"), format!("tail -n {lines} -F -- {n}")),
        LogKind::Systemd => ("id -nG | grep -qwE 'root|adm|systemd-journal'".into(), format!("journalctl -f -n {lines} -o short-iso -u {n}")),
        LogKind::Docker => ("docker ps >/dev/null 2>&1".into(), format!("docker logs -f --tail {lines} {n}")),
        LogKind::Pm2 => ("true".into(), format!("pm2 logs {n} --raw --lines {lines}")),
    };
    let script = format!("exec 3<&0; {run} </dev/null 2>&1 & p=$!; (cat <&3 >/dev/null; kill $p) >/dev/null 2>&1 & w=$!; wait $p; c=$?; kill $w 2>/dev/null; exit $c");
    format!("bash -lc {}", q(&format!("{SUDO}if {ask}; then S=''; fi; exec $S sh -c {}", q(&script))))
}

pub fn clean(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
        if out.len() > LONGEST {
            out.push_str(" ...");
            break;
        }
    }
    out
}

pub fn matches(filter: &str, name: &str, text: &str) -> bool {
    let hay = format!("{name} {text}").to_lowercase();
    filter.to_lowercase().split_whitespace().all(|w| match w.strip_prefix('-').filter(|w| !w.is_empty()) {
        Some(not) => !hay.contains(not),
        None => hay.contains(w),
    })
}

pub async fn follow(host: &Host, vault: &Vault, s: &LogSource, lines: u32, mut on: impl FnMut(String) -> bool) -> Result<()> {
    let link = job::connect(host, vault).await?;
    let mut ch = link.handle.channel_open_session().await?;
    ch.exec(true, command(s, lines)).await?;
    let mut rest: Vec<u8> = vec![];
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ch.wait()).await {
            Err(_) => {
                if !on(String::new()) {
                    break;
                }
            }
            Ok(Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. })) => {
                rest.extend_from_slice(&data);
                let mut keep = true;
                while let Some(i) = rest.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = rest.drain(..=i).collect();
                    let text = clean(&String::from_utf8_lossy(&line));
                    keep &= text.is_empty() || on(text);
                }
                if rest.len() > 4 * LONGEST {
                    keep &= on(clean(&String::from_utf8_lossy(&rest)));
                    rest.clear();
                }
                if !keep {
                    break;
                }
            }
            Ok(Some(ChannelMsg::ExitStatus { exit_status })) => bail!("The log ended (exit code {exit_status})"),
            Ok(Some(ChannelMsg::Close) | None) => bail!("The connection was lost"),
            Ok(Some(_)) => {}
        }
    }
    let _ = ch.close().await;
    Ok(())
}

pub const FILES: [&str; 5] = ["/var/log/nginx/access.log", "/var/log/nginx/error.log", "/var/log/syslog", "/var/log/auth.log", "/var/log/apache2/error.log"];

pub fn service_kind(k: LogKind) -> Option<Kind> {
    match k {
        LogKind::File => None,
        LogKind::Systemd => Some(Kind::Systemd),
        LogKind::Docker => Some(Kind::Docker),
        LogKind::Pm2 => Some(Kind::Pm2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cleaned_and_filtered() {
        assert_eq!(clean("\u{1b}[31mred\u{1b}[0m\ta\r\n\u{7}"), "red    a");
        assert!(clean(&"x".repeat(9000)).len() < 4100);
        assert!(matches("", "web", "a") && matches("WEB err", "web-1", "Error 5") && !matches("web -health", "web", "GET /health"));
        assert!(matches("-", "a", "a - b") && !matches("db", "web", "a"));
    }

    #[test]
    fn names_stay_inside_quotes() {
        for kind in [LogKind::File, LogKind::Systemd, LogKind::Docker, LogKind::Pm2] {
            let c = command(&LogSource { kind, name: "a; rm -rf ~".into(), ..Default::default() }, 5);
            assert!(!c.contains("\" a; rm") && c.starts_with("bash -lc '"), "{c}");
        }
    }
}
