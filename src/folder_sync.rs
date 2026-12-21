use crate::app::App;
use crate::job::Job;
use crate::lan_sync::{self, hash_value, items_of, Items, Renames, Summary};
use crate::model::{self, Vault};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Context, Result};
use egui::RichText;
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAGIC: &[u8] = b"burrow-folder-sync-1\n";
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_COPIES: usize = 20;
const LOOK_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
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
struct Memory {
    id: String,
    stamps: Stamps,
    written: String,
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

type Keys = HashMap<[u8; 16], [u8; 32]>;

fn open(password: &str, keys: &mut Keys, data: &[u8]) -> Result<Copy> {
    let salt = salt_of(data).ok_or_else(|| anyhow!("it is not a Burrow sync file of this version"))?;
    let key = match keys.get(&salt) {
        Some(k) => *k,
        None => lan_sync::derive_with(password, &salt)?,
    };
    let text = lan_sync::unseal(&key, &[MAGIC, &salt].concat(), &data[MAGIC.len() + 16..]).map_err(|_| anyhow!("it has a different password or is damaged"))?;
    keys.insert(salt, key);
    Ok(serde_json::from_slice(&text)?)
}

fn file_of(device: &str) -> String {
    format!("burrow-{}.sync", device.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>())
}

type Seen = BTreeSet<(String, u64, Option<std::time::SystemTime>)>;

fn listing(dir: &Path, own: &str) -> Result<Seen> {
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

struct Read {
    copies: Vec<Copy>,
    problems: Vec<String>,
    keys: Keys,
    seen: Seen,
    own_exists: bool,
}

fn read_all(dir: &Path, own: &str, me: &str, password: &str, mut keys: Keys) -> Result<Read> {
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

fn write_own(dir: &Path, password: &str, copy: &Copy, mut keys: Keys) -> Result<Keys> {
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

fn digest(copy: &Copy) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(serde_json::to_vec(&(&copy.stamps, lan_sync::hashes(&copy.items))).unwrap_or_default()))
}

fn memory_path() -> PathBuf {
    model::data_dir().join("folder-sync.json")
}

fn load_memory(id: &str) -> Option<Memory> {
    let m: Memory = std::fs::read(memory_path()).ok().and_then(|d| serde_json::from_slice(&d).ok())?;
    (m.id == id).then_some(m)
}

fn save_memory(m: &Memory) {
    if let Ok(d) = serde_json::to_vec(m) {
        let _ = crate::secure::write_private(&memory_path(), &d);
    }
}

#[derive(Default)]
pub struct State {
    config: Option<(String, String, String)>,
    keys: Keys,
    memory: Option<Memory>,
    looked: Option<Instant>,
    seen: Option<Seen>,
    vault_at: Option<std::time::SystemTime>,
    reading: Job<Arc<Fresh>>,
    writing: Job<(Keys, String)>,
    to_write: bool,
    own_exists: bool,
    changed: Job<bool>,
    pub others: Vec<String>,
    pub problems: Vec<String>,
    pub done_at: Option<String>,
    show: bool,
    pick_folder: Job<Option<PathBuf>>,
}

fn config(app: &App) -> Option<(String, String, String)> {
    let s = &app.vault.settings.sync;
    (s.folder_on && !s.folder.trim().is_empty() && !s.folder_id.is_empty() && s.folder_password.chars().count() >= MIN_PASSWORD).then(|| (s.folder.trim().to_string(), s.folder_password.clone(), s.folder_id.clone()))
}

struct Fresh {
    read: Read,
    round: Option<Round>,
    vault: Vault,
}

fn take_in(app: &mut App, r: &Round) {
    let st = &app.pages.folder_sync;
    let Some((_, _, id)) = st.config.clone() else { return };
    if r.held > 0 {
        app.toast(format!("The shared folder would have removed {} things here, so Burrow kept them. If you really deleted them, delete them here too.", r.held), false);
    }
    if r.vault != app.vault {
        if r.summary.updated + r.summary.removed > 0 || !r.renames.is_empty() {
            if let Err(e) = model::keep_vault_copy("before-sync") {
                app.pages.folder_sync.problems = vec![format!("Nothing was taken from the folder: a safety copy could not be saved ({e})")];
                return;
            }
        }
        for (_, from, to) in r.renames.iter().filter(|r| r.0 == "hosts") {
            crate::inventory::rename(from, to);
            app.commands.rename_host(from, to);
        }
        app.vault = r.vault.clone();
        app.save();
        if r.summary.total() > 0 {
            app.toast(format!("Taken from the shared folder: {}", r.summary.describe()), true);
        } else if !r.summary.lost.is_empty() {
            app.toast(format!("Changed on two computers at once, the later change was kept. Replaced: {}", r.summary.lost_text()), true);
        }
    }
    let written = app.pages.folder_sync.memory.as_ref().map(|m| m.written.clone()).unwrap_or_default();
    let memory = Memory { id, stamps: r.stamps.clone(), written };
    save_memory(&memory);
    app.pages.folder_sync.memory = Some(memory);
}

pub fn tick(app: &mut App) {
    let want = if app.vault.broken { None } else { config(app) };
    if app.pages.folder_sync.config != want {
        let memory = want.as_ref().and_then(|(_, _, id)| load_memory(id));
        app.pages.folder_sync = State { config: want.clone(), memory, show: app.pages.folder_sync.show, ..Default::default() };
    }
    let Some((dir, password, _)) = want else { return };
    let dir = PathBuf::from(dir);
    let me = lan_sync::device_id();
    match app.pages.folder_sync.writing.take() {
        Some(Ok((keys, digest))) => {
            let st = &mut app.pages.folder_sync;
            st.keys = keys;
            st.done_at = Some(crate::clock::text("%H:%M"));
            if let Some(m) = st.memory.as_mut() {
                m.written = digest;
                save_memory(m);
            }
        }
        Some(Err(e)) => app.pages.folder_sync.problems = vec![e],
        None => {}
    }
    match app.pages.folder_sync.reading.take() {
        Some(Ok(fresh)) => {
            let read = &fresh.read;
            let st = &mut app.pages.folder_sync;
            st.keys = read.keys.clone();
            st.others = read.copies.iter().map(|c| c.name.clone()).collect();
            st.problems = read.problems.clone();
            st.seen = Some(read.seen.clone());
            if st.memory.is_none() && !read.problems.is_empty() {
                return;
            }
            let Some(round) = &fresh.round else { return };
            if app.vault != fresh.vault {
                app.pages.folder_sync.vault_at = None;
                return;
            }
            app.pages.folder_sync.own_exists = read.own_exists;
            take_in(app, round);
            app.pages.folder_sync.to_write = true;
        }
        Some(Err(e)) => app.pages.folder_sync.problems = vec![e],
        None => {
            let st = &mut app.pages.folder_sync;
            if st.reading.running() || st.writing.running() || st.changed.running() {
                return;
            }
            if st.to_write {
                if !app.saved() {
                    return;
                }
                let st = &mut app.pages.folder_sync;
                st.to_write = false;
                st.vault_at = model::vault_mtime();
                let Some(memory) = &st.memory else { return };
                let (vault, stamps, written, own_exists, keys) = (app.vault.clone(), memory.stamps.clone(), memory.written.clone(), st.own_exists, st.keys.clone());
                st.writing.start(&app.shared.rt, &app.shared.ctx, async move {
                    tokio::task::spawn_blocking(move || {
                        let copy = Copy { by: me, name: lan_sync::computer_name(), items: items_of(&vault), stamps };
                        let digest = digest(&copy);
                        let keys = if digest == written && own_exists { keys } else { write_own(&dir, &password, &copy, keys)? };
                        Ok((keys, digest))
                    })
                    .await?
                });
                return;
            }
            let changed = matches!(st.changed.take(), Some(Ok(true)));
            let saved = st.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) && st.vault_at != model::vault_mtime();
            if changed || saved {
                st.looked = Some(Instant::now());
                let (keys, vault, old) = (st.keys.clone(), app.vault.clone(), st.memory.as_ref().map(|m| m.stamps.clone()));
                st.reading.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || {
                        let read = read_all(&dir, &file_of(&me), &me, &password, keys)?;
                        let round = (old.is_some() || read.problems.is_empty()).then(|| round(&vault, old.as_ref(), &read.copies, &me, crate::clock::unix()));
                        Ok(Arc::new(Fresh { read, round, vault }))
                }).await? });
            } else if st.looked.is_none_or(|t| t.elapsed() > LOOK_EVERY) {
                st.looked = Some(Instant::now());
                let seen = st.seen.clone();
                st.changed.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || listing(&dir, &file_of(&me)).map(|l| Some(l) != seen).or(Ok(true))).await? });
            }
        }
    }
}

fn good_password() -> String {
    use rand::Rng;
    let letters = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rngs::OsRng;
    (0..5).map(|_| (0..5).map(|_| letters[rng.gen_range(0..letters.len())] as char).collect::<String>()).collect::<Vec<_>>().join("-")
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    let mut changed = false;
    let mut said = None;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Sync through a shared folder");
        ui.label(RichText::new("For computers that are not on the same network. Pick a folder that Syncthing, OneDrive, Dropbox or a network drive already keeps the same everywhere. Burrow puts one encrypted file per computer in it.").size(12.0).color(pal::MUTED()));
        ui.add_space(6.0);
        let s = &mut app.vault.settings.sync;
        changed |= ui.checkbox(&mut s.folder_on, "Sync through a folder").changed();
        if !s.folder_on {
            return;
        }
        let st = &mut app.pages.folder_sync;
        if let Some(Ok(Some(p))) = st.pick_folder.take() {
            s.folder = p.to_string_lossy().to_string();
            s.folder_id = model::new_id();
            changed = true;
        }
        ui.add_space(6.0);
        egui::Grid::new("folder-sync-grid").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label("Folder");
            ui.horizontal(|ui| {
                if ui.button(if s.folder.is_empty() { "Choose…" } else { "Change…" }).clicked() {
                    let fut = rfd::AsyncFileDialog::new().pick_folder();
                    st.pick_folder.start(&app.shared.rt, ui.ctx(), async move { Ok(fut.await.map(|h| h.path().to_path_buf())) });
                }
                if !s.folder.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&s.folder).color(pal::TEXT())).truncate());
                }
            });
            ui.end_row();
            ui.label("Password");
            ui.horizontal(|ui| {
                changed |= ui.add(kit::field(&mut s.folder_password).password(!st.show).hint_text(format!("at least {MIN_PASSWORD} characters")).desired_width(240.0)).changed();
                if ui.button(if st.show { icon::EYE_SLASH } else { icon::EYE }).on_hover_text("Show or hide").clicked() {
                    st.show = !st.show;
                }
                if s.folder_password.is_empty() {
                    if ui.button("Make one").clicked() {
                        s.folder_password = good_password();
                        st.show = true;
                        changed = true;
                    }
                } else if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(s.folder_password.clone());
                    said = Some("Copied. Type it on your other computers.");
                }
            });
            ui.end_row();
        });
        let short = s.folder_password.chars().count() < MIN_PASSWORD;
        let text = if short {
            format!("Use at least {MIN_PASSWORD} characters. Anyone who gets the files can try to guess it for as long as they like.")
        } else {
            "Use the same password on every computer. Without it nobody can read the files, not even the company that keeps the folder.".into()
        };
        ui.label(RichText::new(text).size(12.0).color(if short { pal::WARN() } else { pal::MUTED() }));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if st.reading.running() || st.writing.running() {
                ui.spinner();
            }
            if let Some(at) = &st.done_at {
                let who = match st.others.as_slice() {
                    [] => "no other computer here yet".to_string(),
                    names => format!("with {}", names.join(", ")),
                };
                ui.label(RichText::new(format!("{}  Up to date at {}, {who}", icon::CHECK_CIRCLE, at)).size(12.5).color(pal::OK()));
            }
        });
        for p in &st.problems {
            ui.add(egui::Label::new(RichText::new(p).size(12.0).color(pal::DANGER())).wrap());
        }
        ui.add_space(2.0);
        ui.label(RichText::new("Changes and deletions travel both ways by themselves while Burrow is open. When two computers change the same thing, the later change wins. Agent permissions, schedules and this computer's own settings stay here.").size(11.5).color(pal::MUTED()));
    });
    if changed {
        let s = &mut app.vault.settings.sync;
        if s.folder_id.is_empty() {
            s.folder_id = model::new_id();
        }
        app.dirty = true;
        app.pages.settings_saved_at = Some(Instant::now());
    }
    if let Some(t) = said {
        app.toast(t, true);
    }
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
    fn the_window_syncs_through_the_folder() {
        let dir = std::env::temp_dir().join(format!("burrow-folder-ui-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let password = "correct horse battery";
        let mut other = Computer::new("other", vec![host("1", "theirs", "10.0.0.1")]);
        other.sync(&[], 100);
        let keys = write_own(&dir, password, &other.copy, Keys::new()).unwrap();
        let mut v = Vault { hosts: vec![host("2", "mine", "10.0.0.2")], ..Default::default() };
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.settings.sync = model::SyncSettings { folder_on: true, folder: dir.to_string_lossy().to_string(), folder_id: model::new_id(), folder_password: password.into(), ..Default::default() };
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[0], &v, App::new);
        let mut wait = |done: &dyn Fn(&App) -> bool| {
            let t = Instant::now();
            while !done(&s.app) {
                assert!(t.elapsed() < Duration::from_secs(40), "{:?}", s.app.pages.folder_sync.problems);
                s.settle();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let own = dir.join(file_of(&lan_sync::device_id()));
        wait(&|a| a.vault.hosts.len() == 2 && a.pages.folder_sync.done_at.is_some());
        let copy = open(password, &mut keys.clone(), &std::fs::read(&own).unwrap()).unwrap();
        assert_eq!(copy.items["hosts"].len(), 2);
        let written = std::fs::metadata(&own).unwrap().modified().unwrap();
        other.vault.hosts[0].label = "renamed".into();
        other.stamps = Some(other.copy.stamps.clone());
        other.sync(&[], 9_000_000_000);
        write_own(&dir, password, &other.copy, keys.clone()).unwrap();
        wait(&|a| a.vault.hosts.iter().any(|h| h.label == "renamed") && !a.pages.folder_sync.writing.running());
        wait(&|_| std::fs::metadata(&own).unwrap().modified().unwrap() > written);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_window_does_not_freeze_while_the_vault_is_locked() {
        let dir = std::env::temp_dir().join(format!("burrow-folder-{}", model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut v = Vault { hosts: vec![host("1", "web", "10.0.0.1")], ..Default::default() };
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.settings.sync = model::SyncSettings { folder_on: true, folder: dir.to_string_lossy().to_string(), folder_id: model::new_id(), folder_password: "a long password".into(), ..Default::default() };
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &v, App::new);
        let start = Instant::now();
        while s.app.pages.folder_sync.done_at.is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "{:?}", s.app.pages.folder_sync.problems);
            s.pass(vec![]);
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut other = Computer::new("other", vec![host("2", "theirs", "10.0.0.2")]);
        other.sync(&[], 100);
        write_own(&dir, "a long password", &other.copy, Keys::new()).unwrap();
        let held = std::thread::spawn(|| {
            let lock = model::lock_vault();
            std::thread::sleep(Duration::from_millis(4000));
            drop(lock);
        });
        let (start, mut slowest) = (Instant::now(), Duration::ZERO);
        while start.elapsed() < Duration::from_secs(8) && s.app.vault.hosts.len() < 2 {
            let one = Instant::now();
            s.pass(vec![]);
            slowest = slowest.max(one.elapsed());
            std::thread::sleep(Duration::from_millis(10));
        }
        held.join().unwrap();
        assert_eq!(s.app.vault.hosts.len(), 2);
        assert!(slowest < Duration::from_millis(700), "one frame took {slowest:?}");
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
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
