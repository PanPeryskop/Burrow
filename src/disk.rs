use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{Host, Vault};
use crate::ssh::shell_quote;
use crate::ui::{self as kit, pal};
use egui::{RichText, Sense, Vec2};
use egui_phosphor::regular as icon;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub bytes: u64,
    pub dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub path: String,
    pub total: u64,
    pub items: Vec<Item>,
    pub fs: Option<(u64, u64)>,
}

#[derive(Clone, Debug)]
pub struct Hint {
    pub title: &'static str,
    pub detail: &'static str,
    pub bytes: u64,
    pub command: String,
}

pub struct DiskView {
    pub host: Host,
    pub path: String,
    listing: Job<Listing>,
    hints: Job<Vec<Hint>>,
    action: Job<String>,
    confirm: Option<(String, String)>,
    shown: Option<Listing>,
    message: Option<(String, bool)>,
}

pub fn norm(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

pub fn parent(path: &str) -> String {
    let p = norm(path);
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

pub fn protected(path: &str) -> bool {
    let p = norm(path);
    let depth = p.split('/').filter(|s| !s.is_empty()).count();
    if depth <= 1 {
        return true;
    }
    let system = ["/proc", "/sys", "/dev", "/run", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"];
    if system.iter().any(|s| p == *s || p.starts_with(&format!("{s}/"))) {
        return true;
    }
    if p.starts_with("/var/lib/") || p.split('/').any(|s| s == ".ssh") {
        return true;
    }
    matches!(parent(&p).as_str(), "/var" | "/var/lib" | "/home")
}

pub fn list_cmd(path: &str) -> String {
    let p = shell_quote(&norm(path));
    format!(
        "{SUDO}cd / ; $S du -x -k -a --max-depth=1 {p} 2>/dev/null | sort -rn | head -80; echo '@@@'; $S find {p} -mindepth 1 -maxdepth 1 -type d -printf '%f\\n' 2>/dev/null; echo '@@@'; df -k -P {p} 2>/dev/null | awk 'NR==2{{print $2\" \"$3}}'"
    )
}

pub fn parse_listing(path: &str, out: &str) -> Listing {
    let path = norm(path);
    let mut sections = out.split("@@@");
    let du = sections.next().unwrap_or("");
    let dirs: Vec<&str> = sections.next().unwrap_or("").lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let fs = sections.next().and_then(|s| {
        let mut it = s.split_whitespace();
        Some((it.next()?.parse::<u64>().ok()? * 1024, it.next()?.parse::<u64>().ok()? * 1024))
    });
    let mut l = Listing { path: path.clone(), fs, ..Default::default() };
    for line in du.lines() {
        let Some((kb, p)) = line.split_once('\t') else { continue };
        let Ok(kb) = kb.trim().parse::<u64>() else { continue };
        let p = norm(p);
        if p == path {
            l.total = kb * 1024;
            continue;
        }
        let name = p.rsplit('/').next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let dir = dirs.contains(&name.as_str());
        l.items.push(Item { name, bytes: kb * 1024, dir });
    }
    l.items.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    l
}

const HINTS_CMD: &str = r#"echo "journal $($S du -sk /var/log/journal 2>/dev/null | cut -f1)"
echo "oldlogs $($S find /var/log -type f \( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \) -printf '%s\n' 2>/dev/null | awk '{s+=$1} END {print int(s/1024)}')"
echo "apt $($S du -sk /var/cache/apt/archives 2>/dev/null | cut -f1)"
echo "coredump $($S du -sk /var/lib/systemd/coredump 2>/dev/null | cut -f1)"
echo "usercache $(du -sk ~/.cache 2>/dev/null | cut -f1)"
echo "npm $(du -sk ~/.npm/_cacache 2>/dev/null | cut -f1)"
if command -v docker >/dev/null 2>&1; then $S docker system df --format 'docker|{{.Type}}|{{.Reclaimable}}' 2>/dev/null; fi
true"#;

pub fn parse_hints(out: &str) -> Vec<Hint> {
    let mut v = vec![];
    let mut add = |title, detail, bytes: u64, command: &str, min: u64| {
        if bytes >= min {
            v.push(Hint { title, detail, bytes, command: format!("{SUDO}{command}") });
        }
    };
    const MB: u64 = 1024 * 1024;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("docker|") {
            let mut it = rest.split('|');
            let (kind, size) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let bytes = job::parse_human(size).unwrap_or(0);
            match kind {
                "Images" => add("Unused Docker images", "Images no container uses. Docker downloads them again if you need one.", bytes, "$S docker image prune -af", 100 * MB),
                "Build Cache" => add("Docker build cache", "Leftovers from building images.", bytes, "$S docker builder prune -af", 100 * MB),
                "Containers" => add("Stopped Docker containers", "Containers that are not running. Files stored inside them (not in volumes) are lost.", bytes, "$S docker container prune -f", 100 * MB),
                _ => {}
            }
            continue;
        }
        let Some((key, kb)) = line.split_once(' ') else { continue };
        let bytes = kb.trim().parse::<u64>().unwrap_or(0) * 1024;
        match key {
            "journal" => add("System journal", "Old system logs kept by journald. Burrow keeps the newest 200 MB.", bytes, "$S journalctl --vacuum-size=200M", 300 * MB),
            "oldlogs" => add("Old rotated logs", "Compressed and numbered log files in /var/log that nothing writes to any more.", bytes, r"$S find /var/log -type f \( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \) -delete", 50 * MB),
            "apt" => add("Downloaded packages", "Installers apt keeps after installing updates.", bytes, "$S apt-get clean", 50 * MB),
            "coredump" => add("Crash dumps", "Memory dumps of programs that crashed.", bytes, "$S sh -c 'rm -rf /var/lib/systemd/coredump/*'", 50 * MB),
            "usercache" => add("Your cache folder", "~/.cache: programs rebuild what they need.", bytes, "rm -rf ~/.cache/*", 100 * MB),
            "npm" => add("npm download cache", "npm downloads packages again when it needs them.", bytes, "npm cache clean --force", 100 * MB),
            _ => {}
        }
    }
    v.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    v
}

pub fn open(app: &mut App, host: &Host) {
    let mut v = DiskView { host: host.clone(), path: "/".into(), listing: Job::default(), hints: Job::default(), action: Job::default(), confirm: None, shown: None, message: None };
    load(&mut v, &app.shared.rt, &app.shared.ctx, &app.vault);
    load_hints(&v, &app.shared.rt, &app.shared.ctx, &app.vault);
    app.disk = Some(v);
}

fn load(v: &mut DiskView, rt: &tokio::runtime::Handle, ctx: &egui::Context, vault: &Vault) {
    let (host, vault, path) = (v.host.clone(), vault.clone(), v.path.clone());
    v.listing.start(rt, ctx, async move {
        let out = job::sh(&host, &vault, &list_cmd(&path), 180).await?;
        let l = parse_listing(&path, &out.stdout);
        if l.items.is_empty() && l.total == 0 {
            anyhow::bail!("Could not measure {path}. {}", out.stderr.lines().last().unwrap_or("It may not exist."));
        }
        Ok(l)
    });
}

fn load_hints(v: &DiskView, rt: &tokio::runtime::Handle, ctx: &egui::Context, vault: &Vault) {
    let (host, vault) = (v.host.clone(), vault.clone());
    v.hints.start(rt, ctx, async move {
        let out = job::sh(&host, &vault, &format!("{SUDO}{HINTS_CMD}"), 120).await?;
        Ok(parse_hints(&out.stdout))
    });
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.disk.take() else { return };
    let mut open = true;
    let (rt, vault) = (app.shared.rt.clone(), app.vault.clone());
    let mut go: Option<String> = None;
    let mut files_at: Option<String> = None;
    if let Some(Ok(l)) = v.listing.result() {
        v.shown = Some(l);
    }
    if let Some(r) = v.action.result() {
        v.action.reset();
        v.message = Some(match r {
            Ok(m) => (m, true),
            Err(e) => (e, false),
        });
        load(&mut v, &rt, ctx, &vault);
        load_hints(&v, &rt, ctx, &vault);
    }
    egui::Window::new(format!("{}  Disk usage on {}", icon::HARD_DRIVES, v.host.display_name()))
        .id(egui::Id::unique("disk-usage"))
        .open(&mut open)
        .pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center())
        .default_size([760.0_f32.min(ctx.content_rect().width() * 0.85), 600.0_f32.min(ctx.content_rect().height() * 0.78)])
        .max_height(ctx.content_rect().height() * 0.85)
        .min_width(480.0)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(v.path != "/", egui::Button::new(icon::ARROW_UP)).on_hover_text("Up one folder").clicked() {
                    go = Some(parent(&v.path));
                }
                let mut acc = String::new();
                if ui.link("/").clicked() {
                    go = Some("/".into());
                }
                for part in v.path.split('/').filter(|s| !s.is_empty()) {
                    acc = format!("{acc}/{part}");
                    if ui.link(format!("{part} /")).clicked() {
                        go = Some(acc.clone());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!v.listing.running(), egui::Button::new(format!("{}  Refresh", icon::ARROW_CLOCKWISE))).clicked() {
                        go = Some(v.path.clone());
                    }
                    if ui.button(format!("{}  Open in files", icon::FOLDER_OPEN)).clicked() {
                        files_at = Some(v.path.clone());
                    }
                });
            });
            if let Some(l) = &v.shown {
                if let Some((size, used)) = l.fs {
                    let frac = used as f32 / size.max(1) as f32;
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("This disk: {} of {} used ({:.0}%)", job::human(used), job::human(size), frac * 100.0)).size(12.5).color(if frac > 0.9 { pal::DANGER() } else { pal::MUTED() }));
                    });
                    ui.add(egui::ProgressBar::new(frac).desired_height(6.0));
                }
            }
            ui.add_space(6.0);
            hints_ui(ui, &mut v);
            ui.add_space(6.0);
            if v.listing.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("Measuring {}. On a big disk this can take a minute.", v.path)).color(pal::MUTED()));
                    if crate::ui::small_button(ui, "Stop").clicked() {
                        v.listing.cancel();
                    }
                });
            }
            if let Some(Err(e)) = v.listing.result() {
                ui.label(RichText::new(e).color(pal::DANGER()));
            }
            if let Some((m, ok)) = &v.message {
                ui.label(RichText::new(m).size(12.5).color(if *ok { pal::OK() } else { pal::DANGER() }));
            }
            let Some(l) = v.shown.clone() else { return };
            ui.label(RichText::new(format!("{} in {}", job::human(l.total), l.path)).strong().color(pal::TEXT()));
            let top = l.items.first().map(|i| i.bytes).unwrap_or(1).max(1);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width();
                for it in &l.items {
                    let (row, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), if it.dir { Sense::click() } else { Sense::hover() });
                    if resp.hovered() {
                        ui.painter().rect_filled(row, 6.0, pal::CARD_HOVER());
                    }
                    let frac = it.bytes as f32 / top as f32;
                    let bar = egui::Rect::from_min_size(egui::pos2(row.right() - 210.0, row.center().y - 4.0), Vec2::new(120.0, 8.0));
                    ui.painter().rect_filled(bar, 4.0, pal::LINE());
                    ui.painter().rect_filled(egui::Rect::from_min_size(bar.min, Vec2::new(120.0 * frac.max(0.01), 8.0)), 4.0, if frac > 0.5 { pal::WARN() } else { pal::ACCENT() });
                    let ic = if it.dir { icon::FOLDER } else { icon::FILE };
                    ui.painter().text(row.left_center() + Vec2::new(12.0, 0.0), egui::Align2::CENTER_CENTER, ic, egui::FontId::proportional(15.0), if it.dir { pal::ACCENT() } else { pal::MUTED() });
                    let clip = egui::Rect::from_min_max(row.min, egui::pos2(bar.left() - 8.0, row.max.y)).intersect(ui.clip_rect());
                    ui.painter().with_clip_rect(clip).text(row.left_center() + Vec2::new(28.0, 0.0), egui::Align2::LEFT_CENTER, &it.name, egui::FontId::proportional(13.5), pal::TEXT());
                    ui.painter().text(row.right_center() - Vec2::new(8.0, 0.0), egui::Align2::RIGHT_CENTER, job::human(it.bytes), egui::FontId::monospace(12.5), pal::TEXT());
                    let full = format!("{}/{}", l.path.trim_end_matches('/'), it.name);
                    if resp.clicked() && it.dir {
                        go = Some(full.clone());
                    }
                    crate::ui::context_menu(&resp, |ui| {
                        if ui.button(format!("{}  Open in files", icon::FOLDER_OPEN)).clicked() {
                            files_at = Some(if it.dir { full.clone() } else { l.path.clone() });
                            ui.close();
                        }
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(full.clone());
                            ui.close();
                        }
                        let blocked = protected(&full);
                        let del = ui.add_enabled(!blocked, egui::Button::new(RichText::new(format!("{}  Delete...", icon::TRASH)).color(pal::DANGER())));
                        let del = if blocked { del.on_disabled_hover_text("Burrow does not delete system folders from here") } else { del };
                        if del.clicked() {
                            v.confirm = Some((format!("Delete {full} ({})?", job::human(it.bytes)), format!("{SUDO}$S rm -rf -- {}", shell_quote(&full))));
                            ui.close();
                        }
                    });
                }
                if l.items.is_empty() {
                    ui.label(RichText::new("This folder is empty.").color(pal::MUTED()));
                }
            });
        });
    if let Some((title, cmd)) = v.confirm.clone() {
        let mut answer = None;
        crate::changes_page::modal(ctx, "disk-clean-up", |ui| {
            kit::heading(ui, "Clean up");
            ui.add_space(4.0);
            ui.label(RichText::new(&title).strong().color(pal::TEXT()));
            ui.add_space(4.0);
            ui.label(RichText::new("This can't be undone. Burrow runs:").size(12.5).color(pal::MUTED()));
            ui.label(RichText::new(cmd.strip_prefix(SUDO).unwrap_or(&cmd).replace("$S ", "sudo ")).monospace().size(12.0).color(pal::TEXT()));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(kit::danger_button("Clean up")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(true) => {
                v.confirm = None;
                v.message = None;
                let (host, vault2) = (v.host.clone(), vault.clone());
                v.action.start(&rt, ctx, async move {
                    let before = job::sh(&host, &vault2, "df -k -P / | awk 'NR==2{print $4}'", 30).await.ok().and_then(|r| r.stdout.trim().parse::<u64>().ok());
                    job::sh_ok(&host, &vault2, &cmd, 600).await?;
                    let after = job::sh(&host, &vault2, "df -k -P / | awk 'NR==2{print $4}'", 30).await.ok().and_then(|r| r.stdout.trim().parse::<u64>().ok());
                    Ok(match (before, after) {
                        (Some(b), Some(a)) if a > b => format!("Done. {} more free.", job::human((a - b) * 1024)),
                        _ => "Done.".to_string(),
                    })
                });
            }
            Some(false) => v.confirm = None,
            None => {}
        }
    }
    if v.action.running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }
    if let Some(p) = go {
        v.path = norm(&p);
        v.message = None;
        load(&mut v, &rt, ctx, &vault);
    }
    let host = v.host.clone();
    if open {
        app.disk = Some(v);
    } else {
        v.listing.cancel();
        v.hints.cancel();
        v.action.cancel();
    }
    if let Some(p) = files_at {
        app.open_sftp_at(Some(&host), Some(p), vec![]);
    }
}

fn hints_ui(ui: &mut egui::Ui, v: &mut DiskView) {
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}  Space you can get back", icon::BROOM)).strong().color(pal::TEXT()));
            if v.hints.running() || v.action.running() {
                ui.spinner();
            }
        });
        match v.hints.result() {
            None => {
                ui.label(RichText::new("Looking at logs, caches and Docker...").size(12.5).color(pal::MUTED()));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(12.5).color(pal::DANGER()));
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.label(RichText::new("Nothing big to clean up: logs, caches and Docker look tidy.").size(12.5).color(pal::MUTED()));
            }
            Some(Ok(list)) => {
                let max_h = (ui.available_height() * 0.35).clamp(64.0, 180.0);
                egui::ScrollArea::vertical().id_salt("disk-hints").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                    for h in list {
                        ui.horizontal(|ui| {
                            ui.add_sized([86.0, 18.0], egui::Label::new(RichText::new(job::human(h.bytes)).monospace().strong().color(pal::WARN())));
                            ui.vertical(|ui| {
                                ui.label(RichText::new(h.title).color(pal::TEXT()));
                                ui.label(RichText::new(h.detail).size(11.5).color(pal::MUTED()));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(!v.action.running(), egui::Button::new("Clean up")).clicked() {
                                    v.confirm = Some((format!("{} ({})", h.title, job::human(h.bytes)), h.command.clone()));
                                }
                            });
                        });
                    }
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_du_output() {
        let out = "5242880\t/var\n4194304\t/var/lib\n1024\t/var/log\n8\t/var/big.iso\n@@@\nlib\nlog\n@@@\n41943040 20971520\n";
        let l = parse_listing("/var/", out);
        assert_eq!(l.total, 5242880 * 1024);
        assert_eq!(l.items[0], Item { name: "lib".into(), bytes: 4194304 * 1024, dir: true });
        assert!(!l.items[2].dir);
        assert_eq!(l.fs, Some((41943040 * 1024, 20971520 * 1024)));
    }

    #[test]
    fn keeps_system_folders_safe() {
        assert!(protected("/"));
        assert!(protected("/var"));
        assert!(protected("/etc/nginx"));
        assert!(protected("/var/lib/docker"));
        assert!(protected("/home/deploy"));
        assert!(!protected("/var/log/nginx"));
        assert!(!protected("/home/deploy/old-backups"));
        assert!(protected("/var/lib/postgresql/16/main"));
        assert!(protected("/home/deploy/.ssh"));
        assert!(protected("/root/.ssh/authorized_keys"));
        assert_eq!(parent("/var/log/"), "/var");
        assert_eq!(norm("/a/./b/../c"), "/a/c");
    }

    #[test]
    fn suggests_cleanups() {
        let out = "journal 2097152\noldlogs 10\napt 204800\nusercache 0\ndocker|Images|1.2GB (60%)\ndocker|Local Volumes|5GB (100%)\n";
        let h = parse_hints(out);
        assert_eq!(h.iter().map(|x| x.title).collect::<Vec<_>>(), ["System journal", "Unused Docker images", "Downloaded packages"]);
        assert!(h[0].command.contains("journalctl --vacuum-size=200M"));
    }
}
