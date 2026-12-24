use crate::app::App;
use crate::lan_sync::{self, Peer};
use crate::model::SyncMode;
use crate::ui::{self as kit, pal};
use egui::RichText;
use egui_phosphor::regular as icon;
use std::time::Duration;

#[derive(Default)]
pub struct SyncUi {
    pub show_password: bool,
    pub new_address: String,
    pub address_error: Option<String>,
}

fn ago(t: i64) -> String {
    let s = (crate::clock::unix() - t).max(0);
    match s {
        s if s < 10 => "just now".into(),
        s if s < 60 => format!("{s}s ago"),
        s if s < 3600 => format!("{}m ago", s / 60),
        _ => crate::clock::text_of(t, "%H:%M"),
    }
}

pub fn card(app: &mut App, ui: &mut egui::Ui) {
    let mut changed = false;
    let mut sync_one: Option<Peer> = None;
    let mut sync_all = false;
    let mut scan = false;
    let mut wider = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Sync with your other computers");
        ui.label(RichText::new("Burrows on the same network find each other and keep servers, passwords, keys, snippets, tunnels, apps and settings the same. Everything goes straight between your computers, encrypted with the sync password, never through the internet.").size(12.0).color(pal::MUTED()));
        ui.add_space(8.0);
        let s = &mut app.vault.settings.sync;
        changed |= ui.checkbox(&mut s.enabled, "Sync with other Burrows on this network").changed();
        if !s.enabled {
            return;
        }
        ui.add_space(6.0);
        egui::Grid::new("sync-grid").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label("Sync password");
            ui.horizontal(|ui| {
                changed |= ui.add(kit::field(&mut s.password).password(!app.pages.sync_ui.show_password).hint_text(format!("at least {} characters", crate::lan_sync::MIN_PASSWORD)).desired_width(240.0)).changed();
                let eye = if app.pages.sync_ui.show_password { icon::EYE_SLASH } else { icon::EYE };
                if ui.button(eye).on_hover_text("Show or hide").clicked() {
                    app.pages.sync_ui.show_password = !app.pages.sync_ui.show_password;
                }
            });
            ui.end_row();
            ui.label("");
            let short = s.password.chars().count() < crate::lan_sync::MIN_PASSWORD;
            ui.label(RichText::new(if short { format!("Use at least {} characters. Every computer needs the same password.", crate::lan_sync::MIN_PASSWORD) } else { "Every computer needs this same password.".to_string() }).size(12.0).color(if short { pal::WARN() } else { pal::MUTED() }));
            ui.end_row();
            ui.label("This computer");
            ui.vertical(|ui| {
                for m in SyncMode::ALL {
                    changed |= ui.radio_value(&mut s.mode, m, m.label()).changed();
                }
            });
            ui.end_row();
            ui.label("When");
            ui.vertical(|ui| {
                changed |= ui.radio_value(&mut s.auto, false, "When I click Sync now").changed();
                let resp = ui.add_enabled(s.mode.accepts(), egui::RadioButton::new(s.auto, "Automatically when Burrow starts"));
                if resp.clicked() {
                    s.auto = true;
                    changed = true;
                }
                if !s.mode.accepts() {
                    resp.on_disabled_hover_text("A computer that only sends has nothing to pick up when it starts");
                }
            });
            ui.end_row();
        });
        ui.add_space(4.0);
        ui.label(RichText::new(match s.mode {
            SyncMode::TwoWay => "Takes newer changes from the others and gives them yours. Edits and deletions travel both ways; if both sides changed the same thing, the later edit wins.",
            SyncMode::Receive => "Takes changes from the others but never gives them anything. If the same server or snippet is different here, their version wins. Good for a laptop that should follow your main computer.",
            SyncMode::Send => "Gives your data to the others but never takes theirs. If they have a different version of the same thing, yours wins. Good for the computer where you keep everything up to date.",
        }).size(12.0).color(pal::MUTED()));
        ui.add_space(10.0);
        let hub = app.sync.clone();
        let (ready, deriving, scanning, wide, error, busy, last, bad, port, local_ip, wrong, unreachable, other_version) = {
            let g = hub.inner.lock();
            let recent = |want: bool| g.refused.values().filter(|(_, at, w)| *w == want && at.elapsed() < Duration::from_secs(90)).count();
            (g.me.is_some(), g.deriving, g.scanning, g.wide, g.error.clone(), g.busy.clone(), g.last.clone(), g.bad_addresses.clone(), g.port, g.local_ip, recent(true), recent(false), g.other_version)
        };
        let peers = hub.peers();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Computers found").strong().color(pal::TEXT()));
            if scanning || deriving {
                ui.spinner();
                let what = if deriving {
                    "preparing the password"
                } else if wide {
                    "nothing nearby, looking behind other routers"
                } else {
                    "looking around the network"
                };
                ui.label(RichText::new(what).size(12.0).color(pal::MUTED()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let usable = peers.iter().filter(|p| lan_sync::can_sync(s.mode, p)).count();
                if ui.add_enabled(ready && usable > 0 && busy.is_empty(), kit::primary_button(&format!("{}  Sync now", icon::ARROWS_CLOCKWISE))).clicked() {
                    sync_all = true;
                }
                if ui.add_enabled(ready && !scanning, egui::Button::new(format!("{}  Look again", icon::MAGNIFYING_GLASS))).on_hover_text("Checks every address on this network").clicked() {
                    scan = true;
                }
            });
        });
        if let Some(e) = &error {
            ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
        }
        ui.add_space(4.0);
        if peers.is_empty() {
            let text = if !ready && !deriving {
                "Set a sync password to start."
            } else {
                "No other Burrow found yet. Turn sync on there too, with the same password. If it still does not show up, add its address below."
            };
            ui.label(RichText::new(text).size(12.5).color(pal::MUTED()));
        }
        if wrong > 0 {
            ui.label(RichText::new(format!("{wrong} other Burrow{} on this network {} a different sync password.", if wrong == 1 { "" } else { "s" }, if wrong == 1 { "uses" } else { "use" })).size(12.0).color(pal::WARN()));
        }
        if other_version {
            ui.label(RichText::new("Another computer on this network has a Burrow version that syncs differently. Update Burrow on every computer.").size(12.0).color(pal::WARN()));
        }
        if unreachable > 0 {
            ui.label(RichText::new(format!("{unreachable} other Burrow{} could not be reached. A firewall may be blocking Burrow there.", if unreachable == 1 { "" } else { "s" })).size(12.0).color(pal::WARN()));
        }
        for p in &peers {
            egui::Frame::new().fill(pal::PANEL2()).corner_radius(8.0).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::DESKTOP).size(18.0).color(pal::ACCENT()));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(&p.name).strong().color(pal::TEXT()));
                        let mut line = format!("{} · {}", p.addr.ip(), p.mode.short());
                        if let Some((t, ok, at)) = last.get(&p.id) {
                            line = format!("{line} · {} {}", ago(*at), t);
                            ui.label(RichText::new(line).size(11.5).color(if *ok { pal::MUTED() } else { pal::DANGER() }));
                        } else {
                            ui.label(RichText::new(line).size(11.5).color(pal::MUTED()));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if busy.contains(&p.id) {
                            ui.spinner();
                        } else if lan_sync::can_sync(s.mode, p) {
                            if ui.button("Sync").clicked() {
                                sync_one = Some(p.clone());
                            }
                        } else {
                            ui.label(RichText::new("modes do not match").size(11.5).color(pal::MUTED())).on_hover_text("For example, two computers that both only send, or both only receive, have nothing to exchange.");
                        }
                    });
                });
            });
            ui.add_space(4.0);
        }
        ui.add_space(8.0);
        ui.collapsing(RichText::new("Computers behind another router").size(12.5), |ui| {
            ui.label(RichText::new("Burrow finds computers connected to the same router by itself. The button below also looks behind the routers between this computer and the internet and on common home networks, and adds what it finds here. A computer behind a second router can reach your main network, but not the other way around, so let that computer do the looking. If a computer still does not show up, add its address, or a whole network like 192.168.1.0/24.").size(12.0).color(pal::MUTED()));
            if ui.add_enabled(ready && !scanning && peers.is_empty(), egui::Button::new("Search other networks too")).on_hover_text("Asks up to 19 common home networks for Burrow and sends a ping to 1.1.1.1 to find the routers. In a company network this can set off an alarm, so ask first.").clicked() {
                wider = true;
            }
            if let Some(ip) = local_ip {
                ui.label(RichText::new(format!("This computer is {ip}, listening on port {}.", if port == 0 { lan_sync::PORT } else { port })).size(12.0).color(pal::MUTED()));
            }
            ui.add_space(4.0);
            let mut remove = None;
            for (i, a) in s.addresses.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(a).monospace().size(12.5));
                    if crate::ui::small_button(ui, icon::X).on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.addresses.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                let r = ui.add(kit::field(&mut app.pages.sync_ui.new_address).hint_text("192.168.1.20 or 192.168.1.0/24").desired_width(220.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Add").clicked() || enter {
                    let a = app.pages.sync_ui.new_address.trim().to_string();
                    match lan_sync::parse_target(&a) {
                        Ok(_) if !s.addresses.contains(&a) => {
                            s.addresses.push(a);
                            app.pages.sync_ui.new_address.clear();
                            app.pages.sync_ui.address_error = None;
                            changed = true;
                            scan = true;
                        }
                        Ok(_) => app.pages.sync_ui.new_address.clear(),
                        Err(e) => app.pages.sync_ui.address_error = Some(e.to_string()),
                    }
                }
            });
            for e in app.pages.sync_ui.address_error.iter().chain(bad.iter()) {
                ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
            }
        });
        ui.add_space(2.0);
        ui.label(RichText::new("Agent permissions, agent chat, the editor, backup schedules and these sync settings stay on each computer. Burrow keeps a copy of its data before every sync that changes something. The first time Windows may ask to let Burrow use the network: allow it for private networks.").size(11.5).color(pal::MUTED()));
    });
    if changed {
        app.dirty = true;
        app.pages.settings_saved_at = Some(std::time::Instant::now());
    }
    if scan || wider {
        let addrs = app.vault.settings.sync.addresses.clone();
        app.sync.scan(&app.shared.rt, &app.shared.ctx, &addrs, true, wider);
    }
    if sync_all {
        let n = lan_sync::sync_all(app);
        if n == 0 {
            app.toast("No computer to sync with", false);
        }
    }
    if let Some(p) = sync_one {
        lan_sync::sync_with(app, &p);
    }
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}
