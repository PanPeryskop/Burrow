use crate::lan_sync::{self, hash_value, items_of, Items, Renames, Summary};
use crate::model::{self, Vault};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAGIC: &[u8] = b"burrow-folder-sync-1\n";

const MAX_FILE: u64 = 64 * 1024 * 1024;

const MAX_COPIES: usize = 20;

pub const LOOK_EVERY: Duration = Duration::from_secs(if cfg!(any(test, feature = "testing")) { 1 } else { 15 });

pub const MIN_PASSWORD: usize = 12;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Stamp {
    pub at: i64,
    pub by: String,
    pub hash: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: Fields,
}

pub type Fields = BTreeMap<String, (i64, String)>;

impl Stamp {
    fn newer(&self, than: &Stamp) -> bool {
        (self.at, &self.by) > (than.at, &than.by)
    }
}

fn fields_of(c: &str, v: &Value, old: &Fields, at: i64) -> Fields {
    lan_sync::shared_fields(c, v)
        .map(|(k, v)| {
            let hash = lan_sync::field_hash(v);
            let kept = old.get(k).filter(|o| o.1 == hash).cloned();
            (k.clone(), kept.unwrap_or((at, hash)))
        })
        .collect()
}

fn join(c: &str, a: (&Stamp, &Value), b: (&Stamp, &Value)) -> (Stamp, Value) {
    let newer = if b.0.newer(a.0) { b } else { a };
    if a.0.fields.is_empty() || b.0.fields.is_empty() {
        return (newer.0.clone(), newer.1.clone());
    }
    let (mut stamp, mut out) = (newer.0.clone(), newer.1.clone());
    for (k, f) in a.0.fields.iter().chain(&b.0.fields) {
        if stamp.fields.get(k).is_none_or(|s| f > s) {
            stamp.fields.insert(k.clone(), f.clone());
        }
    }
    for (k, f) in &stamp.fields {
        let from = if a.0.fields.get(k) == Some(f) { a.1 } else { b.1 };
        if out[k.as_str()] != from[k.as_str()] {
            out[k.as_str()] = from[k.as_str()].clone();
        }
    }
    stamp.hash = Some(hash_value(c, &out));
    (stamp, out)
}

fn clashes(c: &str, id: &str, old: Option<&Stamps>, ours: (&Stamp, &Value), theirs: (&Stamp, &Value)) -> Vec<String> {
    let Some(old) = old.and_then(|o| o.get(c)).and_then(|m| m.get(id)) else { return vec![] };
    let mut out = vec![];
    for (k, was) in &old.fields {
        if let (Some(o), Some(t)) = (ours.0.fields.get(k), theirs.0.fields.get(k)) {
            if o.1 != was.1 && t.1 != was.1 && o.1 != t.1 {
                out.push(format!("{}: {k}", lan_sync::name_of(if t > o { ours.1 } else { theirs.1 })));
            }
        }
    }
    out
}

pub type Stamps = BTreeMap<String, BTreeMap<String, Stamp>>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Copy {
    pub by: String,
    pub name: String,
    pub items: Items,
    pub stamps: Stamps,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub id: String,
    pub stamps: Stamps,
    pub written: String,
}

pub fn observe(stamps: &mut Stamps, items: &Items, by: &str, now: i64, first: Option<i64>) {
    let last = stamps.values().flat_map(|m| m.values()).map(|s| s.at).max().unwrap_or(0);
    let at = first.unwrap_or(now.max(last.saturating_add(1)));
    for (c, list) in items {
        let known = stamps.entry(c.clone()).or_default();
        for (id, v) in list {
            let hash = Some(hash_value(c, v));
            match known.get_mut(id) {
                Some(s) if s.hash == hash => {
                    if s.fields.is_empty() {
                        s.fields = fields_of(c, v, &s.fields, s.at);
                    }
                }
                old => {
                    let fields = fields_of(c, v, &old.map(|s| s.fields.clone()).unwrap_or_default(), at);
                    known.insert(id.clone(), Stamp { at, by: by.into(), hash, fields });
                }
            }
        }
        for (_, s) in known.iter_mut().filter(|(id, s)| s.hash.is_some() && !list.contains_key(*id)) {
            *s = Stamp { at, by: by.into(), ..Default::default() };
        }
    }
}

pub fn latest(copies: &[Copy]) -> Copy {
    let mut out = Copy::default();
    for copy in copies {
        for (c, list) in copy.stamps.iter().filter(|(c, _)| lan_sync::COLLECTIONS.contains(&c.as_str())) {
            for (id, s) in list {
                let item = copy.items.get(c).and_then(|m| m.get(id));
                if item.is_some() != s.hash.is_some() {
                    continue;
                }
                let have = out.stamps.get(c).and_then(|m| m.get(id)).cloned();
                if let (Some(o), Some(own), Some(v)) = (&have, out.items.get(c).and_then(|m| m.get(id)), item) {
                    let (stamp, v) = join(c, (o, own), (s, v));
                    out.stamps.entry(c.clone()).or_default().insert(id.clone(), stamp);
                    out.items.entry(c.clone()).or_default().insert(id.clone(), v);
                    continue;
                }
                if have.is_some_and(|o| !s.newer(&o)) {
                    continue;
                }
                out.stamps.entry(c.clone()).or_default().insert(id.clone(), s.clone());
                let items = out.items.entry(c.clone()).or_default();
                match item {
                    Some(v) => items.insert(id.clone(), v.clone()),
                    None => items.remove(id),
                };
            }
        }
    }
    out
}

pub fn merge(items: &mut Items, stamps: &mut Stamps, theirs: &Copy) -> Summary {
    let mut sum = Summary::default();
    for (c, list) in &theirs.stamps {
        let (items, known) = (items.entry(c.clone()).or_default(), stamps.entry(c.clone()).or_default());
        for (id, s) in list {
            if let (Some(k), Some(own), Some(v)) = (known.get(id), items.get(id), theirs.items.get(c).and_then(|m| m.get(id))) {
                let (stamp, v) = join(c, (k, own), (s, v));
                sum.updated += (hash_value(c, own) != hash_value(c, &v)) as usize;
                items.insert(id.clone(), v);
                known.insert(id.clone(), stamp);
                continue;
            }
            if known.get(id).is_some_and(|k| !s.newer(k)) {
                continue;
            }
            match theirs.items.get(c).and_then(|m| m.get(id)) {
                Some(v) => match items.insert(id.clone(), v.clone()) {
                    None => sum.added += 1,
                    Some(old) => sum.updated += (hash_value(c, &old) != hash_value(c, v)) as usize,
                },
                None => sum.removed += items.remove(id).is_some() as usize,
            }
            known.insert(id.clone(), s.clone());
        }
    }
    sum
}

fn settle(stamps: &mut Stamps, items: &Items) {
    for (c, list) in stamps.iter_mut() {
        list.retain(|id, s| match items.get(c).and_then(|m| m.get(id)) {
            Some(v) => {
                s.hash = Some(hash_value(c, v));
                for (k, f) in s.fields.iter_mut() {
                    f.1 = lan_sync::field_hash(&v[k.as_str()]);
                }
                true
            }
            None => s.hash.is_none(),
        });
    }
}

pub struct Round {
    pub vault: Vault,
    pub renames: Renames,
    pub stamps: Stamps,
    pub summary: Summary,
    pub held: usize,
}

pub fn round(vault: &Vault, old: Option<&Stamps>, others: &[Copy], me: &str, now: i64) -> Round {
    let theirs = latest(others);
    let mut out = vault.clone();
    let mut items = items_of(vault);
    let mut renames = vec![];
    let mut stamps = old.cloned().unwrap_or_default();
    match old {
        Some(_) => observe(&mut stamps, &items, me, now, None),
        None => {
            renames = lan_sync::adopt(&mut items, &theirs.items);
            observe(&mut stamps, &items, me, now, Some(if others.is_empty() { 1 } else { 0 }));
            for (c, list) in theirs.items.iter().filter(|(c, _)| c.as_str() != "settings") {
                for (id, v) in list {
                    let Some(own) = items.get_mut(c).and_then(|m| m.get_mut(id)) else { continue };
                    let filled = lan_sync::fill_blanks(v, own);
                    if hash_value(c, &filled) != hash_value(c, v) {
                        let top = &theirs.stamps[c][id];
                        let at = now.max(top.at.saturating_add(1));
                        stamps.entry(c.clone()).or_default().insert(id.clone(), Stamp { at, by: me.into(), hash: Some(hash_value(c, &filled)), fields: fields_of(c, &filled, &top.fields, at) });
                        *own = filled;
                    }
                }
            }
        }
    }
    let before = items.clone();
    let (mut tried, mut tried_stamps) = (items.clone(), stamps.clone());
    let mut summary = merge(&mut tried, &mut tried_stamps, &theirs);
    for (c, list) in &theirs.stamps {
        for (id, s) in list {
            if let (Some(o), Some(own), Some(v)) = (stamps.get(c).and_then(|m| m.get(id)), items.get(c).and_then(|m| m.get(id)), theirs.items.get(c).and_then(|m| m.get(id))) {
                summary.lost.extend(clashes(c, id, old, (o, own), (s, v)));
            }
        }
    }
    summary.conflicts = summary.lost.len();
    let mut held = 0;
    if lan_sync::wipes_out(&before, &theirs.items, &tried, &summary) {
        held = summary.removed;
        let top = tried_stamps.values().flat_map(|m| m.values()).map(|s| s.at).max().unwrap_or(0);
        let at = now.max(top.saturating_add(1));
        for (c, list) in &before {
            for (id, v) in list {
                let kept = tried.entry(c.clone()).or_default();
                if !kept.contains_key(id) {
                    kept.insert(id.clone(), v.clone());
                    tried_stamps.entry(c.clone()).or_default().insert(id.clone(), Stamp { at, by: me.into(), ..Default::default() });
                }
            }
        }
        summary.removed = 0;
    }
    (items, stamps) = (tried, tried_stamps);
    lan_sync::rename_in_vault(&mut out, &renames);
    lan_sync::apply_items(&mut out, &items);
    settle(&mut stamps, &items_of(&out));
    Round { vault: out, renames, stamps, summary, held }
}

fn seal(key: &[u8; 32], salt: &[u8; 16], copy: &Copy) -> Result<Vec<u8>> {
    let body = lan_sync::seal(key, &[MAGIC, salt].concat(), &serde_json::to_vec(copy)?)?;
    Ok([MAGIC, salt, &body].concat())
}

fn salt_of(data: &[u8]) -> Option<[u8; 16]> {
    data.strip_prefix(MAGIC)?.get(..16)?.try_into().ok()
}

pub type Keys = HashMap<[u8; 16], [u8; 32]>;

pub fn open(password: &str, keys: &mut Keys, data: &[u8]) -> Result<Copy> {
    let salt = salt_of(data).ok_or_else(|| anyhow!("it is not a Burrow sync file of this version"))?;
    let key = match keys.get(&salt) {
        Some(k) => *k,
        None => lan_sync::derive_with(password, &salt)?,
    };
    let text = lan_sync::unseal(&key, &[MAGIC, &salt].concat(), &data[MAGIC.len() + 16..]).map_err(|_| anyhow!("it has a different password or is damaged"))?;
    keys.insert(salt, key);
    Ok(serde_json::from_slice(&text)?)
}

pub fn file_of(device: &str) -> String {
    format!("burrow-{}.sync", device.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>())
}

pub type Seen = BTreeSet<(String, u64, Option<std::time::SystemTime>)>;

pub fn listing(dir: &Path, own: &str) -> Result<Seen> {
    let mut out = Seen::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("Cannot open {}", dir.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("burrow-") && name.ends_with(".sync") && name != own {
            let m = e.metadata()?;
            out.insert((name, m.len(), m.modified().ok()));
        }
    }
    Ok(out)
}

pub struct Read {
    pub copies: Vec<Copy>,
    pub problems: Vec<String>,
    pub keys: Keys,
    pub seen: Seen,
    pub own_exists: bool,
}

pub fn read_all(dir: &Path, own: &str, me: &str, password: &str, mut keys: Keys) -> Result<Read> {
    let seen = listing(dir, own)?;
    let own_exists = dir.join(own).exists();
    let (mut copies, mut problems) = (vec![], vec![]);
    for (name, size, _) in seen.iter().take(MAX_COPIES) {
        let one = || -> Result<Copy> {
            if *size > MAX_FILE {
                bail!("it is too big");
            }
            open(password, &mut keys, &std::fs::read(dir.join(name))?)
        };
        match { one }() {
            Ok(c) if c.by == me => {}
            Ok(c) => copies.push(c),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    if seen.len() > MAX_COPIES {
        problems.push(format!("There are {} sync files here. Delete the ones of computers you no longer use.", seen.len()));
    }
    Ok(Read { copies, problems, keys, seen, own_exists })
}

pub fn write_whole(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    let tmp = dir.join(format!("~{name}.tmp"));
    std::fs::write(&tmp, data).with_context(|| format!("Cannot write to {}", dir.display()))?;
    std::fs::rename(&tmp, dir.join(name)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn write_own(dir: &Path, password: &str, copy: &Copy, mut keys: Keys) -> Result<Keys> {
    let path = dir.join(file_of(&copy.by));
    let salt = std::fs::read(&path).ok().and_then(|d| salt_of(&d)).filter(|s| keys.contains_key(s)).unwrap_or_else(|| *uuid::Uuid::new_v4().as_bytes());
    let key = match keys.get(&salt) {
        Some(k) => *k,
        None => lan_sync::derive_with(password, &salt)?,
    };
    keys.insert(salt, key);
    write_whole(dir, &file_of(&copy.by), &seal(&key, &salt, copy)?)?;
    Ok(keys)
}

pub fn digest(copy: &Copy) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(serde_json::to_vec(&(&copy.stamps, lan_sync::hashes(&copy.items))).unwrap_or_default()))
}

fn memory_path() -> PathBuf {
    model::data_dir().join("folder-sync.json")
}

pub fn load_memory(id: &str) -> Option<Memory> {
    let m: Memory = std::fs::read(memory_path()).ok().and_then(|d| serde_json::from_slice(&d).ok())?;
    (m.id == id).then_some(m)
}

pub fn save_memory(m: &Memory) {
    if let Ok(d) = serde_json::to_vec(m) {
        let _ = crate::secure::write_private(&memory_path(), &d);
    }
}

pub fn good_password() -> String {
    use rand::Rng;
    let letters = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rngs::OsRng;
    (0..5).map(|_| (0..5).map(|_| letters[rng.gen_range(0..letters.len())] as char).collect::<String>()).collect::<Vec<_>>().join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Snippet};

    struct Computer {
        name: &'static str,
        vault: Vault,
        stamps: Option<Stamps>,
        copy: Copy,
    }

    fn host(id: &str, label: &str, address: &str) -> Host {
        Host { id: id.into(), label: label.into(), address: address.into(), agent_access: true, ..Default::default() }
    }

    impl Computer {
        fn new(name: &'static str, hosts: Vec<Host>) -> Computer {
            Computer { name, vault: Vault { hosts, ..Default::default() }, stamps: None, copy: Copy::default() }
        }

        fn sync(&mut self, others: &[&Computer], now: i64) -> Summary {
            let copies: Vec<Copy> = others.iter().filter(|o| o.stamps.is_some()).map(|o| o.copy.clone()).collect();
            let r = round(&self.vault, self.stamps.as_ref(), &copies, self.name, now);
            self.vault = r.vault;
            self.copy = Copy { by: self.name.into(), name: self.name.into(), items: items_of(&self.vault), stamps: r.stamps.clone() };
            self.stamps = Some(r.stamps);
            r.summary
        }

        fn labels(&self) -> Vec<&str> {
            let mut l: Vec<&str> = self.vault.hosts.iter().map(|h| h.label.as_str()).collect();
            l.sort();
            l
        }
    }

    #[test]
    fn two_computers_become_the_same() {
        let mut a = Computer::new("a", vec![host("1", "web", "10.0.0.1"), host("2", "db", "10.0.0.2")]);
        let mut b = Computer::new("b", vec![Host { password: "pw".into(), ..host("9", "web", "10.0.0.1") }, host("3", "own", "10.0.0.3")]);
        a.sync(&[], 100);
        b.sync(&[&a], 200);
        assert_eq!(b.labels(), ["db", "own", "web"]);
        assert_eq!(b.vault.host_by_id("1").unwrap().password, "pw");
        a.sync(&[&b], 300);
        assert_eq!(a.labels(), ["db", "own", "web"]);
        assert_eq!(a.vault.host_by_id("1").unwrap().password, "pw");
        assert_eq!(a.sync(&[&b], 400).total() + b.sync(&[&a], 500).total(), 0);
        a.vault.hosts.retain(|h| h.label != "db");
        a.vault.hosts[0].label = "web-new".into();
        a.sync(&[&b], 600);
        b.sync(&[&a], 700);
        assert_eq!(b.labels(), ["own", "web-new"]);
        assert_eq!(a.sync(&[&b], 800).total(), 0);
        assert_eq!(a.labels(), ["own", "web-new"]);
    }

    #[test]
    fn a_deletion_reaches_a_computer_that_was_away() {
        let mut a = Computer::new("a", (0..6).map(|i| host(&i.to_string(), &format!("h{i}"), &format!("10.0.0.{i}"))).collect());
        a.sync(&[], 100);
        let mut b = Computer::new("b", vec![]);
        let mut c = Computer::new("c", vec![]);
        b.sync(&[&a], 110);
        c.sync(&[&b], 120);
        a.vault.hosts.remove(0);
        a.sync(&[&b, &c], 130);
        b.sync(&[&a, &c], 140);
        assert_eq!((a.vault.hosts.len(), b.vault.hosts.len()), (5, 5));
        c.sync(&[&b], 150);
        assert_eq!(c.vault.hosts.len(), 5);
        assert_eq!(a.sync(&[&b, &c], 160).total(), 0);
    }

    #[test]
    fn the_later_change_wins_everywhere_even_with_a_wrong_clock() {
        let mut a = Computer::new("a", vec![host("1", "web", "10.0.0.1")]);
        let mut b = Computer::new("b", vec![]);
        a.sync(&[], 9_000_000);
        b.sync(&[&a], 100);
        b.vault.hosts[0].label = "from b".into();
        b.sync(&[&a], 110);
        a.sync(&[&b], 9_000_100);
        assert_eq!(a.labels(), ["from b"]);
        a.vault.hosts[0].label = "a again".into();
        b.vault.hosts[0].label = "b again".into();
        a.sync(&[&b], 9_000_200);
        b.sync(&[&a], 120);
        a.sync(&[&b], 9_000_300);
        b.sync(&[&a], 130);
        assert_eq!(a.labels(), b.labels());
    }

    #[test]
    fn what_belongs_to_one_computer_stays_there() {
        let mut a = Computer::new("a", vec![host("1", "web", "10.0.0.1")]);
        a.vault.snippets.push(Snippet { id: "s".into(), name: "s".into(), command: "df".into(), ..Default::default() });
        a.vault.snippets[0].timer = crate::timed::Timer { every_hours: 1, hosts: vec!["1".into()], command: "df".into() };
        a.vault.settings.sync.folder_password = "secret-folder".into();
        a.vault.settings.console.run = true;
        a.sync(&[], 100);
        assert!(!serde_json::to_string(&a.copy).unwrap().contains("secret-folder"));
        let mut b = Computer::new("b", vec![]);
        b.sync(&[&a], 110);
        assert_eq!(b.vault.snippets[0].timer, Default::default());
        assert!(!b.vault.settings.console.run);
        b.vault.hosts[0].agent_access = false;
        assert_eq!(b.sync(&[&a], 120).total() + a.sync(&[&b], 130).total(), 0);
        assert!(a.vault.hosts[0].agent_access);
    }

    #[test]
    fn an_empty_vault_does_not_delete_everything() {
        let many = || (0..6).map(|i| host(&i.to_string(), &format!("h{i}"), &format!("10.0.0.{i}"))).collect::<Vec<_>>();
        let mut a = Computer::new("a", many());
        a.sync(&[], 100);
        let mut b = Computer::new("b", vec![]);
        b.sync(&[&a], 110);
        b.vault.hosts.clear();
        b.sync(&[&a], 120);
        a.sync(&[&b], 130);
        assert_eq!(a.vault.hosts.len(), 6);
        b.sync(&[&a], 140);
        assert_eq!(b.vault.hosts.len(), 6);
    }

    #[test]
    fn files_need_the_password() {
        let dir = std::env::temp_dir().join(format!("burrow-folder-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = Copy { by: "device-one".into(), name: "PC".into(), ..Default::default() };
        let keys = write_own(&dir, "correct horse battery", &copy, Keys::new()).unwrap();
        assert_eq!(write_own(&dir, "correct horse battery", &copy, keys).unwrap().len(), 1);
        std::fs::write(dir.join("burrow-bad.sync"), b"nothing").unwrap();
        std::fs::write(dir.join("other.txt"), b"nothing").unwrap();
        let r = read_all(&dir, "burrow-me.sync", "me", "correct horse battery", Keys::new()).unwrap();
        assert_eq!((r.copies.len(), r.problems.len()), (1, 1));
        let r = read_all(&dir, "burrow-me.sync", "me", "another password", Keys::new()).unwrap();
        assert_eq!((r.copies.len(), r.problems.len()), (0, 2));
        assert_eq!(listing(&dir, &file_of("device-one")).unwrap().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn made_passwords_are_long_enough() {
        assert_eq!(good_password().len(), 29);
        assert_ne!(good_password(), good_password());
    }

    #[test]
    fn different_fields_changed_on_two_computers_are_both_kept() {
        let mut a = Computer::new("a", vec![host("1", "web", "10.0.0.1")]);
        let mut b = Computer::new("b", vec![]);
        let mut c = Computer::new("c", vec![]);
        a.sync(&[], 100);
        b.sync(&[&a], 110);
        c.sync(&[&a, &b], 115);
        a.vault.hosts[0].label = "shop".into();
        b.vault.hosts[0].password = "new".into();
        a.sync(&[&b, &c], 120);
        b.sync(&[&a, &c], 130);
        c.sync(&[&a, &b], 135);
        a.sync(&[&b, &c], 140);
        for v in [&a.vault, &b.vault, &c.vault] {
            assert_eq!((v.hosts[0].label.as_str(), v.hosts[0].password.as_str()), ("shop", "new"));
        }
        assert_eq!(a.sync(&[&b, &c], 150).total() + b.sync(&[&a, &c], 160).total() + c.sync(&[&a, &b], 170).total(), 0);
        a.vault.hosts[0].label = "from a".into();
        b.vault.hosts[0].label = "from b".into();
        a.sync(&[&b, &c], 200);
        let lost = b.sync(&[&a, &c], 210).lost;
        assert_eq!(lost, ["from a: label"]);
        a.sync(&[&b, &c], 220);
        assert_eq!((a.labels(), b.labels()), (vec!["from b"], vec!["from b"]));
    }

    #[test]
    fn copies_made_by_an_older_burrow_still_sync() {
        let mut a = Computer::new("a", vec![host("1", "web", "10.0.0.1")]);
        let mut b = Computer::new("b", vec![]);
        let forget = |c: &mut Computer| {
            for s in c.copy.stamps.values_mut().chain(c.stamps.as_mut().unwrap().values_mut()).flat_map(|m| m.values_mut()) {
                *s = serde_json::from_value(serde_json::json!({"at": s.at, "by": s.by, "hash": s.hash})).unwrap();
            }
        };
        a.sync(&[], 100);
        forget(&mut a);
        b.sync(&[&a], 110);
        a.vault.hosts[0].label = "newer".into();
        a.sync(&[&b], 120);
        forget(&mut a);
        b.sync(&[&a], 130);
        assert_eq!(b.labels(), ["newer"]);
        b.vault.hosts[0].password = "p".into();
        b.sync(&[&a], 140);
        a.sync(&[&b], 150);
        assert_eq!((a.labels(), a.vault.hosts[0].password.as_str()), (vec!["newer"], "p"));
    }
}
