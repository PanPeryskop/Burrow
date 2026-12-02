use crate::model::Host;
use anyhow::{anyhow, Result};
use std::net::{Ipv4Addr, UdpSocket};

pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let seps = s.chars().filter(|c| !c.is_ascii_hexdigit()).all(|c| matches!(c, ':' | '-' | '.' | ' '));
    if hex.len() != 12 || !seps {
        return None;
    }
    let mut out = [0u8; 6];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn packet(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xFF; 6];
    for _ in 0..16 {
        p.extend_from_slice(&mac);
    }
    p
}

pub fn targets(address: &str) -> Vec<Ipv4Addr> {
    let mut v = vec![Ipv4Addr::BROADCAST];
    if let Ok(ip) = address.trim().parse::<Ipv4Addr>() {
        if ip.is_private() {
            let o = ip.octets();
            v.push(Ipv4Addr::new(o[0], o[1], o[2], 255));
        }
    }
    v
}

pub fn wake(h: &Host) -> Result<()> {
    let mac = parse_mac(&h.mac).ok_or_else(|| anyhow!("{} is not a MAC address", h.mac))?;
    let p = packet(mac);
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.set_broadcast(true)?;
    let mut sent = false;
    for ip in targets(&h.address) {
        for port in [9u16, 7] {
            sent |= s.send_to(&p, (ip, port)).is_ok();
        }
    }
    if !sent {
        return Err(anyhow!("Could not send the wake-up signal on this network"));
    }
    Ok(())
}

pub fn wake_ui(app: &mut crate::app::App, h: &Host) {
    match wake(h) {
        Ok(()) => app.toast(format!("Wake-up signal sent to {}. It may take a minute to start.", h.display_name()), true),
        Err(e) => app.toast(e.to_string(), false),
    }
}

pub const MAC_CMD: &str = "ip route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<NF;i++) if($i==\"dev\") print $(i+1); exit}' | xargs -I{} cat /sys/class/net/{}/address 2>/dev/null";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_wake_packets() {
        assert_eq!(parse_mac("AA:bb:cc:00:11:22"), Some([0xAA, 0xBB, 0xCC, 0, 0x11, 0x22]));
        assert_eq!(parse_mac("aa-bb-cc-00-11-22"), Some([0xAA, 0xBB, 0xCC, 0, 0x11, 0x22]));
        assert_eq!(parse_mac("aabb.cc00.1122"), Some([0xAA, 0xBB, 0xCC, 0, 0x11, 0x22]));
        assert_eq!(parse_mac("aa:bb:cc:00:11"), None);
        assert_eq!(parse_mac("zz:bb:cc:00:11:22:33"), None);
        let p = packet([1, 2, 3, 4, 5, 6]);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xFF; 6]);
        assert_eq!(&p[96..], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(targets("192.168.1.20"), vec![Ipv4Addr::BROADCAST, Ipv4Addr::new(192, 168, 1, 255)]);
        assert_eq!(targets("example.com"), vec![Ipv4Addr::BROADCAST]);
    }
}
