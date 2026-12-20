use crate::app::App;
use crate::deploy;
use crate::job::Job;
use crate::model::{self, AppDef};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::RichText;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DAY: i64 = 24 * 3600;

pub struct Source {
    path: PathBuf,
    temporary: bool,
}

impl Source {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git(dir, args).output().map_err(|_| anyhow!("Git is not installed on this computer"))?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn list(dir: &Path) -> Result<Vec<String>> {
    let text = git_text(dir, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads", "refs/remotes"])?;
    let names: Vec<String> = text.lines().filter(|l| !l.ends_with("/HEAD") && *l != "origin").map(String::from).collect();
    let local: Vec<String> = names.iter().filter(|n| !n.starts_with("origin/")).cloned().collect();
    Ok(names.into_iter().filter(|n| n.strip_prefix("origin/").is_none_or(|short| !local.iter().any(|l| l == short))).collect())
}

fn checkout(dir: &Path, branch: &str) -> Result<Source> {
    if branch.starts_with('-') || branch.contains(['\n', ':', ' ']) {
        bail!("{branch} is not a branch name");
    }
    let commit = git_text(dir, &["rev-parse", "--verify", "--quiet", &format!("{branch}^{{commit}}")]).map_err(|_| anyhow!("There is no branch {branch} in {}", dir.display()))?;
    let path = std::env::temp_dir().join("Burrow").join(format!("branch-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path)?;
    let source = Source { path, temporary: true };
    let mut child = git(dir, &["archive", "--format=tar", commit.trim()]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let out = child.stdout.take().ok_or_else(|| anyhow!("git gave no output"))?;
    let mut tar = tar::Archive::new(out);
    tar.set_preserve_permissions(false);
    let unpacked = tar.unpack(&source.path);
    let mut rest = tar.into_inner();
    let _ = std::io::copy(&mut rest, &mut std::io::sink());
    if !child.wait()?.success() {
        bail!("Git could not read the branch {branch}");
    }
    unpacked?;
    Ok(source)
}

pub async fn source(app: &AppDef) -> Result<Source> {
    let dir = PathBuf::from(&app.local_path);
    if app.branch.is_empty() {
        return Ok(Source { path: dir, temporary: false });
    }
    let branch = app.branch.clone();
    tokio::task::spawn_blocking(move || checkout(&dir, &branch)).await?
}

pub fn free_port(listening: &str, taken: &[u16]) -> Option<u16> {
    let used: Vec<u16> = listening.lines().filter_map(|l| l.trim().rsplit(':').next()?.parse().ok()).collect();
    (4100..4400).find(|p| !used.contains(p) && !taken.contains(p))
}

pub fn make(parent: &AppDef, branch: &str, days: i64, all: &[AppDef]) -> AppDef {
    let short = branch.strip_prefix("origin/").unwrap_or(branch);
    let mut app = AppDef {
        id: model::new_id(),
        name: format!("{} {short}", parent.name),
        branch: branch.into(),
        preview_of: parent.id.clone(),
        remove_at: if days > 0 { crate::clock::unix() + days * DAY } else { 0 },
        port: 0,
        domain: String::new(),
        remote_dir: String::new(),
        before_command: String::new(),
        after_command: String::new(),
        backup_first: String::new(),
        current_release: String::new(),
        last_deploy: String::new(),
        last_status: String::new(),
        keep_releases: 2,
        ..parent.clone()
    };
    let base = app.name.clone();
    for n in 2.. {
        if all.iter().all(|a| a.host_id != app.host_id || a.slug() != app.slug()) {
            break;
        }
        app.name = format!("{base} {n}");
    }
    app
}

#[derive(Default)]
pub struct State {
    ask: Option<Ask>,
    checked: Option<Instant>,
    removing: Vec<(String, std::sync::Arc<deploy::Job>)>,
}

struct Ask {
    parent: AppDef,
    branches: Job<Vec<String>>,
    found: Option<std::result::Result<Vec<String>, String>>,
    branch: String,
    days: i64,
}

pub fn ask(app: &mut App, parent: &AppDef) {
    let branches = Job::default();
    let dir = PathBuf::from(&parent.local_path);
    branches.start(&app.shared.rt, &app.shared.ctx, async move { tokio::task::spawn_blocking(move || list(&dir)).await? });
    app.pages.branches.ask = Some(Ask { parent: parent.clone(), branches, found: None, branch: String::new(), days: 0 });
}

fn after(days: i64) -> String {
    match days {
        0 => "When I say so".into(),
        1 => "After 1 day".into(),
        d => format!("After {d} days"),
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(a) = app.pages.branches.ask.as_mut() else { return };
    if let Some(r) = a.branches.take() {
        a.branch = r.as_ref().ok().and_then(|b| b.first().cloned()).unwrap_or_default();
        a.found = Some(r);
    }
    let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    crate::changes_page::modal(ctx, "branch-preview", |ui| {
        kit::heading(ui, &format!("Preview a branch of {}", a.parent.name));
        ui.add_space(4.0);
        ui.label(RichText::new("Burrow puts the branch on the same server as a separate app on a free port. Open it from here through a tunnel. The running app is not touched.").color(pal::MUTED()));
        ui.add_space(10.0);
        match &a.found {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                ui.colored_label(pal::DANGER(), format!("Cannot read the branches: {e}"));
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.colored_label(pal::WARN(), "This project has no branches with commits yet.");
            }
            Some(Ok(list)) => {
                egui::Grid::new("branch-form").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label("Branch");
                    egui::ComboBox::from_id_salt("branch").width(270.0).height(260.0).selected_text(&a.branch).show_ui(ui, |ui| {
                        for b in list {
                            ui.selectable_value(&mut a.branch, b.clone(), b);
                        }
                    });
                    ui.end_row();
                    ui.label("Remove it");
                    egui::ComboBox::from_id_salt("branch-days").width(270.0).selected_text(after(a.days)).show_ui(ui, |ui| {
                        for d in [0, 1, 3, 7, 14] {
                            ui.selectable_value(&mut a.days, d, after(d));
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                if !a.parent.env.is_empty() {
                    ui.label(RichText::new(format!("{}  The preview gets the same variables as {}, so it uses the same database. Edit the preview to change them. Commands before and after a deploy are not copied.", egui_phosphor::regular::WARNING, a.parent.name)).size(12.5).color(pal::WARN()));
                }
                ui.label(RichText::new("Only committed files are sent.").size(12.5).color(pal::MUTED()));
            }
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            go = ui.add_enabled(!a.branch.is_empty(), kit::primary_button("Deploy preview")).clicked();
            close |= ui.button("Cancel").clicked();
        });
    });
    if go {
        let new = make(&a.parent, &a.branch, a.days, &app.vault.apps);
        app.pages.branches.ask = None;
        app.vault.apps.push(new.clone());
        app.save_now();
        let rt = app.shared.rt.clone();
        crate::apps_page::start_deploy(app, &new, &rt);
    } else if close {
        app.pages.branches.ask = None;
    }
}

pub fn left(remove_at: i64, now: i64) -> String {
    match (remove_at - now).max(0) / 3600 {
        0 => "removed within an hour".into(),
        h @ 1..=47 => format!("removed in {h} h"),
        h => format!("removed in {} days", h / 24),
    }
}

pub fn expired(a: &AppDef, now: i64) -> bool {
    !a.preview_of.is_empty() && !a.branch.is_empty() && a.remove_at > 0 && a.remove_at <= now
}

pub fn tick(app: &mut App) {
    let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut app.pages.branches.removing).into_iter().partition(|(_, j)| j.is_done());
    app.pages.branches.removing = rest;
    for (id, j) in done {
        let Some(a) = app.vault.apps.iter().find(|a| a.id == id).cloned() else { continue };
        match j.result() {
            Some(Ok(_)) => {
                app.vault.apps.retain(|a| a.id != id);
                app.save();
                app.toast(format!("The preview {} was removed, because its time is up", a.name), true);
            }
            Some(Err(e)) => {
                app.toast(format!("Could not remove expired preview {}: {e}", a.name), false);
            }
            None => {}
        }
    }
    if !app.pages.branches.removing.is_empty() || app.pages.branches.checked.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) || app.started_at().elapsed() < Duration::from_secs(20) {
        return;
    }
    app.pages.branches.checked = Some(Instant::now());
    let now = crate::clock::unix();
    let over: Vec<AppDef> = app.vault.apps.iter().filter(|a| expired(a, now) && !crate::apps_page::is_busy(app, &a.id)).cloned().collect();
    for a in over {
        let Some(host) = app.vault.host_by_id(&a.host_id).cloned() else { continue };
        let (vault, id) = (app.vault.clone(), a.id.clone());
        let job = deploy::spawn(&app.shared.rt, &format!("Remove {}", a.name), |_| async move { crate::ssh::quietly(async move { deploy::remove(&host, &vault, &a, true).await }).await });
        app.pages.branches.removing.push((id, job));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_separate_apps() {
        let parent = AppDef { name: "Shop".into(), host_id: "h".into(), port: 3000, domain: "shop.example".into(), remote_dir: "/srv/shop".into(), before_command: "migrate".into(), backup_first: "b".into(), env: vec![("A".into(), "1".into())], ..Default::default() };
        let one = make(&parent, "origin/feature/pay", 0, std::slice::from_ref(&parent));
        assert_eq!((one.name.as_str(), one.slug().as_str(), one.port, one.remove_at), ("Shop feature/pay", "shop-feature-pay", 0, 0));
        assert!(one.domain.is_empty() && one.remote_dir.is_empty() && one.before_command.is_empty() && one.backup_first.is_empty() && one.id != parent.id);
        assert_eq!(one.env, parent.env);
        let two = make(&parent, "feature-pay", 3, &[parent.clone(), one.clone()]);
        assert_eq!(two.slug(), "shop-feature-pay-2");
        let now = crate::clock::unix();
        assert!(!expired(&two, now) && expired(&two, now + 4 * DAY) && !expired(&one, now + 400 * DAY));
        assert!(!expired(&AppDef { remove_at: 1, ..parent }, now));
        assert_eq!(left(now + 3 * DAY, now), "removed in 3 days");
    }

    #[test]
    fn picks_a_port_nobody_uses() {
        assert_eq!(free_port("0.0.0.0:4100\n[::]:4101\n*:22\n", &[4102]), Some(4103));
    }

    #[test]
    fn a_branch_is_read_without_touching_the_folder() {
        let d = std::env::temp_dir().join(format!("burrow-git-{}", model::new_id()));
        std::fs::create_dir_all(d.join("app")).unwrap();
        let run = |args: &[&str]| assert!(git(&d, &[&["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=none"], args].concat()).output().unwrap().status.success(), "{args:?}");
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(d.join("app/a.txt"), "main").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "one"]);
        run(&["checkout", "-q", "-b", "feature/x"]);
        std::fs::write(d.join("app/a.txt"), "feature").unwrap();
        run(&["commit", "-q", "-am", "two"]);
        run(&["checkout", "-q", "main"]);
        let mut names = list(&d).unwrap();
        names.sort();
        assert_eq!(names, ["feature/x", "main"]);
        let s = checkout(&d.join("app"), "feature/x").unwrap();
        let path = s.path().to_path_buf();
        assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "feature");
        assert_eq!(std::fs::read_to_string(d.join("app/a.txt")).unwrap(), "main");
        drop(s);
        assert!(!path.exists());
        assert!(checkout(&d, "nope").is_err() && checkout(&d, "--output=x").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
