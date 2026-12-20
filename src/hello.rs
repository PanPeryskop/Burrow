#[cfg(windows)]
mod system {
    use windows::core::{factory, HSTRING};
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows_future::IAsyncOperation;

    pub fn available() -> bool {
        let found = std::thread::spawn(|| UserConsentVerifier::CheckAvailabilityAsync()?.join()).join();
        matches!(found, Ok(Ok(UserConsentVerifierAvailability::Available)))
    }

    pub fn ask(window: isize) -> anyhow::Result<bool> {
        let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        let text = HSTRING::from("Unlock Burrow");
        let op: IAsyncOperation<UserConsentVerificationResult> = unsafe { interop.RequestVerificationForWindowAsync(HWND(window as _), &text)? };
        Ok(op.join()? == UserConsentVerificationResult::Verified)
    }
}

#[cfg(not(windows))]
mod system {
    pub fn available() -> bool {
        false
    }

    pub fn ask(_: isize) -> anyhow::Result<bool> {
        anyhow::bail!("not used on this system")
    }
}

pub use system::ask;

pub fn available() -> bool {
    available_with(None)
}

pub fn available_for(ctx: &egui::Context) -> bool {
    available_with(Some(ctx.clone()))
}

fn available_with(ctx: Option<egui::Context>) -> bool {
    use std::sync::atomic::{AtomicU8, Ordering};
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Ordering::Acquire) {
        3 => true,
        2 => false,
        1 => false,
        _ => {
            if STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                std::thread::spawn(move || {
                    let ok = system::available();
                    STATE.store(if ok { 3 } else { 2 }, Ordering::Release);
                    if let Some(c) = ctx {
                        c.request_repaint();
                    }
                });
            }
            false
        }
    }
}

pub fn window_of(frame: &eframe::Frame) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}
