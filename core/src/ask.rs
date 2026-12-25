use crate::wake::Wake;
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

static CTX: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn start(ctx: &impl Wake) {
    let ctx = ctx.clone();
    let _ = CTX.set(Box::new(move || ctx.request_repaint()));
}

pub fn ready() -> bool {
    CTX.get().is_some()
}

static TOUCH: AtomicU64 = AtomicU64::new(0);

pub struct Touch;

pub fn touching() -> Touch {
    TOUCH.fetch_add(1, Ordering::Relaxed);
    if let Some(ctx) = CTX.get() {
        ctx();
    }
    Touch
}

impl Drop for Touch {
    fn drop(&mut self) {
        TOUCH.fetch_sub(1, Ordering::Relaxed);
        if let Some(ctx) = CTX.get() {
            ctx();
        }
    }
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
    ctx();
    tokio::time::timeout(Duration::from_secs(110), rx).await.ok()?.ok()?
}

pub fn answer(id: u64, question: &Question, value: Option<String>) {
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

#[cfg(any(test, feature = "testing"))]
pub fn answer_with(reply: fn(&Question) -> Option<String>) {
    std::thread::spawn(move || loop {
        let waiting: Vec<(u64, Question)> = QUEUE.lock().iter().map(|p| (p.id, p.question.clone())).collect();
        for (id, q) in waiting {
            answer(id, &q, reply(&q));
        }
        std::thread::sleep(Duration::from_millis(20));
    });
}

pub fn touch_wanted() -> bool {
    TOUCH.load(Ordering::Relaxed) > 0
}

pub fn first() -> Option<(u64, Question)> {
    QUEUE.lock().first().map(|p| (p.id, p.question.clone()))
}

pub fn open() -> bool {
    !QUEUE.lock().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_answer_serves_every_connection_to_the_same_server() {
        let q = |s: &str| Question::NewServer { server: s.into(), key_type: "ssh-ed25519".into(), fingerprint: "SHA256:x".into() };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        start(&crate::wake::none());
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
