pub use burrow_core::folder_sync::*;
use crate::app::App;
use crate::job::Job;
use crate::lan_sync::{self, items_of};
use crate::model::{self, Vault};
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    use crate::lan_sync::Summary;
    use crate::model::Host;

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
}
