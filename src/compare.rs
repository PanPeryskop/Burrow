use crate::a11y::Named;
use crate::files::human_size;
use crate::job::Job;
use crate::preview::Source;
use crate::ssh::{self, shell_quote as q, SftpConn};
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use egui::{RichText, Vec2};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

const MOST: usize = 50_000;
const HASH_UP_TO: u64 = 64 * 1024 * 1024;
const SKIP: [&str; 9] = [".git", "node_modules", ".venv", "__pycache__", "target", ".next", ".cache", ".idea", ".DS_Store"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meta {
    pub size: u64,
    pub time: i64,
}

pub type Files = BTreeMap<String, Meta>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    OnlyLeft,
    OnlyRight,
    Changed,
    Unsure,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    pub files: usize,
    pub kind: Kind,
    pub left: Option<Meta>,
    pub right: Option<Meta>,
}

#[derive(Clone)]
struct Found {
    rows: Vec<Row>,
    same: usize,
}

pub struct Copy {
    pub from: usize,
    pub groups: Vec<(String, Vec<String>)>,
}

pub struct View {
    roots: [String; 2],
    titles: [String; 2],
    sources: [Source; 2],
    skip: bool,
    found: Option<Found>,
    error: Option<String>,
    chosen: HashSet<String>,
    copying: usize,
    job: Job<Found>,
}

fn parse(text: &str) -> Files {
    let file = |l: &str| {
        let mut p = l.splitn(3, ' ');
        let (size, time) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
        Some((p.next()?.strip_prefix("./")?.to_string(), Meta { size, time }))
    };
    text.lines().filter_map(file).collect()
}

async fn list_remote(c: &SftpConn, root: &str, skip: bool) -> Result<Files> {
    let prune = if skip { format!("\\( {} \\) -prune -o ", SKIP.map(|s| format!("-name {}", q(s))).join(" -o ")) } else { String::new() };
    let cmd = format!("cd -- {} && find . {prune}-type f -exec stat -c '%s %Y %n' {{}} + 2>/dev/null | head -n {}", q(root), MOST + 1);
    let r = ssh::exec(&c.handle, &cmd, Duration::from_secs(300), None).await?;
    if r.timed_out || !r.stderr.trim().is_empty() {
        bail!("Could not read {root}: {}", if r.timed_out { "it took too long" } else { r.stderr.trim() });
    }
    Ok(parse(&r.stdout))
}

fn list_local(root: &Path, skip: bool) -> Result<Files> {
    let mut out = Files::new();
    let mut todo = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = todo.pop() {
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(kind) = e.file_type() else { continue };
            if skip && SKIP.contains(&name.as_str()) {
                continue;
            }
            let rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if kind.is_dir() {
                todo.push((e.path(), rel));
            } else if kind.is_file() {
                let m = e.metadata()?;
                let time = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                out.insert(rel, Meta { size: m.len(), time });
            }
            if out.len() > MOST {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

async fn list(s: &Source, skip: bool) -> Result<Files> {
    match s {
        Source::Remote(c, root) => list_remote(c, root, skip).await,
        Source::Local(p) => {
            let p = p.clone();
            tokio::task::spawn_blocking(move || list_local(&p, skip)).await?
        }
    }
}

fn hash_file(path: &Path) -> Option<String> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).ok()?, &mut h).ok()?;
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

async fn hashes(s: &Source, names: &[String]) -> Result<BTreeMap<String, String>> {
    match s {
        Source::Local(root) => {
            let (root, names) = (root.clone(), names.to_vec());
            Ok(tokio::task::spawn_blocking(move || names.into_iter().filter_map(|n| Some((n.clone(), hash_file(&root.join(&n))?))).collect()).await?)
        }
        Source::Remote(c, root) => {
            let input: String = names.iter().map(|n| format!("./{n}\0")).collect();
            let r = ssh::exec(&c.handle, &format!("cd -- {} && xargs -0 sha256sum -- 2>/dev/null", q(root)), Duration::from_secs(900), Some(input.as_bytes())).await?;
            if r.timed_out {
                bail!("Comparing the contents took too long. Choose a smaller folder.");
            }
            Ok(r.stdout.lines().filter_map(|l| l.split_once("  ./")).map(|(h, n)| (n.to_string(), h.to_string())).collect())
        }
    }
}

fn folders(files: &Files) -> BTreeSet<&str> {
    files.keys().flat_map(|f| f.match_indices('/').map(|(i, _)| &f[..i])).collect()
}

pub fn differences(left: &Files, right: &Files, same_content: &HashSet<String>, unsure: &HashSet<String>) -> Vec<Row> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for (here, there, kind) in [(left, right, Kind::OnlyLeft), (right, left, Kind::OnlyRight)] {
        let known = folders(there);
        for (path, meta) in here.iter().filter(|(p, _)| !there.contains_key(*p)) {
            let top = path.match_indices('/').map(|(i, _)| &path[..i]).find(|d| !known.contains(d) && !there.contains_key(*d));
            let name = top.map_or(path.clone(), |d| format!("{d}/"));
            let row = rows.entry(name.clone()).or_insert(Row { path: name, files: 0, kind, left: None, right: None });
            row.files += 1;
            let side = if kind == Kind::OnlyLeft { &mut row.left } else { &mut row.right };
            let sum = side.get_or_insert(Meta { size: 0, time: 0 });
            sum.size += meta.size;
            sum.time = sum.time.max(meta.time);
        }
    }
    for (path, l) in left {
        let Some(r) = right.get(path) else { continue };
        if l == r || same_content.contains(path) {
            continue;
        }
        let kind = if unsure.contains(path) { Kind::Unsure } else { Kind::Changed };
        rows.insert(path.clone(), Row { path: path.clone(), files: 1, kind, left: Some(*l), right: Some(*r) });
    }
    rows.into_values().collect()
}

async fn compare(sources: [Source; 2], skip: bool) -> Result<Found> {
    let (left, right) = tokio::join!(list(&sources[0], skip), list(&sources[1], skip));
    let (left, right) = (left?, right?);
    if left.len() > MOST || right.len() > MOST {
        bail!("There are more than {MOST} files. Choose a smaller folder.");
    }
    let alike: Vec<(&String, &Meta)> = left.iter().filter(|(p, l)| right.get(*p).is_some_and(|r| r.size == l.size && r != *l)).collect();
    let (check, unsure): (Vec<_>, Vec<_>) = alike.into_iter().partition(|(_, m)| m.size <= HASH_UP_TO);
    let check: Vec<String> = check.into_iter().map(|(p, _)| p.clone()).collect();
    let mut unsure: HashSet<String> = unsure.into_iter().map(|(p, _)| p.clone()).collect();
    let mut same = HashSet::new();
    if !check.is_empty() {
        let (a, b) = tokio::join!(hashes(&sources[0], &check), hashes(&sources[1], &check));
        let (a, b) = (a?, b?);
        for p in check {
            match (a.get(&p), b.get(&p)) {
                (Some(x), Some(y)) if x == y => same.insert(p),
                (Some(_), Some(_)) => false,
                _ => unsure.insert(p),
            };
        }
    }
    let rows = differences(&left, &right, &same, &unsure);
    let shared = left.keys().filter(|p| right.contains_key(*p)).count();
    let differ = rows.iter().filter(|r| r.left.is_some() && r.right.is_some()).count();
    Ok(Found { rows, same: shared - differ })
}

pub fn grouped(paths: &[&str]) -> Vec<(String, Vec<String>)> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in paths {
        let p = p.trim_end_matches('/');
        let parent = p.rsplit_once('/').map_or("", |(d, _)| d);
        out.entry(parent.into()).or_default().push(p.into());
    }
    out.into_iter().collect()
}

fn when(m: Option<Meta>) -> String {
    let Some(m) = m else { return "-".into() };
    let time = crate::clock::minute_of(m.time);
    format!("{}  {time}", human_size(m.size))
}

impl View {
    pub fn open(roots: [String; 2], titles: [String; 2], sources: [Source; 2], rt: &tokio::runtime::Handle, ctx: &egui::Context) -> View {
        let v = View { roots, titles, sources, skip: true, found: None, error: None, chosen: HashSet::new(), copying: 0, job: Job::default() };
        v.start(rt, ctx);
        v
    }

    pub fn root(&self, side: usize) -> &str {
        &self.roots[side]
    }

    pub fn cancel(&self) {
        self.job.cancel();
    }

    fn start(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
        self.job.start(rt, ctx, compare(self.sources.clone(), self.skip));
    }

    pub fn ui(&mut self, ctx: &egui::Context, rt: &tokio::runtime::Handle, id: u64) -> (bool, Option<Copy>) {
        match self.job.take() {
            Some(Ok(f)) => {
                self.chosen.clear();
                self.copying = 0;
                self.found = Some(f);
                self.error = None;
            }
            Some(Err(e)) => {
                self.found = None;
                self.error = Some(e);
            }
            None => {}
        }
        let (mut open, mut again, mut copy) = (true, false, None);
        let room = ctx.content_rect().size() * 0.88;
        egui::Window::new("Compare folders").id(egui::Id::unique(("compare", id))).open(&mut open).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_size([940.0_f32.min(room.x), 520.0_f32.min(room.y)]).max_size(room).show(ctx, |ui| {
            for side in 0..2 {
                ui.add(egui::Label::new(RichText::new(format!("{}  {}: {}", ["Left", "Right"][side], self.titles[side], self.roots[side])).size(12.5).color(pal::MUTED())).truncate());
            }
            ui.horizontal(|ui| {
                again |= ui.add_enabled(!self.job.running(), egui::Button::new("Compare again")).clicked();
                again |= ui.checkbox(&mut self.skip, "Skip .git, node_modules and similar").changed();
                if self.job.running() {
                    ui.spinner();
                } else if self.copying > 0 {
                    ui.label(RichText::new(format!("Copying {}. Compare again when the transfers end.", self.copying)).size(12.5).color(pal::WARN()));
                }
            });
            if let Some(e) = &self.error {
                ui.colored_label(pal::DANGER(), e);
            }
            let Some(f) = &self.found else { return };
            if f.rows.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(format!("No differences. {} files are the same.", f.same)).size(15.0).color(pal::OK())));
                return;
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Select:").size(12.5).color(pal::MUTED()));
                for (kind, label) in [(Kind::OnlyLeft, "Only on the left"), (Kind::OnlyRight, "Only on the right"), (Kind::Changed, "Different"), (Kind::Unsure, "Not sure")] {
                    let of: Vec<&Row> = f.rows.iter().filter(|r| r.kind == kind).collect();
                    if of.is_empty() {
                        continue;
                    }
                    let all = of.iter().all(|r| self.chosen.contains(&r.path));
                    if ui.selectable_label(all, format!("{label} ({})", of.len())).clicked() {
                        for r in of {
                            if all { self.chosen.remove(&r.path) } else { self.chosen.insert(r.path.clone()) };
                        }
                    }
                }
                ui.label(RichText::new(format!("{} files are the same", f.same)).size(12.5).color(pal::MUTED()));
            });
            let list = (ui.available_height() - 46.0).max(80.0);
            egui::ScrollArea::vertical().max_height(list).auto_shrink([false, false]).show_rows(ui, 26.0, f.rows.len(), |ui, range| {
                for r in &f.rows[range] {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), egui::Sense::click());
                    let on = self.chosen.contains(&r.path);
                    let resp = resp.choice(egui::accesskit::Role::CheckBox, &r.path, on);
                    if on || resp.hovered() {
                        ui.painter().rect_filled(rect, 4.0, if on { pal::SELECTED() } else { pal::CARD_HOVER() });
                    }
                    let (mark, color) = match r.kind {
                        Kind::OnlyLeft => ("only left", pal::ACCENT()),
                        Kind::OnlyRight => ("only right", pal::ACCENT()),
                        Kind::Changed => ("different", pal::WARN()),
                        Kind::Unsure => ("not sure", pal::MUTED()),
                    };
                    let side = (rect.width() * 0.25).clamp(80.0, 190.0);
                    let name_room = (rect.width() - 2.0 * side - 90.0).max(60.0);
                    let name = if r.files > 1 { format!("{}  ({} files)", r.path, r.files) } else { r.path.clone() };
                    let mut job = egui::text::LayoutJob::simple_singleline(name, egui::FontId::proportional(13.0), pal::TEXT());
                    job.wrap = egui::text::TextWrapping::truncate_at_width(name_room);
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, pal::TEXT());
                    let mark_clip = egui::Rect::from_min_max(egui::pos2(rect.left() + name_room + 10.0, rect.top()), egui::pos2(rect.right() - 2.0 * side, rect.bottom())).intersect(ui.clip_rect());
                    ui.painter().with_clip_rect(mark_clip).text(egui::pos2(rect.left() + name_room + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, mark, egui::FontId::proportional(12.5), color);
                    let left_clip = egui::Rect::from_min_max(egui::pos2(rect.right() - 2.0 * side, rect.top()), egui::pos2(rect.right() - side - 4.0, rect.bottom())).intersect(ui.clip_rect());
                    let right_clip = egui::Rect::from_min_max(egui::pos2(rect.right() - side, rect.top()), rect.max).intersect(ui.clip_rect());
                    ui.painter().with_clip_rect(left_clip).text(egui::pos2(rect.right() - side - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, &when(r.left), egui::FontId::proportional(12.5), pal::MUTED());
                    ui.painter().with_clip_rect(right_clip).text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, &when(r.right), egui::FontId::proportional(12.5), pal::MUTED());
                    let resp = if r.kind == Kind::Unsure { resp.on_hover_text("The size is the same, but the contents were not compared (a big or unreadable file)") } else { resp.on_hover_text(&r.path) };
                    if resp.clicked() && !self.chosen.remove(&r.path) {
                        self.chosen.insert(r.path.clone());
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                for from in 0..2 {
                    let picked: Vec<&Row> = f.rows.iter().filter(|r| self.chosen.contains(&r.path) && [r.left, r.right][from].is_some()).collect();
                    let replaced = picked.iter().filter(|r| [r.right, r.left][from].is_some()).count();
                    let label = if from == 0 { format!("Copy {} to the right  →", picked.len()) } else { format!("←  Copy {} to the left", picked.len()) };
                    let b = ui.add_enabled(!picked.is_empty(), if from == 0 { kit::primary_button(&label) } else { egui::Button::new(label) });
                    if b.on_hover_text(format!("{replaced} file(s) on the other side will be replaced. New folders are copied with everything inside.")).clicked() {
                        copy = Some(Copy { from, groups: grouped(&picked.iter().map(|r| r.path.as_str()).collect::<Vec<_>>()) });
                    }
                    if replaced > 0 {
                        ui.label(RichText::new(format!("replaces {replaced}")).size(12.0).color(pal::WARN()));
                    }
                }
            });
        });
        if let Some(c) = &copy {
            self.copying = c.groups.iter().map(|g| g.1.len()).sum();
            self.chosen.clear();
        }
        if again {
            self.start(rt, ctx);
        }
        if !open {
            self.job.cancel();
        }
        (open, copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, u64, i64)]) -> Files {
        list.iter().map(|(p, size, time)| (p.to_string(), Meta { size: *size, time: *time })).collect()
    }

    #[test]
    fn new_folders_are_one_row_and_changed_files_are_found() {
        let left = files(&[("a.txt", 1, 1), ("same.txt", 5, 1), ("touched.txt", 5, 1), ("new/one", 1, 1), ("new/deep/two", 2, 9), ("lib/x", 1, 1), ("big", 9, 1)]);
        let right = files(&[("a.txt", 2, 1), ("same.txt", 5, 1), ("touched.txt", 5, 7), ("lib/y", 1, 1), ("big", 9, 2)]);
        let rows = differences(&left, &right, &["touched.txt".to_string()].into(), &["big".to_string()].into());
        let short: Vec<(&str, Kind, usize)> = rows.iter().map(|r| (r.path.as_str(), r.kind, r.files)).collect();
        assert_eq!(short, [("a.txt", Kind::Changed, 1), ("big", Kind::Unsure, 1), ("lib/x", Kind::OnlyLeft, 1), ("lib/y", Kind::OnlyRight, 1), ("new/", Kind::OnlyLeft, 2)]);
        assert_eq!(rows[4].left, Some(Meta { size: 3, time: 9 }));
    }

    #[test]
    fn copies_are_grouped_by_folder() {
        assert_eq!(grouped(&["a", "new/", "lib/x", "lib/y"]), [("".to_string(), vec!["a".to_string(), "new".into()]), ("lib".into(), vec!["lib/x".into(), "lib/y".into()])]);
    }

    #[test]
    fn reads_the_list_from_a_server() {
        assert_eq!(parse("12 1700000000 ./a b/c.txt\nbad line\n"), files(&[("a b/c.txt", 12, 1700000000)]));
    }

    #[test]
    fn two_folders_on_this_computer() {
        let d = std::env::temp_dir().join(format!("burrow-compare-{}", crate::model::new_id()));
        for (p, t) in [("l/a", "one"), ("r/a", "one"), ("l/b", "two"), ("r/b", "TWO"), ("l/.git/x", "x"), ("l/n/m", "new")] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), t).unwrap();
        }
        let old = std::time::SystemTime::now() - Duration::from_secs(500);
        for p in ["r/a", "r/b"] {
            std::fs::File::options().write(true).open(d.join(p)).unwrap().set_modified(old).unwrap();
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let f = rt.block_on(compare([Source::Local(d.join("l")), Source::Local(d.join("r"))], true)).unwrap();
        assert_eq!(f.rows.iter().map(|r| (r.path.as_str(), r.kind)).collect::<Vec<_>>(), [("b", Kind::Changed), ("n/", Kind::OnlyLeft)]);
        assert_eq!(f.same, 1);
        std::fs::remove_dir_all(d).unwrap();
    }
}
