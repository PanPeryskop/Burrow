use crate::app::{App, Page};
use crate::inventory::{self, Change, Kind, Snapshot};
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Default)]
pub struct InventoryState {
    pub host: String,
    pub compare: Option<usize>,
    pub filter: String,
    pub(crate) history: Option<(String, Vec<Snapshot>)>,
    other: Option<(String, Option<Snapshot>)>,
    scan: Arc<Mutex<Scan>>,
}

#[derive(Default)]
struct Scan {
    running: Option<String>,
    done: Option<(String, Result<(), String>)>,
}

pub fn open_for(app: &mut App, host_id: &str) {
    app.active = 0;
    app.page = Page::Inventory;
    app.pages.inventory.host = host_id.to_string();
    app.pages.inventory.compare = None;
}

fn start_scan(app: &App, host: &Host) {
    let scan = app.pages.inventory.scan.clone();
    {
        let mut s = scan.lock();
        if s.running.is_some() {
            return;
        }
        s.running = Some(host.id.clone());
    }
    let (host, vault, ctx) = (host.clone(), app.vault.clone(), app.shared.ctx.clone());
    app.shared.rt.spawn(async move {
        let r = inventory::scan(&host, &vault).await.map(|_| ()).map_err(|e| e.to_string());
        let mut s = scan.lock();
        s.running = None;
        s.done = Some((host.id.clone(), r));
        ctx.request_repaint();
    });
}

fn change_icon(k: Kind) -> (&'static str, egui::Color32) {
    match k {
        Kind::Added => ("+", pal::OK()),
        Kind::Removed => ("-", pal::DANGER()),
        Kind::Changed => ("~", pal::WARN()),
    }
}

fn section(ui: &mut egui::Ui, id: &str, title: String, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong().color(pal::TEXT())).id_salt(id).default_open(open).show(ui, |ui| {
        ui.add_space(2.0);
        add(ui);
        ui.add_space(4.0);
    });
}

fn change_list(ui: &mut egui::Ui, changes: &[Change]) {
    let mut area = "";
    for c in changes {
        if c.area != area {
            area = c.area;
            ui.add_space(4.0);
            ui.label(RichText::new(area).size(12.0).strong().color(pal::MUTED()));
        }
        let (sym, color) = change_icon(c.kind);
        ui.horizontal(|ui| {
            ui.label(RichText::new(sym).monospace().strong().color(color));
            ui.label(RichText::new(&c.text).monospace().size(12.0).color(pal::TEXT()));
        });
    }
}

fn versus_card(st: &mut InventoryState, ui: &mut egui::Ui, hosts: &[Host], host: &Host, cur: &Snapshot) {
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let chosen = st.other.as_ref().and_then(|(id, _)| hosts.iter().find(|h| h.id == *id)).filter(|h| h.id != host.id).cloned();
        ui.horizontal(|ui| {
            kit::heading(ui, "Compare with another server");
            egui::ComboBox::from_id_salt("inventory-other").selected_text(chosen.as_ref().map_or("Pick a server".into(), |h| h.display_name())).show_ui(ui, |ui| {
                for h in hosts.iter().filter(|h| h.id != host.id) {
                    if ui.selectable_label(chosen.as_ref().is_some_and(|c| c.id == h.id), h.display_name()).clicked() {
                        st.other = Some((h.id.clone(), inventory::load(&h.id).pop()));
                    }
                }
            });
            if chosen.is_some() && ui.button("Clear").clicked() {
                st.other = None;
            }
        });
        let Some(h) = chosen else { return };
        match st.other.as_ref().and_then(|o| o.1.as_ref()) {
            None => {
                ui.label(RichText::new(format!("{} was not scanned yet. Pick it above and click Scan now.", h.display_name())).size(12.5).color(pal::WARN()));
            }
            Some(other) => {
                ui.label(RichText::new(format!("Scans from {} and {}. The sign + is only on {}, - is only on {}, ~ differs (first {}, then {}).", crate::changes_page::when(&cur.at), crate::changes_page::when(&other.at), h.display_name(), host.display_name(), host.display_name(), h.display_name())).size(12.0).color(pal::MUTED()));
                let found = inventory::versus(cur, other);
                if found.is_empty() {
                    ui.label(RichText::new(format!("{}  No differences.", icon::CHECK)).color(pal::OK()));
                }
                egui::ScrollArea::vertical().id_salt("inventory-versus").max_height(320.0).auto_shrink([false, true]).show(ui, |ui| change_list(ui, &found));
            }
        }
    });
}

fn boxed_list(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt(id).max_height(260.0).auto_shrink([false, true]).show(ui, add);
    });
}

fn mono_list(ui: &mut egui::Ui, id: &str, items: &[String], empty: &str) {
    if items.is_empty() {
        ui.label(RichText::new(empty).size(12.5).color(pal::MUTED()));
        return;
    }
    boxed_list(ui, id, |ui| {
        for i in items {
            ui.label(RichText::new(i).monospace().size(12.0).color(pal::TEXT()));
        }
    });
}

fn ports_table(ui: &mut egui::Ui, ports: &[String]) {
    if ports.is_empty() {
        ui.label(RichText::new("Nothing listens, or Burrow could not read it.").size(12.5).color(pal::MUTED()));
        return;
    }
    boxed_list(ui, "inv-ports-box", |ui| {
        egui::Grid::new("inv-ports-grid").num_columns(3).spacing([28.0, 4.0]).show(ui, |ui| {
            for h in ["Protocol", "Address", "Program"] {
                ui.label(RichText::new(h).size(11.5).color(pal::MUTED()));
            }
            ui.end_row();
            for line in ports {
                let mut parts = line.splitn(3, ' ');
                let proto = parts.next().unwrap_or("");
                let addr = parts.next().unwrap_or("");
                let prog = parts.next().unwrap_or("");
                let public = addr.starts_with("0.0.0.0") || addr.starts_with('*') || addr.starts_with("[::]");
                ui.label(RichText::new(proto).monospace().size(12.0).color(pal::MUTED()));
                ui.label(RichText::new(addr).monospace().size(12.0).color(if public { pal::TEXT() } else { pal::MUTED() })).on_hover_text(if public { "Reachable from other machines (unless a firewall blocks it)" } else { "Only reachable from the server itself" });
                ui.label(RichText::new(if prog.is_empty() { "-" } else { prog }).monospace().size(12.0).color(pal::ACCENT()));
                ui.end_row();
            }
        });
    });
}

fn disk_bar(ui: &mut egui::Ui, mount: &str, used: u32, size: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(120.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(120.0);
            ui.add(egui::Label::new(RichText::new(mount).monospace().size(12.0).color(pal::TEXT())).truncate());
        });
        let (r, _) = ui.allocate_exact_size(Vec2::new(220.0, 10.0), egui::Sense::hover());
        let color = if used >= 90 { pal::DANGER() } else if used >= 75 { pal::WARN() } else { pal::ACCENT() };
        ui.painter().rect_filled(r, 5.0, pal::MUTED().gamma_multiply(0.25));
        let fill = egui::Rect::from_min_size(r.min, Vec2::new(r.width() * (used.min(100) as f32 / 100.0), r.height()));
        ui.painter().rect_filled(fill, 5.0, color);
        ui.label(RichText::new(format!("{used}% of {size}")).size(12.0).color(pal::MUTED()));
    });
}

pub fn inventory_page(app: &mut App, ui: &mut egui::Ui) {
    let hosts: Vec<Host> = app.vault.hosts.clone();
    crate::pages::head(app, ui, "A snapshot of what is on a server: services, open ports, scheduled tasks, users, packages, certificates and disks. Scan again later to see exactly what changed. Kept on this computer only.", |_, _| {});
    if hosts.is_empty() {
        ui.label(RichText::new("Add a server first.").color(pal::MUTED()));
        return;
    }
    if !hosts.iter().any(|h| h.id == app.pages.inventory.host) {
        app.pages.inventory.host = hosts[0].id.clone();
    }
    let host = hosts.iter().find(|h| h.id == app.pages.inventory.host).cloned().unwrap_or_else(|| hosts[0].clone());
    let (running, done) = {
        let mut s = app.pages.inventory.scan.lock();
        (s.running.clone(), s.done.take())
    };
    if let Some((hid, r)) = done {
        app.pages.inventory.history = None;
        app.pages.inventory.other = None;
        app.pages.inventory.compare = None;
        match r {
            Ok(()) => app.toast("Scan finished", true),
            Err(e) => app.toast(format!("Scan failed: {e}"), false),
        }
        let _ = hid;
    }
    if app.pages.inventory.history.as_ref().is_none_or(|(h, _)| *h != host.id) {
        app.pages.inventory.history = Some((host.id.clone(), inventory::load(&host.id)));
    }
    let history = app.pages.inventory.history.as_ref().map(|(_, v)| v.clone()).unwrap_or_default();
    let busy = running.is_some();
    if busy {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }
    let mut pick = host.id.clone();
    let mut scan = false;
    let mut forget = false;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("inventory-host").width(220.0).selected_text(format!("{}  {}", icon::HARD_DRIVES, host.display_name())).show_ui(ui, |ui| {
            for h in &hosts {
                ui.selectable_value(&mut pick, h.id.clone(), h.display_name());
            }
        }).response.on_hover_text("Server");
        if ui.add_enabled(!busy, kit::primary_button(&format!("{}  Scan now", icon::MAGNIFYING_GLASS))).clicked() {
            scan = true;
        }
        if busy {
            ui.spinner();
            ui.label(RichText::new("Scanning, this takes a few seconds").size(12.5).color(pal::MUTED()));
        } else if let Some(last) = history.last() {
            ui.label(RichText::new(format!("Last scan {} · {} kept", crate::changes_page::when(&last.at), history.len())).size(12.5).color(pal::MUTED()));
        }
        if !history.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("Forget scans").color(pal::DANGER()))).on_hover_text("Delete the saved scans of this server from this computer").clicked() {
                    forget = true;
                }
            });
        }
    });
    if pick != host.id {
        app.pages.inventory.host = pick;
        app.pages.inventory.compare = None;
        return;
    }
    if scan {
        start_scan(app, &host);
    }
    if forget {
        app.confirm = Some(crate::confirm::Ask::new(
            format!("Forget scans of {}?", host.display_name()),
            "Deletes the saved snapshots on this computer. Nothing changes on the server.",
            "Forget scans",
            crate::confirm::Act::ForgetScans(host.id.clone()),
        ));
    }
    let Some(cur) = history.last().cloned() else {
        ui.add_space(20.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icon::CLIPBOARD_TEXT).size(32.0).color(pal::MUTED()));
                ui.label(RichText::new("No scans of this server yet").strong().size(15.0).color(pal::TEXT()));
                ui.label(RichText::new("Click Scan now. Nothing is installed on the server: Burrow just reads it over SSH.").color(pal::MUTED()));
            });
            ui.add_space(14.0);
        });
        return;
    };
    ui.add_space(10.0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let before = ui.spacing().item_spacing;
        let stats = [
            ("System", if cur.os.is_empty() { "unknown".into() } else { cur.os.clone() }),
            ("Kernel", cur.kernel.clone()),
            ("Uptime", cur.uptime.trim_start_matches("up ").to_string()),
            ("Open ports", cur.ports.len().to_string()),
            ("Services", cur.services.len().to_string()),
            ("Packages", cur.packages.len().to_string()),
        ];
        let room = ui.available_width();
        let columns = if room > 860.0 { 6 } else if room > 500.0 { 3 } else { 2 };
        let width = ((room - 10.0 * (columns - 1) as f32) / columns as f32).floor();
        let stroke = if pal::STRONG() { egui::Stroke::new(1.0, pal::LINE()) } else { egui::Stroke::NONE };
        ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
        for row in stats.chunks(columns) {
            ui.horizontal(|ui| {
                for (label, value) in row {
                    egui::Frame::new().fill(pal::CARD()).stroke(stroke).corner_radius(10.0).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((width - 28.0).max(70.0));
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(*label).size(11.5).color(pal::MUTED()));
                            ui.add(egui::Label::new(RichText::new(value).strong().size(15.0).color(pal::TEXT())).truncate());
                        });
                    });
                }
            });
        }
        ui.spacing_mut().item_spacing = before;
        ui.add_space(12.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let earlier: Vec<(usize, &Snapshot)> = history.iter().enumerate().take(history.len() - 1).collect();
            if earlier.is_empty() {
                kit::heading(ui, "What changed");
                ui.label(RichText::new("This is the first scan. Scan again later and Burrow shows what changed in between.").size(12.5).color(pal::MUTED()));
                return;
            }
            let idx = app.pages.inventory.compare.filter(|i| *i < history.len() - 1).unwrap_or(history.len() - 2);
            ui.horizontal(|ui| {
                kit::heading(ui, "What changed since");
                let mut pick = idx;
                egui::ComboBox::from_id_salt("inventory-compare").selected_text(crate::changes_page::when(&history[idx].at)).show_ui(ui, |ui| {
                    for (i, s) in earlier.iter().rev() {
                        ui.selectable_value(&mut pick, *i, crate::changes_page::when(&s.at));
                    }
                });
                if pick != idx {
                    app.pages.inventory.compare = Some(pick);
                }
            });
            let changes: Vec<Change> = inventory::diff(&history[idx], &cur);
            if changes.is_empty() {
                ui.label(RichText::new(format!("{}  Nothing changed.", icon::CHECK)).color(pal::OK()));
                return;
            }
            change_list(ui, &changes);
        });
        if hosts.len() > 1 {
            ui.add_space(12.0);
            versus_card(&mut app.pages.inventory, ui, &hosts, &host, &cur);
        }
        ui.add_space(12.0);
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            kit::heading(ui, "Current state");
            section(ui, "inv-ports", format!("Listening ports · {}", cur.ports.len()), true, |ui| ports_table(ui, &cur.ports));
            section(ui, "inv-services", format!("Running services · {}", cur.services.len()), false, |ui| mono_list(ui, "inv-services-box", &cur.services, "No systemd services found."));
            section(ui, "inv-cron", format!("Scheduled tasks · {}", cur.cron.len()), false, |ui| mono_list(ui, "inv-cron-box", &cur.cron, "No cron jobs or timers."));
            section(ui, "inv-users", format!("Users · {}", cur.users.len()), false, |ui| mono_list(ui, "inv-users-box", &cur.users, "No users found."));
            section(ui, "inv-disks", format!("Disks · {}", cur.disks.len()), true, |ui| {
                for (mount, used, size) in &cur.disks {
                    disk_bar(ui, mount, *used, size);
                }
            });
            section(ui, "inv-certs", format!("Certificates · {}", cur.certs.len()), true, |ui| {
                if cur.certs.is_empty() {
                    ui.label(RichText::new("No Let's Encrypt or Caddy certificates found.").size(12.5).color(pal::MUTED()));
                }
                for (name, exp) in &cur.certs {
                    let days = inventory::cert_days(exp);
                    let (text, color) = match days {
                        Some(d) if d < 0 => (format!("expired {} days ago", -d), pal::DANGER()),
                        Some(d) if d < 14 => (format!("expires in {d} days"), pal::DANGER()),
                        Some(d) if d < 30 => (format!("expires in {d} days"), pal::WARN()),
                        Some(d) => (format!("{d} days left"), pal::OK()),
                        None => (exp.clone(), pal::MUTED()),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).monospace().size(12.0).color(pal::TEXT()));
                        ui.label(RichText::new(text).size(12.0).color(color));
                    });
                }
            });
            section(ui, "inv-containers", format!("Containers · {}", cur.containers.len()), false, |ui| mono_list(ui, "inv-containers-box", &cur.containers, "No running containers."));
            section(ui, "inv-pm2", format!("pm2 · {}", cur.pm2.len()), false, |ui| mono_list(ui, "inv-pm2-box", &cur.pm2, "Nothing runs under pm2."));
            section(ui, "inv-packages", format!("Packages · {}", cur.packages.len()), false, |ui| {
                ui.add(kit::field(&mut app.pages.inventory.filter).hint_text(format!("{}  Filter packages", icon::MAGNIFYING_GLASS)).desired_width(240.0));
                let f = app.pages.inventory.filter.to_lowercase();
                let shown: Vec<String> = cur.packages.iter().filter(|(n, _)| f.is_empty() || n.to_lowercase().contains(&f)).take(400).map(|(n, v)| format!("{n}  {v}")).collect();
                ui.add_space(4.0);
                mono_list(ui, "inv-packages-box", &shown, "No packages match.");
            });
        });
    });
}

pub fn summary(snap: &Snapshot, prev: Option<&Snapshot>) -> serde_json::Value {
    let changes: Vec<serde_json::Value> = prev
        .map(|p| inventory::diff(p, snap))
        .unwrap_or_default()
        .into_iter()
        .map(|c| serde_json::json!({"area": c.area, "change": match c.kind { Kind::Added => "added", Kind::Removed => "removed", Kind::Changed => "changed" }, "what": c.text}))
        .collect();
    serde_json::json!({
        "scanned_at": snap.at,
        "os": snap.os, "kernel": snap.kernel, "uptime": snap.uptime,
        "listening_ports": snap.ports, "running_services": snap.services, "scheduled_tasks": snap.cron,
        "users": snap.users, "disks": snap.disks.iter().map(|(m, u, s)| serde_json::json!({"mount": m, "used_percent": u, "size": s})).collect::<Vec<_>>(),
        "certificates": snap.certs.iter().map(|(n, e)| serde_json::json!({"name": n, "expires": e, "days_left": inventory::cert_days(e)})).collect::<Vec<_>>(),
        "containers": snap.containers, "pm2": snap.pm2, "package_count": snap.packages.len(),
        "changes_since_previous_scan": if prev.is_some() { serde_json::json!(changes) } else { serde_json::json!("first scan") },
        "previous_scan_at": prev.map(|p| p.at.clone()),
    })
}
