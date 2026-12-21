use crate::app::App;
use crate::job::{self, human, parse_human, Job, SUDO};
use crate::model::{Host, Vault};
use crate::ssh::shell_quote as q;
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
    pub used: bool,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub name: String,
    pub file: String,
    pub services: Vec<(String, String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub images: Vec<Item>,
    pub volumes: Vec<Item>,
    pub cache: u64,
    pub projects: Vec<Project>,
}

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

const FIND: &str = "D='docker'; docker ps >/dev/null 2>&1 || D=\"$S docker\"; ";
const LIST: &str = r#"$D system df -v --format '{{json .}}' && echo __projects__ && $D ps -a --filter label=com.docker.compose.project --format '{{.Label "com.docker.compose.project"}}|{{.Label "com.docker.compose.service"}}|{{.Names}}|{{.Status}}|{{.Label "com.docker.compose.project.config_files"}}'"#;

pub fn parse(out: &str) -> Result<Data> {
    let (json, projects) = out.split_once("__projects__").unwrap_or((out, ""));
    let v: Value = serde_json::from_str(json.trim())?;
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    let text = |x: &Value, key: &str| x[key].as_str().unwrap_or("").to_string();
    let size = |x: &Value| parse_human(x["Size"].as_str().unwrap_or(""));
    let mut images: Vec<Item> = list("Images")
        .iter()
        .map(|x| {
            let (repo, tag) = (text(x, "Repository"), text(x, "Tag"));
            let id = text(x, "ID");
            let name = match (repo.as_str(), tag.as_str()) {
                ("<none>" | "", _) => format!("no name ({})", id.trim_start_matches("sha256:").chars().take(12).collect::<String>()),
                (r, "<none>" | "") => r.to_string(),
                (r, t) => format!("{r}:{t}"),
            };
            Item { used: x["Containers"].as_str().and_then(|c| c.parse::<i64>().ok()).unwrap_or(0) > 0, size: size(x), about: format!("made {}", text(x, "CreatedSince")), id, name }
        })
        .collect();
    let mut volumes: Vec<Item> = list("Volumes")
        .iter()
        .map(|x| Item { id: text(x, "Name"), name: text(x, "Name"), size: size(x), used: x["Links"].as_str().and_then(|c| c.parse::<i64>().ok()).unwrap_or(1) > 0, about: text(x, "Driver") })
        .collect();
    for l in [&mut images, &mut volumes] {
        l.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name)));
    }
    let cache = list("BuildCache").iter().filter_map(size).sum();
    let mut found: Vec<Project> = vec![];
    for line in projects.lines() {
        let p: Vec<&str> = line.trim().splitn(5, '|').collect();
        let [name, service, container, status, file] = p.as_slice() else { continue };
        let row = (service.to_string(), container.to_string(), status.to_string());
        match found.iter_mut().find(|p| p.name == *name) {
            Some(p) => p.services.push(row),
            None => found.push(Project { name: name.to_string(), file: file.split(',').next().unwrap_or("").to_string(), services: vec![row] }),
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Data { images, volumes, cache, projects: found })
}

pub async fn list(host: &Host, vault: &Vault) -> Result<Data> {
    let r = job::sh(host, vault, &format!("{SUDO}{FIND}{LIST}"), 90).await?;
    if r.exit_code != Some(0) {
        let e = r.stderr.trim();
        if e.contains("permission denied") || e.contains("password is required") {
            bail!("Docker on this server needs root or the docker group.");
        }
        bail!("{}", if e.is_empty() { "Docker did not answer." } else { e });
    }
    parse(&r.stdout)
}

pub async fn run(host: &Host, vault: &Vault, cmd: &str) -> Result<String> {
    job::sh_ok(host, vault, &format!("{SUDO}{FIND}{cmd}"), 300).await
}

pub async fn compose_file(host: &Host, vault: &Vault, path: &str) -> Result<String> {
    job::sh_ok(host, vault, &format!("{SUDO}f={}; if [ -r \"$f\" ]; then head -c 1000000 \"$f\"; else $S head -c 1000000 \"$f\"; fi", q(path)), 30).await
}

pub fn shell_cmd(container: &str) -> String {
    format!("$(docker ps >/dev/null 2>&1 || echo sudo) docker exec -it {} sh -c 'command -v bash >/dev/null && exec bash || exec sh'", q(container))
}

pub fn remove_image(i: &Item) -> String {
    let by_name = !i.name.starts_with("no name (");
    format!("$D image rm {}", q(if by_name { &i.name } else { &i.id }))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_docker_keeps() {
        let out = r#"{"Images":[{"Containers":"0","CreatedSince":"2 days ago","ID":"sha256:ec3254093e206fe77e","Repository":"<none>","Size":"3.33MB","Tag":"<none>"},{"Containers":"1","ID":"sha256:0a","Repository":"redis","Size":"130MB","Tag":"7","CreatedSince":"1 hour ago"}],"Containers":[],"Volumes":[{"Driver":"local","Links":"0","Name":"old","Size":"1.5GB"},{"Driver":"nfs","Links":"1","Name":"far","Size":"N/A"}],"BuildCache":[{"Size":"10MB"},{"Size":"5MB"}]}
__projects__
shop|web|shop-web-1|Up 2 hours|/srv/shop/compose.yml,/srv/shop/extra.yml
shop|db|shop-db-1|Exited (1) 3 minutes ago|/srv/shop/compose.yml,/srv/shop/extra.yml
"#;
        let d = parse(out).unwrap();
        assert_eq!(d.images.iter().map(|i| (i.name.as_str(), i.used)).collect::<Vec<_>>(), [("redis:7", true), ("no name (ec3254093e20)", false)]);
        assert_eq!(remove_image(&d.images[0]), "$D image rm 'redis:7'");
        assert_eq!(remove_image(&d.images[1]), "$D image rm 'sha256:ec3254093e206fe77e'");
        assert_eq!((d.volumes[0].name.as_str(), d.volumes[0].size, d.volumes[1].size, d.cache), ("old", Some(1_500_000_000), None, 15_000_000));
        assert_eq!((d.projects.len(), d.projects[0].services.len(), d.projects[0].file.as_str()), (1, 2, "/srv/shop/compose.yml"));
        assert!(parse("permission denied").is_err());
        assert!(shell_cmd("it's").contains(r"'it'\''s'"));
    }
}
