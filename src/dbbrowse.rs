pub use burrow_core::dbbrowse::*;
use crate::a11y::Named;
use crate::app::App;
use crate::backup::Found;
use crate::job::{self, Job};
use crate::model::Host;
use crate::ui::{self as kit, pal};
use egui::{FontId, RichText, Sense, Vec2};
use egui_phosphor::regular as icon;

pub fn open(app: &mut App, host: &Host, db: &Found) {
    let v = View { host: host.clone(), db: db.clone(), tables: Job::default(), filter: String::new(), table: None, sort: None, page: 0, sql: String::new(), rows: Job::default(), export: Job::default() };
    let (h, vault, f) = (host.clone(), app.vault.clone(), db.clone());
    v.tables.start(&app.shared.rt, &app.shared.ctx, async move { tables(&h, &vault, &f).await });
    app.pages.database = Some(v);
}

fn start(v: &View, app: &App, job: &Job<Rows>, sql: String) {
    let (h, vault, f) = (v.host.clone(), app.vault.clone(), v.db.clone());
    job.start(&app.shared.rt, &app.shared.ctx, async move { ask(&h, &vault, &f, &sql).await });
}

fn load_page(v: &View, app: &App) {
    if let Some(t) = &v.table {
        start(v, app, &v.rows, format!("{} LIMIT {} OFFSET {}", table_sql(&v.db, t, v.sort.as_ref()), PAGE + 1, v.page * PAGE));
    }
}

enum Click {
    Column(String),
    Copy(String),
}

fn grid(ui: &mut egui::Ui, r: &Rows, most: usize, sort: Option<&(String, bool)>) -> Option<Click> {
    let font = FontId::monospace(12.5);
    let height = 24.0;
    let shown = r.rows.len().min(most);
    let len = |c: &Cell| c.as_ref().map_or(4, |t| t.chars().take(WIDEST).count());
    let widths: Vec<f32> = r.head.iter().enumerate().map(|(i, h)| r.rows.iter().take(200).filter_map(|row| row.get(i)).map(len).max().unwrap_or(0).max(h.chars().count() + 2).clamp(3, WIDEST) as f32 * 7.8 + 20.0).collect();
    let total: f32 = widths.iter().sum();
    let column = |x: f32| widths.iter().scan(0.0, |left, w| { *left += w; Some(*left) }).position(|right| x < right);
    let mut click = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt("db-rows").auto_shrink([false, false]).show_rows(ui, height, shown + 1, |ui, range| {
        let wide = total.max(ui.available_width());
        for row_idx in range {
            if row_idx == 0 {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(wide, height), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, pal::CARD_HOVER());
                let mut x = rect.left();
                for (h, w) in r.head.iter().zip(&widths) {
                    let arrow = match sort {
                        Some((c, down)) if c == h => if *down { " \u{2193}" } else { " \u{2191}" },
                        _ => "",
                    };
                    let text: String = h.chars().take(WIDEST).collect();
                    let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(*w, rect.height()));
                    let resp = ui.interact(cell, ui.scope_id().with(("sort", h)), Sense::click()).button(&format!("Sort by {text}"));
                    ui.painter().with_clip_rect(cell.intersect(ui.clip_rect())).text(egui::pos2(x + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, text + arrow, font.clone(), pal::TEXT());
                    if resp.on_hover_text("Click a column to sort by it").clicked() {
                        click = Some(Click::Column(h.clone()));
                    }
                    x += w;
                }
                continue;
            }
            let i = row_idx - 1;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(wide, height), Sense::CLICK);
            let resp = resp.choice(egui::accesskit::Role::Row, &r.rows[i].iter().map(|c| c.as_deref().unwrap_or("NULL")).collect::<Vec<_>>().join(", "), false);
            if resp.hovered() || i % 2 == 1 {
                ui.painter().rect_filled(rect, 0.0, if resp.hovered() { pal::HOVER() } else { pal::CARD() });
            }
            let mut x = rect.left();
            for (c, w) in r.rows[i].iter().zip(&widths) {
                let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(*w, rect.height()));
                let (text, color) = match c {
                    Some(t) if t.chars().count() > WIDEST => (t.chars().take(WIDEST - 1).collect::<String>().replace(['\n', '\r', '\t'], " ") + "\u{2026}", pal::TEXT()),
                    Some(t) => (t.replace(['\n', '\r', '\t'], " "), pal::TEXT()),
                    None => ("NULL".into(), pal::MUTED()),
                };
                ui.painter().with_clip_rect(cell.intersect(ui.clip_rect())).text(egui::pos2(x + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font.clone(), color);
                x += w;
            }
            let cell = resp.hover_pos().and_then(|p| column(p.x - rect.left())).and_then(|c| r.rows[i].get(c).cloned().flatten());
            if let Some(t) = cell {
                if resp.clicked() {
                    click = Some(Click::Copy(t.clone()));
                }
                if t.chars().count() > WIDEST || t.contains('\n') {
                    resp.on_hover_text_at_pointer(t.chars().take(1500).collect::<String>());
                }
            }
        }
    });
    click
}

fn save(app: &mut App, v: &View, r: &Rows) {
    let label = v.table.as_ref().map_or(v.db.db.clone(), |t| t.name.clone());
    let file: String = label.chars().map(|c| if c.is_alphanumeric() || "-_".contains(c) { c } else { '-' }).collect();
    let data = to_csv(r);
    let rows = r.rows.len();
    let cut = r.cut;
    let fut = rfd::AsyncFileDialog::new().set_file_name(format!("{file}.csv")).add_filter("CSV", &["csv"]).save_file();
    let events = app.shared.events.clone();
    let ctx = app.shared.ctx.clone();
    app.shared.rt.spawn(async move {
        if let Some(h) = fut.await {
            let p = h.path().to_path_buf();
            let res = tokio::task::spawn_blocking(move || std::fs::write(&p, data).map(|()| p)).await;
            let msg = match res {
                Ok(Ok(_)) if cut => (format!("Saved the first {rows} rows. The rest was too big."), false),
                Ok(Ok(p)) => (format!("Saved {rows} rows to {}", p.display()), true),
                Ok(Err(e)) => (format!("Could not save the file: {e}"), false),
                Err(e) => (format!("Could not save the file: {e}"), false),
            };
            let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
            ctx.request_repaint();
        }
    });
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.pages.database.take() else { return };
    match v.export.take() {
        Some(Ok(r)) => save(app, &v, &r),
        Some(Err(e)) => app.toast(e, false),
        None => {}
    }
    let screen = ctx.content_rect();
    let room = screen.size() - Vec2::new(24.0, 80.0);
    let mut open = true;
    let (mut load, mut run, mut export) = (false, false, false);
    let mut clicked = None;
    egui::Window::new(format!("{}  {} on {}", icon::DATABASE, v.db.db, v.host.display_name())).id(egui::Id::unique("db-browser")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(screen.center() + Vec2::new(0.0, 12.0)).fixed_size([1080.0_f32.min(room.x), 640.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.set_min_size(ui.available_size());
        let side_w = 190.0_f32.min((ui.available_width() * 0.28).max(120.0));
        egui::Panel::left("db-tables").resizable(false).exact_size(side_w).frame(egui::Frame::new()).show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            ui.add(kit::field(&mut v.filter).hint_text(format!("{}  Filter tables", icon::MAGNIFYING_GLASS)).desired_width((side_w - 16.0).max(90.0)));
            ui.add_space(4.0);
            match v.tables.result() {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).color(pal::DANGER())).wrap());
                }
                Some(Ok(all)) => {
                    let f = v.filter.to_lowercase();
                    egui::ScrollArea::vertical().id_salt("db-table-list").auto_shrink([false, false]).show(ui, |ui| {
                        if all.is_empty() {
                            ui.label(RichText::new("No tables.").color(pal::MUTED()));
                        }
                        for t in all.iter().filter(|t| t.label().to_lowercase().contains(&f)) {
                            let on = v.table.as_ref() == Some(t);
                            let label = t.label();
                            let short = if label.chars().count() > 20 { label.chars().take(19).collect::<String>() + "\u{2026}" } else { label };
                            let text = format!("{}  {short}", if t.view { icon::EYE } else { icon::TABLE });
                            let about = if t.view { "View".to_string() } else { format!("{}, {}", t.label(), job::human(t.size)) };
                            if ui.selectable_label(on, text).on_hover_text(about).clicked() {
                                v.table = Some(t.clone());
                                v.sort = None;
                                v.page = 0;
                                load = true;
                            }
                        }
                    });
                }
            }
        });
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 0 })).show(ui, |ui| {
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut v.sql).font(FontId::monospace(13.0)).hint_text("SELECT ... (reading only)").desired_width((ui.available_width() - 90.0).max(100.0)).margin(egui::Margin::symmetric(10, 7)));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                run = ui.add_enabled(!v.sql.trim().is_empty() && !v.rows.running(), kit::primary_button("Run")).clicked() || enter && !v.sql.trim().is_empty();
            });
            ui.add_space(6.0);
            let result = v.rows.result();
            egui::Panel::bottom("db-foot").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 0 })).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let Some(Ok(r)) = &result else {
                        ui.add(egui::Label::new(RichText::new("Burrow only reads here: it can't change or delete anything in the database.").size(12.0).color(pal::MUTED())).truncate());
                        return;
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if v.export.running() {
                            ui.spinner();
                        } else {
                            export = ui.button(format!("{}  Save as CSV", icon::DOWNLOAD_SIMPLE)).on_hover_text(if v.table.is_some() { "The whole table, up to 16 MB" } else { "The result of your question" }).clicked();
                        }
                        if ui.available_width() > 360.0 {
                            ui.label(RichText::new("click a cell to copy it").size(11.5).color(pal::MUTED()));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            if v.table.is_some() {
                                if ui.add_enabled(v.page > 0, egui::Button::new(icon::CARET_LEFT)).on_hover_text("Previous rows").clicked() {
                                    v.page -= 1;
                                    load = true;
                                }
                                if ui.add_enabled(r.rows.len() > PAGE, egui::Button::new(icon::CARET_RIGHT)).on_hover_text("Next rows").clicked() {
                                    v.page += 1;
                                    load = true;
                                }
                                let n = r.rows.len().min(PAGE);
                                ui.add(egui::Label::new(RichText::new(if n == 0 { "No rows".into() } else { format!("Rows {} to {}", v.page * PAGE + 1, v.page * PAGE + n) }).size(12.5).color(pal::MUTED())).truncate());
                            } else {
                                let text = if r.rows.len() > MOST || r.cut { format!("First {} rows shown. Add LIMIT to ask for less.", r.rows.len().min(MOST)) } else { format!("{} rows", r.rows.len()) };
                                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(pal::MUTED())).truncate());
                            }
                        });
                    });
                });
            });
            match &result {
                None if v.rows.running() => {
                    ui.spinner();
                }
                None => {
                    ui.add_space(40.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("Pick a table, or write a question in SQL.").color(pal::MUTED())));
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).color(pal::DANGER())).wrap());
                }
                Some(Ok(r)) => clicked = grid(ui, r, if v.table.is_some() { PAGE } else { MOST }, v.sort.as_ref()),
            }
        });
    });
    match clicked {
        Some(Click::Column(c)) if v.table.is_some() => {
            let down = v.sort.as_ref().is_some_and(|(s, down)| *s == c && !down);
            v.sort = Some((c, down));
            v.page = 0;
            load = true;
        }
        Some(Click::Copy(t)) => {
            ctx.copy_text(t);
            app.toast("Copied", true);
        }
        _ => {}
    }
    if run {
        v.table = None;
        v.sort = None;
        match check(&v.sql, mysql(&v.db)) {
            Ok(sql) => start(&v, app, &v.rows, sql),
            Err(e) => v.rows.start(&app.shared.rt, ctx, async move { Err(e) }),
        }
    } else if load {
        load_page(&v, app);
    }
    if export {
        match (&v.table, v.rows.result()) {
            (Some(t), _) => start(&v, app, &v.export, table_sql(&v.db, t, v.sort.as_ref())),
            (None, Some(Ok(r))) => save(app, &v, &r),
            _ => {}
        }
    }
    if open {
        app.pages.database = Some(v);
    } else {
        v.tables.cancel();
        v.rows.cancel();
        v.export.cancel();
    }
}
