#![cfg_attr(not(windows), allow(dead_code))]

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
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

pub fn press(act: Act) {
    *PRESSED.lock() = Some(act);
    if let Some(c) = CTX.lock().as_ref() {
        c.request_repaint();
    }
}

pub fn pressed() -> Option<Act> {
    PRESSED.lock().take()
}

pub fn hidden() -> bool {
    HIDDEN.load(Ordering::Relaxed)
}

pub fn placed() -> bool {
    PLACED.load(Ordering::Relaxed)
}

pub fn place(ctx: &egui::Context) {
    let mut tried = TRIED.lock();
    if placed() || tried.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
        return;
    }
    *tried = Some(Instant::now());
    *CTX.lock() = Some(ctx.clone());
    PLACED.store(cfg!(test) || native::place(), Ordering::Relaxed);
}

pub fn hide() -> bool {
    HIDDEN.store(placed(), Ordering::Relaxed);
    placed()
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
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

#[cfg(not(windows))]
mod native {
    pub fn place() -> bool {
        false
    }

    pub fn remove() {}
}

#[cfg(windows)]
mod native {
    use super::{press, Act};
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CLICKED: u32 = WM_APP + 1;
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static BAR_IS_BACK: AtomicU32 = AtomicU32::new(0);

    fn wide(t: &str) -> Vec<u16> {
        t.encode_utf16().chain([0]).collect()
    }

    fn icon_data(window: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = window;
        d.uID = 1;
        d
    }

    fn add(window: HWND) -> bool {
        let mut d = icon_data(window);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = CLICKED;
        unsafe {
            d.hIcon = LoadIconW(GetModuleHandleW(std::ptr::null()), std::ptr::without_provenance(1));
            if d.hIcon.is_null() {
                d.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }
        }
        for (to, c) in d.szTip.iter_mut().zip(wide("Burrow")) {
            *to = c;
        }
        unsafe { Shell_NotifyIconW(NIM_ADD, &d) != 0 }
    }

    fn menu(window: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, 1, wide("Open Burrow").as_ptr());
            AppendMenuW(menu, MF_STRING, 2, wide("Quit Burrow").as_ptr());
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            SetForegroundWindow(window);
            match TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, window, std::ptr::null()) {
                1 => press(Act::Open),
                2 => press(Act::Quit),
                _ => {}
            }
            DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn handle(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match message {
            CLICKED => {
                match l as u32 & 0xFFFF {
                    WM_LBUTTONUP => press(Act::Open),
                    WM_RBUTTONUP => menu(window),
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                PostQuitMessage(0);
                0
            }
            m if m != 0 && m == BAR_IS_BACK.load(Ordering::Relaxed) => {
                add(window);
                0
            }
            _ => DefWindowProcW(window, message, w, l),
        }
    }

    pub fn place() -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let class = wide("BurrowTray");
            let mut c: WNDCLASSW = std::mem::zeroed();
            c.lpfnWndProc = Some(handle);
            c.hInstance = GetModuleHandleW(std::ptr::null());
            c.lpszClassName = class.as_ptr();
            RegisterClassW(&c);
            BAR_IS_BACK.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
            let window = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), c.hInstance, std::ptr::null());
            let placed = !window.is_null() && add(window);
            if placed {
                WINDOW.store(window as isize, Ordering::Release);
            }
            if tx.send(placed).is_err() || !placed {
                if !window.is_null() {
                    DestroyWindow(window);
                }
                return;
            }
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        });
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    }

    pub fn remove() {
        let window = WINDOW.swap(0, Ordering::AcqRel);
        if window != 0 {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window as HWND));
                PostMessageW(window as HWND, WM_CLOSE, 0, 0);
            }
        }
    }

    #[test]
    #[ignore = "shows a real icon beside the clock for a moment"]
    fn the_icon_comes_and_goes() {
        for _ in 0..2 {
            assert!(place());
            std::thread::sleep(Duration::from_millis(300));
            remove();
            assert_eq!(WINDOW.load(Ordering::Relaxed), 0);
        }
    }
}
