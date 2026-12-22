use crate::a11y::Named;
use crate::model::{Host, Vault};
use crate::ssh::{self, AppEvent, Progress, SftpConn};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::{Color32, Key, Pos2, Rect, RichText, Sense, Vec2};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use parking_lot::Mutex;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

mod actions;
mod editor;
mod pane;
mod system;
mod transfers;

pub use transfers::{settle, transfer_list, transfers_height};

use editor::*;
pub use system::*;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: String,
    pub perms: String,
}

impl Entry {
    pub fn kind(&self) -> String {
        if self.is_dir {
            "folder".into()
        } else if self.is_link {
            "link".into()
        } else {
            match self.name.rsplit_once('.') {
                Some((a, ext)) if !a.is_empty() && ext.len() <= 6 => format!("{} file", ext.to_uppercase()),
                _ => "file".into(),
            }
        }
    }
}

pub fn human_size(n: u64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.2} {}", units[i])
    }
}

fn is_archive(name: &str) -> bool {
    let n = name.to_lowercase();
    [".zip", ".tar.gz", ".tgz", ".tar", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".gz", ".7z", ".rar"]
        .iter()
        .any(|e| n.ends_with(e))
}

fn looks_textual(name: &str) -> bool {
    let n = name.to_lowercase();
    let bin = [
        ".zip", ".gz", ".tgz", ".tar", ".bz2", ".xz", ".7z", ".rar", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico",
        ".pdf", ".exe", ".dll", ".so", ".bin", ".iso", ".mp3", ".mp4", ".mkv", ".avi", ".mov", ".woff", ".woff2",
        ".ttf", ".otf", ".db", ".sqlite", ".jar", ".class", ".o", ".a", ".deb", ".rpm", ".img", ".bak",
    ];
    !bin.iter().any(|e| n.ends_with(e))
}

pub struct RemoteState {
    pub host: Host,
    pub conn: Option<Arc<SftpConn>>,
    pub connecting: bool,
    pub error: Option<String>,
    pub log: Vec<String>,
    pub show_log: bool,
    pub started: Instant,
}

#[derive(PartialEq)]
pub enum Mode {
    Local,
    Picker,
    Remote,
}

type ViewKey = (u64, String, bool, u8, bool);

pub struct Pane {
    pub mode: Mode,
    round: u64,
    version: u64,
    view: Option<(ViewKey, Arc<Vec<Entry>>)>,
    cursor: Option<usize>,
    scroll: f32,
    reveal: bool,
    pub remote: Option<RemoteState>,
    pub path: String,
    pub entries: Vec<Entry>,
    pub selected: HashSet<String>,
    anchor: Option<usize>,
    pub filter: String,
    pub show_filter: bool,
    pub show_hidden: bool,
    back: Vec<String>,
    fwd: Vec<String>,
    sort_col: u8,
    sort_asc: bool,
    pub loading: bool,
    pub error: Option<String>,
    renaming: Option<(String, String)>,
    editing_path: Option<String>,
    picker_search: String,
    rect: Rect,
    row_rects: Vec<(String, bool, Rect)>,
}

impl Pane {
    fn new(mode: Mode) -> Pane {
        let path = if mode == Mode::Local {
            dirs::home_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        Pane {
            mode,
            round: next_round(),
            version: 0,
            view: None,
            cursor: None,
            scroll: 0.0,
            reveal: false,
            remote: None,
            path,
            entries: vec![],
            selected: HashSet::new(),
            anchor: None,
            filter: String::new(),
            show_filter: false,
            show_hidden: false,
            back: vec![],
            fwd: vec![],
            sort_col: 0,
            sort_asc: true,
            loading: false,
            error: None,
            renaming: None,
            editing_path: None,
            picker_search: String::new(),
            rect: Rect::NOTHING,
            row_rects: vec![],
        }
    }

    pub fn conn(&self) -> Option<Arc<SftpConn>> {
        self.remote.as_ref().and_then(|r| r.conn.clone())
    }

    pub fn title(&self) -> String {
        match self.mode {
            Mode::Local => "Local".into(),
            Mode::Picker => "Select a server".into(),
            Mode::Remote => self.remote.as_ref().map(|r| r.host.display_name()).unwrap_or_default(),
        }
    }

    fn ready(&self) -> bool {
        match self.mode {
            Mode::Local => !self.path.is_empty(),
            Mode::Remote => self.conn().is_some(),
            Mode::Picker => false,
        }
    }

    fn full(&self, name: &str) -> String {
        match self.mode {
            Mode::Remote => ssh::join_remote(&self.path, name),
            _ => {
                if self.path.is_empty() {
                    name.to_string()
                } else {
                    PathBuf::from(&self.path).join(name).to_string_lossy().to_string()
                }
            }
        }
    }

    fn parent(&self) -> Option<String> {
        match self.mode {
            Mode::Remote => {
                if self.path == "/" || self.path.is_empty() {
                    None
                } else {
                    Some(ssh::parent_remote(&self.path))
                }
            }
            _ => {
                if self.path.is_empty() {
                    return None;
                }
                match Path::new(&self.path).parent() {
                    Some(p) => Some(p.to_string_lossy().to_string()),
                    None => {
                        if cfg!(windows) {
                            Some(String::new())
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }

    fn visible(&mut self) -> Arc<Vec<Entry>> {
        let key = (self.version, self.filter.to_lowercase(), self.show_hidden, self.sort_col, self.sort_asc);
        if let Some((_, v)) = self.view.as_ref().filter(|(k, _)| *k == key) {
            return v.clone();
        }
        let v = Arc::new(self.arrange(&key.1));
        self.view = Some((key, v.clone()));
        v
    }

    fn arrange(&self, filter: &str) -> Vec<Entry> {
        let mut v: Vec<(String, &Entry)> = self
            .entries
            .iter()
            .filter(|e| self.show_hidden || !e.name.starts_with('.'))
            .map(|e| (e.name.to_lowercase(), e))
            .filter(|(low, _)| filter.is_empty() || low.contains(filter))
            .collect();
        let by_rights = self.mode == Mode::Remote;
        v.sort_by(|(an, a), (bn, b)| {
            let o = match self.sort_col {
                1 => a.modified.cmp(&b.modified),
                2 => a.size.cmp(&b.size),
                3 if by_rights => a.perms.cmp(&b.perms),
                3 => a.kind().cmp(&b.kind()),
                _ => an.cmp(bn),
            };
            let o = if self.sort_asc { o } else { o.reverse() };
            b.is_dir.cmp(&a.is_dir).then(o).then_with(|| an.cmp(bn))
        });
        v.into_iter().map(|(_, e)| e.clone()).collect()
    }

    fn set_entries(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.version += 1;
    }

    fn hidden_count(&self) -> usize {
        self.entries.iter().filter(|e| e.name.starts_with('.')).count()
    }

    fn pick(&mut self, rows: &[Entry], at: usize, extend: bool) {
        let Some(e) = rows.get(at) else { return };
        let from = self.anchor.filter(|_| extend).filter(|a| *a < rows.len());
        self.selected = match from {
            Some(a) => rows[a.min(at)..=a.max(at)].iter().map(|x| x.name.clone()).collect(),
            None => std::iter::once(e.name.clone()).collect(),
        };
        if from.is_none() {
            self.anchor = Some(at);
        }
        self.cursor = Some(at);
        self.reveal = true;
    }

    fn crumbs(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        match self.mode {
            Mode::Remote => {
                out.push(("/".to_string(), "/".to_string()));
                let mut acc = String::new();
                for part in self.path.split('/').filter(|s| !s.is_empty()) {
                    acc.push('/');
                    acc.push_str(part);
                    out.push((part.to_string(), acc.clone()));
                }
            }
            _ => {
                if cfg!(windows) {
                    out.push(("This PC".to_string(), String::new()));
                }
                let p = PathBuf::from(&self.path);
                let mut acc = PathBuf::new();
                for comp in p.components() {
                    acc.push(comp.as_os_str());
                    let s = comp.as_os_str().to_string_lossy().to_string();
                    if s == "\\" || s == "/" {
                        if !cfg!(windows) {
                            out.push(("/".into(), "/".into()));
                        }
                        continue;
                    }
                    let mut path = acc.to_string_lossy().to_string();
                    if path.ends_with(':') {
                        path.push('\\');
                    }
                    out.push((s.trim_end_matches('\\').to_string(), path));
                }
            }
        }
        out
    }
}

enum Msg {
    Connected(usize, u64, Result<(Arc<SftpConn>, String)>),
    Listed(usize, u64, String, Result<Vec<Entry>>),
    Done { msg: String, ok: bool, refresh: [bool; 2] },
    OpDone(u64),
    EditorLoaded(u64, Option<u32>, Result<String>),
    EditorSaved(u64, String, std::result::Result<Option<u32>, SaveProblem>),
    OpenLocal(String),
    Followed(usize, u64, Entry),
    ExternalReady(usize, String, PathBuf, Arc<SftpConn>, Option<u32>),
    DragReady(Result<Vec<PathBuf>>),
    PickedUpload(usize, Vec<PathBuf>),
    PickedDownload(usize, Vec<String>, PathBuf),
}

enum SaveProblem {
    Changed,
    Failed(String),
}

const ROW_H: f32 = 28.0;
const TRANSFER_HEAD: f32 = 34.0;
const TRANSFER_ROW: f32 = 30.0;

pub struct Transfer {
    pub label: String,
    pub prog: Arc<Progress>,
    pub state: Arc<Mutex<Option<Result<(), String>>>>,
    pub started: Instant,
    pub finished_at: Option<Instant>,
    retry: Option<Retry>,
}

impl Transfer {
    pub fn new(label: String) -> Transfer {
        Transfer { label, prog: Default::default(), state: Default::default(), started: Instant::now(), finished_at: None, retry: None }
    }
}

#[derive(Clone)]
enum Retry {
    Upload { paths: Vec<PathBuf>, conn: Arc<SftpConn>, host: String, to: usize, dest: String },
    Download { conn: Arc<SftpConn>, srcs: Vec<String>, dir: PathBuf, refresh: Option<usize> },
}

enum Dialog {
    NewFolder(usize, String),
    NewFile(usize, String),
    Delete(usize, Vec<String>),
    Compress(usize, Vec<String>, String, bool),
    Chmod(usize, Vec<String>, String, bool),
    GoTo(usize, String),
    Replace(Vec<String>, Box<Act>),
    Unsaved,
}

struct Editor {
    id: u64,
    pane: usize,
    remote: Option<Arc<SftpConn>>,
    path: String,
    text: String,
    original: String,
    changed: bool,
    lines: usize,
    loading: bool,
    saving: bool,
    close_after: bool,
    changed_elsewhere: bool,
    stamp: Option<u32>,
    error: Option<String>,
    root: bool,
    unread: bool,
    find: Option<FindText>,
}

fn delete_words(local: bool) -> (&'static str, bool) {
    if local {
        ("Move to trash", false)
    } else {
        ("Delete forever", true)
    }
}

fn find_all(text: &str, q: &str) -> Vec<usize> {
    let fold = |t: &str| t.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect::<Vec<char>>();
    let (text, q) = (fold(text), fold(q));
    if q.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    let mut i = 0;
    while i + q.len() <= text.len() {
        if text[i..i + q.len()] == q[..] {
            out.push(i);
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Default)]
struct FindText {
    query: String,
    searched: String,
    hits: Vec<usize>,
    at: usize,
    jump: bool,
    focus: bool,
}

impl Editor {
    fn new(id: u64, pane: usize, remote: Option<Arc<SftpConn>>, path: String) -> Editor {
        Editor { id, pane, remote, path, text: String::new(), original: String::new(), changed: false, lines: 0, loading: true, saving: false, close_after: false, changed_elsewhere: false, stamp: None, error: None, root: false, unread: true, find: None }
    }

    fn dirty(&self) -> bool {
        self.changed
    }

    fn look(&mut self) {
        self.changed = self.text != self.original;
        self.lines = self.text.lines().count();
        if let Some(f) = self.find.as_mut() {
            f.searched.clear();
        }
    }
}

struct Drag {
    from: usize,
    names: Vec<String>,
    last: Option<Pos2>,
}

pub struct FilesCx<'a> {
    pub vault: &'a Vault,
    pub events: &'a mpsc::Sender<AppEvent>,
    pub toasts: &'a mut Vec<(String, bool)>,
    pub open_terminal: &'a mut Option<(Host, String)>,
    pub edit_host: &'a mut Option<String>,
}

enum Act {
    Navigate(usize, String),
    Refresh(usize),
    Back(usize),
    Fwd(usize),
    Open(usize, String),
    Transfer { from: usize, names: Vec<String>, to: usize, dest: String, sure: bool },
    Put { paths: Vec<PathBuf>, to: usize, dest: String, sure: bool },
    Reconnect(usize),
    Move { pane: usize, names: Vec<String>, dest: String },
    Rename(usize, String, String),
    Extract(usize, String),
    Edit(usize, String),
    Preview(usize, String),
    Compare,
    Duplicate(usize, String),
    TerminalHere(usize),
    PickHost(usize, Host),
    SetLocal(usize),
    SetPicker(usize),
    Upload(usize, bool),
    DownloadTo(usize, Vec<String>),
    CopyPath(usize, Vec<String>),
    DragOut(usize, Vec<String>),
    Dialog(Dialog),
    OpenExternal(usize, String),
}

pub struct FilesTab {
    pub id: u64,
    pub panes: [Pane; 2],
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    pub transfers: Vec<Transfer>,
    drag: Option<Drag>,
    dialog: Option<Dialog>,
    editor: Option<Editor>,
    preview: Option<crate::preview::View>,
    compare: Option<crate::compare::View>,
    pub drag_out_request: Option<Vec<PathBuf>>,
    last_hover_pane: usize,
    active_pane: usize,
    ops: Vec<(u64, String)>,
    ctx: egui::Context,
    rt: tokio::runtime::Handle,
    acts: Vec<Act>,
    initialised: bool,
    watches: Vec<crate::remote_edit::Watch>,
    editor_label: String,
    pub start_path: Option<String>,
    pub uploads: Vec<PathBuf>,
}

impl Drop for FilesTab {
    fn drop(&mut self) {
        for t in &self.transfers {
            t.prog.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(p) = &self.preview {
            p.cancel();
        }
        if let Some(c) = &self.compare {
            c.cancel();
        }
    }
}

impl FilesTab {
    pub fn new(ctx: &egui::Context, rt: &tokio::runtime::Handle, id: u64) -> FilesTab {
        let (tx, rx) = mpsc::channel();
        FilesTab {
            id,
            panes: [Pane::new(Mode::Local), Pane::new(Mode::Picker)],
            tx,
            rx,
            transfers: vec![],
            drag: None,
            dialog: None,
            editor: None,
            preview: None,
            compare: None,
            drag_out_request: None,
            last_hover_pane: 1,
            active_pane: 0,
            ops: vec![],
            ctx: ctx.clone(),
            rt: rt.clone(),
            acts: vec![],
            initialised: false,
            watches: vec![],
            editor_label: "VS Code".into(),
            start_path: None,
            uploads: vec![],
        }
    }

    pub fn title(&self) -> String {
        for p in self.panes.iter().rev() {
            if p.mode == Mode::Remote {
                return p.title();
            }
        }
        "SFTP".into()
    }

    pub fn host_color(&self) -> Option<[u8; 3]> {
        self.panes.iter().rev().find_map(|p| p.remote.as_ref().map(|r| r.host.color))
    }

    pub fn connect(&mut self, i: usize, host: Host, vault: &Vault, events: &mpsc::Sender<AppEvent>) {
        self.active_pane = i;
        let p = &mut self.panes[i];
        p.mode = Mode::Remote;
        p.round = next_round();
        let round = p.round;
        p.loading = false;
        p.set_entries(vec![]);
        p.selected.clear();
        p.path.clear();
        p.back.clear();
        p.fwd.clear();
        p.error = None;
        p.remote = Some(RemoteState {
            host: host.clone(),
            conn: None,
            connecting: true,
            error: None,
            log: vec![format!("{} Connecting to {}", crate::model::now(), host.target())],
            show_log: false,
            started: Instant::now(),
        });
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let vault = vault.clone();
        let events = events.clone();
        self.rt.spawn(async move {
            let r = async {
                let (conn, known) = ssh::open_sftp(&host, &vault).await?;
                let _ = events.send(AppEvent::Connected { host: host.clone(), known, kind: "SFTP", by_agent: false });
                let home = conn.sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into());
                Ok((Arc::new(conn), home))
            }
            .await;
            let _ = tx.send(Msg::Connected(i, round, r));
            ctx.request_repaint();
        });
    }

    pub fn load(&mut self, i: usize, path: String) {
        let p = &mut self.panes[i];
        if p.mode == Mode::Picker || (p.mode == Mode::Remote && p.conn().is_none()) {
            return;
        }
        p.round = next_round();
        p.loading = true;
        let (round, conn) = (p.round, p.conn().filter(|_| p.mode == Mode::Remote));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let r = match conn {
                Some(conn) => ssh::list_dir(&conn.sftp, &path).await.map(|v| {
                    v.into_iter().map(|e| Entry { name: e.name, is_dir: e.is_dir, is_link: e.is_link, size: e.size, modified: e.modified, perms: e.permissions }).collect()
                }),
                None => {
                    let dir = path.clone();
                    tokio::task::spawn_blocking(move || list_local(&dir)).await.unwrap_or_else(|e| Err(anyhow!("{e}")))
                }
            };
            let _ = tx.send(Msg::Listed(i, round, path, r));
            ctx.request_repaint();
        });
    }

    fn navigate(&mut self, i: usize, path: String) {
        let old = self.panes[i].path.clone();
        if old != path {
            self.panes[i].back.push(old);
            self.panes[i].fwd.clear();
        }
        self.panes[i].filter.clear();
        self.load(i, path);
    }

    fn begin_op(&mut self, label: String) -> u64 {
        let id = next_round();
        self.ops.push((id, label));
        id
    }

    fn spawn_op<F, Fut>(&mut self, label: impl Into<String>, refresh: [bool; 2], f: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<String>> + Send + 'static,
    {
        let id = self.begin_op(label.into());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let (msg, ok) = match f().await {
                Ok(m) => (m, true),
                Err(e) => (e.to_string(), false),
            };
            let _ = tx.send(Msg::OpDone(id));
            let _ = tx.send(Msg::Done { msg, ok, refresh });
            ctx.request_repaint();
        });
    }

    fn spawn_local<F>(&mut self, label: impl Into<String>, refresh: [bool; 2], f: F)
    where
        F: FnOnce() -> Result<String> + Send + 'static,
    {
        self.spawn_op(label, refresh, move || async move { tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| Err(anyhow!("{e}"))) });
    }

    pub fn unfinished(&self) -> Option<String> {
        if let Some(ed) = self.editor.as_ref().filter(|e| e.dirty()) {
            return Some(format!("{} has changes that are not saved.", crate::remote_edit::file_name(&ed.path.replace('\\', "/"))));
        }
        if let Some(w) = self.watches.iter().find(|w| w.problem().is_some()) {
            return Some(format!("Your last save of {} did not reach the server.", w.name()));
        }
        let n = self.transfers.iter().filter(|t| t.state.lock().is_none()).count();
        match n {
            0 => None,
            1 => Some("1 transfer is still running.".into()),
            _ => Some(format!("{n} transfers are still running.")),
        }
    }

    fn rf(i: usize) -> [bool; 2] {
        let mut r = [false; 2];
        r[i] = true;
        r
    }

    pub fn poll(&mut self, cx: &mut FilesCx) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Connected(i, round, _) if self.panes[i].round != round => {}
                Msg::Connected(i, _, r) => {
                    let start = self.start_path.take();
                    let p = &mut self.panes[i];
                    let mut load = None;
                    if let Some(rs) = p.remote.as_mut() {
                        rs.connecting = false;
                        match r {
                            Ok((conn, home)) => {
                                rs.log.push(format!("{} Connected, home is {home}", crate::model::now()));
                                rs.conn = Some(conn);
                                let dir = match start.as_deref() {
                                    Some("~") => home.clone(),
                                    Some(s) if s.starts_with("~/") => ssh::join_remote(&home, &s[2..]),
                                    Some(s) if s.starts_with('/') => s.to_string(),
                                    _ => home.clone(),
                                };
                                p.path = dir.clone();
                                load = Some(dir);
                            }
                            Err(e) => {
                                rs.log.push(format!("{} {e}", crate::model::now()));
                                rs.error = Some(e.to_string());
                                rs.show_log = true;
                            }
                        }
                    }
                    if let Some(h) = load {
                        self.load(i, h.clone());
                        let up = std::mem::take(&mut self.uploads);
                        if !up.is_empty() {
                            self.put(up, i, h, false);
                        }
                    }
                }
                Msg::Listed(i, round, ..) if self.panes[i].round != round => {}
                Msg::Listed(i, _, path, r) => {
                    let p = &mut self.panes[i];
                    p.loading = false;
                    match r {
                        Ok(v) => {
                            if p.path != path {
                                p.selected.clear();
                                p.cursor = None;
                                p.anchor = None;
                                p.scroll = 0.0;
                            }
                            p.set_entries(v);
                            p.path = path;
                            p.error = None;
                            let names: HashSet<String> = p.entries.iter().map(|e| e.name.clone()).collect();
                            p.selected.retain(|n| names.contains(n));
                        }
                        Err(e) => p.error = Some(e.to_string()),
                    }
                }
                Msg::Done { msg, ok, refresh } => {
                    if !msg.is_empty() {
                        cx.toasts.push((msg, ok));
                    }
                    for (i, r) in refresh.iter().enumerate() {
                        if *r {
                            let path = self.panes[i].path.clone();
                            self.load(i, path);
                        }
                    }
                }
                Msg::OpDone(id) => self.ops.retain(|o| o.0 != id),
                Msg::EditorLoaded(id, stamp, r) => {
                    if let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) {
                        ed.loading = false;
                        ed.stamp = stamp;
                        match r {
                            Ok(t) => {
                                ed.text = t.clone();
                                ed.original = t;
                                ed.look();
                                ed.unread = false;
                            }
                            Err(e) => ed.error = Some(e.to_string()),
                        }
                    }
                }
                Msg::EditorSaved(id, text, r) => {
                    let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) else { continue };
                    ed.saving = false;
                    match r {
                        Ok(stamp) => {
                            ed.original = text;
                            ed.look();
                            ed.stamp = stamp;
                            ed.error = None;
                            ed.changed_elsewhere = false;
                            cx.toasts.push((format!("Saved {}", ed.path), true));
                            let (pane, done) = (ed.pane, ed.close_after && !ed.dirty());
                            if done {
                                self.editor = None;
                            }
                            self.acts.push(Act::Refresh(pane));
                        }
                        Err(SaveProblem::Changed) => {
                            ed.close_after = false;
                            ed.changed_elsewhere = true;
                        }
                        Err(SaveProblem::Failed(e)) => {
                            ed.close_after = false;
                            ed.error = Some(format!("Not saved: {e}"));
                        }
                    }
                }
                Msg::DragReady(r) => match r {
                    Ok(paths) if self.ctx.input(|i| i.pointer.primary_down()) => self.drag_out_request = Some(paths),
                    Ok(paths) => {
                        let tx = self.tx.clone();
                        let ctx = self.ctx.clone();
                        self.rt.spawn_blocking(move || {
                            let (msg, ok) = match keep_in_downloads(&paths) {
                                Ok(dir) => (format!("Saved to {}", dir.display()), true),
                                Err(e) => (e.to_string(), false),
                            };
                            let _ = tx.send(Msg::Done { msg, ok, refresh: [false, false] });
                            ctx.request_repaint();
                        });
                    }
                    Err(e) => cx.toasts.push((format!("Could not prepare files: {e}"), false)),
                },
                Msg::PickedUpload(i, picked) => {
                    if !picked.is_empty() {
                        let dest = self.panes[i].path.clone();
                        self.put(picked, i, dest, false);
                    }
                }
                Msg::PickedDownload(i, names, dir) => {
                    if let Some(c) = self.panes[i].conn() {
                        let srcs: Vec<String> = names.iter().map(|n| self.panes[i].full(n)).collect();
                        self.download_job(c, srcs, dir, None);
                    }
                }
                Msg::OpenLocal(p) => open_with_system(&p),
                Msg::Followed(i, round, e) if self.panes[i].round == round => self.open_entry(i, e, cx),
                Msg::Followed(..) => {}
                Msg::ExternalReady(pane, remote, local, conn, stamp) => {
                    let name = crate::remote_edit::file_name(&remote);
                    let opened = match crate::remote_edit::launch(&cx.vault.settings.external_editor, &local) {
                        Ok(()) => {
                            cx.toasts.push((format!("Opened {name} in {}. Every save goes back to the server.", self.editor_label), true));
                            true
                        }
                        Err(e) if runs_code(&name) => {
                            crate::remote_edit::remove_copy(&local);
                            cx.toasts.push((format!("{e}. {name} is a program, so Burrow won't open it with the default app."), false));
                            false
                        }
                        Err(e) => {
                            open_with_system(&local.to_string_lossy());
                            cx.toasts.push((format!("{e}. Opened {name} with the default app instead; saves still go back to the server."), false));
                            true
                        }
                    };
                    if opened {
                        self.watches.retain(|w| w.remote != remote || w.pane != pane);
                        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                        let tell = move |msg: String, ok: bool| {
                            let _ = tx.send(Msg::Done { msg, ok, refresh: if ok { Self::rf(pane) } else { [false; 2] } });
                            ctx.request_repaint();
                        };
                        self.watches.push(crate::remote_edit::Watch::start(&self.rt, pane, remote, conn, local, stamp, tell));
                    }
                }
            }
        }
        settle(&mut self.transfers);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut FilesCx) {
        if !self.initialised {
            self.initialised = true;
            let p = self.panes[0].path.clone();
            self.load(0, p);
        }
        let full = ui.available_rect_before_wrap();
        self.editor_label = crate::remote_edit::editor_name(&cx.vault.settings.external_editor);
        let watch_h = if self.watches.is_empty() { 0.0 } else { 34.0 };
        let transfers_h = self.transfers_height(full.height());
        let body = Rect::from_min_max(full.min, Pos2::new(full.max.x, full.max.y - transfers_h - watch_h));
        let mid = body.center().x;
        let rects = [
            Rect::from_min_max(body.min, Pos2::new(mid - 1.0, body.max.y)),
            Rect::from_min_max(Pos2::new(mid + 1.0, body.min.y), body.max),
        ];
        ui.painter().rect_filled(Rect::from_min_max(Pos2::new(mid - 1.0, body.min.y), Pos2::new(mid + 1.0, body.max.y)), 0.0, pal::LINE());
        for i in 0..2 {
            self.panes[i].rect = rects[i];
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rects[i]).id_salt(("pane", self.id, i)));
            child.set_clip_rect(rects[i]);
            self.pane_ui(&mut child, i, cx);
        }
        if watch_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - transfers_h - watch_h), Pos2::new(full.max.x, full.max.y - transfers_h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("watches", self.id)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            child.painter().rect_filled(r, 0.0, pal::ACCENT().gamma_multiply(0.12));
            child.painter().hline(r.x_range(), r.top(), (1.0, pal::LINE()));
            child.add_space(12.0);
            let stuck = self.watches.iter().position(|w| w.problem().is_some());
            match stuck.map(|k| (k, self.watches[k].name(), self.watches[k].problem().unwrap_or_default())) {
                Some((k, name, problem)) => {
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        if self.watches[k].needs_root() && ui.button("Upload as root").on_hover_text("Uses sudo. The owner and permissions of the file stay the same.").clicked() {
                            self.watches[k].push_as_root();
                        }
                        if ui.button("Stop").on_hover_text(format!("Stop watching {name}. Your copy stays in {}", self.watches[k].local().display())).clicked() {
                            self.watches.remove(k);
                        } else if ui.button("Upload anyway").on_hover_text("Replace the file on the server with your version").clicked() {
                            self.watches[k].push_anyway();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(format!("{}  {name}: {problem}", egui_phosphor::regular::WARNING)).color(pal::DANGER())).truncate()).on_hover_text(&problem);
                        });
                    });
                }
                None => {
                    let names: Vec<String> = self.watches.iter().map(|w| w.name()).collect();
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        if ui.button("Stop").on_hover_text("Stop uploading changes from these files").clicked() {
                            self.watches.clear();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let text = format!("{}  Editing in {}: {}. Every save goes to the server.", egui_phosphor::regular::CODE, self.editor_label, names.join(", "));
                            ui.add(egui::Label::new(RichText::new(text).color(pal::TEXT())).truncate());
                        });
                    });
                }
            }
        }
        if transfers_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - transfers_h), full.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("transfers", self.id)));
            self.transfers_ui(&mut child);
        }

        self.handle_drag(ui);
        self.handle_os_drop(ui);
        self.dialogs(ui.ctx(), cx);
        self.editor_ui(ui.ctx());
        if self.preview.as_mut().is_some_and(|p| !p.ui(ui.ctx(), &self.rt, self.id)) {
            self.preview = None;
        }
        self.compare_ui(ui.ctx());

        let acts = std::mem::take(&mut self.acts);
        for a in acts {
            self.apply(a, cx);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry { name: name.into(), is_dir, is_link: false, size, modified: String::new(), perms: String::new() }
    }

    #[test]
    fn lists_are_sorted_once_and_hide_dotfiles() {
        let mut p = Pane::new(Mode::Local);
        p.set_entries(vec![entry("b.txt", false, 1), entry(".env", false, 2), entry("A.txt", false, 3), entry("src", true, 0)]);
        let names = |v: &[Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let first = p.visible();
        assert_eq!(names(&first), ["src", "A.txt", "b.txt"]);
        assert!(Arc::ptr_eq(&first, &p.visible()));
        assert_eq!(p.hidden_count(), 1);
        p.show_hidden = true;
        assert_eq!(names(&p.visible()), ["src", ".env", "A.txt", "b.txt"]);
        p.filter = "TXT".into();
        assert_eq!(names(&p.visible()), ["A.txt", "b.txt"]);
        let rows = p.visible();
        p.pick(&rows, 0, false);
        p.pick(&rows, 1, true);
        assert_eq!(p.selected.len(), 2);
        p.pick(&rows, 1, false);
        assert_eq!(p.selected.len(), 1);
    }

    #[test]
    fn local_changes_never_replace_silently() {
        let dir = std::env::temp_dir().join(format!("burrow-files-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |n: &str| dir.join(n).to_string_lossy().to_string();
        std::fs::write(at("a"), "a").unwrap();
        std::fs::write(at("b"), "b").unwrap();
        assert!(rename_local(&at("a"), &at("b")).is_err());
        assert_eq!(std::fs::read_to_string(at("b")).unwrap(), "b");
        rename_local(&at("a"), &at("c")).unwrap();
        assert!(matches!(save_local(&at("b"), "new", "other", local_stamp(&at("b")), false), Err(SaveProblem::Changed)));
        let long = "n".repeat(240);
        std::fs::write(at(&long), "old").unwrap();
        assert!(save_local(&at(&long), "new", "old", local_stamp(&at(&long)), false).is_ok());
        assert_eq!(std::fs::read_to_string(at(&long)).unwrap(), "new");
        assert!(save_local(&at("b"), "new", "other", local_stamp(&at("b")), true).is_ok());
        assert!(copy_into(std::slice::from_ref(&dir), &dir, &Progress::default()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        let taken: HashSet<String> = ["a copy.txt".to_string()].into();
        assert_eq!(free_name(&taken, "a.txt"), "a copy 2.txt");
        assert_eq!(free_name(&taken, ".env"), ".env copy");
        assert!(check_name("  ").is_err() && check_name("..").is_err());
        assert_eq!(pane::fit_crumbs(&[50.0, 50.0, 50.0], 110.0), 1);
        assert_eq!(pane::fit_crumbs(&[50.0, 500.0], 110.0), 1);
    }

    #[test]
    fn drives_and_loose_names_are_never_deleted() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        assert!(check_trash(&[PathBuf::from(root)]).is_err());
        assert!(check_trash(&[PathBuf::from("loose.txt")]).is_err());
        assert!(check_trash(&[]).is_err());
        assert!(check_trash(&[std::env::temp_dir().join("some-file.txt")]).is_ok());
    }

    #[test]
    #[ignore = "puts a folder in the real Recycle Bin"]
    fn deleted_files_go_to_the_trash() {
        let dir = std::env::temp_dir().join(format!("burrow-trash-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        move_to_trash(std::slice::from_ref(&dir)).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn found_text_is_marked_where_it_stands() {
        let ctx = egui::Context::default();
        let mut found = vec![];
        ctx.run_ui(Default::default(), |ui| {
            let galley = ui.painter().layout_no_wrap("one two\ntwo three".into(), egui::FontId::monospace(12.0), egui::Color32::WHITE);
            found = editor::marks(&galley, &find_all("one two\ntwo three", "two"), 3);
        })
        .textures_delta
        .clear();
        let [a, b] = found[..] else { panic!("{found:?}") };
        assert!(a.left() > b.left() && a.top() < b.top() && (a.width() - b.width()).abs() < 1.0 && b.left() == 0.0 && a.width() > 10.0, "{found:?}");
    }

    #[test]
    fn unpacking_never_replaces_files() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("config.php", "packed");
        assert_eq!(run(&dir, "tar -czf site.tar.gz config.php").code, 0);
        dir.write("config.php", "mine");
        for folder in ["site", "site-2"] {
            let r = run(&dir, &extract_into_cmd(".", "site.tar.gz"));
            assert_eq!(r.code, 0, "{}", r.err);
            assert_eq!(dir.read("config.php"), "mine");
            assert_eq!(dir.read(&format!("{folder}/config.php")), "packed");
            assert_eq!(r.out.trim(), folder);
        }
        assert_eq!(extract_local(&dir.0.to_string_lossy(), "site.tar.gz").unwrap(), "site-3");
        assert_eq!(dir.read("config.php"), "mine");
        assert_eq!(dir.read("site-3/config.php"), "packed");
    }

    #[test]
    fn a_broken_archive_leaves_no_empty_folder() {
        use crate::test_shell::{run, Folder};
        let dir = Folder::new();
        dir.write("site.tar.gz", "not an archive");
        assert_ne!(run(&dir, &extract_into_cmd(".", "site.tar.gz")).code, 0);
        assert!(extract_local(&dir.0.to_string_lossy(), "site.tar.gz").is_err());
        assert!(!dir.has("site"));
    }

    #[test]
    fn a_failed_local_save_keeps_the_old_file() {
        let dir = crate::test_shell::Folder::new();
        dir.write("a.txt", "old");
        let at = dir.0.join("a.txt").to_string_lossy().to_string();
        assert!(save_local(&at, "new", "old", None, false).is_ok());
        assert_eq!(dir.read("a.txt"), "new");
        let left = std::fs::read_dir(&dir.0).unwrap().count();
        assert_eq!(left, 2);
    }

    #[test]
    fn deleting_on_a_server_looks_different() {
        assert_eq!(delete_words(true), ("Move to trash", false));
        assert_eq!(delete_words(false), ("Delete forever", true));
    }

    #[test]
    fn the_editor_has_line_numbers_and_search() {
        assert_eq!(find_all("Ala ma kota, ala", "ala"), [0, 13]);
        assert_eq!(find_all("zażółć żółć", "żółć"), [2, 7]);
        assert!(find_all("abc", "").is_empty());
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[1], &crate::ui_tests::vault(), crate::app::App::new);
        s.app.open_sftp(None);
        s.settle();
        let text: String = (1..=120).map(|i| format!("line{i} port\n")).collect();
        let Some(crate::app::Tab::Files(f)) = s.app.tabs.last_mut() else { panic!() };
        f.editor = Some(Editor { text: text.clone(), original: text, ..Editor::new(1, 0, None, "notes.txt".into()) });
        f.editor.as_mut().unwrap().loading = false;
        s.settle();
        for n in ["1", "2", "7"] {
            assert!(s.seen.iter().any(|x| x.text == n), "no line number {n}");
        }
        assert!(!s.seen.iter().any(|x| x.text == "119"));
        s.keys(egui::Modifiers::COMMAND, Key::F);
        s.type_in("line118");
        s.key(Key::Enter);
        s.need("1 of 1");
        assert!(s.seen.iter().any(|x| x.text == "118"), "the match is not on the screen");
    }
}
