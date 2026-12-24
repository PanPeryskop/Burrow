use crate::links::Link;
use crate::model;
use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde_json::json;
use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Wish {
    File(PathBuf),
    Link(Link, bool),
}

static LOCK: Mutex<Option<File>> = Mutex::new(None);
static WISHES: Mutex<Vec<Wish>> = Mutex::new(vec![]);
const LONGEST: u64 = 64 * 1024;

pub fn wishes() -> Vec<Wish> {
    std::mem::take(&mut *WISHES.lock())
}

fn door(dir: &Path) -> PathBuf {
    dir.join("open.json")
}

fn lock(dir: &Path) -> Option<File> {
    let file = File::options().create(true).truncate(false).write(true).open(dir.join("window.lock")).ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(_)) => Some(file),
    }
}

fn answer(stream: TcpStream, token: &str) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(stream.try_clone()?.take(LONGEST)).read_line(&mut line)?;
    let v: serde_json::Value = serde_json::from_str(&line)?;
    if v["token"].as_str() != Some(token) {
        bail!("wrong token");
    }
    if let Some(f) = v["file"].as_str() {
        WISHES.lock().push(Wish::File(f.into()));
    }
    if let Some(l) = v["link"].as_str() {
        WISHES.lock().push(Wish::Link(Link::parse(l)?, v["trusted"].as_bool() == Some(true)));
    }
    crate::tray::press(crate::tray::Act::Open);
    writeln!(&stream, "ok")?;
    Ok(())
}

fn listen(dir: &Path) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let info = json!({"port": listener.local_addr()?.port(), "token": token});
    crate::secure::write_private_atomic(&door(dir), info.to_string().as_bytes())?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer(stream, &token);
        }
    });
    Ok(())
}

fn call(dir: &Path, wish: Option<&Wish>) -> Result<()> {
    let info: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(door(dir))?)?;
    let port = info["port"].as_u64().unwrap_or(0) as u16;
    let stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(700))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut ask = json!({"token": info["token"]});
    match wish {
        Some(Wish::File(f)) => ask["file"] = json!(std::path::absolute(f)?),
        Some(Wish::Link(l, trusted)) => {
            ask["link"] = json!(l.text());
            ask["trusted"] = json!(trusted);
        }
        None => {}
    }
    writeln!(&stream, "{ask}")?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.trim() != "ok" {
        bail!("no answer");
    }
    Ok(())
}

#[cfg(windows)]
fn let_it_come_forward() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

#[cfg(not(windows))]
fn let_it_come_forward() {}

fn first_in(dir: &Path, wish: Option<&Wish>, patience: Duration) -> bool {
    let start = Instant::now();
    loop {
        if let Some(file) = lock(dir) {
            *LOCK.lock() = Some(file);
            let _ = listen(dir);
            return true;
        }
        let_it_come_forward();
        if call(dir, wish).is_ok() {
            return false;
        }
        if start.elapsed() > patience {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn first(wish: Option<&Wish>) -> bool {
    first_in(&model::data_dir(), wish, Duration::from_secs(6))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("burrow-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_second_start_hands_everything_to_the_first() {
        let _one = crate::ui_tests::ONE_WINDOW.lock();
        let d = folder("one");
        let soon = Duration::from_secs(3);
        assert!(first_in(&d, None, soon));
        assert!(!first_in(&d, None, soon));
        let link = Link::parse("burrow://ssh/web").unwrap();
        assert!(!first_in(&d, Some(&Wish::Link(link.clone(), true)), soon));
        assert!(!first_in(&d, Some(&Wish::File("servers.burrow".into())), soon));
        assert_eq!(wishes(), [Wish::Link(link, true), Wish::File(std::path::absolute("servers.burrow").unwrap())]);
        assert!(wishes().is_empty());
        *LOCK.lock() = None;
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn opening_burrow_keeps_the_saved_window_size() {
        let d = folder("size");
        let size = r#"{"width":1300.0,"height":700.0,"maximized":true}"#;
        std::fs::write(d.join("window.json"), size).unwrap();
        listen(&d).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("window.json")).unwrap(), size);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_wrong_token_opens_nothing_and_a_dead_window_does_not_block() {
        let d = folder("dead");
        let held = lock(&d).unwrap();
        listen(&d).unwrap();
        let mut info: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(door(&d)).unwrap()).unwrap();
        info["token"] = json!("guess");
        std::fs::write(door(&d), info.to_string()).unwrap();
        assert!(call(&d, Some(&Wish::File("x.burrow".into()))).is_err());
        let start = Instant::now();
        assert!(first_in(&d, None, Duration::from_millis(300)));
        assert!(start.elapsed() < Duration::from_secs(4));
        drop(held);
        assert!(lock(&d).is_some());
        let _ = std::fs::remove_dir_all(d);
    }
}
