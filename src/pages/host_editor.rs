use super::*;

pub(super) fn host_editor(app: &mut App, ui: &mut egui::Ui) {
    let keys: Vec<(String, String)> = app.vault.keys.iter().map(|k| (k.id.clone(), k.name.clone())).collect();
    let snippets: Vec<String> = app.vault.snippets.iter().map(|s| s.name.clone()).collect();
    let groups = app.vault.groups();
    let all_hosts: Vec<(String, String)> = app.vault.hosts.iter().map(|h| (h.id.clone(), h.display_name())).collect();
    let Some(ed) = app.editor.as_mut() else { return };
    let mut save = false;
    let mut close = false;
    let mut connect = false;
    let mut delete = false;
    let mut find_mac = false;
    let mut check = false;
    let can_save = !ed.host.address.trim().is_empty();
    ui.horizontal(|ui| {
        ui.label(RichText::new(if ed.is_new { "New server" } else { "Edit server" }).strong().size(16.0).color(pal::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::ghost(ui, egui::Button::new(RichText::new("×").size(18.0)).frame(false)).on_hover_text("Close").clicked() {
                close = true;
            }
            if !ed.is_new && kit::ghost(ui, egui::Button::new(RichText::new("\u{E4A6}").size(15.0).color(pal::DANGER())).frame(false)).on_hover_text("Delete server").clicked() {
                delete = true;
            }
        });
    });
    ui.add_space(10.0);
    egui::Panel::bottom("host-editor-bottom")
        .frame(egui::Frame::new().fill(pal::PANEL()).inner_margin(egui::Margin { left: 0, right: 0, top: 10, bottom: 0 }))
        .show_separator_line(false)
        .show(ui, |ui| {
            if let Some(r) = ed.check_job.take() {
                let of = ed.checked.take().map(|(h, _)| h).unwrap_or_default();
                ed.checked = Some((of, r));
            }
            let checking = ed.check_job.running();
            ui.horizontal(|ui| {
                if ui.add_enabled(can_save && !checking, egui::Button::new(format!("{}  Check connection", egui_phosphor::regular::PLUGS_CONNECTED)).min_size(Vec2::new(0.0, 28.0))).on_hover_text("Log in once and log out again. Nothing is saved.").clicked() {
                    check = true;
                }
                if checking {
                    ui.spinner();
                    if ui.link("Stop").clicked() {
                        ed.check_job.cancel();
                    }
                }
            });
            if let Some((_, r)) = ed.checked.as_ref().filter(|(h, _)| !checking && *h == ed.host) {
                let (text, color) = match r {
                    Ok(t) => (t, pal::OK()),
                    Err(t) => (t, pal::WARN()),
                };
                kit::list(110.0).id_salt("checked").auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                });
            }
            ui.horizontal(|ui| {
                let w = ui.available_width();
                if ui.add_enabled(can_save, egui::Button::new(RichText::new("Save").strong()).min_size(Vec2::new(w * 0.3, 38.0))).clicked() {
                    save = true;
                }
                let fill = if can_save { pal::ACCENT() } else { pal::CARD() };
                let label = RichText::new("Connect").strong().size(14.5).color(if can_save { pal::on(fill) } else { pal::MUTED() });
                if ui.add_enabled(can_save, egui::Button::new(label).fill(fill).min_size(Vec2::new(ui.available_width(), 38.0))).on_hover_text("Save and open a terminal").clicked() {
                    save = true;
                    connect = true;
                }
            });
        });
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let h = &mut ed.host;
        section(ui, "Address", |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let bg = Color32::from_rgb(h.color[0], h.color[1], h.color[2]);
                ui.painter().rect_filled(r, 7.0, bg);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "\u{E560}", egui::FontId::proportional(15.0), pal::on(bg));
                boxed(ui, "", "IP address or name", &mut h.address, false, true);
            });
        });
        section(ui, "General", |ui| {
            boxed(ui, "", "Label", &mut h.label, false, false);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                ui.allocate_ui(Vec2::new((w - 48.0).max(80.0), 36.0), |ui| boxed(ui, "\u{E24A}", "Group", &mut h.group, false, false));
                crate::ui::menu_button(ui, "\u{E136}", |ui| {
                    if groups.is_empty() {
                        ui.label(RichText::new("No groups yet. Type a name.").color(pal::MUTED()));
                    }
                    for g in &groups {
                        if ui.button(g).clicked() {
                            h.group = g.clone();
                            ui.close();
                        }
                    }
                }).response.on_hover_text("Pick a group");
            });
            boxed(ui, "\u{E478}", "Tags (comma separated)", &mut ed.tags, false, false);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Color").size(12.5).color(pal::MUTED()));
                for (name, c) in [("Blue", [88, 140, 255]), ("Red", [240, 120, 90]), ("Orange", [240, 170, 90]), ("Green", [120, 200, 140]), ("Cyan", [90, 200, 220]), ("Violet", [170, 130, 240]), ("Pink", [230, 110, 170]), ("Gray", [140, 145, 170])] {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                    let resp = resp.choice(egui::accesskit::Role::RadioButton, name, h.color == c).on_hover_text(name);
                    ui.painter().rect_filled(r, 5.0, Color32::from_rgb(c[0], c[1], c[2]));
                    if h.color == c {
                        ui.painter().rect_stroke(r.expand(2.0), 6.0, (2.0, pal::TEXT()), egui::StrokeKind::Outside);
                    }
                    if resp.clicked() {
                        h.color = c;
                    }
                }
            });
        });
        section(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SSH on").strong().color(pal::TEXT()));
                ui.add(egui::DragValue::new(&mut h.port).range(1..=65535));
                ui.label(RichText::new("port").strong().color(pal::TEXT()));
            });
            ui.add_space(4.0);
            ui.separator();
            ui.label(RichText::new("Credentials").strong().color(pal::TEXT()));
            ui.add_space(2.0);
            boxed(ui, "\u{E4C2}", "Username (root)", &mut h.username, false, false);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                ui.allocate_ui(Vec2::new((w - 36.0).max(80.0), 36.0), |ui| boxed(ui, "\u{E2FA}", "Password", &mut h.password, !ed.show_pw, false));
                if kit::ghost(ui, egui::Button::new(if ed.show_pw { "\u{E224}" } else { "\u{E220}" }).frame(false)).on_hover_text("Show or hide").clicked() {
                    ed.show_pw = !ed.show_pw;
                }
            });
            let current = keys.iter().find(|(id, _)| *id == h.key_id).map(|(_, n)| format!("\u{E2D6}  {n}")).unwrap_or_else(|| "+  SSH key".into());
            egui::ComboBox::from_id_salt("key").width(ui.available_width()).selected_text(RichText::new(current).color(pal::TEXT())).show_ui(ui, |ui| {
                ui.selectable_value(&mut h.key_id, String::new(), "No key");
                for (id, name) in &keys {
                    ui.selectable_value(&mut h.key_id, id.clone(), name);
                }
                if keys.is_empty() {
                    ui.label(RichText::new("Make or import one under Security > Keys").color(pal::MUTED()));
                }
            }).response.on_hover_text("SSH key to log in with");
        });
        let d = Host::default();
        let used = !h.jump_host.is_empty() || h.use_agent != d.use_agent || h.forward_agent || !h.startup_snippet.is_empty() || h.keepalive_secs != d.keepalive_secs || !h.mac.is_empty();
        let advanced = egui::CollapsingHeader::new(RichText::new("Advanced").strong().color(pal::TEXT())).id_salt(("host-advanced", &h.id)).default_open(used).show(ui, |ui| {
            section(ui, "", |ui| {
                let others: Vec<&(String, String)> = all_hosts.iter().filter(|(id, _)| *id != h.id).collect();
                if !others.is_empty() {
                    let cur = others.iter().find(|(id, _)| *id == h.jump_host).map(|(_, n)| format!("\u{E0A0}  Through {n}")).unwrap_or_else(|| "\u{E0A0}  Direct connection".into());
                    egui::ComboBox::from_id_salt("jump").width(ui.available_width()).selected_text(RichText::new(cur).color(pal::TEXT())).show_ui(ui, |ui| {
                        ui.selectable_value(&mut h.jump_host, String::new(), "Direct connection");
                        for (id, n) in &others {
                            ui.selectable_value(&mut h.jump_host, id.clone(), format!("Through {n}"));
                        }
                    })
                    .response
                    .on_hover_text("Reach this server through another saved server (a jump host, like ssh -J)");
                }
                toggle_row(ui, "\u{E40C}", "Also try my SSH agent", &mut h.use_agent);
                toggle_row(ui, egui_phosphor::regular::SHARE_NETWORK, "Share my SSH agent with it", &mut h.forward_agent);
                if h.forward_agent {
                    ui.label(RichText::new("In your terminals, this server can log in further with your keys. Anyone with root there can use them too while you are connected, so turn it on only for servers you trust. Terminals opened by AI agents never share it.").size(11.5).color(pal::WARN()));
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("\u{E860}").color(pal::MUTED()));
                    egui::ComboBox::from_id_salt("startup")
                        .width(ui.available_width())
                        .selected_text(if h.startup_snippet.is_empty() { RichText::new("Startup snippet").color(pal::MUTED()) } else { RichText::new(h.startup_snippet.clone()).color(pal::TEXT()) })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut h.startup_snippet, String::new(), "Nothing");
                            for s in &snippets {
                                ui.selectable_value(&mut h.startup_snippet, s.clone(), s);
                            }
                        }).response.on_hover_text("What to run after connecting");
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("\u{E492}").color(pal::MUTED()));
                    ui.label(RichText::new("Keep-alive").color(pal::TEXT()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("sec").color(pal::MUTED()));
                        ui.add(egui::DragValue::new(&mut h.keepalive_secs).range(0..=600));
                    });
                });
                if let Some(r) = ed.mac_job.result() {
                    match r {
                        Ok(m) if crate::wol::parse_mac(&m).is_some() => h.mac = m,
                        _ => {}
                    }
                    ed.mac_job.reset();
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(egui_phosphor::regular::POWER).color(pal::MUTED()));
                    let w = ui.available_width();
                    ui.add(kit::field(&mut h.mac).hint_text("MAC address, to wake it up").desired_width((w - 60.0).max(80.0)));
                    if ed.mac_job.running() {
                        ui.spinner();
                    } else if crate::ui::small_button(ui, "Find").on_hover_text("Ask the server for its network card address. Wake-on-LAN works for computers on your own network.").clicked() {
                        find_mac = true;
                    }
                });
                if !h.mac.trim().is_empty() && crate::wol::parse_mac(&h.mac).is_none() {
                    ui.label(RichText::new("Write it like 1c:2b:3a:4d:5e:6f").size(11.5).color(pal::DANGER()));
                }
            });
        });
        if advanced.header_response.clicked() && !advanced.fully_closed() {
            advanced.header_response.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add_space(8.0);
        section(ui, "More", |ui| {
            toggle_row(ui, egui_phosphor::regular::SHIELD_WARNING, "Production server", &mut h.production);
            ui.label(RichText::new("Burrow marks its tabs in red and asks before risky commands like rm -rf or shutdown. AI agents wait for you before any change there. You choose that in Agents > Access.").size(11.5).color(pal::MUTED()));
            toggle_row(ui, "\u{E46A}", "Favorite", &mut h.favorite);
            toggle_row(ui, "\u{EB5A}", "AI agents may use this server", &mut h.agent_access);
            if h.agent_access {
                toggle_row(ui, "\u{E220}", "Read only for agents", &mut h.agent_read_only);
            } else {
                ui.label(RichText::new("Off: agents can't connect to this server. New servers start like this.").size(11.5).color(pal::MUTED()));
            }
            ui.add_space(4.0);
            ui.add(egui::TextEdit::multiline(&mut h.notes).hint_text("Notes").desired_rows(3).desired_width(f32::INFINITY));
        });
    });
    if check {
        let vault = app.vault.clone();
        if let Some(ed) = app.editor.as_mut() {
            ed.checked = Some((ed.host.clone(), Err(String::new())));
            ed.check_job.start(&app.shared.rt, &app.shared.ctx, crate::first_run::check(ed.cleaned(), vault));
        }
    }
    if find_mac {
        let vault = app.vault.clone();
        if let Some(ed) = app.editor.as_ref() {
            let h = ed.host.clone();
            ed.mac_job.start(&app.shared.rt, &app.shared.ctx, async move {
                let out = crate::job::sh_ok(&h, &vault, crate::wol::MAC_CMD, 20).await?;
                let m = out.trim().to_string();
                if crate::wol::parse_mac(&m).is_none() {
                    anyhow::bail!("no address");
                }
                Ok(m)
            });
        }
    }
    let Some(ed) = app.editor.as_mut() else { return };
    if save {
        let h = ed.cleaned();
        match app.vault.hosts.iter_mut().find(|x| x.id == h.id) {
            Some(x) => *x = h.clone(),
            None => app.vault.hosts.push(h.clone()),
        }
        app.save();
        app.editor = None;
        app.toast(format!("Saved {}", h.display_name()), true);
        if connect {
            app.connect(&h);
        }
    } else if close && ed.dirty() {
        app.confirm = Some(crate::confirm::Ask::new("Close without saving?", "Your changes to this server are lost.", "Discard changes", crate::confirm::Act::DiscardHostEdit));
    } else if close {
        app.editor = None;
    } else if delete {
        let id = ed.host.id.clone();
        app.confirm = crate::confirm::delete_host(app, &id);
    }
}
