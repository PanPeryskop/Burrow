pub use burrow_core::wol::*;
use crate::model::Host;

pub fn wake_ui(app: &mut crate::app::App, h: &Host) {
    match wake(h) {
        Ok(()) => app.toast(format!("Wake-up signal sent to {}. It may take a minute to start.", h.display_name()), true),
        Err(e) => app.toast(e.to_string(), false),
    }
}
