use std::sync::Arc;

pub trait Wake: Clone + Send + Sync + 'static {
    fn request_repaint(&self);
}

impl Wake for Arc<dyn Fn() + Send + Sync> {
    fn request_repaint(&self) {
        self()
    }
}

#[cfg(feature = "egui")]
impl Wake for egui::Context {
    fn request_repaint(&self) {
        egui::Context::request_repaint(self)
    }
}

pub fn none() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}
