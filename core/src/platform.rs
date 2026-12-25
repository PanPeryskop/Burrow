use crate::vault_key::Store;
use std::path::PathBuf;
use std::sync::OnceLock;

pub trait Platform: Send + Sync {
    fn data_dir(&self) -> PathBuf;
    fn files_dir(&self) -> PathBuf;
    fn device_name(&self) -> String;
    fn open_link(&self, link: &str);
    fn key_store(&self) -> Box<dyn Store>;
}

static PLATFORM: OnceLock<Box<dyn Platform>> = OnceLock::new();

pub fn set(platform: impl Platform + 'static) -> bool {
    PLATFORM.set(Box::new(platform)).is_ok()
}

pub fn current() -> Option<&'static dyn Platform> {
    PLATFORM.get().map(|p| p.as_ref())
}
