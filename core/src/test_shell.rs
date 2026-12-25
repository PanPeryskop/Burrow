use std::path::{Path, PathBuf};

pub struct Folder(pub PathBuf);

impl Default for Folder {
    fn default() -> Folder {
        Folder::new()
    }
}

impl Folder {
    pub fn new() -> Folder {
        let p = std::env::temp_dir().join(format!("burrow-sh-{}", crate::model::new_id()));
        std::fs::create_dir_all(p.join("home")).unwrap();
        Folder(p)
    }

    pub fn write(&self, name: &str, text: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

fn shell() -> PathBuf {
    let git = Path::new("C:/Program Files/Git/bin/sh.exe");
    if cfg!(windows) && git.exists() {
        git.into()
    } else {
        "sh".into()
    }
}

pub fn run(dir: &Folder, script: &str) -> Ran {
    let file = dir.0.join("home").join("script.sh");
    std::fs::write(&file, script).unwrap();
    let o = std::process::Command::new(shell()).arg("home/script.sh").current_dir(&dir.0).env("HOME", dir.0.join("home")).output().expect("these tests need sh, on Windows the one from Git");
    Ran { code: o.status.code().unwrap_or(-1), out: String::from_utf8_lossy(&o.stdout).into(), err: String::from_utf8_lossy(&o.stderr).into() }
}
