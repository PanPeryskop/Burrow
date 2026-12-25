use crate::wake::Wake;
use anyhow::{anyhow, bail, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const WARN_DAYS: i64 = 14;

#[derive(Clone, Debug, PartialEq)]
pub struct CertInfo {
    pub domain: String,
    pub expires: Option<i64>,
    pub problem: Option<String>,
    pub error: Option<String>,
}

impl CertInfo {
    pub fn days_left(&self) -> Option<i64> {
        self.expires.map(crate::clock::days_until)
    }

    pub fn needs_attention(&self) -> bool {
        self.error.is_some() || self.problem.is_some() || self.days_left().is_some_and(|d| d < WARN_DAYS)
    }
}

#[derive(Debug)]
struct Inspect(Arc<CryptoProvider>);

impl ServerCertVerifier for Inspect {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tlv(d: &[u8], i: usize) -> Option<(u8, usize, usize)> {
    let tag = *d.get(i)?;
    let first = *d.get(i + 1)? as usize;
    let (len, start) = if first < 0x80 {
        (first, i + 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for k in 0..n {
            len = (len << 8) | *d.get(i + 2 + k)? as usize;
        }
        (len, i + 2 + n)
    };
    let end = start.checked_add(len)?;
    (end <= d.len()).then_some((tag, start, end))
}

fn parse_time(tag: u8, s: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(s).ok()?.trim_end_matches('Z');
    let full = match tag {
        0x17 => {
            let yy: i32 = s.get(0..2)?.parse().ok()?;
            format!("{}{}", if yy >= 50 { 1900 + yy } else { 2000 + yy }, &s[2..])
        }
        0x18 => s.to_string(),
        _ => return None,
    };
    crate::clock::utc(jiff::civil::DateTime::strptime("%Y%m%d%H%M%S", full.get(0..14)?).ok()?)
}

pub fn not_after(der: &[u8]) -> Option<i64> {
    let (t, s, _) = tlv(der, 0)?;
    if t != 0x30 {
        return None;
    }
    let (t, tbs, _) = tlv(der, s)?;
    if t != 0x30 {
        return None;
    }
    let mut i = tbs;
    let (t, _, end) = tlv(der, i)?;
    if t == 0xA0 {
        i = end;
    }
    for _ in 0..3 {
        let (_, _, end) = tlv(der, i)?;
        i = end;
    }
    let (t, v, _) = tlv(der, i)?;
    if t != 0x30 {
        return None;
    }
    let (_, _, nb_end) = tlv(der, v)?;
    let (tt, ns, ne) = tlv(der, nb_end)?;
    parse_time(tt, &der[ns..ne])
}

pub fn clean_domain(input: &str) -> Option<(String, u16)> {
    let t = input.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host_port = t.split('/').next()?.trim();
    if host_port.is_empty() {
        return None;
    }
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse().ok()?),
        _ => (host_port, 443),
    };
    let ok = host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && host.contains('.');
    ok.then(|| (host.to_lowercase(), port))
}

fn connect(all: &[std::net::SocketAddr]) -> Result<TcpStream> {
    let mut why = anyhow!("could not find the server");
    for addr in all.iter().take(4) {
        match TcpStream::connect_timeout(addr, Duration::from_secs(8)) {
            Ok(s) => return Ok(s),
            Err(e) => why = anyhow!("could not connect: {e}"),
        }
    }
    Err(why)
}

fn handshake(host: &str, port: u16, config: rustls::ClientConfig) -> Result<rustls::ClientConnection> {
    let name = ServerName::try_from(host.to_string()).map_err(|_| anyhow!("not a domain name"))?;
    let mut conn = rustls::ClientConnection::new(Arc::new(config), name)?;
    let mut sock = connect(&(host, port).to_socket_addrs()?.collect::<Vec<_>>())?;
    sock.set_read_timeout(Some(Duration::from_secs(8)))?;
    sock.set_write_timeout(Some(Duration::from_secs(8)))?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock)?;
    }
    let _ = sock.flush();
    Ok(conn)
}

pub fn explain(err: &str) -> String {
    let e = err.to_lowercase();
    if e.contains("notvalidforname") || e.contains("not valid for name") {
        "issued for another name".into()
    } else if e.contains("expired") {
        "expired".into()
    } else if e.contains("unknownissuer") || e.contains("unknown issuer") || e.contains("badsignature") {
        "not trusted (unknown issuer)".into()
    } else if e.contains("notvalidyet") {
        "not valid yet".into()
    } else if e.contains("revoked") {
        "revoked".into()
    } else {
        "not trusted".into()
    }
}

pub fn check(domain: &str) -> Result<(i64, Option<String>)> {
    let (host, port) = clean_domain(domain).ok_or_else(|| anyhow!("not a domain name"))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let inspect = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Inspect(provider.clone())))
        .with_no_client_auth();
    let conn = handshake(&host, port, inspect).map_err(|e| anyhow!("TLS handshake failed: {e}"))?;
    let leaf = conn.peer_certificates().and_then(|c| c.first()).ok_or_else(|| anyhow!("the server sent no certificate"))?;
    let Some(expires) = not_after(leaf.as_ref()) else { bail!("could not read the certificate") };
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let verified = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?.with_root_certificates(roots).with_no_client_auth();
    let problem = handshake(&host, port, verified).err().map(|e| explain(&format!("{e:?} {e}")));
    Ok((expires, problem))
}

#[derive(Default)]
pub struct Watch {
    pub results: Vec<CertInfo>,
    pub checking: bool,
    pub at: Option<Instant>,
    pub warned: bool,
}

pub fn run(state: &Arc<Mutex<Watch>>, ctx: &impl Wake, domains: Vec<String>) {
    {
        let mut w = state.lock();
        if w.checking {
            return;
        }
        w.checking = true;
    }
    let (state, ctx) = (state.clone(), ctx.clone());
    std::thread::spawn(move || {
        let handles: Vec<_> = domains
            .into_iter()
            .map(|d| {
                std::thread::spawn(move || {
                    match check(&d) {
                        Ok((expires, problem)) => CertInfo { domain: d, expires: Some(expires), problem, error: None },
                        Err(e) => CertInfo { domain: d, expires: None, problem: None, error: Some(e.to_string()) },
                    }
                })
            })
            .collect();
        let mut results: Vec<CertInfo> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
        results.sort_by_key(|r| (!r.needs_attention(), r.days_left().unwrap_or(i64::MAX)));
        let mut w = state.lock();
        w.results = results;
        w.checking = false;
        w.at = Some(Instant::now());
        w.warned = false;
        ctx.request_repaint();
    });
}

pub fn domains(vault: &crate::model::Vault) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for d in vault.apps.iter().map(|a| a.domain.clone()).chain(vault.settings.watched_domains.iter().cloned()) {
        if let Some((h, p)) = clean_domain(&d) {
            let key = if p == 443 { h } else { format!("{h}:{p}") };
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_address_of_a_site_is_tried() {
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(connect(&[closed, open.local_addr().unwrap()]).is_ok());
        assert!(connect(&[closed]).is_err());
    }

    #[test]
    fn reads_domains() {
        assert_eq!(clean_domain("https://Example.com/path"), Some(("example.com".into(), 443)));
        assert_eq!(clean_domain("api.example.com:8443"), Some(("api.example.com".into(), 8443)));
        assert_eq!(clean_domain("localhost"), None);
        assert_eq!(clean_domain("bad domain.com"), None);
    }

    #[test]
    fn explains_tls_errors() {
        assert_eq!(explain("InvalidCertificate(NotValidForName)"), "issued for another name");
        assert_eq!(explain("invalid peer certificate: UnknownIssuer"), "not trusted (unknown issuer)");
        assert_eq!(explain("InvalidCertificate(Expired)"), "expired");
        assert_eq!(explain("something else"), "not trusted");
    }

    #[test]
    fn reads_certificate_dates() {
        let mut der = vec![];
        let utc = b"270301120000Z";
        let validity_inner: Vec<u8> = [&[0x17, utc.len() as u8][..], utc, &[0x17, utc.len() as u8][..], utc].concat();
        let validity: Vec<u8> = [&[0x30, validity_inner.len() as u8][..], &validity_inner].concat();
        let version = [0xA0u8, 0x03, 0x02, 0x01, 0x02];
        let serial = [0x02u8, 0x01, 0x01];
        let alg = [0x30u8, 0x00];
        let issuer = [0x30u8, 0x00];
        let tbs_inner: Vec<u8> = [&version[..], &serial, &alg, &issuer, &validity].concat();
        let tbs: Vec<u8> = [&[0x30, tbs_inner.len() as u8][..], &tbs_inner].concat();
        der.extend_from_slice(&[0x30, tbs.len() as u8]);
        der.extend_from_slice(&tbs);
        let t = not_after(&der).unwrap();
        assert_eq!(jiff::Timestamp::from_second(t).unwrap().strftime("%Y-%m-%d").to_string(), "2027-03-01");
        assert!(parse_time(0x18, b"20301231235959Z").is_some());
    }
}
