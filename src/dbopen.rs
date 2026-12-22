use crate::app::App;
use crate::backup::{parse_found, Found, FIND_CMD};
use crate::job::{self, Job, SUDO};
use crate::model::{BackupKind, Host, PortForward};
use crate::ssh::shell_quote;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub struct DbView {
    pub host: Host,
    pub found: Job<Vec<Found>>,
    pub address: Job<(Found, String)>,
}

pub fn port(kind: BackupKind) -> u16 {
    if kind == BackupKind::Mysql {
        3306
    } else {
        5432
    }
}

pub fn shell_cmd(f: &Found) -> String {
    let db = shell_quote(&f.db);
    match (f.kind, f.container.is_empty()) {
        (BackupKind::Mysql, true) => format!("sudo mysql {db}"),
        (_, true) => format!("sudo -u postgres psql {db}"),
        (kind, false) => {
            let inner = if kind == BackupKind::Mysql { format!("export MYSQL_PWD=\"${{MYSQL_ROOT_PASSWORD:-$MARIADB_ROOT_PASSWORD}}\"; exec mysql -uroot {db}") } else { format!("psql -U \"${{POSTGRES_USER:-postgres}}\" {db}") };
            format!("$(docker ps >/dev/null 2>&1 || echo sudo) docker exec -it {} sh -c {}", shell_quote(&f.container), shell_quote(&inner))
        }
    }
}

pub fn url(f: &Found, local_port: u16) -> String {
    if f.kind == BackupKind::Mysql {
        format!("mysql://root@127.0.0.1:{local_port}/{}", f.db)
    } else {
        format!("postgresql://postgres@localhost:{local_port}/{}", f.db)
    }
}

pub fn open(app: &mut App, host: &Host) {
    let v = DbView { host: host.clone(), found: Job::default(), address: Job::default() };
    let (h, vault) = (host.clone(), app.vault.clone());
    v.found.start(&app.shared.rt, &app.shared.ctx, async move {
        let out = job::sh(&h, &vault, &format!("{SUDO}{FIND_CMD}"), 60).await?;
        Ok(parse_found(&out.stdout))
    });
    app.dbview = Some(v);
}

fn running_port(app: &App, host_id: &str, dest: &str, port: u16) -> Option<u16> {
    app.shared.forwards.lock().iter().find(|f| f.forward.host_id == host_id && f.forward.dest_port == port && f.forward.dest_host == dest && f.running.load(Ordering::Relaxed)).map(|f| f.forward.bind_port)
}

fn tunnel(app: &mut App, host: &Host, f: &Found, dest: String) {
    let p = port(f.kind);
    if running_port(app, &host.id, &dest, p).is_some() {
        return;
    }
    let what = if f.container.is_empty() { f.db.clone() } else { format!("{} in {}", f.db, f.container) };
    let fwd = PortForward { name: format!("{what} on {}", host.display_name()), host_id: host.id.clone(), bind_port: crate::services_page::local_port_for(p), dest_host: dest, dest_port: p, ..Default::default() };
    app.pages.services.pending = Some(crate::services_page::Pending { fwd, open: false, path: String::new(), since: Instant::now(), started: false });
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(v) = app.dbview.take() else { return };
    if let Some(r) = v.address.result() {
        v.address.reset();
        match r {
            Ok((f, ip)) => {
                let h = v.host.clone();
                tunnel(app, &h, &f, ip);
            }
            Err(e) => app.toast(e, false),
        }
    }
    let mut open = true;
    let mut action: Option<(Found, bool)> = None;
    let mut browse: Option<Found> = None;
    egui::Window::new(format!("{}  Databases on {}", icon::DATABASE, v.host.display_name())).id(egui::Id::unique("db-open")).open(&mut open).collapsible(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_width(700.0_f32.min((ctx.content_rect().width() - 40.0).max(320.0))).show(ctx, |ui| {
        if v.found.running() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking for PostgreSQL and MySQL, also in Docker...");
            });
            return;
        }
        let list = match v.found.result() {
            Some(Ok(l)) => l,
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal::DANGER()));
                return;
            }
            None => return,
        };
        if list.is_empty() {
            let text = if v.host.username.trim() == "root" { "Burrow found no PostgreSQL or MySQL databases on this server or in Docker." } else { "Burrow found no databases it can reach. It needs sudo without a password, or a database running in Docker." };
            ui.label(RichText::new(text).color(pal::MUTED()));
            return;
        }
        for f in &list {
            kit::card_frame().inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(format!("{}  Use on this computer", icon::PLUGS_CONNECTED)).on_hover_text("Open a tunnel so database apps on this computer (DBeaver, TablePlus, pgAdmin) can connect").clicked() {
                            action = Some((f.clone(), false));
                        }
                        if ui.button(format!("{}  Browse", icon::TABLE)).on_hover_text("Look at the tables here. Reading only.").clicked() {
                            browse = Some(f.clone());
                        }
                        if ui.button(format!("{}  Terminal", icon::TERMINAL_WINDOW)).on_hover_text("Open the database in a terminal").clicked() {
                            action = Some((f.clone(), true));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            let place = if f.container.is_empty() { "on the server".to_string() } else { format!("in Docker ({})", f.container) };
                            let kind = if f.kind == BackupKind::Mysql { "MySQL" } else { "PostgreSQL" };
                            ui.add(egui::Label::new(RichText::new(&f.db).strong().color(pal::TEXT())).truncate());
                            ui.add(egui::Label::new(RichText::new(format!("{kind} {place}")).size(11.5).color(pal::MUTED())).truncate());
                        });
                    });
                });
                let dest = if f.container.is_empty() { Some("127.0.0.1".to_string()) } else { None };
                let local = app.shared.forwards.lock().iter().find(|x| x.forward.host_id == v.host.id && x.forward.dest_port == port(f.kind) && x.running.load(Ordering::Relaxed) && (dest.as_deref().is_none_or(|d| d == x.forward.dest_host)) && x.forward.name.starts_with(&f.db)).map(|x| x.forward.bind_port);
                if let Some(p) = local {
                    let u = url(f, p);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&u).monospace().size(12.0).color(pal::ACCENT()));
                        if crate::ui::small_button(ui, icon::COPY).on_hover_text("Copy").clicked() {
                            ui.ctx().copy_text(u.clone());
                        }
                    });
                    ui.label(RichText::new("Use the database's own password. The tunnel stays open while Burrow runs; stop it under Servers > Tunnels.").size(11.0).color(pal::MUTED()));
                }
            });
            ui.add_space(4.0);
        }
    });
    if let Some(f) = browse {
        crate::dbbrowse::open(app, &v.host, &f);
        return;
    }
    if let Some((f, term)) = action {
        let h = v.host.clone();
        if term {
            app.open_terminal(&h, Some(shell_cmd(&f)), None);
        } else if f.container.is_empty() {
            tunnel(app, &h, &f, "127.0.0.1".into());
        } else {
            let vault = app.vault.clone();
            v.address.start(&app.shared.rt, &app.shared.ctx, async move {
                let cmd = format!("{SUDO}$S docker inspect -f '{{{{range .NetworkSettings.Networks}}}}{{{{.IPAddress}}}} {{{{end}}}}' {}", shell_quote(&f.container));
                let out = job::sh_ok(&h, &vault, &cmd, 20).await?;
                let ip = out.split_whitespace().find(|x| x.parse::<std::net::Ipv4Addr>().is_ok()).ok_or_else(|| anyhow::anyhow!("{} has no network address Burrow can reach", f.container))?.to_string();
                Ok((f, ip))
            });
        }
    }
    if open {
        app.dbview = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_the_right_client() {
        let pg = Found { kind: BackupKind::Postgres, container: String::new(), db: "shop".into() };
        assert_eq!(shell_cmd(&pg), "sudo -u postgres psql 'shop'");
        assert_eq!(url(&pg, 5433), "postgresql://postgres@localhost:5433/shop");
        let my = Found { kind: BackupKind::Mysql, container: "db".into(), db: "wp".into() };
        assert!(shell_cmd(&my).starts_with("$(docker ps >/dev/null 2>&1 || echo sudo) docker exec -it 'db' sh -c 'export MYSQL_PWD="));
        assert_eq!(url(&my, 3306), "mysql://root@127.0.0.1:3306/wp");
    }
}
