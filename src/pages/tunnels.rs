use super::*;

pub(super) fn forwarding_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Tunnels (port forwarding) let you reach services on or behind a server as if they ran on this computer, or the other way round.", |app, ui| {
        if ui.add(kit::primary_button("+ New tunnel")).clicked() {
            app.pages.fwd_edit = Some((PortForward { host_id: kit::only_server(&app.vault.hosts), ..Default::default() }, true));
        }
    });
    let mut remove = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.pages.fwd_edit.as_ref().is_some_and(|e| e.1) {
            tunnel_form(app, ui);
        }
        if app.vault.forwards.is_empty() {
            ui.label(RichText::new("No tunnels yet. Example: listen on 127.0.0.1:5433 → 127.0.0.1:5432 through your database server.").color(pal::MUTED()));
        }
        for f in app.vault.forwards.clone() {
            if app.pages.fwd_edit.as_ref().is_some_and(|e| !e.1 && e.0.id == f.id) {
                tunnel_form(app, ui);
                continue;
            }
            let status = app.shared.forward_status(&f.id);
            let running = status.as_ref().map(|s| s.0).unwrap_or(false);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E0A0}", if running { pal::OK() } else { pal::CARD_HOVER() }, 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 230.0).max(140.0));
                        let server = app.vault.host_by_id(&f.host_id).cloned();
                        let host = server.as_ref().map(|h| h.display_name()).unwrap_or_else(|| "(no server)".into());
                        ui.label(RichText::new(format!("{} · {}", f.name, f.kind.label())).strong().color(pal::TEXT()));
                        ui.label(RichText::new(format!("{} via {host}", f.describe())).size(12.0).color(pal::MUTED()));
                        if open_to_network(&f.bind_address) {
                            ui.label(RichText::new(if f.kind == ForwardKind::Remote { "Open to everyone who can reach the server".to_string() } else { format!("Open to your whole network{}", network_place(&f).filter(|_| !running).map(|p| format!(" at {p}")).unwrap_or_default()) }).size(12.0).color(pal::WARN()));
                        }
                        if let Some((_, st, n)) = &status {
                            let c = if st.starts_with("Failed") { pal::DANGER() } else if running { pal::OK() } else { pal::MUTED() };
                            ui.label(RichText::new(format!("{st}{}", if running { format!(" · {n} open connection(s)") } else { String::new() })).size(12.0).color(c));
                            if running {
                                for place in places(&f, server.as_ref()) {
                                    place_row(app, ui, &f, place, st.starts_with("Active"));
                                }
                            }
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(RichText::new("\u{E4A6}").color(pal::DANGER())).on_hover_text("Delete").clicked() {
                            remove = Some((f.id.clone(), f.name.clone()));
                        }
                        if ui.button("\u{E3B4}").on_hover_text("Edit").clicked() {
                            app.pages.fwd_edit = Some((f.clone(), false));
                        }
                        if running {
                            if ui.button("\u{E46C} Stop").clicked() {
                                app.shared.stop_forward(&f.id);
                            }
                        } else if ui.add(kit::primary_button("\u{E3D0} Start")).clicked() {
                            if let Err(e) = app.shared.start_forward(f.clone(), app.vault.clone(), false) {
                                app.toast(e.to_string(), false);
                            }
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    });
    if let Some((id, name)) = remove {
        app.confirm = Some(crate::confirm::Ask::new(format!("Delete the tunnel \"{name}\"?"), "It stops now and is removed from your list.", "Delete", crate::confirm::Act::DeleteTunnel(id)));
    }
    if !app.vault.forwards.is_empty() {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

fn tunnel_form(app: &mut App, ui: &mut egui::Ui) {
    if let Some((mut f, is_new)) = app.pages.fwd_edit.take() {
        let mut keep = true;
        kit::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let field_w = (ui.available_width() - 180.0).clamp(140.0, 280.0);
            egui::Grid::new("fwd").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                let hint = f.auto_name();
                ui.add(kit::field(&mut f.name).hint_text(hint).desired_width(field_w));
                ui.end_row();
                ui.label("Through server");
                kit::server_pick(ui, "fwdhost", field_w, &app.vault.hosts, &mut f.host_id);
                ui.end_row();
                ui.label("Type");
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut f.kind, ForwardKind::Local, "Local (one port)");
                    ui.radio_value(&mut f.kind, ForwardKind::Dynamic, "Dynamic (SOCKS proxy)");
                    if ui.radio_value(&mut f.kind, ForwardKind::Remote, "Remote").on_hover_text("The other way round: show on the server something that runs on this computer, e.g. to receive webhooks").changed() && f.dest_host == "127.0.0.1" {
                        f.dest_host = "localhost".into();
                    }
                });
                ui.end_row();
                let remote = f.kind == ForwardKind::Remote;
                let (alone, wide) = (f.bind_address.trim() == "127.0.0.1", everywhere(&f.bind_address));
                let typed = app.pages.fwd_typed == f.id || !(alone || wide);
                ui.label("Who can use it");
                ui.horizontal_wrapped(|ui| {
                    if ui.radio(alone && !typed, if remote { "Only the server" } else { "Only this computer" }).clicked() {
                        f.bind_address = "127.0.0.1".into();
                        app.pages.fwd_typed.clear();
                    }
                    if ui.radio(wide && !typed, if remote { "Everyone who can reach the server" } else { "My whole network" }).clicked() {
                        f.bind_address = "0.0.0.0".into();
                        app.pages.fwd_typed.clear();
                    }
                    if ui.radio(typed, "Another address").on_hover_text("Listen only on one address, e.g. the one of your VPN").clicked() {
                        app.pages.fwd_typed = f.id.clone();
                    }
                });
                ui.end_row();
                ui.label(match (typed, remote) {
                    (true, true) => "Listen on the server",
                    (true, false) => "Listen on this computer",
                    (false, true) => "Port on the server",
                    (false, false) => "Port on this computer",
                });
                ui.horizontal(|ui| {
                    if typed {
                        ui.add(kit::field(&mut f.bind_address).hint_text("e.g. 10.8.0.2").desired_width(120.0));
                        ui.label(":");
                    }
                    ui.add(egui::DragValue::new(&mut f.bind_port).range(1..=65535));
                });
                ui.end_row();
                if f.kind != ForwardKind::Dynamic {
                    ui.label(if f.kind == ForwardKind::Remote { "Destination (seen from here)" } else { "Destination (seen from server)" });
                    ui.horizontal(|ui| {
                        ui.add(kit::field(&mut f.dest_host).desired_width(120.0));
                        ui.label(":");
                        ui.add(egui::DragValue::new(&mut f.dest_port).range(1..=65535));
                    });
                    ui.end_row();
                }
                ui.label("");
                ui.checkbox(&mut f.auto_start, "Start automatically when the app opens");
                ui.end_row();
            });
            let here = local_place(&f);
            let there = network_place(&f);
            ui.label(RichText::new(match f.kind {
                ForwardKind::Local => match there {
                    Some(there) => format!("Open http://{here} on this computer or http://{there} on another device in your network to reach {}:{} from the server.", f.dest_host, f.dest_port),
                    None => format!("Open http://{here} on this computer to reach {}:{} from the server.", f.dest_host, f.dest_port),
                },
                ForwardKind::Remote => format!("Programs on the server that open {here} reach {}:{} seen from this computer.", f.dest_host, f.dest_port),
                ForwardKind::Dynamic => format!("Set your browser's SOCKS5 proxy to {here}{} to browse through the server.", there.map(|t| format!(", or {t} on another device in your network,")).unwrap_or_default()),
            }).size(12.0).color(pal::MUTED()));
            if f.kind == ForwardKind::Remote && open_to_network(&f.bind_address) {
                ui.label(RichText::new(format!("{}  Anyone who can reach the server can use this. Most servers allow it only with GatewayPorts in their SSH settings.", egui_phosphor::regular::WARNING)).color(pal::DANGER()));
            } else if open_to_network(&f.bind_address) {
                ui.label(RichText::new(format!("{}  Anyone on your network can use this tunnel, not only you.{}", egui_phosphor::regular::WARNING, if cfg!(windows) { " If another device can't connect, allow Burrow in the Windows firewall." } else { "" })).color(pal::DANGER()));
            }
            let running = app.shared.forward_running(&f.id);
            ui.horizontal(|ui| {
                if ui.add_enabled(!f.host_id.is_empty() && !f.bind_address.trim().is_empty(), kit::primary_button(if running { "Save and restart" } else { "Save" })).on_disabled_hover_text(if f.host_id.is_empty() { "Pick a server first" } else { "Type the address to listen on" }).clicked() {
                    if f.name.trim().is_empty() {
                        f.name = f.auto_name();
                    }
                    if running {
                        app.shared.stop_forward(&f.id);
                        app.pages.fwd_restart = Some(f.clone());
                    }
                    match app.vault.forwards.iter_mut().find(|x| x.id == f.id) {
                        Some(x) => *x = f.clone(),
                        None => app.vault.forwards.push(f.clone()),
                    }
                    app.save();
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
        if keep {
            app.pages.fwd_edit = Some((f, is_new));
        }
        ui.add_space(10.0);
    }
}

fn everywhere(address: &str) -> bool {
    matches!(address.trim(), "0.0.0.0" | "::" | "[::]")
}

fn place_at(address: &str, port: u16) -> String {
    let a = address.trim();
    if a.contains(':') && !a.starts_with('[') {
        format!("[{a}]:{port}")
    } else {
        format!("{a}:{port}")
    }
}

fn local_place(f: &PortForward) -> String {
    place_at(if everywhere(&f.bind_address) { "localhost" } else { &f.bind_address }, f.bind_port)
}

fn places(f: &PortForward, server: Option<&Host>) -> Vec<String> {
    match server {
        Some(h) if f.kind == ForwardKind::Remote && everywhere(&f.bind_address) => vec![place_at(&h.address, f.bind_port)],
        _ => std::iter::once(local_place(f)).chain(network_place(f)).collect(),
    }
}

fn place_row(app: &mut App, ui: &mut egui::Ui, f: &PortForward, place: String, ready: bool) {
    ui.horizontal(|ui| {
        if f.kind == ForwardKind::Local {
            let text = RichText::new(format!("{}  {place}", egui_phosphor::regular::GLOBE)).color(pal::OK());
            let open = ui.add_enabled_ui(ready, |ui| crate::ui::small_button(ui, text)).inner;
            if open.on_hover_text("Open in the browser").on_disabled_hover_text("Not connected yet").clicked() {
                let scheme = if matches!(f.dest_port, 443 | 8443) { "https" } else { "http" };
                ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{scheme}://{place}")));
            }
        } else {
            ui.label(RichText::new(&place).size(12.5).color(pal::TEXT()));
        }
        let hint = match f.kind {
            ForwardKind::Local => "Copy the address",
            ForwardKind::Dynamic => "Copy the address of the SOCKS proxy",
            ForwardKind::Remote => "Copy the address on the server",
        };
        if crate::ui::small_button(ui, egui_phosphor::regular::COPY).on_hover_text(hint).clicked() {
            ui.ctx().copy_text(place.clone());
            app.toast(format!("Copied {place}"), true);
        }
    });
}

fn network_place(f: &PortForward) -> Option<String> {
    if f.kind == ForwardKind::Remote || !everywhere(&f.bind_address) {
        return None;
    }
    crate::lan_sync::local_ipv4().map(|ip| format!("{ip}:{}", f.bind_port))
}

pub fn open_to_network(address: &str) -> bool {
    let a = address.trim().trim_matches(['[', ']']);
    match a.parse::<std::net::IpAddr>() {
        Ok(ip) => !ip.is_loopback(),
        Err(_) => !a.is_empty() && !a.eq_ignore_ascii_case("localhost"),
    }
}
