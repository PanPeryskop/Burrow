use crate::app::{App, Tab};
use crate::changes_page;
use crate::files::{FilesTab, Mode};
use crate::model::{self, StartTabs};
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Terminal,
    Files,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub kind: Kind,
    pub host_id: String,
    pub folder: String,
    pub local_folder: String,
    pub tmux: String,
    pub more: Vec<SavedPane>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPane {
    pub host_id: String,
    pub folder: String,
    pub tmux: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub tabs: Vec<SavedTab>,
    pub tunnels: Vec<String>,
}

#[derive(Default)]
pub struct State {
    saved: Vec<SavedTab>,
    pub offer: Vec<SavedTab>,
    pub naming: Option<String>,
    naming_focus: bool,
    saving: crate::job::Job<Vec<SavedTab>>,
    failed_at: Option<std::time::Instant>,
}

fn path() -> std::path::PathBuf {
    model::data_dir().join("tabs.dat")
}

fn load() -> Vec<SavedTab> {
    let text = std::fs::read_to_string(path()).ok().and_then(|t| crate::secure::open(&t).ok());
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(tabs: &[SavedTab]) -> anyhow::Result<()> {
    let sealed = crate::secure::seal(&serde_json::to_string(tabs)?)?;
    Ok(crate::secure::write_private_atomic(&path(), sealed.as_bytes())?)
}

fn files_tab(f: &FilesTab) -> Option<SavedTab> {
    let remote = f.panes.iter().find(|p| p.mode == Mode::Remote)?;
    let host_id = remote.remote.as_ref()?.host.id.clone();
    let local_folder = f.panes.iter().find(|p| p.mode == Mode::Local).map(|p| p.path.clone()).unwrap_or_default();
    Some(SavedTab { kind: Kind::Files, host_id, folder: remote.path.clone(), local_folder, ..Default::default() })
}

pub fn open_tabs(app: &App) -> Vec<SavedTab> {
    let session = |id: &u64| app.shared.session(*id).filter(|s| s.local.is_none());
    let found = app.tabs.iter().filter_map(|t| match t {
        Tab::Vault => None,
        Tab::Files(f) => files_tab(f),
        Tab::Term(p) => {
            let ids = p.ids();
            let mut panes = ids.iter().filter_map(session).filter(|s| app.vault.host_by_id(&s.host.id).is_some()).map(|s| SavedPane {
                host_id: s.host.id.clone(),
                folder: s.cwd().filter(|c| c.starts_with('/')).unwrap_or_default(),
                tmux: s.tmux.clone().unwrap_or_default(),
            });
            let first = panes.next()?;
            let more = panes.collect();
            Some(SavedTab { host_id: first.host_id, folder: first.folder, tmux: first.tmux, more, ..Default::default() })
        }
    });
    found.filter(|t| app.vault.host_by_id(&t.host_id).is_some()).collect()
}

pub fn start(app: &mut App) {
    let last: Vec<SavedTab> = load().into_iter().filter(|t| app.vault.host_by_id(&t.host_id).is_some()).collect();
    if last.is_empty() {
        return;
    }
    match app.vault.settings.start_tabs {
        StartTabs::Nothing => {}
        StartTabs::Offer => app.spaces.offer = last,
        StartTabs::Reopen => reopen(app, &last),
    }
}

pub fn remember(app: &mut App) {
    match app.spaces.saving.take() {
        Some(Ok(tabs)) => {
            app.spaces.saved = tabs;
            app.spaces.failed_at = None;
        }
        Some(Err(_)) => {
            app.spaces.failed_at = Some(std::time::Instant::now());
        }
        None => {}
    }
    if app.spaces.saving.running() || app.spaces.failed_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(30)) {
        return;
    }
    let tabs = open_tabs(app);
    if tabs == app.spaces.saved || (tabs.is_empty() && !app.spaces.offer.is_empty()) {
        return;
    }
    app.spaces.saving.start(&app.shared.rt, &app.shared.ctx, async move {
        tokio::task::spawn_blocking(move || {
            store(&tabs)?;
            Ok(tabs)
        })
        .await?
    });
}

pub fn remember_now(app: &mut App) {
    let tabs = open_tabs(app);
    if tabs == app.spaces.saved || (tabs.is_empty() && !app.spaces.offer.is_empty()) {
        return;
    }
    if store(&tabs).is_ok() {
        app.spaces.saved = tabs;
    }
}

pub fn reopen(app: &mut App, tabs: &[SavedTab]) {
    for t in tabs {
        let Some(h) = app.vault.host_by_id(&t.host_id).cloned() else { continue };
        let named = |n: &String| Some(n.clone()).filter(|n| crate::persist::valid_name(n));
        match t.kind {
            Kind::Files => {
                app.open_sftp_at(Some(&h), Some(t.folder.clone()).filter(|f| !f.is_empty()), vec![]);
                if let Some(Tab::Files(f)) = app.tabs.last_mut() {
                    if std::path::Path::new(&t.local_folder).is_dir() {
                        f.panes[0].path = t.local_folder.clone();
                    }
                }
            }
            Kind::Terminal => {
                let start = |folder: &String, tmux: &Option<String>| Some(folder).filter(|f| tmux.is_none() && f.starts_with('/')).map(|f| format!("cd {}", crate::ssh::shell_quote(f)));
                let tmux = named(&t.tmux);
                app.open_terminal(&h, start(&t.folder, &tmux), tmux);
                let tab = app.tabs.len() - 1;
                for p in t.more.iter().take(crate::panes::MOST - 1) {
                    if let Some(h) = app.vault.host_by_id(&p.host_id).cloned() {
                        let tmux = named(&p.tmux);
                        app.add_pane(tab, h, start(&p.folder, &tmux), tmux);
                    }
                }
            }
        }
    }
}

pub fn open(app: &mut App, id: &str) {
    let Some(w) = app.vault.settings.workspaces.iter().find(|w| w.id == id).cloned() else { return };
    let gone = w.tabs.iter().filter(|t| app.vault.host_by_id(&t.host_id).is_none()).count();
    for id in &w.tunnels {
        let Some(f) = app.vault.forwards.iter().find(|f| f.id == *id).cloned() else { continue };
        if !app.shared.forward_running(&f.id) {
            if let Err(e) = app.shared.start_forward(f, app.vault.clone(), false) {
                app.toast(e.to_string(), false);
            }
        }
    }
    let first = app.tabs.len();
    reopen(app, &w.tabs);
    app.active = first.min(app.tabs.len() - 1);
    if gone > 0 {
        app.toast(format!("{gone} tab(s) of \"{}\" were skipped: their server is no longer saved", w.name), false);
    }
}

fn running_tunnels(app: &App) -> Vec<String> {
    app.shared.forwards.lock().iter().filter(|f| f.running.load(Ordering::Relaxed)).map(|f| f.forward.id.clone()).filter(|id| app.vault.forwards.iter().any(|f| f.id == *id)).collect()
}

pub fn keep(app: &mut App, name: &str) {
    let (tabs, tunnels) = (open_tabs(app), running_tunnels(app));
    let all = &mut app.vault.settings.workspaces;
    match all.iter_mut().find(|w| w.name.eq_ignore_ascii_case(name)) {
        Some(w) => (w.tabs, w.tunnels) = (tabs, tunnels),
        None => all.push(Workspace { id: model::new_id(), name: name.into(), tabs, tunnels }),
    }
    app.dirty = true;
    app.toast(format!("Saved \"{name}\""), true);
}

fn summary(app: &App, t: &SavedTab) -> String {
    let name = app.vault.host_by_id(&t.host_id).map(|h| h.display_name()).unwrap_or_else(|| "deleted server".into());
    match t.kind {
        Kind::Files => format!("{name} (files)"),
        Kind::Terminal if !t.more.is_empty() => format!("{name} ({} terminals)", t.more.len() + 1),
        Kind::Terminal => name,
    }
}

pub fn list(app: &App, tabs: &[SavedTab], most: usize) -> String {
    let mut names: Vec<String> = tabs.iter().take(most).map(|t| summary(app, t)).collect();
    if tabs.len() > most {
        names.push(format!("{} more", tabs.len() - most));
    }
    names.join(", ")
}

pub fn offer(app: &mut App, ui: &mut egui::Ui) {
    if app.spaces.offer.is_empty() {
        return;
    }
    let (mut go, mut drop) = (false, false);
    let names = list(app, &app.spaces.offer, 4);
    egui::Frame::new().fill(pal::PANEL()).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                drop = kit::ghost(ui, egui::Button::new(RichText::new("×").size(16.0)).frame(false)).on_hover_text("Not now. Settings > Terminal decides what happens at start.").clicked();
                go = ui.add(egui::Button::new("Reopen")).clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{}  Open last time: {names}", egui_phosphor::regular::CLOCK_COUNTER_CLOCKWISE)).size(13.0).color(pal::TEXT())).truncate());
                });
            });
        });
    });
    ui.add_space(6.0);
    if go || drop {
        let tabs = std::mem::take(&mut app.spaces.offer);
        if go {
            reopen(app, &tabs);
        }
    }
}

pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    crate::ui::menu_button(ui, "Workspaces  \u{E136}", |ui| {
        ui.set_min_width(230.0);
        let all: Vec<(String, String, String)> = app.vault.settings.workspaces.iter().map(|w| (w.id.clone(), w.name.clone(), list(app, &w.tabs, 6))).collect();
        if all.is_empty() {
            ui.label(RichText::new("A workspace opens a set of terminals, files and tunnels with one click.").size(12.0).color(pal::MUTED()));
        }
        for (id, name, tabs) in all {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::ghost(ui, egui::Button::new(RichText::new(egui_phosphor::regular::TRASH).size(13.0).color(pal::DANGER())).frame(false)).on_hover_text("Delete this workspace. Servers and tabs stay.").clicked() {
                        app.confirm = Some(crate::confirm::Ask::new(
                            format!("Delete the workspace \"{name}\"?"),
                            "Your servers and open tabs stay as they are.",
                            "Delete",
                            crate::confirm::Act::DeleteWorkspace(id.clone(), name.clone()),
                        ));
                        ui.close();
                    }
                    let wide = ui.available_width();
                    if ui.add(egui::Button::new(&name).min_size(Vec2::new(wide, 26.0)).truncate()).on_hover_text(tabs).clicked() {
                        open(app, &id);
                        ui.close();
                    }
                });
            });
        }
        ui.separator();
        let any = !open_tabs(app).is_empty() || !running_tunnels(app).is_empty();
        if ui.add_enabled(any, egui::Button::new("Save what is open now…")).on_disabled_hover_text("Open a terminal, files or a tunnel first").clicked() {
            app.spaces.naming = Some(String::new());
            app.spaces.naming_focus = true;
            ui.close();
        }
    });
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut name) = app.spaces.naming.take() else { return };
    let tabs = list(app, &open_tabs(app), 8);
    let tunnels = running_tunnels(app).len();
    let exists = app.vault.settings.workspaces.iter().any(|w| w.name.eq_ignore_ascii_case(name.trim()));
    let (mut go, mut cancel) = (false, false);
    changes_page::modal(ctx, "workspace-name", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(RichText::new("Save as a workspace").strong().size(17.0).color(pal::TEXT()));
        if !tabs.is_empty() {
            ui.label(RichText::new(format!("Tabs: {tabs}")).size(12.5).color(pal::MUTED()));
        }
        if tunnels > 0 {
            ui.label(RichText::new(format!("Running tunnels: {tunnels}")).size(12.5).color(pal::MUTED()));
        }
        let r = ui.add(kit::field(&mut name).hint_text("Name, e.g. Shop").desired_width(f32::INFINITY));
        if std::mem::take(&mut app.spaces.naming_focus) {
            r.request_focus();
        }
        let ready = !name.trim().is_empty();
        ui.horizontal(|ui| {
            let save = ui.add_enabled(ready, kit::primary_button(if exists { "Replace" } else { "Save" }).min_size(Vec2::new(100.0, 32.0))).clicked();
            go = save || (ready && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            cancel = ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    if go {
        keep(app, name.trim());
    } else if !cancel {
        app.spaces.naming = Some(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Vault};
    use crate::ui_tests::{Screen, SIZES};

    fn vault() -> Vault {
        let mut v = Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.hosts.push(Host { id: "h".into(), label: "web".into(), address: "127.0.0.1".into(), port: 1, ..Default::default() });
        v
    }

    fn tab(kind: Kind, host: &str) -> SavedTab {
        SavedTab { kind, host_id: host.into(), ..Default::default() }
    }

    #[test]
    fn last_tabs_are_offered_and_reopened() {
        for size in SIZES {
            let mut s = Screen::new(size, &vault(), |ctx, rt| {
                store(&[tab(Kind::Terminal, "h"), tab(Kind::Files, "h"), tab(Kind::Terminal, "gone")]).unwrap();
                App::new(ctx, rt)
            });
            assert_eq!(s.app.tabs.len(), 1);
            s.need("Open last time: web, web (files)");
            let flush = |app: &mut App| {
                remember(app);
                while app.spaces.saving.running() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                remember(app);
            };
            flush(&mut s.app);
            assert_eq!(load().len(), 3);
            let go = s.need("Reopen");
            s.click(go);
            assert_eq!(s.app.tabs.len(), 3);
            assert!(s.app.spaces.offer.is_empty());
            flush(&mut s.app);
            assert_eq!(load(), [tab(Kind::Terminal, "h"), SavedTab { local_folder: load()[1].local_folder.clone(), ..tab(Kind::Files, "h") }]);
            while s.app.tabs.len() > 1 {
                s.app.close_tab(1);
            }
            flush(&mut s.app);
            assert!(load().is_empty());
        }
    }

    #[test]
    fn a_workspace_keeps_the_open_tabs() {
        let mut s = Screen::new(SIZES[1], &vault(), |ctx, rt| {
            store(&[]).unwrap();
            App::new(ctx, rt)
        });
        let h = s.app.vault.hosts[0].clone();
        s.app.connect(&h);
        s.app.active = 1;
        s.app.split_active();
        s.app.active = 0;
        s.settle();
        let menu = s.need("Workspaces");
        s.click(menu);
        let save = s.need("Save what is open now");
        s.click(save);
        s.need("Tabs: web (2 terminals)");
        s.type_in("Shop");
        let save = s.seen.iter().find(|x| x.text == "Save").map(|x| x.rect.center()).unwrap();
        s.click(save);
        let w = s.app.vault.settings.workspaces[0].clone();
        assert_eq!((w.name.as_str(), w.tabs.len(), w.tabs[0].more.len()), ("Shop", 1, 1));
        open(&mut s.app, &w.id);
        assert_eq!(s.app.tabs.len(), 3);
        assert_eq!(s.app.shared.sessions.lock().len(), 4);
        keep(&mut s.app, "shop");
        assert_eq!(s.app.vault.settings.workspaces.len(), 1);
        assert_eq!(s.app.vault.settings.workspaces[0].tabs.len(), 2);
        store(&[]).unwrap();
    }
}
