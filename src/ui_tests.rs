use crate::app::{App, Page};
use crate::model::{self, ConfirmLevel, Host, Vault};
use egui::{Event, Pos2, Rect, Shape, Vec2};
use parking_lot::{Mutex, MutexGuard};

pub const SIZES: [(f32, f32); 4] = [(820.0, 520.0), (1280.0, 640.0), (1366.0, 690.0), (1600.0, 900.0)];

pub static ONE_WINDOW: Mutex<()> = Mutex::new(());

pub struct Seen {
    pub text: String,
    pub rect: Rect,
    pub whole: bool,
    pub cut: bool,
}

pub struct Screen<A> {
    pub app: A,
    ctx: egui::Context,
    frame: eframe::Frame,
    size: Vec2,
    time: f64,
    pub seen: Vec<Seen>,
    pub nodes: Vec<egui::accesskit::Node>,
    pub commands: Vec<egui::ViewportCommand>,
    pub sent: Vec<egui::OutputCommand>,
    closing: bool,
    ids: Vec<egui::accesskit::NodeId>,
    _rt: tokio::runtime::Runtime,
    _one: MutexGuard<'static, ()>,
}

fn collect(shape: &Shape, clip: Rect, out: &mut Vec<Seen>) {
    match shape {
        Shape::Vec(all) => all.iter().for_each(|s| collect(s, clip, out)),
        Shape::Text(t) if !t.galley.text().trim().is_empty() && t.opacity_factor > 0.0 => {
            let rect = t.visual_bounding_rect();
            if rect.is_positive() && clip.intersect(rect).is_positive() {
                out.push(Seen { text: t.galley.text().to_string(), rect, whole: clip.expand(1.5).contains_rect(rect), cut: t.galley.elided });
            }
        }
        _ => {}
    }
}

impl<A: eframe::App> Screen<A> {
    pub fn new(size: (f32, f32), vault: &Vault, make: impl FnOnce(&egui::Context, tokio::runtime::Handle) -> A) -> Screen<A> {
        let one = ONE_WINDOW.lock();
        vault.save().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let app = make(&ctx, rt.handle().clone());
        let mut s = Screen { app, ctx, frame: eframe::Frame::_new_kittest(), size: size.into(), time: 0.0, seen: vec![], nodes: vec![], commands: vec![], sent: vec![], closing: false, ids: vec![], _rt: rt, _one: one };
        s.settle();
        s
    }

    pub fn pass(&mut self, events: Vec<Event>) {
        self.time += 0.25;
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), time: Some(self.time), events, focused: true, ..Default::default() };
        if std::mem::take(&mut self.closing) {
            input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        }
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| {
            app.logic(&ui.ctx().clone(), frame);
            app.ui(ui, frame);
        });
        out.textures_delta.clear();
        self.sent.append(&mut out.platform_output.commands);
        self.commands = out.viewport_output.values().flat_map(|v| v.commands.clone()).collect();
        (self.ids, self.nodes) = out.platform_output.accesskit_update.take().map(|u| u.nodes.into_iter().unzip()).unwrap_or_default();
        self.seen.clear();
        let screen = Rect::from_min_size(Pos2::ZERO, self.size);
        for s in &out.shapes {
            collect(&s.shape, s.clip_rect.intersect(screen), &mut self.seen);
        }
    }

    pub fn close_window(&mut self) {
        self.closing = true;
        self.pass(vec![]);
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.pass(vec![]);
        }
    }

    pub fn click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.pass(vec![Event::PointerMoved(at)]);
        self.pass(vec![button(true)]);
        self.pass(vec![button(false)]);
        self.pass(vec![Event::PointerGone]);
        self.settle();
    }

    pub fn right_click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        self.pass(vec![Event::PointerMoved(at)]);
        self.pass(vec![button(true)]);
        self.pass(vec![button(false)]);
        self.settle();
    }

    pub fn scroll(&mut self, at: Pos2, by: f32) {
        self.pass(vec![Event::PointerMoved(at)]);
        self.pass(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, by), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() }]);
        self.settle();
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.pass(vec![Event::PointerMoved(from)]);
        self.pass(vec![button(from, true)]);
        for i in 1..=8 {
            self.pass(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 8.0))]);
        }
        self.pass(vec![button(to, false)]);
        self.pass(vec![Event::PointerGone]);
        self.settle();
    }

    pub fn type_in(&mut self, text: &str) {
        self.pass(vec![Event::Text(text.into())]);
        self.pass(vec![]);
    }

    pub fn key(&mut self, key: egui::Key) {
        self.keys(egui::Modifiers::NONE, key);
    }

    pub fn keys(&mut self, modifiers: egui::Modifiers, key: egui::Key) {
        for pressed in [true, false] {
            self.pass(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
        self.settle();
    }

    pub fn ring(&self) -> Option<Rect> {
        self.ctx.plugin::<crate::a11y::Helper>().lock().ring
    }

    pub fn focused_name(&self) -> String {
        let id = self.ctx.memory(|m| m.focused()).map(|i| i.accesskit_id());
        self.ids.iter().zip(&self.nodes).find(|(i, _)| Some(**i) == id).and_then(|(_, n)| n.label()).unwrap_or_default().to_string()
    }

    pub fn find(&self, text: &str) -> Option<&Seen> {
        self.seen.iter().find(|s| s.text.contains(text) && s.whole)
    }

    pub fn need(&self, text: &str) -> Pos2 {
        match self.find(text) {
            Some(s) => s.rect.center(),
            None => panic!("\"{text}\" is not on the {} screen. Visible: {:?}", self.size, self.seen.iter().map(|s| s.text.as_str()).collect::<Vec<_>>()),
        }
    }
}

pub fn vault() -> Vault {
    let mut v = Vault::starter();
    for i in 0..12 {
        v.hosts.push(Host { id: format!("h{i}"), label: format!("server-{i}"), address: format!("192.0.2.{i}"), username: "root".into(), group: if i % 2 == 0 { "Shop".into() } else { String::new() }, production: i == 0, ..Default::default() });
    }
    v.settings.check_updates = false;
    v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
    v
}

fn menu_item(s: &Screen<App>, name: &str, wide: f32) -> Rect {
    let found: Vec<Rect> = s.seen.iter().filter(|x| x.text == name && x.whole && x.rect.right() < wide).map(|x| x.rect).collect();
    assert_eq!(found.len(), 1, "menu item \"{name}\" at {}", s.size);
    found[0]
}

#[test]
fn the_whole_menu_is_visible_and_every_page_opens() {
    for size in SIZES {
        let mut s = Screen::new(size, &vault(), App::new);
        let wide = if size.0 < 1400.0 { 80.0 } else { 172.0 };
        let rects: Vec<Rect> = crate::pages::MENU.iter().map(|g| menu_item(&s, g.1, wide)).collect();
        for (i, a) in rects.iter().enumerate() {
            assert!(rects[i + 1..].iter().all(|b| !a.intersects(*b)), "menu items overlap at {size:?}");
        }
        for ((_, name, pages), at) in crate::pages::MENU.iter().zip(rects) {
            s.click(at.center());
            assert!(s.app.page == pages[0].0, "\"{name}\" opened another page at {size:?}");
            for (page, title) in pages.iter() {
                let tab = s.seen.iter().find(|x| x.text == *title && x.whole && x.rect.left() > wide && x.rect.top() < 110.0).map(|x| x.rect.center());
                s.click(tab.unwrap_or_else(|| panic!("no \"{title}\" title at {size:?}")));
                assert!(s.app.page == *page, "\"{title}\" opened another page at {size:?}");
                for other in crate::pages::MENU.iter() {
                    menu_item(&s, other.1, wide);
                }
                let cut: Vec<&str> = s.seen.iter().filter(|x| x.rect.right() > size.0 + 2.0 || x.rect.left() < -2.0).map(|x| x.text.as_str()).collect();
                assert!(cut.is_empty(), "text runs off the screen on \"{title}\" at {size:?}: {cut:?}");
            }
        }
    }
}

#[test]
fn the_top_bar_keeps_its_buttons() {
    for size in SIZES {
        let mut s = Screen::new(size, &vault(), App::new);
        for i in [egui_phosphor::regular::PLUS, egui_phosphor::regular::BELL] {
            assert!(s.seen.iter().any(|x| x.text.contains(i) && x.whole && x.rect.bottom() < 46.0), "{i:?} is missing at {size:?}");
        }
        s.need("server-0");
        let plus = s.seen.iter().find(|x| x.text.contains(egui_phosphor::regular::PLUS) && x.whole && x.rect.bottom() < 46.0).unwrap().rect.center();
        s.click(plus);
        s.need("New server");
    }
}

#[test]
fn zoomed_ui_fits_all_pages_and_keeps_contrast() {
    let mut v = vault();
    v.settings.ui_scale = 1.4;
    let size = (820.0, 520.0);
    let mut s = Screen::new(size, &v, App::new);
    let wide = 80.0;
    let rects: Vec<Rect> = crate::pages::MENU.iter().map(|g| menu_item(&s, g.1, wide)).collect();
    for ((_, _, pages), at) in crate::pages::MENU.iter().zip(rects) {
        s.click(at.center());
        for (page, title) in pages.iter() {
            let tab = s.seen.iter().find(|x| x.text == *title && x.whole && x.rect.left() > wide && x.rect.top() < 110.0).map(|x| x.rect.center());
            s.click(tab.unwrap_or_else(|| panic!("no \"{title}\" title at zoomed {size:?}")));
            assert!(s.app.page == *page);
            let cut: Vec<&str> = s.seen.iter().filter(|x| x.rect.right() > size.0 + 2.0 || x.rect.left() < -2.0).map(|x| x.text.as_str()).collect();
            assert!(cut.is_empty(), "zoomed text runs off screen on \"{title}\": {cut:?}");
        }
    }
    let mint = egui::Color32::from_rgb(0x3D, 0xD6, 0x8C);
    let amber = egui::Color32::from_rgb(0xF5, 0xB9, 0x42);
    let blue = egui::Color32::from_rgb(0x1E, 0x90, 0xFF);
    assert_ne!(crate::ui::pal::on(mint), egui::Color32::WHITE);
    assert_ne!(crate::ui::pal::on(amber), egui::Color32::WHITE);
    assert_eq!(crate::ui::pal::on(blue), egui::Color32::WHITE);
}

#[test]
fn the_old_never_ask_default_is_questioned_once() {
    let mut v = vault();
    v.settings.agent.confirm = ConfirmLevel::Off;
    for size in SIZES {
        let mut s = Screen::new(size, &v, App::new);
        s.need("Should AI agents ask you first?");
        for level in [ConfirmLevel::Changes, ConfirmLevel::Off] {
            s.need(level.label());
        }
        s.key(egui::Key::Escape);
        let pick = s.need(ConfirmLevel::Risky.label());
        s.click(pick);
        assert_eq!(s.app.vault.settings.agent.confirm, ConfirmLevel::Risky);
        assert!(s.app.vault.settings.agent.confirm_chosen);
        assert!(s.find("Should AI agents ask you first?").is_none());
    }
    let mut s = Screen::new(SIZES[1], &v, App::new);
    let keep = s.need(ConfirmLevel::Off.label());
    s.click(keep);
    let kept = s.app.vault.clone();
    assert_eq!(kept.settings.agent.confirm, ConfirmLevel::Off);
    drop(s);
    let s = Screen::new(SIZES[1], &kept, App::new);
    assert!(s.find("Should AI agents ask you first?").is_none());
    drop(s);
    let s = Screen::new(SIZES[1], &vault(), App::new);
    assert!(s.find("Should AI agents ask you first?").is_none());
}

#[test]
fn deleting_a_server_asks_first() {
    let mut s = Screen::new(SIZES[1], &vault(), App::new);
    assert!(s.app.page == Page::Hosts);
    s.app.confirm = Some(crate::confirm::Ask::new("Delete server-1?", "It has no tunnels", "Delete", crate::confirm::Act::Quit));
    s.settle();
    s.need("Delete server-1?");
    s.key(egui::Key::Escape);
    assert!(s.find("Delete server-1?").is_none());
    assert!(model::vault_path().exists());
}

fn saved_ids() -> Vec<String> {
    Vault::load().hosts.iter().skip(12).map(|h| h.id.clone()).collect()
}

fn extra(id: &str) -> Host {
    Host { id: id.into(), label: id.into(), address: format!("{id}.example"), ..Default::default() }
}

fn wait_for(s: &mut Screen<App>, what: &str, mut done: impl FnMut(&mut App) -> bool) {
    let start = std::time::Instant::now();
    while !done(&mut s.app) {
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "{what} took too long");
        s.pass(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_change_made_while_saving_keeps_what_an_agent_added() {
    let mut s = Screen::new(SIZES[1], &vault(), App::new);
    Vault::change(|v| {
        v.hosts.push(extra("agent"));
        Ok(())
    })
    .unwrap();
    s.app.vault.hosts.push(extra("mine"));
    s.app.save();
    s.pass(vec![]);
    s.app.vault.hosts.push(extra("later"));
    s.app.save();
    wait_for(&mut s, "saving", |_| saved_ids().contains(&"later".to_string()));
    let mut ids = saved_ids();
    ids.sort();
    assert_eq!(ids, ["agent", "later", "mine"]);
    let mut shown: Vec<String> = s.app.vault.hosts.iter().skip(12).map(|h| h.id.clone()).collect();
    shown.sort();
    assert_eq!(shown, ids);
}

#[test]
fn a_save_that_failed_is_tried_again() {
    let mut s = Screen::new(SIZES[1], &vault(), App::new);
    let path = model::vault_path();
    let aside = path.with_extension("aside");
    std::fs::rename(&path, &aside).unwrap();
    std::fs::create_dir_all(path.join("in-the-way")).unwrap();
    s.app.vault.hosts.push(extra("mine"));
    s.app.save();
    wait_for(&mut s, "failing", |a| a.save_failed());
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::rename(&aside, &path).unwrap();
    wait_for(&mut s, "saving again", |_| saved_ids() == ["mine"]);
}

#[test]
fn an_update_waits_for_unfinished_work() {
    let mut s = Screen::new(SIZES[1], &vault(), App::new);
    s.app.pages.backups.running.lock().insert("nightly".into());
    *s.app.updater.state.lock() = crate::update::State::Ready { version: "9.9.9".into(), setup: "no-such-setup.exe".into(), sha256: String::new() };
    s.settle();
    let at = s.need("Restart to update");
    s.click(at);
    s.need("1 backup(s) are still running");
    assert!(matches!(s.app.updater.get(), crate::update::State::Ready { .. }));
    let at = s.need("Update now");
    s.click(at);
    assert!(matches!(s.app.updater.get(), crate::update::State::Error(_)));
}

#[test]
fn deploying_to_production_asks_first() {
    let mut v = vault();
    for (id, host) in [("shop", "h0"), ("blog", "h1")] {
        v.apps.push(model::AppDef { id: id.into(), name: id.into(), host_id: host.into(), local_path: "missing".into(), ..Default::default() });
    }
    let mut s = Screen::new(SIZES[3], &v, App::new);
    let (shop, blog) = (v.apps[0].clone(), v.apps[1].clone());
    let rt = s.app.shared.rt.clone();
    crate::apps_page::start_deploy(&mut s.app, &shop, &rt);
    s.settle();
    assert!(crate::apps_page::busy(&s.app).is_empty() && !s.app.pages.apps.jobs.contains_key("shop"));
    s.need("server-0");
    let yes = s.need("Deploy to production");
    s.click(yes);
    assert!(s.app.pages.apps.jobs.contains_key("shop"));
    crate::apps_page::start_deploy(&mut s.app, &blog, &rt);
    assert!(s.app.pages.apps.jobs.contains_key("blog"));
}

#[test]
fn a_long_list_draws_only_what_is_near() {
    let mut v = vault();
    for i in 0..1000 {
        v.hosts.push(Host { id: format!("m{i}"), label: format!("many-{i:04}"), address: format!("10.1.{}.{}", i / 250, i % 250), group: "Many".into(), ..Default::default() });
    }
    for (page, most) in [(crate::app::Page::Hosts, 200), (crate::app::Page::Security, 60)] {
        let mut s = Screen::new(SIZES[1], &v, App::new);
        s.app.page = page;
        s.settle();
        let drawn = s.nodes.iter().filter(|n| n.label().is_some_and(|l| l.contains("many-"))).count().max(s.seen.iter().filter(|x| x.text.contains("many-")).count());
        assert!(drawn <= most, "{drawn} of 1000 servers were drawn");
        let first = s.seen.iter().filter(|x| x.text.starts_with("many-") || x.text.starts_with("server-")).count();
        assert!(first > 0);
    }
}
