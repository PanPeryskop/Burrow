use super::*;

pub(super) fn known_hosts_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Identities of servers you connected to before. If one changes, Burrow stops and warns you before sending any password.", |app, ui| {
        if ui.button("\u{E030}  Import ~/.ssh/known_hosts").on_hover_text("Trust the servers your other SSH tools already know").clicked() {
            let path = dirs::home_dir().unwrap_or_default().join(".ssh").join("known_hosts");
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let found = model::parse_known_hosts(&text);
                    let before = app.vault.known_hosts.len();
                    model::merge(&mut app.vault, model::Vault { known_hosts: found, ..Default::default() });
                    let added = app.vault.known_hosts.len() - before;
                    app.save();
                    app.toast(format!("Imported {added} server identit{}", if added == 1 { "y" } else { "ies" }), true);
                }
                Err(e) => app.toast(format!("{}: {e}", path.display()), false),
            }
        }
    });
    let mut remove = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.vault.known_hosts.is_empty() {
            ui.label(RichText::new("Nothing yet. Servers are added here the first time you connect.").color(pal::MUTED()));
        }
        for (i, k) in app.vault.known_hosts.iter().enumerate() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, "\u{E40C}", pal::CARD_HOVER(), 30.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 100.0).max(140.0));
                        ui.label(RichText::new(format!("{}:{}", k.host, k.port)).strong().color(pal::TEXT()));
                        ui.label(RichText::new(format!("{} · {} · first seen {}", k.key_type, k.fingerprint, k.added)).size(11.5).color(pal::MUTED()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Forget").on_hover_text("Remove so the next connection trusts the new identity").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
    if let Some(k) = remove.and_then(|i: usize| app.vault.known_hosts.get(i)) {
        let act = crate::confirm::Act::ForgetKnown { host: k.host.clone(), port: k.port, retry: None };
        app.confirm = Some(crate::confirm::Ask::new(format!("Forget {}:{}?", k.host, k.port), "The next connection trusts whatever identity the server shows. Do this only if you reinstalled it.", "Forget", act));
    }
}

pub(super) fn logs_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "Every connection, newest first. Click one to connect again.", |app, ui| {
        if ui.add_enabled(!app.vault.history.is_empty(), egui::Button::new("Clear")).clicked() {
            app.confirm = Some(crate::confirm::Ask::new("Clear the connection history?", "The list is emptied on this computer. Servers stay as they are.", "Clear", crate::confirm::Act::ClearHistory));
        }
    });
    let mut connect = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.vault.history.is_empty() {
            ui.label(RichText::new("No connections yet.").color(pal::MUTED()));
        }
        for e in &app.vault.history {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
            let resp = resp.button(&format!("{}, {}, {}", e.label, e.target, e.at));
            if resp.hovered() {
                ui.painter().rect_filled(rect, 6.0, pal::CARD());
            }
            let color = app.vault.host_by_id(&e.host_id).map(kit::host_color).unwrap_or(pal::CARD_HOVER());
            let icon = egui::Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::splat(24.0));
            ui.painter().rect_filled(icon, 6.0, color);
            let at_font = egui::FontId::proportional(12.0);
            let at_w = ui.painter().layout_no_wrap(e.at.clone(), at_font.clone(), pal::MUTED()).size().x;
            let text_right = (rect.right() - at_w - 22.0).max(rect.left() + 80.0);
            let text_clip = egui::Rect::from_min_max(egui::pos2(rect.left() + 40.0, rect.top()), egui::pos2(text_right, rect.bottom())).intersect(ui.clip_rect());
            ui.painter().with_clip_rect(text_clip).text(rect.left_center() + Vec2::new(44.0, -7.0), egui::Align2::LEFT_CENTER, &e.label, egui::FontId::proportional(14.0), pal::TEXT());
            let who = if e.by_agent { " · by an agent" } else { "" };
            ui.painter().with_clip_rect(text_clip).text(rect.left_center() + Vec2::new(44.0, 9.0), egui::Align2::LEFT_CENTER, format!("{} · {}{who}", e.kind, e.target), egui::FontId::proportional(11.5), pal::MUTED());
            ui.painter().text(rect.right_center() - Vec2::new(12.0, 0.0), egui::Align2::RIGHT_CENTER, &e.at, at_font, pal::MUTED());
            if resp.clicked() {
                connect = app.vault.host_by_id(&e.host_id).cloned();
            }
        }
    });
    if let Some(h) = connect {
        app.connect(&h);
    }
}
