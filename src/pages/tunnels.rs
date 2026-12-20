use super::*;

pub(super) fn forwarding_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Tunnels (port forwarding) let you reach services on or behind a server as if they ran on this computer, or the other way round.", |app, ui| {
        if ui.add(kit::primary_button("+ New tunnel")).clicked() {
            let host_id = app.vault.hosts.first().map(|h| h.id.clone()).unwrap_or_default();
            app.pages.fwd_edit = Some((PortForward { host_id, name: "Web admin".into(), ..Default::default() }, true));
        }
    });
    let mut remove = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if let Some((mut f, is_new)) = app.pages.fwd_edit.take() {
            let mut keep = true;
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let field_w = (ui.available_width() - 180.0).clamp(140.0, 280.0);
                egui::Grid::new("fwd").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(kit::field(&mut f.name).desired_width(field_w));
                    ui.end_row();
                    ui.label("Through server");
                    let cur = app.vault.host_by_id(&f.host_id).map(|h| h.display_name()).unwrap_or_else(|| "Pick a server".into());
                    egui::ComboBox::from_id_salt("fwdhost").selected_text(cur).show_ui(ui, |ui| {
                        for h in &app.vault.hosts {
                            ui.selectable_value(&mut f.host_id, h.id.clone(), h.display_name());
                        }
                    });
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
                    ui.label(if f.kind == ForwardKind::Remote { "Listen on the server" } else { "Listen on this computer" });
                    ui.horizontal(|ui| {
                        ui.add(kit::field(&mut f.bind_address).desired_width(120.0));
                        ui.label(":");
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
                let here = if matches!(f.bind_address.trim(), "0.0.0.0" | "::" | "[::]") { "localhost" } else { f.bind_address.trim() };
                ui.label(RichText::new(match f.kind {
                    ForwardKind::Local => format!("Open http://{}:{} on this computer to reach {}:{} from the server.", here, f.bind_port, f.dest_host, f.dest_port),
                    ForwardKind::Remote => format!("Programs on the server that open {}:{} reach {}:{} seen from this computer.", here, f.bind_port, f.dest_host, f.dest_port),
                    ForwardKind::Dynamic => format!("Set your browser's SOCKS5 proxy to {}:{} to browse through the server.", here, f.bind_port),
                }).size(12.0).color(pal::MUTED()));
                if f.kind == ForwardKind::Remote && open_to_network(&f.bind_address) {
                    ui.label(RichText::new(format!("{}  Anyone who can reach the server can use this. Most servers allow it only with GatewayPorts in their SSH settings.", egui_phosphor::regular::WARNING)).color(pal::DANGER()));
                } else if open_to_network(&f.bind_address) {
                    ui.label(RichText::new(format!("{}  Anyone on your network can use this tunnel, not only you. Use 127.0.0.1 to keep it to this computer.", egui_phosphor::regular::WARNING)).color(pal::DANGER()));
                }
                let running = app.shared.forward_running(&f.id);
                ui.horizontal(|ui| {
                    if ui.add(kit::primary_button(if running { "Save and restart" } else { "Save" })).clicked() {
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
                    let _ = is_new;
                });
            });
            if keep {
                app.pages.fwd_edit = Some((f, is_new));
            }
            ui.add_space(10.0);
        }
        if app.vault.forwards.is_empty() {
            ui.label(RichText::new("No tunnels yet. Example: listen on 127.0.0.1:5433 → 127.0.0.1:5432 through your database server.").color(pal::MUTED()));
        }
        for f in app.vault.forwards.clone() {
            let status = app.shared.forward_status(&f.id);
            let running = status.as_ref().map(|s| s.0).unwrap_or(false);
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E0A0}", if running { pal::OK() } else { pal::CARD_HOVER() }, 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 230.0).max(140.0));
                        let host = app.vault.host_by_id(&f.host_id).map(|h| h.display_name()).unwrap_or_else(|| "(no server)".into());
                        ui.label(RichText::new(format!("{} · {}", f.name, f.kind.label())).strong().color(pal::TEXT()));
                        ui.label(RichText::new(format!("{} via {host}", f.describe())).size(12.0).color(pal::MUTED()));
                        if open_to_network(&f.bind_address) {
                            ui.label(RichText::new(if f.kind == ForwardKind::Remote { "Open to everyone who can reach the server" } else { "Open to your whole network" }).size(12.0).color(pal::WARN()));
                        }
                        if let Some((_, st, n)) = &status {
                            let c = if st.starts_with("Failed") { pal::DANGER() } else if running { pal::OK() } else { pal::MUTED() };
                            ui.label(RichText::new(format!("{st}{}", if running { format!(" · {n} open connection(s)") } else { String::new() })).size(12.0).color(c));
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

pub(super) fn open_to_network(address: &str) -> bool {
    let a = address.trim().trim_matches(['[', ']']);
    match a.parse::<std::net::IpAddr>() {
        Ok(ip) => !ip.is_loopback(),
        Err(_) => !a.is_empty() && !a.eq_ignore_ascii_case("localhost"),
    }
}
