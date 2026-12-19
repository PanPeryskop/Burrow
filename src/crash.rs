use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static LAST: Mutex<Option<String>> = Mutex::new(None);

pub fn log_path() -> PathBuf {
    crate::model::data_dir().join("crash.log")
}

pub fn install() {
    let main = std::thread::current().id();
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let p = info.payload();
        let what = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown error".into());
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let me = std::thread::current();
        write(&format!("panic in thread {} at {at}: {what}\n{}", me.name().unwrap_or("unnamed"), std::backtrace::Backtrace::force_capture()));
        if me.id() == main {
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{what}\n\nat {at}"));
        }
        default(info);
    }));
}

fn write(text: &str) {
    let path = log_path();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024) {
        let _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} Burrow {} ({} {})\n{text}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    }
}

fn show(title: &str, body: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(format!("{body}\n\nDetails were saved to:\n{}", log_path().display()))
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

pub fn crashed() {
    let what = LAST.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_else(|| "unknown error".into());
    show("Burrow stopped", &format!("Burrow ran into an error and had to close:\n\n{what}"));
}

pub fn no_window(err: &str) {
    write(&format!("could not open the window: {err}"));
    show(
        "Burrow could not start",
        &format!("Burrow could not open its window:\n\n{err}\n\nThis usually means the graphics driver is missing or too old for OpenGL 2.0. Install the latest driver for your graphics card from the computer maker, then start Burrow again."),
    );
}
