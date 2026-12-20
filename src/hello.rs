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
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(system::available)
}

pub fn window_of(frame: &eframe::Frame) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}
