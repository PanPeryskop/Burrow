use crate::ask::{self, Question};
use crate::ssh::{self, shell_quote as q, ExecResult, SftpConn};
use anyhow::{anyhow, bail, Result};
use base64::Engine;
use parking_lot::Mutex;
use std::time::{Duration, Instant};

const KEEP: Duration = Duration::from_secs(15 * 60);
const MARK: &str = "burrow-is-root";
const LIMIT: Duration = Duration::from_secs(120);
pub const MAX_READ: usize = 5_000_000;

static KNOWN: Mutex<Vec<(String, String, Instant)>> = Mutex::new(vec![]);

#[derive(Debug, PartialEq)]
pub enum Saved {
    Done(Option<u32>),
    Changed,
}

const SAVE: &str = r#"R=$(readlink -f -- "$1" 2>/dev/null); [ -n "$R" ] || R=$1
if [ -d "$R" ]; then echo "$1 is a folder" >&2; exit 1; fi
if [ -n "$3" ] && [ -e "$R" ] && [ "$(stat -c %Y -- "$R")" != "$3" ]; then echo CHANGED; exit 0; fi
case "$R" in /etc/sudoers|/etc/sudoers.d/*) visudo -cf "$2" >&2 || exit 1;; esac
if [ -e "$R" ]; then
  B=$(mktemp) && cat -- "$R" > "$B" || exit 1
  if cat -- "$2" > "$R"; then rm -f -- "$B"; else cat -- "$B" > "$R" && rm -f -- "$B"; exit 1; fi
else cat -- "$2" > "$R" || exit 1; fi
echo "SAVED $(stat -c %Y -- "$R")""#;

pub fn denied(error: &str) -> bool {
    let e = error.to_lowercase();
    e.contains("permission denied") || e.contains("operation not permitted")
}

fn kept(login: &str) -> Option<String> {
    let mut all = KNOWN.lock();
    all.retain(|k| k.2.elapsed() < KEEP);
    all.iter().find(|k| k.0 == login).map(|k| k.1.clone())
}

fn keep(login: &str, password: &str) {
    let mut all = KNOWN.lock();
    all.retain(|k| k.0 != login);
    all.push((login.into(), password.into(), Instant::now()));
}

pub fn forget() {
    KNOWN.lock().clear();
}

fn wrapped(script: &str, args: &[&str]) -> String {
    let body = format!("exec </dev/null; echo {MARK}; {script}");
    let args: Vec<String> = args.iter().map(|a| q(a)).collect();
    format!("sh -c {} sh {}", q(&body), args.join(" "))
}

fn as_root(mut r: ExecResult) -> Result<ExecResult, ExecResult> {
    match r.stdout.split_once(MARK) {
        Some((_, rest)) => {
            r.stdout = rest.trim_start_matches('\n').to_string();
            Ok(r)
        }
        None => Err(r),
    }
}

pub async fn run(conn: &SftpConn, script: &str, args: &[&str]) -> Result<ExecResult> {
    let cmd = wrapped(script, args);
    let look = ssh::exec(&conn.handle, "id -u; command -v sudo >/dev/null || echo none; sudo -n true 2>/dev/null && echo free", Duration::from_secs(20), None).await?.stdout;
    let has = |w: &str| look.lines().any(|l| l.trim() == w);
    if has("0") {
        return as_root(ssh::exec(&conn.handle, &cmd, LIMIT, None).await?).map_err(|r| anyhow!("{}", r.stderr.trim()));
    }
    if has("none") {
        bail!("This server has no sudo, so Burrow can't work as root here. Log in as root, or install sudo.");
    }
    if has("free") {
        if let Ok(r) = as_root(ssh::exec(&conn.handle, &format!("sudo -n -- {cmd}"), LIMIT, None).await?) {
            return Ok(r);
        }
    }
    let (login, server) = (ssh::login_key(&conn.host), conn.host.display_name());
    let mut saved = Some(conn.host.password.clone()).filter(|p| !p.is_empty());
    let mut asked = 0;
    loop {
        let password = match kept(&login).or_else(|| saved.take()) {
            Some(p) => p,
            None if asked == 3 => bail!("sudo did not accept the password"),
            None => {
                let instructions = if asked == 0 { "This needs root. Burrow keeps the password in memory for 15 minutes and never saves it." } else { "sudo did not accept the password. Try again." };
                asked += 1;
                let question = Question::Login { server: server.clone(), instructions: instructions.into(), prompt: "Your password on the server (sudo)".into(), hidden: true };
                ask::ask(question).await.filter(|p| !p.is_empty()).ok_or_else(|| anyhow!("Cancelled"))?
            }
        };
        let r = ssh::exec(&conn.handle, &format!("LC_ALL=C sudo -k -S -p '' -- {cmd}"), LIMIT, Some(format!("{password}\n").as_bytes())).await?;
        match as_root(r) {
            Ok(r) => {
                keep(&login, &password);
                return Ok(r);
            }
            Err(r) => {
                KNOWN.lock().retain(|k| k.0 != login);
                let e = r.stderr.to_lowercase();
                if e.contains("not in the sudoers") || e.contains("not allowed") || e.contains("may not run") {
                    bail!("Your account may not use sudo on this server");
                }
                if r.timed_out || e.contains("tty") {
                    bail!("sudo did not work: {}", r.stderr.trim());
                }
            }
        }
    }
}

pub async fn read(conn: &SftpConn, path: &str) -> Result<(Vec<u8>, Option<u32>)> {
    let script = format!("if [ -d \"$1\" ]; then echo \"$1 is a folder\" >&2; exit 1; fi; S=$(stat -L -c '%s %Y' -- \"$1\") || exit 1; [ \"${{S% *}}\" -le {MAX_READ} ] || {{ echo 'The file is too big for the editor' >&2; exit 1; }}; echo \"${{S#* }}\"; base64 < \"$1\"");
    let r = run(conn, &script, &[path]).await?;
    if r.exit_code != Some(0) {
        bail!("{}", r.stderr.trim());
    }
    let (stamp, data) = r.stdout.split_once('\n').unwrap_or((&r.stdout, ""));
    let packed: String = data.split_whitespace().collect();
    Ok((base64::engine::general_purpose::STANDARD.decode(packed)?, stamp.trim().parse().ok()))
}

pub async fn write(conn: &SftpConn, path: &str, data: &[u8], known: Option<u32>) -> Result<Saved> {
    let staged = ssh::exec(&conn.handle, "umask 077; T=$(mktemp) && cat > \"$T\" && echo \"$(wc -c < \"$T\" | tr -d ' ') $T\"", LIMIT, Some(data)).await?;
    let (size, temp) = staged.stdout.trim().split_once(' ').ok_or_else(|| anyhow!("Cannot prepare the file on the server: {}", staged.stderr.trim()))?;
    let done = if size == data.len().to_string() { run(conn, SAVE, &[path, temp, &known.map(|k| k.to_string()).unwrap_or_default()]).await } else { Err(anyhow!("Only {size} of {} bytes arrived", data.len())) };
    let _ = ssh::exec(&conn.handle, &format!("rm -f -- {}", q(temp)), Duration::from_secs(20), None).await;
    let r = done?;
    let last = r.stdout.lines().last().unwrap_or("").trim();
    if last == "CHANGED" {
        return Ok(Saved::Changed);
    }
    match last.strip_prefix("SAVED ") {
        Some(t) => Ok(Saved::Done(t.parse().ok())),
        None => bail!("Cannot write {path} as root: {}", r.stderr.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_forgotten_on_request() {
        keep("a", "one");
        keep("a", "two");
        assert_eq!(kept("a").as_deref(), Some("two"));
        forget();
        assert_eq!(kept("a"), None);
    }

    #[test]
    fn knows_a_refused_write() {
        assert!(denied("Cannot write /etc/hosts: sh: 1: cannot create /etc/hosts: Permission denied"));
        assert!(!denied("No space left on device"));
    }

    #[test]
    fn arguments_stay_arguments() {
        let cmd = wrapped("echo \"$1\"", &["/tmp/a'; rm -rf /;'"]);
        let words = shell_words::split(&cmd).unwrap();
        assert_eq!(words.last().unwrap(), "/tmp/a'; rm -rf /;'");
        assert_eq!(words.len(), 5);
    }
}
