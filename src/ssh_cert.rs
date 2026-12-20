use crate::model::SshKey;
use anyhow::{anyhow, bail, Result};
use russh::keys::{Certificate, PublicKey};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub name: String,
    pub users: Vec<String>,
    pub from: i64,
    pub until: Option<i64>,
}

impl Info {
    pub fn problem(&self, now: i64) -> Option<String> {
        if self.until.is_some_and(|t| t <= now) {
            return Some(format!("The certificate expired on {}", day(self.until.unwrap_or_default())));
        }
        (self.from > now).then(|| format!("The certificate is valid only from {}", day(self.from)))
    }

    pub fn describe(&self, now: i64) -> String {
        let users = if self.users.is_empty() { "any user".to_string() } else { self.users.join(", ") };
        match (self.problem(now), self.until) {
            (Some(p), _) => p,
            (None, Some(t)) => format!("Certificate for {users}, valid until {}", day(t)),
            (None, None) => format!("Certificate for {users}, never expires"),
        }
    }
}

pub fn day(t: i64) -> String {
    crate::clock::minute_of(t)
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

fn is_text(s: &str) -> bool {
    s.split_whitespace().next().is_some_and(|w| w.contains("-cert-v01@openssh.com"))
}

pub fn load(saved: &str) -> Result<Option<Certificate>> {
    let saved = saved.trim();
    if saved.is_empty() {
        return Ok(None);
    }
    let text = if is_text(saved) { saved.to_string() } else { std::fs::read_to_string(saved).map_err(|e| anyhow!("Cannot read the certificate {saved}: {e}"))? };
    let cert = Certificate::from_openssh(text.trim()).map_err(|e| anyhow!("That is not an SSH certificate: {e}"))?;
    Ok(Some(cert))
}

pub fn info(cert: &Certificate) -> Info {
    let until = cert.valid_before();
    Info {
        name: cert.key_id().to_string(),
        users: cert.valid_principals().to_vec(),
        from: i64::try_from(cert.valid_after()).unwrap_or(i64::MAX),
        until: i64::try_from(until).ok().filter(|_| until != u64::MAX),
    }
}

pub fn info_of(k: &SshKey) -> Option<Result<Info>> {
    load(&k.certificate).map(|c| c.map(|c| info(&c))).transpose()
}

pub fn check(k: &SshKey, saved: &str) -> Result<Info> {
    let cert = load(saved)?.ok_or_else(|| anyhow!("The certificate is empty"))?;
    if !cert.cert_type().is_user() {
        bail!("This is a server certificate. Burrow needs a user certificate, usually a file that ends with -cert.pub.");
    }
    let own = PublicKey::from_openssh(&k.public_key).map_err(|e| anyhow!("The key {} cannot be read: {e}", k.name))?;
    if own.key_data() != cert.public_key() {
        bail!("This certificate was made for another key, not for {}", k.name);
    }
    Ok(info(&cert))
}

pub fn beside(key_file: &std::path::Path) -> std::path::PathBuf {
    let mut name = key_file.file_name().unwrap_or_default().to_os_string();
    name.push("-cert.pub");
    key_file.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn signed(k: &SshKey, users: &[&str], from: u64, until: u64, server: bool) -> String {
        use russh::keys::ssh_key::{certificate, rand_core::UnwrapErr};
        let mut rng = UnwrapErr(getrandom::SysRng);
        let ca = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519).unwrap();
        let own = PublicKey::from_openssh(&k.public_key).unwrap();
        let mut b = certificate::Builder::new_with_random_nonce(&mut rng, own.key_data().clone(), from, until).unwrap();
        b.key_id("anna@laptop").unwrap();
        b.cert_type(if server { certificate::CertType::Host } else { certificate::CertType::User }).unwrap();
        for u in users {
            b.valid_principal(*u).unwrap();
        }
        b.sign(&ca).unwrap().to_openssh().unwrap()
    }

    #[test]
    fn certificates_are_checked_before_they_are_saved() {
        let k = crate::ssh::generate_key("work", "ed25519").unwrap();
        let other = crate::ssh::generate_key("other", "ed25519").unwrap();
        let good = signed(&k, &["anna", "deploy"], 1_000, 2_000_000_000, false);
        let i = check(&k, &good).unwrap();
        assert_eq!((i.name.as_str(), i.users.len(), i.until), ("anna@laptop", 2, Some(2_000_000_000)));
        assert!(i.describe(1_500).starts_with("Certificate for anna, deploy, valid until 2033-05-18"));
        assert!(i.problem(500).unwrap().contains("only from") && i.problem(2_000_000_001).unwrap().contains("expired"));
        assert!(check(&other, &good).unwrap_err().to_string().contains("another key"));
        assert!(check(&k, &signed(&k, &["web"], 1_000, 2_000_000_000, true)).unwrap_err().to_string().contains("server certificate"));
        assert!(check(&k, &k.public_key).is_err() && check(&k, "").is_err());
    }

    #[test]
    fn a_renewed_certificate_file_is_read_again() {
        let mut k = crate::ssh::generate_key("work", "ed25519").unwrap();
        let file = std::env::temp_dir().join(format!("burrow-{}-cert.pub", crate::model::new_id()));
        std::fs::write(&file, signed(&k, &["anna"], 1_000, 2_000, false)).unwrap();
        k.certificate = file.to_string_lossy().into();
        assert_eq!(info_of(&k).unwrap().unwrap().until, Some(2_000));
        std::fs::write(&file, signed(&k, &["anna"], 1_000, 2_000_000_000, false)).unwrap();
        assert_eq!(info_of(&k).unwrap().unwrap().until, Some(2_000_000_000));
        std::fs::remove_file(&file).unwrap();
        assert!(info_of(&k).unwrap().is_err());
        assert_eq!(beside(std::path::Path::new("keys/id_ed25519")), std::path::Path::new("keys/id_ed25519-cert.pub"));
    }
}
