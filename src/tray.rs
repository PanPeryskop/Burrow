use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Open,
    Quit,
}

static PRESSED: Mutex<Option<Act>> = Mutex::new(None);
static HIDDEN: AtomicBool = AtomicBool::new(false);
static PLACED: AtomicBool = AtomicBool::new(false);
static GONE: Mutex<Option<Instant>> = Mutex::new(None);
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
const PATIENCE: Duration = Duration::from_secs(10);

pub fn press(act: Act) {
    *PRESSED.lock() = Some(act);
    wake();
}

fn wake() {
    let ctx = CTX.lock().clone();
    if let Some(c) = ctx {
        c.request_repaint();
    }
}

pub fn hidden() -> bool {
    HIDDEN.load(Ordering::Relaxed)
}

pub fn placed() -> bool {
    PLACED.load(Ordering::Relaxed) && GONE.lock().is_none()
}

fn set_online(on: bool) {
    let mut gone = GONE.lock();
    *gone = if on { None } else { gone.or_else(|| Some(Instant::now())) };
    drop(gone);
    wake();
}

fn place(ctx: &egui::Context) {
    *CTX.lock() = Some(ctx.clone());
    let mut tried = TRIED.lock();
    if PLACED.load(Ordering::Relaxed) || tried.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
        return;
    }
    *tried = Some(Instant::now());
    set_online(true);
    if cfg!(test) {
        PLACED.store(true, Ordering::Relaxed);
    } else {
        native::place();
    }
}

pub fn attend(ctx: &egui::Context) -> bool {
    place(ctx);
    let settled = SINCE.lock().is_none_or(|t| t.elapsed() > Duration::from_secs(1));
    if hidden() && settled && !cfg!(test) && native::came_back() {
        HIDDEN.store(false, Ordering::Relaxed);
    }
    let act = PRESSED.lock().take();
    let left = GONE.lock().filter(|_| hidden()).map(|t| PATIENCE.saturating_sub(t.elapsed()));
    let lost = left == Some(Duration::ZERO);
    if let Some(wait) = left.filter(|_| !lost) {
        ctx.request_repaint_after(wait);
    }
    if act == Some(Act::Open) || lost {
        open_window(ctx);
    }
    act == Some(Act::Quit)
}

pub fn hide(ctx: &egui::Context) {
    *SINCE.lock() = Some(Instant::now());
    HIDDEN.store(true, Ordering::Relaxed);
    if cfg!(test) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    } else {
        native::hide(ctx);
    }
}

pub fn remove() {
    *TRIED.lock() = None;
    HIDDEN.store(false, Ordering::Relaxed);
    if PLACED.swap(false, Ordering::Relaxed) && !cfg!(test) {
        native::remove();
    }
}

pub fn open_window(ctx: &egui::Context) {
    HIDDEN.store(false, Ordering::Relaxed);
    if !cfg!(test) {
        native::before_opening(ctx);
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

fn picture(size: u32) -> image::RgbaImage {
    let logo = image::load_from_memory(include_bytes!("../assets/icon.png")).map(|i| i.into_rgba8()).unwrap_or_default();
    let square = image::imageops::crop_imm(&logo, 14, 14, 228, 228).to_image();
    image::imageops::resize(&square, size, size, image::imageops::FilterType::Lanczos3)
}

#[cfg(any(target_os = "macos", test))]
fn outline(size: u32) -> image::RgbaImage {
    let mut img = picture(size);
    for p in img.pixels_mut() {
        let [r, g, b, a] = p.0;
        let white = ((r.min(g).min(b) as f32 / 255.0 - 0.6) / 0.35).clamp(0.0, 1.0);
        p.0 = [0, 0, 0, (a as f32 * (1.0 - white)) as u8];
    }
    img
}

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{press, Act, PLACED};
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    thread_local! {
        static ICON: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    }

    fn build() -> Option<TrayIcon> {
        let menu = Menu::new();
        menu.append_items(&[&MenuItem::with_id("open", "Open Burrow", true, None), &MenuItem::with_id("quit", "Quit Burrow", true, None)]).ok()?;
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| press(if e.id.as_ref() == "quit" { Act::Quit } else { Act::Open }))));
        let icon = TrayIconBuilder::new().with_tooltip("Burrow").with_menu(Box::new(menu));
        platform::dress(icon)?.build().ok()
    }

    fn icon(img: image::RgbaImage) -> Option<Icon> {
        let (w, h) = img.dimensions();
        Icon::from_rgba(img.into_raw(), w, h).ok()
    }

    pub fn place() {
        platform::stay_awake();
        let made = build();
        PLACED.store(made.is_some(), Ordering::Relaxed);
        ICON.with(|i| *i.borrow_mut() = made);
    }

    pub fn remove() {
        ICON.with(|i| i.borrow_mut().take());
    }

    pub use platform::{before_opening, came_back, hide};

    #[cfg(windows)]
    mod platform {
        use super::{icon, press, Act, TrayIconBuilder};
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

        pub fn dress(b: TrayIconBuilder) -> Option<TrayIconBuilder> {
            TrayIconEvent::set_event_handler(Some(|e| {
                if matches!(e, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
                    press(Act::Open);
                }
            }));
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 128) as u32;
            Some(b.with_icon(icon(crate::tray::picture(size))?).with_menu_on_left_click(false))
        }

        pub fn stay_awake() {}

        pub fn came_back() -> bool {
            false
        }

        pub fn hide(ctx: &egui::Context) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        pub fn before_opening(_: &egui::Context) {}
    }

    #[cfg(target_os = "macos")]
    mod platform {
        use super::{icon, TrayIconBuilder};
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

        pub fn dress(b: TrayIconBuilder) -> Option<TrayIconBuilder> {
            Some(b.with_icon_templated(icon(crate::tray::outline(36))?).with_menu_on_left_click(true))
        }

        pub fn stay_awake() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                let why = NSString::from_str("Tunnels and terminals stay connected");
                std::mem::forget(NSProcessInfo::processInfo().beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &why));
            });
        }

        fn app() -> Option<objc2::rc::Retained<NSApplication>> {
            MainThreadMarker::new().map(NSApplication::sharedApplication)
        }

        pub fn came_back() -> bool {
            app().is_some_and(|a| !a.isHidden())
        }

        pub fn hide(_: &egui::Context) {
            if let Some(a) = app() {
                a.hide(None);
            }
        }

        pub fn before_opening(_: &egui::Context) {
            if let Some(a) = app() {
                a.unhide(None);
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod native {
    use super::{picture, press, set_online, Act, PLACED};
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::StandardItem;
    use parking_lot::Mutex;
    use std::sync::atomic::Ordering;

    static HANDLE: Mutex<Option<Handle<Burrow>>> = Mutex::new(None);

    struct Burrow {
        icons: Vec<ksni::Icon>,
    }

    impl ksni::Tray for Burrow {
        fn id(&self) -> String {
            "burrow".into()
        }

        fn title(&self) -> String {
            "Burrow".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons.clone()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "Burrow".into(), ..Default::default() }
        }

        fn activate(&mut self, _: i32, _: i32) {
            press(Act::Open);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, act: Act| StandardItem { label: label.into(), activate: Box::new(move |_: &mut Self| press(act)), ..Default::default() }.into();
            vec![item("Open Burrow", Act::Open), item("Quit Burrow", Act::Quit)]
        }

        fn watcher_online(&self) {
            set_online(true);
        }

        fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
            set_online(false);
            true
        }
    }

    fn argb(size: u32) -> ksni::Icon {
        let mut data = picture(size).into_raw();
        data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.rotate_right(1));
        ksni::Icon { width: size as i32, height: size as i32, data }
    }

    fn wayland() -> bool {
        ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty()))
    }

    pub fn place() {
        std::thread::spawn(|| {
            let mut slot = HANDLE.lock();
            if slot.is_none() {
                *slot = Burrow { icons: [16, 22, 24, 32, 48, 64].map(argb).to_vec() }.spawn().ok();
                PLACED.store(slot.is_some(), Ordering::Relaxed);
            }
        });
    }

    pub fn remove() {
        if let Some(h) = HANDLE.lock().take() {
            h.shutdown().wait();
        }
    }

    pub fn came_back() -> bool {
        false
    }

    pub fn hide(ctx: &egui::Context) {
        ctx.send_viewport_cmd(if wayland() { egui::ViewportCommand::Minimized(true) } else { egui::ViewportCommand::Visible(false) });
    }

    pub fn before_opening(ctx: &egui::Context) {
        if wayland() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_the_logo_at_every_size() {
        for size in [16, 20, 24, 32, 48] {
            let img = picture(size);
            assert_eq!(img.dimensions(), (size, size));
            let at = |x: f32, y: f32| img.get_pixel((x * size as f32) as u32, (y * size as f32) as u32).0;
            let [r, _, b, a] = at(0.5, 0.12);
            assert!(b > 200 && r < 150 && a > 250, "{size}: {:?}", at(0.5, 0.12));
            assert!(img.pixels().any(|p| p.0[0] > 200 && p.0[1] > 200 && p.0[3] > 250), "{size}: no sign in it");
        }
    }

    #[test]
    fn a_hidden_window_comes_back_when_the_desktop_loses_its_tray() {
        let _one = crate::ui_tests::ONE_WINDOW.lock();
        let ctx = egui::Context::default();
        let woken = std::sync::Arc::new(Mutex::new(vec![]));
        let seen = woken.clone();
        ctx.set_request_repaint_callback(move |r| seen.lock().push(r.delay));
        remove();
        *CTX.lock() = None;
        let pass = || {
            ctx.begin_pass(egui::RawInput::default());
            attend(&ctx);
            let mut out = ctx.end_pass();
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        attend(&ctx);
        hide(&ctx);
        for _ in 0..5 {
            pass();
        }
        woken.lock().clear();
        set_online(false);
        assert!(woken.lock().contains(&Duration::ZERO), "{:?}", woken.lock());
        let waits: Vec<Duration> = (0..5).map(|_| pass()).collect();
        assert!(hidden() && !placed());
        assert!(waits[4] > Duration::from_secs(8) && waits[4] <= PATIENCE, "{waits:?}");
        *GONE.lock() = Instant::now().checked_sub(PATIENCE + Duration::from_secs(1));
        attend(&ctx);
        assert!(!hidden());
        set_online(true);
        remove();
        *CTX.lock() = None;
    }

    #[test]
    fn the_menu_bar_picture_has_one_colour_and_a_cut_out_sign() {
        let img = outline(36);
        assert!(img.pixels().all(|p| p.0[..3] == [0, 0, 0]));
        assert!(img.get_pixel(18, 4).0[3] > 250);
        let sign = picture(36).enumerate_pixels().filter(|(_, _, p)| p.0[0] > 245 && p.0[1] > 245 && p.0[3] > 250).map(|(x, y, _)| img.get_pixel(x, y).0[3]).collect::<Vec<_>>();
        assert!(sign.len() > 20 && sign.iter().all(|a| *a < 20), "{sign:?}");
    }
}
