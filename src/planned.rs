use crate::app::App;
use crate::job::Job;
use crate::model;
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use egui::RichText;
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const MOST: usize = 200;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub at: String,
    pub client: String,
    pub tool: String,
    pub args: Value,
    pub summary: String,
    pub details: String,
    pub hosts: String,
    pub warning: String,
    pub production: bool,
    pub error: String,
}

fn dir() -> PathBuf {
    model::data_dir().join("planned")
}

fn path(id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("bad id");
    }
    Ok(dir().join(format!("{id}.json")))
}

pub fn save(i: &Item) -> Result<()> {
    std::fs::create_dir_all(dir())?;
    let p = path(&i.id)?;
    let tmp = p.with_extension("tmp");
    crate::secure::write_private(&tmp, crate::secure::seal(&serde_json::to_string(i)?)?.as_bytes())?;
    std::fs::rename(tmp, p)?;
    Ok(())
}

pub fn forget(id: &str) {
    if let Ok(p) = path(id) {
        let _ = std::fs::remove_file(p);
    }
}

pub fn list() -> Vec<Item> {
    let files = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json"));
    let mut v: Vec<Item> = files.filter_map(|p| serde_json::from_str(&crate::secure::open(&std::fs::read_to_string(p).ok()?).ok()?).ok()).collect();
    v.sort_by(|a, b| (&a.at, &a.id).cmp(&(&b.at, &b.id)));
    v
}

pub fn new_id() -> String {
    format!("{}-{}", crate::clock::text("%Y%m%d%H%M%S%6f"), &uuid::Uuid::new_v4().simple().to_string()[..6])
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub done: usize,
    pub failed: Option<String>,
}

pub async fn run(items: Vec<Item>) -> Result<Outcome> {
    let mut out = Outcome::default();
    let mut client = crate::mcp::Runner::new();
    for mut i in items {
        match crate::ssh::quietly(client.run(&i.client, &i.tool, &i.args)).await {
            Ok(()) => {
                forget(&i.id);
                out.done += 1;
            }
            Err(e) => {
                i.error = e.to_string();
                save(&i)?;
                out.failed = Some(format!("{}: {e}", i.tool));
                break;
            }
        }
    }
    Ok(out)
}

#[derive(Default)]
pub struct View {
    items: Vec<Item>,
    pub(crate) loaded: Option<Instant>,
    loading: Job<Vec<Item>>,
    open: HashSet<String>,
    work: Job<Outcome>,
    ask: Option<Vec<String>>,
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    if let Some(r) = app.pages.planned.work.take() {
        match r {
            Ok(Outcome { done, failed: None }) => app.toast(format!("Done: {done} planned change{}", if done == 1 { "" } else { "s" }), true),
            Ok(Outcome { done, failed: Some(e) }) => app.toast(format!("Stopped after {done}. {e}"), false),
            Err(e) => app.toast(e, false),
        }
        app.pages.planned.loaded = None;
    }
    if let Some(Ok(items)) = app.pages.planned.loading.take() {
        app.pages.planned.items = items;
    }
    let st = &mut app.pages.planned;
    if !st.loading.running() && st.loaded.is_none_or(|t| Instant::now().checked_duration_since(t).is_some_and(|d| d > Duration::from_secs(2))) {
        st.loaded = Some(Instant::now());
        st.loading.start(&app.shared.rt, ui.ctx(), async { Ok(tokio::task::spawn_blocking(list).await?) });
    }
    let dry = app.vault.settings.agent.dry_run;
    if st.items.is_empty() {
        if dry {
            ui.label(RichText::new(format!("{}  Planning mode is on: agents change nothing. What they want to do will wait here for you.", icon::LIST_CHECKS)).size(12.5).color(pal::MUTED()));
            ui.add_space(8.0);
        }
        return;
    }
    let busy = st.work.running();
    let items = st.items.clone();
    let (mut go, mut drop, mut discard_all, mut toggle): (Option<Vec<String>>, Option<Vec<String>>, bool, Option<String>) = (None, None, false, None);
    let all = || items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}  Planned by agents", icon::LIST_CHECKS)).strong().size(15.0).color(pal::TEXT()));
            ui.label(RichText::new("nothing here was done yet").size(12.5).color(pal::MUTED()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, kit::primary_button(&format!("{}  Do all {}", icon::PLAY, items.len()))).on_hover_text("From the oldest to the newest. Stops at the first one that fails.").clicked() {
                    go = Some(all());
                }
                if ui.add_enabled(!busy, egui::Button::new(RichText::new("Discard all").color(pal::DANGER()))).clicked() {
                    discard_all = true;
                }
                if busy {
                    ui.spinner();
                }
            });
        });
        for i in &items {
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(icon::X).small()).on_hover_text("Discard").clicked() {
                        drop = Some(vec![i.id.clone()]);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Do it").small()).clicked() {
                        go = Some(vec![i.id.clone()]);
                    }
                    if crate::ui::small_button(ui, if st.open.contains(&i.id) { "Less" } else { "Details" }).clicked() {
                        toggle = Some(i.id.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&i.tool).monospace().size(12.5).color(pal::TEXT()));
                        if i.production {
                            kit::prod_badge(ui);
                        }
                        let place = if i.hosts.is_empty() { String::new() } else { format!("on {} · ", i.hosts) };
                        ui.add(egui::Label::new(RichText::new(format!("{place}{}", i.summary.replace('\n', " "))).size(12.0).color(pal::MUTED())).truncate());
                    });
                });
            });
            if !i.warning.is_empty() {
                ui.label(RichText::new(format!("{}  {}", icon::WARNING, i.warning)).size(12.0).color(pal::WARN()));
            }
            if !i.error.is_empty() {
                ui.label(RichText::new(format!("Failed: {}", i.error)).size(12.0).color(pal::DANGER()));
            }
            if st.open.contains(&i.id) {
                ui.label(RichText::new(format!("{}, {}", i.client, crate::changes_page::when(&i.at))).size(11.5).color(pal::MUTED()));
                egui::ScrollArea::vertical().id_salt(&i.id).max_height(180.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&i.details).monospace().size(12.0).color(pal::TEXT())).selectable(true).wrap());
                });
            }
        }
    });
    ui.add_space(8.0);
    if let Some(id) = toggle {
        if !st.open.remove(&id) {
            st.open.insert(id);
        }
    }
    if let Some(ids) = drop {
        ids.iter().for_each(|id| forget(id));
        st.loaded = None;
    }
    if discard_all {
        app.confirm = Some(crate::confirm::Ask::new(
            format!("Discard all {} planned changes?", items.len()),
            "Nothing was run on your servers yet. The queued changes will be removed.",
            "Discard all",
            crate::confirm::Act::DiscardPlanned(all()),
        ));
    }
    if let Some(ids) = go {
        let serious = items.iter().any(|i| ids.contains(&i.id) && (i.production || !i.warning.is_empty()));
        if serious {
            st.ask = Some(ids);
        } else {
            begin(app, ids);
        }
    }
    ask(app, ui.ctx());
}

fn begin(app: &mut App, ids: Vec<String>) {
    let chosen: Vec<Item> = app.pages.planned.items.iter().filter(|i| ids.contains(&i.id)).cloned().collect();
    app.pages.planned.work.start(&app.shared.rt, &app.shared.ctx, run(chosen));
}

fn ask(app: &mut App, ctx: &egui::Context) {
    let Some(ids) = app.pages.planned.ask.clone() else { return };
    let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    crate::changes_page::modal(ctx, "planned-ask", |ui| {
        kit::heading(ui, "Do it now?");
        for i in app.pages.planned.items.iter().filter(|i| ids.contains(&i.id) && (i.production || !i.warning.is_empty())).take(6) {
            let why = if i.warning.is_empty() { "changes a production server".to_string() } else { i.warning.clone() };
            ui.label(RichText::new(format!("{}  {}: {why}", icon::WARNING, i.tool)).color(pal::WARN()));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            go = ui.add(kit::danger_button(&if ids.len() == 1 { "Do it".to_string() } else { format!("Do all {}", ids.len()) })).clicked();
            close |= ui.button("Cancel").clicked();
        });
    });
    if go {
        begin(app, ids);
    }
    if go || close {
        app.pages.planned.ask = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planned_changes_are_kept_in_order_and_sealed() {
        let client = model::new_id();
        let item = |n: &str| Item { id: new_id(), at: "2026-12-20 10:00:00".into(), client: client.clone(), tool: n.into(), args: serde_json::json!({"password": "hunter2-plan"}), ..Default::default() };
        let (a, b) = (item("first"), item("second"));
        save(&b).unwrap();
        save(&a).unwrap();
        let raw = std::fs::read_to_string(path(&a.id).unwrap()).unwrap();
        assert_eq!(raw.contains("hunter2-plan"), crate::secure::seal("{}").unwrap() == "{}");
        let mine = || list().into_iter().filter(|i| i.client == client).map(|i| i.tool).collect::<Vec<_>>();
        assert_eq!(mine(), ["first", "second"]);
        forget(&a.id);
        assert_eq!(mine(), ["second"]);
        forget(&b.id);
        assert!(mine().is_empty() && path("../vault").is_err() && path("").is_err());
    }
}
