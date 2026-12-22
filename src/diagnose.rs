use crate::model::Host;
use std::io::ErrorKind;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::time::timeout;

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Edit,
    ForgetKnown,
    UsePort(u16),
    Wake,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub text: String,
    pub act: Option<(String, Act)>,
}

fn tip(text: impl Into<String>) -> Tip {
    Tip { text: text.into(), act: None }
}

fn tip_with(text: impl Into<String>, label: &str, act: Act) -> Tip {
    Tip { text: text.into(), act: Some((label.into(), act)) }
}

pub fn from_error(err: &str, h: &Host) -> Option<Vec<Tip>> {
    if err.contains("identity changed") {
        return Some(vec![tip_with("If you rebuilt or reinstalled this server, it got a new identity and this is expected. If you didn't, don't connect: someone may be listening in.", "Forget the old identity", Act::ForgetKnown)]);
    }
    if err.starts_with("Login refused") {
        let mut v = vec![];
        if h.key_id.is_empty() && !h.use_agent {
            v.push(tip_with("Only a password was tried. Many servers accept keys only: pick a key in the server's settings.", "Edit server", Act::Edit));
        } else {
            v.push(tip_with("Your key may not be on this server yet. Log in once with the password, then use Security > Keys > Install on server.", "Edit server", Act::Edit));
        }
        if matches!(h.username.trim(), "" | "root") {
            v.push(tip("Many cloud servers don't allow root. Try ubuntu, debian, admin or ec2-user as the username."));
        } else {
            v.push(tip(format!("Check that the user {} exists on the server.", h.username.trim())));
        }
        return Some(v);
    }
    if err.starts_with("Could not unlock key") {
        return Some(vec![tip_with("The passphrase for the key is wrong.", "Edit server", Act::Edit)]);
    }
    if err.contains("was deleted") || err.starts_with("No way to log in") || err.contains("no address yet") {
        return Some(vec![tip_with("The server's settings are missing something.", "Edit server", Act::Edit)]);
    }
    if err.starts_with("Jump host") || err.contains("jump host") {
        return Some(vec![tip("The problem is on the way, at the jump host. Connect to that one alone first.")]);
    }
    None
}

async fn speaks_ssh(addr: std::net::SocketAddr, wait: Duration) -> Option<bool> {
    let mut s = timeout(wait, TcpStream::connect(addr)).await.ok()?.ok()?;
    let mut buf = [0u8; 64];
    match timeout(Duration::from_secs(3), s.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => Some(buf[..n].starts_with(b"SSH-")),
        _ => Some(false),
    }
}

pub async fn probe(h: Host) -> Vec<Tip> {
    if !h.jump_host.is_empty() {
        return vec![tip("This server is reached through a jump host. Connect to the jump host alone to see if that part works.")];
    }
    let addr = h.address.trim().to_string();
    let addrs: Vec<std::net::SocketAddr> = match timeout(Duration::from_secs(6), tokio::net::lookup_host((addr.as_str(), h.port))).await {
        Ok(Ok(a)) => a.collect(),
        _ => vec![],
    };
    let Some(first) = addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).copied() else {
        return vec![tip_with(format!("Burrow can't find {addr}. Check the spelling. If it's a name from a company network, connect to its VPN first."), "Edit server", Act::Edit)];
    };
    let mut v = vec![];
    match timeout(Duration::from_secs(6), TcpStream::connect(first)).await {
        Ok(Ok(mut s)) => {
            let mut buf = [0u8; 64];
            let ssh = matches!(timeout(Duration::from_secs(4), s.read(&mut buf)).await, Ok(Ok(n)) if n > 0 && buf[..n].starts_with(b"SSH-"));
            if ssh {
                v.push(tip("The server answers and speaks SSH, so the network is fine. Try again; if it keeps failing, the server may be overloaded or limiting new logins."));
                return v;
            }
            v.push(tip(format!("Port {} answers, but not with SSH. It may be the wrong port.", h.port)));
        }
        Ok(Err(e)) if e.kind() == ErrorKind::ConnectionRefused => {
            v.push(tip(format!("The server is on, but nothing listens on port {}. SSH may be stopped, or it uses another port.", h.port)));
        }
        _ => {
            let online = timeout(Duration::from_secs(4), TcpStream::connect(("1.1.1.1", 443))).await.map(|r| r.is_ok()).unwrap_or(false);
            if !online {
                return vec![tip("This computer seems to be offline. Check your internet connection.")];
            }
            let local = match first.ip() {
                std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
                std::net::IpAddr::V6(_) => false,
            };
            let mut t = format!("{addr} doesn't answer. It may be off or asleep, or a firewall blocks port {}.", h.port);
            if local {
                t.push_str(" It's on a local network, so you need to be on the same network or its VPN.");
            }
            if crate::wol::parse_mac(&h.mac).is_some() {
                v.push(tip_with(t, "Wake it up", Act::Wake));
            } else {
                v.push(tip(t));
            }
        }
    }
    for p in [22u16, 2222, 2022, 22022] {
        if p == h.port {
            continue;
        }
        if speaks_ssh(std::net::SocketAddr::new(first.ip(), p), Duration::from_secs(3)).await == Some(true) {
            v.push(tip_with(format!("SSH answers on port {p}."), &format!("Use port {p}"), Act::UsePort(p)));
            break;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_login_problems() {
        let h = Host { address: "1.2.3.4".into(), username: "root".into(), ..Default::default() };
        let v = from_error("Login refused for root@1.2.3.4 (tried: password). Check the username, password or key.", &h).unwrap();
        assert_eq!(v[0].act.as_ref().map(|a| a.1.clone()), Some(Act::Edit));
        assert!(v[1].text.contains("ubuntu"));
        let v = from_error("WARNING: the server's identity changed!\nSaved fingerprint: x", &h).unwrap();
        assert_eq!(v[0].act.as_ref().map(|a| a.1.clone()), Some(Act::ForgetKnown));
        assert!(from_error("Timed out reaching 1.2.3.4:22 (15 s)", &h).is_none());
    }

    #[tokio::test]
    async fn finds_closed_ports() {
        let held = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        held.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into()).unwrap();
        let port = held.local_addr().unwrap().as_socket().unwrap().port();
        let h = Host { address: "127.0.0.1".into(), port, ..Default::default() };
        let v = probe(h).await;
        assert!(v[0].text.contains("nothing listens"), "{v:?}");
    }
}
