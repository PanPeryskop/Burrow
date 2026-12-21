use super::*;

fn in_order(name: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    for c in name.to_lowercase().chars().chain([' ']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>12}"));
            digits.clear();
        }
        out.push(c);
    }
    out
}

pub(super) fn search_order(app: &App, q: &str) -> Vec<usize> {
    let quick = Host::parse_quick(q).filter(|_| q.contains('@') || q.contains('.'));
    let hosts = &app.vault.hosts;
    let mut v: Vec<usize> = (0..hosts.len())
        .filter(|&i| hosts[i].matches(q) || quick.as_ref().is_some_and(|x| x.address.eq_ignore_ascii_case(&hosts[i].address)))
        .filter(|&i| app.group_filter.is_empty() || hosts[i].group == app.group_filter)
        .collect();
    v.sort_by_cached_key(|&i| (hosts[i].group.clone(), in_order(&hosts[i].display_name())));
    v
}

pub(super) fn enter_target(q: &str, shown: &[Host]) -> Option<Host> {
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    if q.contains('@') {
        let typed = Host::parse_quick(q)?;
        let user = |h: &Host| if h.username.is_empty() { "root".to_string() } else { h.username.clone() };
        let same = |h: &&Host| h.address.eq_ignore_ascii_case(&typed.address) && h.port == typed.port && user(h) == user(&typed);
        return Some(shown.iter().find(same).cloned().unwrap_or(typed));
    }
    shown.iter().find(|h| h.display_name().eq_ignore_ascii_case(q)).or(shown.first()).cloned().or_else(|| Host::parse_quick(q))
}

pub(super) fn hosts_page(app: &mut App, ui: &mut egui::Ui) {
    head(app, ui, "", |app, ui| {
        if app.editor.is_some() && ui.ctx().content_rect().width() < 1100.0 {
            return;
        }
        if ui.add(kit::primary_button("+ New server")).clicked() {
            app.new_host();
        }
        if ui.button(format!("{}  Files", egui_phosphor::regular::FOLDER)).on_hover_text("Open the file browser").clicked() {
            app.open_sftp(None);
        }
    });
    // search / quick connect bar
    let mut go = false;
    // The bar's hover/focus look uses last frame's rect (a Frame paints before its content).
    let bar_id = ui.scope_id().with("search-bar");
    let (prev_rect, focused): (Option<egui::Rect>, bool) = ui.ctx().data(|d| (d.get_temp(bar_id), d.get_temp(bar_id.with("f")).unwrap_or(false)));
    let hovered = prev_rect.is_some_and(|r| ui.rect_contains_pointer(r));
    let bar_stroke = if focused { egui::Stroke::new(1.0_f32, pal::ACCENT()) } else if hovered { egui::Stroke::new(1.0_f32, pal::SELECTED()) } else { egui::Stroke::new(1.0_f32, pal::PANEL()) };
    let bar = egui::Frame::new().fill(if hovered || focused { pal::CARD() } else { pal::PANEL() }).stroke(bar_stroke).corner_radius(8.0).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("\u{E30C}").size(15.0).color(pal::MUTED()));
            let w = (ui.available_width() - 90.0).max(100.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut app.search)
                    .hint_text("Find a server, or type user@address to connect")
                    .frame(egui::Frame::NONE).align(egui::Align2::LEFT_CENTER)
                    .desired_width(w)
                    .font(egui::FontId::proportional(14.5))
                    .margin(Vec2::new(4.0, 6.0)),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui.add_enabled(!app.search.trim().is_empty(), egui::Button::new("Connect")).clicked() {
                go = true;
            }
            r.has_focus()
        })
        .inner
    });
    let (bar_rect, bar_focus) = (bar.response.rect, bar.inner);
    ui.ctx().data_mut(|d| {
        d.insert_temp(bar_id, bar_rect);
        d.insert_temp(bar_id.with("f"), bar_focus);
    });
    if hovered != ui.rect_contains_pointer(bar_rect) {
        ui.ctx().request_repaint();
    }
    if app.search.trim().is_empty() {
        crate::workspace::offer(app, ui);
    }
    let q = app.search.clone();
    let hosts = search_order(app, &q);
    let target = if q.trim().is_empty() { None } else { enter_target(&q, &hosts.iter().map(|&i| app.vault.hosts[i].clone()).collect::<Vec<_>>()) };
    if let (true, Some(h)) = (go, &target) {
        app.connect(h);
    }
    let picked = target.map(|h| h.id).filter(|_| !q.trim().is_empty());
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        crate::ui::menu_button(ui, "Import  \u{E136}", |ui| {
            crate::imports::menu(app, ui);
            ui.separator();
            if ui.button("Encrypted Burrow backup…").clicked() {
                app.page = Page::Settings;
                app.pages.settings_tab = 4;
                app.pages.share_by = Some(3);
                ui.close();
            }
            if !app.vault.hosts.is_empty() && ui.button("Export to ~/.ssh/config…").on_hover_text("So the normal ssh command knows your servers too").clicked() {
                crate::imports::start_export(app);
                ui.close();
            }
        });
        crate::workspace::menu(app, ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::ghost(ui, egui::Button::new(if app.vault.settings.list_view { "\u{E560}" } else { "\u{E2F0}" }).frame(false)).on_hover_text("Grid or list").clicked() {
                app.vault.settings.list_view = !app.vault.settings.list_view;
                app.save();
            }
            let groups = app.vault.groups();
            if !groups.is_empty() {
                let label = if app.group_filter.is_empty() { "All groups".to_string() } else { app.group_filter.clone() };
                crate::ui::menu_button(ui, format!("{label}  \u{E136}"), |ui| {
                    if ui.selectable_label(app.group_filter.is_empty(), "All groups").clicked() {
                        app.group_filter.clear();
                        ui.close();
                    }
                    for g in groups {
                        if ui.selectable_label(app.group_filter == g, &g).clicked() {
                            app.group_filter = g;
                            ui.close();
                        }
                    }
                }).response.on_hover_text("Show one group");
            }
        });
    });
    ui.add_space(8.0);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if let Some(ed) = app.editor.as_ref().filter(|e| e.is_new) {
            ui.label(RichText::new("New").strong().size(14.0).color(pal::TEXT()));
            ui.add_space(6.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(300.0f32.min(ui.available_width()), 60.0), Sense::hover());
            ui.painter().rect_filled(rect, 8.0, pal::CARD());
            ui.painter().rect_stroke(rect, 8.0, (2.0, pal::ACCENT()), egui::StrokeKind::Inside);
            let icon = egui::Rect::from_min_size(rect.min + Vec2::new(12.0, 10.0), Vec2::splat(40.0));
            let bg = kit::host_color(&ed.host);
            ui.painter().rect_filled(icon, 9.0, bg);
            ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, "\u{E560}", egui::FontId::proportional(16.0), pal::on(bg));
            let (name, color) = if ed.host.address.is_empty() { ("New server".to_string(), pal::MUTED()) } else { (if ed.host.label.is_empty() { ed.host.address.clone() } else { ed.host.label.clone() }, pal::TEXT()) };
            ui.painter().text(icon.right_center() + Vec2::new(12.0, -9.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), color);
            ui.painter().text(icon.right_center() + Vec2::new(12.0, 10.0), egui::Align2::LEFT_CENTER, "ssh", egui::FontId::proportional(11.5), pal::MUTED());
            ui.add_space(16.0);
        }
        if app.vault.hosts.is_empty() {
            crate::first_run::welcome(app, ui);
            return;
        }
        let grouped = q.is_empty() && app.group_filter.is_empty();
        let favs: Vec<usize> = hosts.iter().copied().filter(|&i| app.vault.hosts[i].favorite).collect();
        let mut sections: Vec<(String, Vec<usize>)> = vec![];
        let hosts: Vec<usize> = hosts.iter().copied().filter(|i| !grouped || !favs.contains(i)).collect();
        if !favs.is_empty() && grouped {
            sections.push(("\u{E46A} Favorites".into(), favs));
        }
        let mut groups: Vec<String> = hosts.iter().map(|&i| app.vault.hosts[i].group.clone()).collect();
        groups.sort();
        groups.dedup();
        let only = groups.len() == 1 && sections.is_empty();
        for g in groups {
            let list: Vec<usize> = hosts.iter().copied().filter(|&i| app.vault.hosts[i].group == g).collect();
            let title = match (g.is_empty(), only) {
                (true, true) => String::new(),
                (true, false) => "Without a group".into(),
                _ => g,
            };
            sections.push((title, list));
        }
        for (title, list) in sections {
            if !title.is_empty() {
                ui.label(RichText::new(title).strong().size(13.5).color(pal::MUTED()));
                ui.add_space(4.0);
            }
            if app.vault.settings.list_view {
                for &i in &list {
                    if kit::far(ui, 40.0) {
                        continue;
                    }
                    let Some(h) = app.vault.hosts.get(i).cloned() else { continue };
                    host_row(app, ui, &h, picked.as_deref() == Some(h.id.as_str()));
                }
            } else {
                let w = ui.available_width();
                let cols = ((w + 10.0) / 280.0).floor().max(1.0);
                let card_w = ((w - 10.0 * (cols - 1.0)) / cols).floor() - 1.0;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                    for row in list.chunks(cols as usize) {
                        if kit::far(ui, kit::CARD_HEIGHT) {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            for &i in row {
                                let Some(h) = app.vault.hosts.get(i).cloned() else { continue };
                                let card = kit::host_card(ui, &h, card_w, picked.as_deref() == Some(h.id.as_str()));
                                host_menu(app, &card.open, &h);
                                more_menu(app, ui, &card.more, &h);
                                if card.files {
                                    app.open_sftp(Some(&h));
                                } else if card.open.clicked() {
                                    app.connect(&h);
                                }
                            }
                        });
                    }
                });
            }
            ui.add_space(16.0);
        }
        if hosts.is_empty() && !q.trim().is_empty() {
            ui.label(RichText::new("No saved server matches. Press Enter to connect to it directly.").color(pal::MUTED()));
        }
    });
}

pub(super) fn host_row(app: &mut App, ui: &mut egui::Ui, h: &Host, picked: bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
    let resp = resp.button(&kit::spoken(h));
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal::CARD());
    }
    if picked {
        ui.painter().rect_stroke(rect, 6.0, (1.5, pal::ACCENT()), egui::StrokeKind::Inside);
    }
    let icon = egui::Rect::from_min_size(rect.min + Vec2::new(8.0, 6.0), Vec2::splat(28.0));
    let bg = kit::host_color(h);
    ui.painter().rect_filled(icon, 7.0, bg);
    ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, h.initials(), egui::FontId::proportional(12.0), pal::on(bg));
    let last = if h.last_connected.is_empty() { "never".to_string() } else { h.last_connected.clone() };
    let last_text = format!("last: {last}");
    let last_font = egui::FontId::proportional(11.5);
    let last_w = ui.painter().layout_no_wrap(last_text.clone(), last_font.clone(), pal::MUTED()).size().x;
    let text_right = (rect.right() - 78.0 - last_w - 8.0).max(icon.right() + 40.0);
    let text_clip = egui::Rect::from_min_max(egui::pos2(icon.right() + 8.0, rect.top()), egui::pos2(text_right, rect.bottom())).intersect(ui.clip_rect());
    ui.painter().with_clip_rect(text_clip).text(icon.right_center() + Vec2::new(12.0, -8.0), egui::Align2::LEFT_CENTER, h.display_name(), egui::FontId::proportional(14.0), pal::TEXT());
    ui.painter().with_clip_rect(text_clip).text(icon.right_center() + Vec2::new(12.0, 9.0), egui::Align2::LEFT_CENTER, h.target(), egui::FontId::proportional(11.5), pal::MUTED());
    let last_clip = egui::Rect::from_min_max(egui::pos2(text_right + 4.0, rect.top()), egui::pos2(rect.right() - 70.0, rect.bottom())).intersect(ui.clip_rect());
    ui.painter().with_clip_rect(last_clip).text(rect.right_center() - Vec2::new(74.0, 0.0), egui::Align2::RIGHT_CENTER, last_text, last_font, pal::MUTED());
    let mut buttons = ui.new_child(egui::UiBuilder::new().id_salt(("row-buttons", &h.id)).max_rect(egui::Rect::from_min_max(egui::pos2(rect.right() - 66.0, rect.top()), rect.max)).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let more = kit::icon_toggle(&mut buttons, egui_phosphor::regular::DOTS_THREE_VERTICAL, false, Vec2::splat(26.0)).on_hover_text("More actions");
    let files = kit::icon_toggle(&mut buttons, egui_phosphor::regular::FOLDER, false, Vec2::splat(26.0)).on_hover_text("Browse files").clicked();
    more_menu(app, ui, &more, h);
    if h.production {
        let tag = egui::Rect::from_center_size(egui::pos2(icon.center().x, icon.bottom()), Vec2::new(30.0, 12.0));
        ui.painter().rect_filled(tag, 4.0, pal::DANGER());
        ui.painter().text(tag.center(), egui::Align2::CENTER_CENTER, "PROD", egui::FontId::proportional(8.0), pal::on(pal::DANGER()));
    }
    host_menu(app, &resp, h);
    if files {
        app.open_sftp(Some(h));
    } else if resp.clicked() {
        app.connect(h);
    }
}

pub(super) fn more_menu(app: &mut App, ui: &egui::Ui, more: &egui::Response, h: &Host) {
    let id = more.id.with("menu");
    if more.clicked() {
        egui::Popup::toggle_id(ui.ctx(), id);
    }
    crate::ui::popup_below(id, more, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(240.0);
        ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.style_mut().visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            let room = (ui.ctx().content_rect().bottom() - more.rect.bottom()).max(more.rect.top()) - 30.0;
            egui::ScrollArea::vertical().max_height(room.max(200.0)).show(ui, |ui| host_actions(app, ui, h));
        });
    });
}

pub(super) fn host_menu(app: &mut App, resp: &egui::Response, h: &Host) {
    crate::ui::context_menu(resp, |ui| host_actions(app, ui, h));
}

pub(super) fn host_actions(app: &mut App, ui: &mut egui::Ui, h: &Host) {
    {
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding.y = 2.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        kit::menu_title(ui, "CONNECT");
        if ui.button(">_  Connect (terminal)").clicked() {
            app.connect(h);
            ui.close();
        }
        let persistent_default = app.vault.settings.persistent_terminals;
        let other = if persistent_default { ">_  Open a normal terminal" } else { "\u{221E}  Open a persistent terminal (tmux)" };
        if ui.button(other).on_hover_text("A persistent terminal keeps running on the server when the connection drops or Burrow closes").clicked() {
            app.open_terminal(h, None, (!persistent_default).then(crate::persist::new_name));
            ui.close();
        }
        if ui.button("\u{221E}  Persistent terminals…").clicked() {
            app.show_kept(h);
            ui.close();
        }
        if ui.button("\u{E24A}  Browse files (SFTP)").clicked() {
            app.open_sftp(Some(h));
            ui.close();
        }
        ui.add_space(4.0);
        kit::menu_title(ui, "CHECK");
        if ui.button(format!("{}  Services (pm2, Docker, systemd)", egui_phosphor::regular::STACK)).clicked() {
            crate::services_page::open_for(app, &h.id, None);
            ui.close();
        }
        if ui.button(format!("{}  Server state (what changed)", egui_phosphor::regular::CLIPBOARD_TEXT)).clicked() {
            crate::inventory_page::open_for(app, &h.id);
            ui.close();
        }
        if ui.button(format!("{}  Disk usage", egui_phosphor::regular::HARD_DRIVES)).clicked() {
            crate::disk::open(app, h);
            ui.close();
        }
        if ui.button(format!("{}  Scheduled tasks (cron)", egui_phosphor::regular::CALENDAR_DOTS)).clicked() {
            crate::cron::open(app, h);
            ui.close();
        }
        if ui.button(format!("{}  Open database", egui_phosphor::regular::DATABASE)).clicked() {
            crate::dbopen::open(app, h);
            ui.close();
        }
        ui.add_space(4.0);
        kit::menu_title(ui, "MANAGE");
        if ui.button("\u{E3B4}  Edit").clicked() {
            app.edit_host(&h.id);
            ui.close();
        }
        if ui.button(if h.favorite { "\u{E46A}  Remove from favorites" } else { "\u{E46A}  Add to favorites" }).clicked() {
            if let Some(x) = app.vault.hosts.iter_mut().find(|x| x.id == h.id) {
                x.favorite = !x.favorite;
            }
            app.save();
            ui.close();
        }
        if ui.button("\u{E1CA}  Duplicate").clicked() {
            let mut c = h.clone();
            c.id = Host::default().id;
            c.label = format!("{} copy", h.display_name());
            app.vault.hosts.push(c);
            app.save();
            ui.close();
        }
        if ui.button("\u{E198}  Copy address").clicked() {
            ui.ctx().copy_text(h.target());
            ui.close();
        }
        if app.vault.settings.console.links && ui.button(format!("{}  Copy a link to this server", egui_phosphor::regular::LINK)).on_hover_text("Paste it in your notes. Clicking it opens this server in Burrow.").clicked() {
            let link = crate::links::Link { kind: crate::links::Kind::Terminal, host: h.display_name(), path: None };
            ui.ctx().copy_text(link.text());
            app.toast("Link copied", true);
            ui.close();
        }
        if crate::wol::parse_mac(&h.mac).is_some() && ui.button(format!("{}  Wake up", egui_phosphor::regular::POWER)).on_hover_text("Send a Wake-on-LAN signal on your network").clicked() {
            crate::wol::wake_ui(app, h);
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new("\u{E4A6}  Delete").color(pal::DANGER())).clicked() {
            app.confirm = crate::confirm::delete_host(app, &h.id);
            ui.close();
        }
    }
}
