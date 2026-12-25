pub use burrow_core::docker::*;
use crate::app::App;
use crate::job::{human, Job};
use crate::model::Host;
use crate::ssh::shell_quote as q;
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Images,
    Volumes,
    Compose,
}

#[derive(Clone)]
struct Ask {
    title: String,
    text: String,
    cmd: String,
}

pub struct View {
    host: Host,
    tab: Tab,
    data: Job<Data>,
    shown: Option<Data>,
    work: Job<String>,
    ask: Option<Ask>,
    file: Option<(String, Job<String>)>,
}

pub fn open(app: &mut App, host: &Host) {
    let v = View { host: host.clone(), tab: Tab::Images, data: Job::default(), shown: None, work: Job::default(), ask: None, file: None };
    refresh(&v, app);
    app.pages.docker = Some(v);
}

fn refresh(v: &View, app: &App) {
    let (h, vault) = (v.host.clone(), app.vault.clone());
    v.data.start(&app.shared.rt, &app.shared.ctx, async move { list(&h, &vault).await });
}

fn items(ui: &mut egui::Ui, list: &[Item], busy: bool) -> Option<Item> {
    let mut remove = None;
    for i in list {
        ui.horizontal(|ui| {
            ui.set_min_height(38.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy && !i.used, egui::Button::new(RichText::new(icon::TRASH).color(pal::DANGER()))).on_hover_text("Remove").on_disabled_hover_text("A container uses it").clicked() {
                    remove = Some(i.clone());
                }
                ui.allocate_ui_with_layout(Vec2::new(84.0, 38.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.set_min_width(84.0);
                    ui.label(RichText::new(i.size.map_or("?".into(), human)).monospace().size(12.5).color(pal::TEXT()));
                });
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(RichText::new(&i.name).color(pal::TEXT())).truncate());
                    ui.label(RichText::new(format!("{}  ·  {}", if i.used { "in use" } else { "not used" }, i.about)).size(11.5).color(pal::MUTED()));
                });
            });
        });
        ui.separator();
    }
    remove
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.pages.docker.take() else { return };
    let mut error = None;
    match v.data.result() {
        Some(Ok(d)) => v.shown = Some(d),
        Some(Err(e)) => error = Some(e),
        None => {}
    }
    match v.work.take() {
        Some(Ok(m)) => {
            app.toast(m, true);
            refresh(&v, app);
        }
        Some(Err(e)) => {
            app.toast(e, false);
            refresh(&v, app);
        }
        None => {}
    }
    let busy = v.work.running() || v.data.running();
    let room = ctx.content_rect().size() - Vec2::new(40.0, 90.0);
    let mut open = true;
    let mut again = false;
    let mut terminal: Option<String> = None;
    let mut show_file: Option<String> = None;
    egui::Window::new(format!("{}  Docker on {}", icon::CUBE, v.host.display_name())).id(egui::Id::unique("docker-panel")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center() + Vec2::new(0.0, 12.0)).fixed_size([680.0_f32.min(room.x), 440.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.set_min_height(ui.available_height());
        ui.horizontal(|ui| {
            ui.selectable_value(&mut v.tab, Tab::Images, "Images");
            ui.selectable_value(&mut v.tab, Tab::Volumes, "Volumes");
            ui.selectable_value(&mut v.tab, Tab::Compose, "Compose");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                again = ui.add_enabled(!busy, egui::Button::new(format!("{}  Refresh", icon::ARROW_CLOCKWISE))).clicked();
                if busy {
                    ui.spinner();
                }
            });
        });
        ui.add_space(4.0);
        if let Some(e) = &error {
            ui.label(RichText::new(e).color(pal::DANGER()));
            return;
        }
        let Some(d) = v.shown.clone() else {
            ui.label(RichText::new("Counting sizes. This can take a moment.").color(pal::MUTED()));
            return;
        };
        let free: u64 = d.images.iter().filter(|i| !i.used).filter_map(|i| i.size).sum();
        match v.tab {
            Tab::Images => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}, up to {} not used. Build cache: {}.", count(d.images.len(), "image"), human(free), human(d.cache))).size(12.5).color(pal::MUTED()));
                    if free > 0 && ui.add_enabled(!busy, egui::Button::new("Remove unused images...")).clicked() {
                        v.ask = Some(Ask { title: "Remove unused images?".into(), text: "Removes every image no container uses. Docker downloads them again when you need them, but images built on this server have to be built again.".into(), cmd: "$D image prune -af".into() });
                    }
                    if d.cache > 0 && ui.add_enabled(!busy, egui::Button::new("Clear build cache...")).clicked() {
                        v.ask = Some(Ask { title: "Clear the build cache?".into(), text: "The next build of each image takes longer.".into(), cmd: "$D builder prune -af".into() });
                    }
                });
            }
            Tab::Volumes => {
                ui.label(RichText::new(format!("{}. Volumes keep data of containers, such as databases. A volume that is not used now may still hold data you need.", count(d.volumes.len(), "volume"))).size(12.5).color(pal::MUTED()));
            }
            Tab::Compose => {
                ui.label(RichText::new("Projects started with Docker Compose, and the state of each service.").size(12.5).color(pal::MUTED()));
            }
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt(v.tab as u8).auto_shrink([false, false]).show(ui, |ui| match v.tab {
            Tab::Images => {
                if let Some(i) = items(ui, &d.images, busy) {
                    v.ask = Some(Ask { title: format!("Remove {}?", i.name), text: "Docker needs to download or build this image again to use it.".into(), cmd: remove_image(&i) });
                }
            }
            Tab::Volumes => {
                if let Some(i) = items(ui, &d.volumes, busy) {
                    v.ask = Some(Ask { title: format!("Delete the volume {}?", i.name), text: "All data in it is deleted. This can't be undone, and Burrow makes no copy.".into(), cmd: format!("$D volume rm {}", q(&i.id)) });
                }
            }
            Tab::Compose => {
                if d.projects.is_empty() {
                    ui.label(RichText::new("No Compose projects on this server.").color(pal::MUTED()));
                }
                for p in &d.projects {
                    kit::card_frame().inner_margin(10.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&p.name).strong().color(pal::TEXT()));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !p.file.is_empty() && ui.button(format!("{}  Show file", icon::FILE_TEXT)).clicked() {
                                    show_file = Some(p.file.clone());
                                }
                                ui.add(egui::Label::new(RichText::new(&p.file).size(11.5).color(pal::MUTED())).truncate());
                            });
                        });
                        for (service, container, status) in &p.services {
                            let up = status.starts_with("Up");
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(if up { icon::CHECK_CIRCLE } else { icon::WARNING_CIRCLE }).color(if up { pal::OK() } else { pal::WARN() }));
                                ui.label(RichText::new(service).color(pal::TEXT()));
                                ui.label(RichText::new(status).size(12.0).color(pal::MUTED()));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if up && crate::ui::small_button(ui, format!("{}  Shell", icon::TERMINAL_WINDOW)).clicked() {
                                        terminal = Some(container.clone());
                                    }
                                });
                            });
                        }
                    });
                    ui.add_space(6.0);
                }
            }
        });
    });
    if let Some(path) = show_file {
        let job = Job::default();
        let (h, vault, p) = (v.host.clone(), app.vault.clone(), path.clone());
        job.start(&app.shared.rt, ctx, async move { compose_file(&h, &vault, &p).await });
        v.file = Some((path, job));
    }
    if let Some((path, job)) = &v.file {
        let mut keep = true;
        egui::Window::new(format!("{}  {path}", icon::FILE_TEXT)).id(egui::Id::unique("compose-file")).open(&mut keep).order(egui::Order::Foreground).collapsible(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_size([620.0_f32.min(room.x), 380.0_f32.min(room.y)]).max_size(room).show(ctx, |ui| match job.result() {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal::DANGER()));
            }
            Some(Ok(t)) => {
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| ui.add(egui::Label::new(RichText::new(t).monospace().size(12.5).color(pal::TEXT())).extend()));
            }
        });
        if !keep {
            v.file = None;
        }
    }
    if let Some(a) = v.ask.clone() {
        let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        crate::changes_page::modal(ctx, "docker-ask", |ui| {
            kit::heading(ui, &a.title);
            ui.label(RichText::new(&a.text).color(pal::TEXT()));
            if v.host.production {
                ui.label(RichText::new(format!("{} is a production server.", v.host.display_name())).strong().color(pal::DANGER()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                go = ui.add(kit::danger_button("Remove")).clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        if go {
            let (h, vault, cmd) = (v.host.clone(), app.vault.clone(), a.cmd);
            v.work.start(&app.shared.rt, ctx, async move {
                let out = run(&h, &vault, &cmd).await?;
                Ok(out.lines().rev().find(|l| l.starts_with("Total")).map_or("Removed".into(), |l| l.trim().to_string()))
            });
        }
        if go || close {
            v.ask = None;
        }
    }
    if again {
        refresh(&v, app);
    }
    if let Some(c) = terminal {
        let h = v.host.clone();
        app.open_terminal(&h, Some(shell_cmd(&c)), None);
        return;
    }
    if open {
        app.pages.docker = Some(v);
    } else {
        v.data.cancel();
        v.work.cancel();
        if let Some((_, j)) = &v.file {
            j.cancel();
        }
    }
}
