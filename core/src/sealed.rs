use age::secrecy::ExposeSecret;
use age::stream::StreamWriter;
use anyhow::{anyhow, bail, Result};
use std::io::{Read, Write};
use std::path::Path;

pub const EXT: &str = ".age";
const MAGIC: &[u8] = b"age-encryption.org/v1";

enum Key {
    Modern(age::pq::Identity),
    Classic(age::x25519::Identity),
}

pub fn new_key() -> String {
    age::pq::Identity::generate().to_string().expose_secret().to_string()
}

fn parse(text: &str) -> Result<Key> {
    let t = text.trim().to_uppercase();
    if let Ok(k) = t.parse::<age::pq::Identity>() {
        return Ok(Key::Modern(k));
    }
    if let Ok(k) = t.parse::<age::x25519::Identity>() {
        return Ok(Key::Classic(k));
    }
    bail!("That is not a recovery key. It starts with AGE-SECRET-KEY- and is one long line.")
}

pub fn read_key(text: &str) -> Result<String> {
    let line = text.lines().map(str::trim).find(|l| l.to_uppercase().starts_with("AGE-SECRET-KEY-")).unwrap_or(text).trim();
    parse(line)?;
    Ok(line.to_uppercase())
}

pub fn writer<W: Write>(key: &str, out: W) -> Result<StreamWriter<W>> {
    let to: Box<dyn age::Recipient> = match parse(key)? {
        Key::Modern(k) => Box::new(k.to_public()),
        Key::Classic(k) => Box::new(k.to_public()),
    };
    Ok(age::Encryptor::with_recipients(std::iter::once(&*to))?.wrap_output(out)?)
}

pub fn public(key: &str) -> Result<String> {
    Ok(match parse(key)? {
        Key::Modern(k) => k.to_public().to_string(),
        Key::Classic(k) => k.to_public().to_string(),
    })
}

pub fn seal_for(people: &[String], data: &[u8]) -> Result<Vec<u8>> {
    let to = people.iter().map(|p| p.parse::<age::pq::Recipient>().map_err(|e| anyhow!("{e}"))).collect::<Result<Vec<_>>>()?;
    let mut w = age::Encryptor::with_recipients(to.iter().map(|r| r as &dyn age::Recipient))?.wrap_output(vec![])?;
    w.write_all(data)?;
    Ok(w.finish()?)
}

pub fn open_with(key: &str, data: &[u8]) -> Result<Option<Vec<u8>>> {
    let own: Box<dyn age::Identity> = match parse(key)? {
        Key::Modern(k) => Box::new(k),
        Key::Classic(k) => Box::new(k),
    };
    let mut out = vec![];
    match age::Decryptor::new_buffered(data)?.decrypt(std::iter::once(&*own)) {
        Ok(mut r) => r.read_to_end(&mut out)?,
        Err(age::DecryptError::NoMatchingKeys) => return Ok(None),
        Err(e) => bail!("it is damaged: {e}"),
    };
    Ok(Some(out))
}

pub fn is_sealed(path: &Path) -> bool {
    let mut start = [0u8; MAGIC.len()];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == MAGIC
}

pub fn reader(path: &Path, keys: &[String]) -> Result<Box<dyn Read + Send>> {
    let file = std::fs::File::open(path).map_err(|e| anyhow!("Cannot open {}: {e}", path.display()))?;
    if !is_sealed(path) {
        return Ok(Box::new(std::io::BufReader::new(file)));
    }
    if keys.is_empty() {
        bail!("This copy is encrypted and Burrow has no recovery key here. Add the key under Backups > Recovery key.");
    }
    let own: Vec<Box<dyn age::Identity>> = keys
        .iter()
        .filter_map(|k| parse(k).ok())
        .map(|k| match k {
            Key::Modern(k) => Box::new(k) as Box<dyn age::Identity>,
            Key::Classic(k) => Box::new(k),
        })
        .collect();
    match age::Decryptor::new_buffered(std::io::BufReader::new(file))?.decrypt(own.iter().map(|k| &**k)) {
        Ok(r) => Ok(Box::new(r)),
        Err(age::DecryptError::NoMatchingKeys) => bail!("This copy was encrypted with another recovery key. Add that key under Backups > Recovery key."),
        Err(e) => bail!("This encrypted copy is damaged: {e}"),
    }
}

pub enum Sink {
    Plain(std::fs::File),
    Sealed(StreamWriter<std::fs::File>),
}

impl Sink {
    pub fn new(file: std::fs::File, key: Option<&str>) -> Result<Sink> {
        Ok(match key {
            Some(k) => Sink::Sealed(writer(k, file)?),
            None => Sink::Plain(file),
        })
    }

    pub fn finish(self) -> std::io::Result<std::fs::File> {
        match self {
            Sink::Plain(f) => Ok(f),
            Sink::Sealed(w) => w.finish(),
        }
    }
}

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Sink::Plain(f) => f.write(b),
            Sink::Sealed(w) => w.write(b),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Sink::Plain(f) => f.flush(),
            Sink::Sealed(w) => w.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed(dir: &Path, key: &str, data: &[u8]) -> std::path::PathBuf {
        let p = dir.join("copy.age");
        let mut s = Sink::new(std::fs::File::create(&p).unwrap(), Some(key)).unwrap();
        s.write_all(data).unwrap();
        s.finish().unwrap();
        p
    }

    fn read(p: &Path, keys: &[String]) -> Result<Vec<u8>> {
        let mut out = vec![];
        reader(p, keys)?.read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn encrypted_copies_need_the_right_key() {
        let dir = std::env::temp_dir().join(format!("burrow-sealed-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (new_key(), new_key());
        assert!(new.starts_with("AGE-SECRET-KEY-PQ-1") && old != new);
        let data = vec![7u8; 200_000];
        let p = sealed(&dir, &old, &data);
        let raw = std::fs::read(&p).unwrap();
        assert!(is_sealed(&p) && raw.len() > data.len() && !raw.windows(64).any(|w| w == &data[..64]));
        assert_eq!(read(&p, &[new.clone(), old.clone()]).unwrap(), data);
        assert!(read(&p, std::slice::from_ref(&new)).unwrap_err().to_string().contains("another recovery key"));
        assert!(read(&p, &[]).unwrap_err().to_string().contains("no recovery key"));
        std::fs::write(&p, &raw[..raw.len() - 70_000]).unwrap();
        assert!(read(&p, std::slice::from_ref(&old)).is_err(), "a cut copy is noticed");
        let mut changed = raw.clone();
        let at = changed.len() - 100;
        changed[at] ^= 1;
        std::fs::write(&p, changed).unwrap();
        assert!(read(&p, std::slice::from_ref(&old)).is_err(), "a changed copy is noticed");
        std::fs::write(&p, b"plain text, long enough to look at").unwrap();
        assert_eq!(read(&p, &[]).unwrap(), b"plain text, long enough to look at");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recovery_keys_are_read_from_files_and_old_tools() {
        let k = new_key();
        assert_eq!(read_key(&format!("# created: today\n# public key: age1pq1x\n{k}\n")).unwrap(), k);
        assert_eq!(read_key(&format!("  {}  ", k.to_lowercase())).unwrap(), k);
        let classic = "AGE-SECRET-KEY-1GQ9778VQXMMJVE8SK7J6VT8UJ4HDQAJUVSFCWCM02D8GEWQ72PVQ2Y5J33";
        assert_eq!(read_key(classic).unwrap(), classic);
        assert!(read_key("").is_err() && read_key(&k[..k.len() - 1]).is_err() && read_key("AGE-SECRET-KEY-1ABC").is_err());
    }
}
