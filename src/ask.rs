use crate::ui::{self as kit, pal};
use egui::{Color32, RichText, Vec2};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Question {
    NewServer { server: String, key_type: String, fingerprint: String },
    Login { server: String, instructions: String, prompt: String, hidden: bool },
}

struct Pending {
    id: u64,
    question: Question,
    answer: oneshot::Sender<Option<String>>,
}

static QUEUE: Mutex<Vec<Pending>> = Mutex::new(vec![]);
static TRUSTED: Mutex<Option<HashSet<Question>>> = Mutex::new(None);
static CTX: OnceLock<egui::Context> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn start(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
}

pub fn ready() -> bool {
    CTX.get().is_some()
}

static TOUCH: AtomicU64 = AtomicU64::new(0);

pub struct Touch;

pub fn touching() -> Touch {
    TOUCH.fetch_add(1, Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
    Touch
}

impl Drop for Touch {
    fn drop(&mut self) {
        TOUCH.fetch_sub(1, Ordering::Relaxed);
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    }
}

fn touch_hint(ctx: &egui::Context) {
    if TOUCH.load(Ordering::Relaxed) == 0 {
        return;
    }
    egui::Area::new(egui::Id::unique("touch-key")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, [0.0, 60.0]).show(ctx, |ui| {
        kit::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{}  Touch your security key to log in", egui_phosphor::regular::FINGERPRINT)).strong().color(pal::TEXT()));
            });
        });
    });
}

struct Remove(u64);

impl Drop for Remove {
    fn drop(&mut self) {
        QUEUE.lock().retain(|p| p.id != self.0);
    }
}

pub async fn ask(question: Question) -> Option<String> {
    let ctx = CTX.get()?;
    if TRUSTED.lock().as_ref().is_some_and(|t| t.contains(&question)) {
        return Some(String::new());
    }
    let (tx, rx) = oneshot::channel();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    QUEUE.lock().push(Pending { id, question, answer: tx });
    let _remove = Remove(id);
    ctx.request_repaint();
    tokio::time::timeout(Duration::from_secs(110), rx).await.ok()?.ok()?
}

fn answer(id: u64, question: &Question, value: Option<String>) {
    let mut q = QUEUE.lock();
    let shared = matches!(question, Question::NewServer { .. });
    if shared && value.is_some() {
        TRUSTED.lock().get_or_insert_with(HashSet::new).insert(question.clone());
    }
    let mut i = 0;
    while i < q.len() {
        if q[i].id == id || (shared && q[i].question == *question) {
            let _ = q.remove(i).answer.send(value.clone());
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
pub fn answer_with(reply: fn(&Question) -> Option<String>) {
    std::thread::spawn(move || loop {
        let waiting: Vec<(u64, Question)> = QUEUE.lock().iter().map(|p| (p.id, p.question.clone())).collect();
        for (id, q) in waiting {
            answer(id, &q, reply(&q));
        }
        std::thread::sleep(Duration::from_millis(20));
    });
}

pub fn open() -> bool {
    !QUEUE.lock().is_empty()
}

#[derive(Default)]
pub struct Input {
    id: u64,
    text: String,
}

pub fn window(ctx: &egui::Context, input: &mut Input) {
    touch_hint(ctx);
    let Some((id, question)) = QUEUE.lock().first().map(|p| (p.id, p.question.clone())) else { return };
    let fresh = input.id != id;
    if fresh {
        *input = Input { id, text: String::new() };
    }
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut reply: Option<Option<String>> = esc.then_some(None);
    crate::changes_page::modal(ctx, "ask", |ui| match &question {
        Question::NewServer { server, key_type, fingerprint } => {
            ui.label(RichText::new(format!("First connection to {server}")).strong().size(16.0).color(pal::TEXT()));
            ui.add_space(6.0);
            ui.label(RichText::new("Burrow has not seen this server before. Nothing was sent to it yet. If you can, compare this fingerprint with the one shown by your hosting provider.").color(pal::MUTED()));
            ui.add_space(8.0);
            ui.label(RichText::new(key_type).size(12.0).color(pal::MUTED()));
            ui.add(egui::Label::new(RichText::new(fingerprint).monospace().size(12.5).color(pal::TEXT())).selectable(true).wrap());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Trust and connect")).clicked() {
                    reply = Some(Some(String::new()));
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 0.0))).clicked() {
                    reply = Some(None);
                }
            });
        }
        Question::Login { server, instructions, prompt, hidden } => {
            ui.label(RichText::new(format!("{server} asks")).strong().size(16.0).color(pal::TEXT()));
            if !instructions.trim().is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(instructions.trim()).color(pal::MUTED()));
            }
            ui.add_space(8.0);
            ui.label(RichText::new(prompt.trim()).color(pal::TEXT()));
            let r = ui.add(egui::TextEdit::singleline(&mut input.text).password(*hidden).desired_width(f32::INFINITY).margin(Vec2::new(8.0, 6.0)));
            if fresh {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary_button("Continue")).clicked() || enter {
                    reply = Some(Some(std::mem::take(&mut input.text)));
                }
                if ui.add(egui::Button::new(RichText::new("Cancel").color(Color32::PLACEHOLDER)).min_size(Vec2::new(90.0, 0.0))).clicked() {
                    reply = Some(None);
                }
            });
        }
    });
    if let Some(v) = reply {
        answer(id, &question, v);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_answer_serves_every_connection_to_the_same_server() {
        let _one = crate::ui_tests::ONE_WINDOW.lock();
        let q = |s: &str| Question::NewServer { server: s.into(), key_type: "ssh-ed25519".into(), fingerprint: "SHA256:x".into() };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        start(&egui::Context::default());
        let a = rt.spawn(ask(q("one")));
        let b = rt.spawn(ask(q("one")));
        let c = rt.spawn(ask(q("two")));
        while QUEUE.lock().len() < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        answer(0, &q("one"), Some(String::new()));
        assert!(rt.block_on(a).unwrap().is_some());
        assert!(rt.block_on(b).unwrap().is_some());
        answer(0, &q("two"), None);
        assert!(rt.block_on(c).unwrap().is_none());
        assert!(rt.block_on(ask(q("one"))).is_some());
        assert!(!open());
    }
}
