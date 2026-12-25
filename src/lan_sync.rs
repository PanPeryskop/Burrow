pub use burrow_core::lan_sync::*;
use crate::model::{self, SyncMode};
use std::time::{Duration, Instant};

pub fn sync_with(app: &mut crate::app::App, peer: &Peer) {
    let mode = app.vault.settings.sync.mode;
    let (rt, ctx) = (app.shared.rt.clone(), app.shared.ctx.clone());
    let hub = app.sync.clone();
    match mode {
        SyncMode::TwoWay if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, peer.mode.accepts()),
        SyncMode::TwoWay | SyncMode::Send if peer.mode.accepts() => hub.push(&rt, &ctx, peer, data_of(&app.vault)),
        SyncMode::Receive if peer.mode.serves() => hub.fetch(&rt, &ctx, peer, false),
        _ => note(&hub, &peer.id, format!("Nothing to do: {} {}", peer.name, peer.mode.short()), false),
    }
}

pub fn sync_all(app: &mut crate::app::App) -> usize {
    let mode = app.vault.settings.sync.mode;
    let peers: Vec<Peer> = app.sync.peers().into_iter().filter(|p| can_sync(mode, p)).collect();
    for p in &peers {
        sync_with(app, p);
    }
    peers.len()
}

fn note(hub: &Hub, peer: &str, text: String, ok: bool) {
    hub.inner.lock().last.insert(peer.to_string(), (text, ok, crate::clock::unix()));
}

fn take_in(app: &mut crate::app::App, peer: &str, name: &str, remote: &SyncData) -> Summary {
    let bases = load_bases();
    let saved_at = data_of(&app.vault).saved_at;
    let t = combine(&app.vault, saved_at, remote, bases.get(peer));
    if t.held > 0 {
        app.toast(format!("{name} would have removed {} things here, so Burrow kept them. If you really deleted them there, delete them here too.", t.held), false);
    }
    if t.summary.total() > 0 || !t.renames.is_empty() {
        if t.summary.updated + t.summary.removed > 0 || !t.renames.is_empty() {
            if let Err(e) = model::keep_vault_copy("before-sync") {
                app.toast(format!("Did not take the data from {name}: a safety copy could not be saved ({e})"), false);
                return Summary::default();
            }
        }
        for (_, from, to) in t.renames.iter().filter(|r| r.0 == "hosts") {
            crate::inventory::rename(from, to);
            app.commands.rename_host(from, to);
        }
        app.vault = t.vault;
        app.save();
        remember_edit(digest(&items_of(&app.vault)), saved_at.max(remote.saved_at));
        if t.summary.total() > 0 {
            app.toast(format!("Synced with {name}: {}", t.summary.describe()), true);
        }
    }
    save_base(peer, t.base);
    t.summary
}

pub fn tick(app: &mut crate::app::App) {
    if app.vault.broken {
        return;
    }
    let s = app.vault.settings.sync.clone();
    app.sync.configure(&app.shared.rt, &app.shared.ctx, &s);
    let hub = app.sync.clone();
    let ready = hub.inner.lock().me.is_some();
    if !s.enabled || !ready {
        return;
    }
    let due = hub.inner.lock().snap_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
    if due {
        let saved = model::vault_mtime();
        let stale = {
            let mut g = hub.inner.lock();
            g.snap_at = Some(Instant::now());
            g.snapshot.is_none() || g.snap_of != saved
        };
        if stale {
            let d = data_of(&app.vault);
            let mut g = hub.inner.lock();
            g.snapshot = Some(d);
            g.snap_of = saved;
        }
    }
    let (swept, scanned_at) = {
        let g = hub.inner.lock();
        (g.swept, g.scanned_at)
    };
    if !swept {
        hub.inner.lock().swept = true;
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, true, false);
    } else if !s.addresses.is_empty() && scanned_at.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
        hub.scan(&app.shared.rt, &app.shared.ctx, &s.addresses, false, false);
    }
    let found = std::mem::take(&mut hub.inner.lock().discovered);
    if !found.is_empty() {
        let list = &mut app.vault.settings.sync.addresses;
        let before = list.len();
        for a in found {
            let text = if a.port() == PORT { a.ip().to_string() } else { a.to_string() };
            if !list.contains(&text) {
                list.push(text);
            }
        }
        if list.len() > before {
            app.save();
        }
    }
    let events = std::mem::take(&mut hub.inner.lock().events);
    for e in events {
        match e {
            Event::Incoming(id, name, data) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, format!("{name} sent its data: {}", sum.describe()), true);
            }
            Event::Fetched(id, name, Ok(data), then_push) => {
                let sum = take_in(app, &id, &name, &data);
                note(&hub, &id, sum.describe(), true);
                if then_push {
                    if let Some(p) = hub.peers().into_iter().find(|p| p.id == id) {
                        let mut out = data_of(&app.vault);
                        out.based_on = digest(&data.items);
                        hub.push(&app.shared.rt, &app.shared.ctx, &p, out);
                    }
                }
            }
            Event::Fetched(id, name, Err(e), _) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not sync with {name}: {e}"), false);
            }
            Event::Pushed(id, name, Ok(h)) => {
                save_base(&id, h);
                let prev = hub.inner.lock().last.get(&id).filter(|l| l.1 && l.2 > crate::clock::unix() - 30).map(|l| l.0.clone());
                note(&hub, &id, match prev {
                    Some(p) => format!("{p}; sent my data"),
                    None => "sent my data".into(),
                }, true);
                let _ = name;
            }
            Event::Pushed(id, name, Err(e)) => {
                note(&hub, &id, e.clone(), false);
                app.toast(format!("Could not send data to {name}: {e}"), false);
            }
        }
    }
    if s.auto && s.mode.accepts() && app.started_at().elapsed() < Duration::from_secs(90) {
        let todo: Vec<Peer> = hub.peers().into_iter().filter(|p| can_sync(s.mode, p) && !hub.inner.lock().auto_done.contains(&p.id)).collect();
        for p in todo {
            hub.inner.lock().auto_done.insert(p.id.clone());
            sync_with(app, &p);
        }
    }
    app.shared.ctx.request_repaint_after(Duration::from_secs(2));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    #[test]
    #[ignore]
    fn two_burrows_find_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let key = [9u8; 32];
        let hubs: Vec<Hub> = ["one", "two"].iter().map(|id| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock();
                g.me = Some(Me { key, id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs.iter().any(|h| h.peers().is_empty()) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let seen: Vec<Vec<String>> = hubs.iter().map(|h| h.peers().into_iter().map(|p| format!("{} {}", p.id, p.addr)).collect()).collect();
        let ports: Vec<u16> = hubs.iter().map(|h| h.inner.lock().port).collect();
        let errors: Vec<Option<String>> = hubs.iter().map(|h| h.inner.lock().error.clone()).collect();
        println!("ports {ports:?} errors {errors:?} seen {seen:?}");
        hubs[1].scan(rt.handle(), &ctx, &["127.0.0.1".to_string()], true, true);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && hubs[1].inner.lock().scanning {
            std::thread::sleep(Duration::from_millis(200));
        }
        println!("after scan {:?}", hubs[1].peers().into_iter().map(|p| format!("{} {} scanned={}", p.id, p.addr, p.scanned)).collect::<Vec<_>>());
        assert!(hubs.iter().all(|h| !h.peers().is_empty()), "{seen:?}");
    }

    #[test]
    #[ignore]
    fn other_passwords_are_told_apart_and_off_means_closed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let hubs: Vec<Hub> = [("one", 3u8), ("two", 4u8)].iter().map(|(id, k)| {
            let h = Hub::default();
            {
                let mut g = h.inner.lock();
                g.me = Some(Me { key: [*k; 32], id: id.to_string(), name: id.to_string(), mode: SyncMode::TwoWay });
                g.started = true;
            }
            rt.block_on(h.start(rt.handle(), &ctx));
            h
        }).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && hubs[0].inner.lock().refused.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
        }
        let refused: Vec<bool> = hubs[0].inner.lock().refused.values().map(|r| r.2).collect();
        assert_eq!(refused, [true]);
        assert!(hubs[0].peers().is_empty());
        let port = hubs[0].inner.lock().port;
        hubs[0].inner.lock().config = Some(("x".into(), SyncMode::TwoWay));
        hubs[0].configure(rt.handle(), &ctx, &model::SyncSettings::default());
        std::thread::sleep(Duration::from_millis(500));
        assert!(std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_err(), "port {port} still open");
    }
}
