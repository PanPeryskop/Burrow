use crate::app::App;
use crate::ui::{self as kit, pal};
use crate::undo::{self, Change, Session, Status};
use egui::{Color32, RichText, Sense, Vec2};
use egui_phosphor::regular as icon;
use std::collections::{HashMap, HashSet};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct ChangesState {
    sessions: Vec<Session>,
    statuses: HashMap<String, HashMap<String, Status>>,
    loaded: Option<Instant>,
    loading: crate::job::Job<(Vec<Session>, HashMap<String, HashMap<String, Status>>)>,
    run: Arc<Mutex<Run>>,
    diff: Option<DiffView>,
    diff_job: crate::job::Job<DiffView>,
    closed: HashSet<String>,
    opened: HashSet<String>,
    forget: Option<String>,
}

#[derive(Default)]
struct Run {
    busy: Option<String>,
    message: Option<(String, bool)>,
    conflict: Option<(String, Vec<String>, String)>,
    finished: bool,
}

#[derive(Clone)]
struct DiffView {
    title: String,
    lines: Vec<Option<(char, String)>>,
    added: usize,
    removed: usize,
}

pub fn when(at: &str) -> String {
    let Some(t) = crate::clock::read(at) else { return at.to_string() };
    let today = crate::clock::today();
    let time = t.strftime("%H:%M").to_string();
    if t.date() == today {
        format!("today {time}")
    } else if Some(t.date()) == today.yesterday().ok() {
        format!("yesterday {time}")
    } else {
        format!("{} {time}", t.strftime("%b %-d"))
    }
}

fn reload(st: &mut ChangesState, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
    if st.loading.running() {
        return;
    }
    st.loaded = Some(Instant::now());
    st.loading.start(rt, ctx, async {
        tokio::task::spawn_blocking(|| {
            let sessions: Vec<Session> = undo::list_sessions().into_iter().filter(|s| !s.changes.is_empty()).take(60).collect();
            let statuses: HashMap<String, HashMap<String, Status>> = sessions.iter().map(|s| (s.id.clone(), undo::load_status(&s.id))).collect();
            Ok((sessions, statuses))
        })
        .await?
    });
}

fn start(app: &App, session: String, ids: Vec<String>, force: bool) {
    let run = app.pages.changes.run.clone();
    {
        let mut r = run.lock();
        if r.busy.is_some() {
            return;
        }
        r.busy = Some(if ids.len() > 1 { format!("Undoing {} changes", ids.len()) } else { "Undoing".into() });
        r.message = None;
        r.conflict = None;
    }
    let ctx = app.shared.ctx.clone();
    app.shared.rt.spawn(async move {
        let mut done = 0;
        let mut outcome: Option<(String, bool)> = None;
        for (i, cid) in ids.iter().enumerate() {
            let Some(change) = undo::load_session(&session).and_then(|s| s.changes.into_iter().find(|c| c.id == *cid)) else { continue };
            match undo::undo_change(&session, &change, force).await {
                Ok(()) => {
                    undo::set_status(&session, cid, Status { undone: true, at: crate::model::now(), ..Default::default() });
                    done += 1;
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg.starts_with(undo::CONFLICT) {
                        run.lock().conflict = Some((session.clone(), ids[i..].to_vec(), msg.trim_start_matches(undo::CONFLICT).to_string()));
                    } else {
                        let done = undo::load_status(&session).get(cid).map_or(0, |s| s.done);
                        undo::set_status(&session, cid, Status { undone: false, error: msg.clone(), at: crate::model::now(), done });
                        outcome = Some((format!("Undo stopped: {msg}"), false));
                    }
                    break;
                }
            }
        }
        let mut r = run.lock();
        r.busy = None;
        r.finished = true;
        if r.conflict.is_none() {
            r.message = Some(outcome.unwrap_or_else(|| (if done == 1 { "Change undone".into() } else { format!("{done} changes undone") }, true)));
        }
        ctx.request_repaint();
    });
}

fn start_diff(st: &mut ChangesState, rt: &tokio::runtime::Handle, ctx: &egui::Context, session: String, c: Change) {
    st.diff_job.start(rt, ctx, async move {
        tokio::task::spawn_blocking(move || {
            let (path, old, new) = c.file_diff().ok_or_else(|| anyhow::anyhow!("No file content was saved for this change"))?;
            let old = match old {
                Some(b) => String::from_utf8_lossy(&undo::load_blob(&session, b)?).to_string(),
                None => String::new(),
            };
            let new = String::from_utf8_lossy(&undo::load_blob(&session, new)?).to_string();
            let full = undo::line_diff(&old, &new);
            let added = full.iter().filter(|l| l.0 == '+').count();
            let removed = full.iter().filter(|l| l.0 == '-').count();
            Ok(DiffView { title: format!("{path} on {}", c.host), lines: undo::compact_diff(&full, 3), added, removed })
        })
        .await?
    });
}

fn status_of<'a>(st: &'a ChangesState, session: &str, c: &Change) -> Option<&'a Status> {
    st.statuses.get(session).and_then(|m| m.get(&c.id))
}

fn tool_icon(tool: &str) -> &'static str {
    match tool {
        "write_file" => icon::PENCIL_SIMPLE,
        "delete_path" => icon::TRASH,
        "upload" | "sync_folder" => icon::UPLOAD_SIMPLE,
        "download" => icon::DOWNLOAD_SIMPLE,
        "move_path" => icon::ARROWS_LEFT_RIGHT,
        "copy_path" => icon::COPY,
        "make_directory" => icon::FOLDER_PLUS,
        "compress" | "extract" => icon::FILE_ZIP,
        "set_permissions" => icon::LOCK_KEY,
        "run_command" | "run_command_on_many" | "run_snippet" | "app_send_input" | "app_run_in_terminal" => icon::TERMINAL_WINDOW,
        t if t.starts_with("deploy") || t.starts_with("app_") || t == "set_app_env" || t == "expose_app" || t == "prepare_server" => icon::ROCKET_LAUNCH,
        t if t.contains("key") => icon::KEY,
        t if t.contains("host") => icon::HARD_DRIVES,
        t if t.contains("snippet") => icon::CODE,
        t if t.contains("forward") => icon::ARROWS_SPLIT,
        _ => icon::GEAR,
    }
}

pub fn changes_page(app: &mut App, ui: &mut egui::Ui) {
    if let Some(Ok((sessions, statuses))) = app.pages.changes.loading.take() {
        app.pages.changes.sessions = sessions;
        app.pages.changes.statuses = statuses;
    }
    match app.pages.changes.diff_job.take() {
        Some(Ok(d)) => app.pages.changes.diff = Some(d),
        Some(Err(e)) => app.toast(e, false),
        None => {}
    }
    let finished = std::mem::take(&mut app.pages.changes.run.lock().finished);
    let stale = app.pages.changes.loaded.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
    if stale || finished {
        reload(&mut app.pages.changes, &app.shared.rt, ui.ctx());
    }
    ui.ctx().request_repaint_after(Duration::from_secs(3));
    let (busy, message, conflict) = {
        let r = app.pages.changes.run.lock();
        (r.busy.clone(), r.message.clone(), r.conflict.clone())
    };
    let mut undo_req: Option<(String, Vec<String>)> = None;
    let mut forget_req: Option<String> = None;
    let mut diff_req: Option<(String, Change)> = None;
    let mut toggle: Option<(String, bool)> = None;

    crate::pages::head(app, ui, &format!("What AI agents changed through Burrow, one session per connection. Undo a single change or a whole session. Backups are kept for {} days.", undo::KEEP_DAYS), |_, _| {});
    if let Some(b) = &busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(b).color(pal::ACCENT()));
        });
        ui.add_space(6.0);
    } else if let Some((m, ok)) = &message {
        ui.label(RichText::new(m).color(if *ok { pal::OK() } else { pal::DANGER() }));
        ui.add_space(6.0);
    }

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        crate::planned::card(app, ui);
        let mut open_agents = false;
        let st = &app.pages.changes;
        if st.sessions.is_empty() {
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::CLOCK_COUNTER_CLOCKWISE).size(34.0).color(pal::MUTED()));
                    ui.add_space(6.0);
                    ui.label(RichText::new("No agent changes yet").strong().size(15.0).color(pal::TEXT()));
                    ui.label(RichText::new("When an assistant changes files, servers or apps through Burrow, you'll see it here and can undo it.").color(pal::MUTED()));
                    ui.add_space(8.0);
                    if ui.add(kit::primary_button("Set up agent access")).clicked() {
                        open_agents = true;
                    }
                });
                ui.add_space(18.0);
            });
            if open_agents {
                app.page = crate::app::Page::Agents;
            }
            return;
        }
        for (si, s) in st.sessions.iter().enumerate() {
            let pending: Vec<String> = s.changes.iter().rev().filter(|c| c.undoable() && !status_of(st, &s.id, c).is_some_and(|x| x.undone)).map(|c| c.id.clone()).collect();
            let open = if si == 0 { !st.closed.contains(&s.id) } else { st.opened.contains(&s.id) };
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let caret = if open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                    let head = ui.add(egui::Label::new(RichText::new(format!("{caret}  {}", s.client)).strong().size(15.0).color(pal::TEXT())).sense(Sense::click()));
                    let n = s.changes.len();
                    ui.label(RichText::new(format!("{} · {n} change{}", when(&s.started), if n == 1 { "" } else { "s" })).size(12.5).color(pal::MUTED()));
                    if head.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        toggle = Some((s.id.clone(), !open));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        crate::ui::menu_button(ui, RichText::new(icon::DOTS_THREE).size(16.0), |ui| {
                            if ui.button(format!("{}  Forget this session", icon::TRASH)).on_hover_text("Delete its backups here and on the servers. Its changes stay as they are.").clicked() {
                                forget_req = Some(s.id.clone());
                                ui.close();
                            }
                        }).response.on_hover_text("More actions");
                        if pending.len() > 1 && ui.add_enabled(busy.is_none(), egui::Button::new(format!("{}  Undo session", icon::ARROW_COUNTER_CLOCKWISE))).on_hover_text("Undo every change of this session, newest first").clicked() {
                            undo_req = Some((s.id.clone(), pending.clone()));
                        }
                    });
                });
                if !open {
                    return;
                }
                ui.add_space(6.0);
                for c in s.changes.iter().rev() {
                    let status = status_of(st, &s.id, c);
                    let undone = status.is_some_and(|x| x.undone);
                    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::hover());
                    ui.painter().hline(row.x_range(), row.top(), (1.0, pal::LINE()));
                    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("change-row", &s.id, &c.id)).max_rect(row.shrink2(Vec2::new(4.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    let tint = if undone { pal::MUTED() } else if !c.ok { pal::WARN() } else { pal::ACCENT() };
                    let (ir, _) = child.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    child.painter().rect_filled(ir, 7.0, tint.gamma_multiply(0.16));
                    child.painter().text(ir.center(), egui::Align2::CENTER_CENTER, tool_icon(&c.tool), egui::FontId::proportional(15.0), tint);
                    child.add_space(6.0);
                    let text_w = (child.available_width() - 230.0).max(120.0);
                    child.allocate_ui_with_layout(Vec2::new(text_w, 38.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&c.tool).monospace().size(12.5).color(if undone { pal::MUTED() } else { pal::TEXT() }));
                            if !c.host.is_empty() {
                                ui.label(RichText::new(format!("on {}", c.host)).size(12.0).color(pal::MUTED()));
                            }
                            if !c.ok {
                                ui.label(RichText::new("failed").size(11.5).color(pal::WARN()));
                            }
                        });
                        let detail = c.summary.split(' ').filter(|p| !p.starts_with("host=")).collect::<Vec<_>>().join(" ");
                        ui.add(egui::Label::new(RichText::new(detail).size(11.5).color(pal::MUTED())).truncate());
                    });
                    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(when(&c.at)).size(11.5).color(pal::MUTED()));
                        ui.add_space(8.0);
                        if undone {
                            ui.label(RichText::new(format!("{}  Undone", icon::CHECK)).size(12.0).color(pal::OK()));
                        } else if c.undoable() {
                            let tip = if c.note.is_empty() { c.describe() } else { format!("{}\n\n{}", c.describe(), c.note) };
                            if ui.add_enabled(busy.is_none(), egui::Button::new(format!("{}  Undo", icon::ARROW_COUNTER_CLOCKWISE))).on_hover_text(tip).clicked() {
                                undo_req = Some((s.id.clone(), vec![c.id.clone()]));
                            }
                        } else {
                            ui.label(RichText::new("Can't undo").size(12.0).color(pal::MUTED())).on_hover_text(&c.reason);
                        }
                        if c.file_diff().is_some() && ui.button(format!("{}  Diff", icon::GIT_DIFF)).on_hover_text("See what changed in the file").clicked() {
                            diff_req = Some((s.id.clone(), c.clone()));
                        }
                    });
                    if let Some(e) = status.map(|x| x.error.as_str()).filter(|e| !e.is_empty()) {
                        ui.label(RichText::new(e).size(11.5).color(pal::DANGER()));
                    }
                }
            });
            ui.add_space(10.0);
        }
    });

    let st = &mut app.pages.changes;
    if let Some((id, open)) = toggle {
        if open {
            st.opened.insert(id.clone());
            st.closed.remove(&id);
        } else {
            st.closed.insert(id.clone());
            st.opened.remove(&id);
        }
    }
    if let Some((sid, c)) = diff_req {
        start_diff(st, &app.shared.rt, ui.ctx(), sid, c);
    }
    if let Some(id) = forget_req {
        app.pages.changes.forget = Some(id);
    }
    if let Some((sid, ids)) = undo_req {
        start(app, sid, ids, false);
    }
    dialogs(app, ui.ctx(), conflict);
}

fn dialogs(app: &mut App, ctx: &egui::Context, conflict: Option<(String, Vec<String>, String)>) {
    if let Some((sid, ids, why)) = conflict {
        let mut answer = None;
        modal(ctx, "undo-conflict", |ui| {
            ui.label(RichText::new(format!("{}  Changed after the agent", icon::WARNING)).strong().size(16.0).color(pal::WARN()));
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{why}. Undoing now puts back what was there before the agent and throws away the newer edit.")).color(pal::TEXT()));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Undo anyway").strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER()).min_size(Vec2::new(120.0, 32.0))).clicked() {
                    answer = Some(true);
                }
                if ui.add(egui::Button::new("Keep it").min_size(Vec2::new(100.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if let Some(go) = answer {
            app.pages.changes.run.lock().conflict = None;
            if go {
                start(app, sid, ids, true);
            }
        }
    }
    if let Some(id) = app.pages.changes.forget.clone() {
        let mut answer = None;
        modal(ctx, "forget-session", |ui| {
            ui.label(RichText::new("Forget this session?").strong().size(16.0).color(pal::TEXT()));
            ui.add_space(4.0);
            ui.label(RichText::new("Its backups are deleted here and on the servers, so its changes can't be undone any more. The changes themselves stay as they are.").color(pal::MUTED()));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Forget").strong().color(pal::on(pal::DANGER()))).fill(pal::DANGER()).min_size(Vec2::new(100.0, 32.0))).clicked() {
                    answer = Some(true);
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(100.0, 32.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(false);
                }
            });
        });
        if let Some(go) = answer {
            app.pages.changes.forget = None;
            if go {
                if let Some(s) = undo::load_session(&id) {
                    undo::forget(&app.shared.rt, s);
                }
                app.pages.changes.loaded = None;
            }
        }
    }
    let mut close = false;
    if let Some(d) = &app.pages.changes.diff {
        let room = [
            (ctx.content_rect().width() - 40.0).max(260.0),
            (ctx.content_rect().height() - 40.0).max(200.0),
        ];
        egui::Window::new("diff")
            .title_bar(false)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .default_size([760.0_f32.min(room[0]), 520.0_f32.min(ctx.content_rect().height() * 0.8)])
            .max_size(room)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&d.title).strong().color(pal::TEXT()));
                    ui.label(RichText::new(format!("+{}", d.added)).color(pal::OK()));
                    ui.label(RichText::new(format!("-{}", d.removed)).color(pal::DANGER()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                egui::Frame::new().fill(pal::TOP()).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
                    let font = egui::FontId::monospace(12.0);
                    let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 4.0;
                    egui::ScrollArea::both().id_salt("diff-scroll").auto_shrink([false, false]).show_rows(ui, row_h, d.lines.len().max(1), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if d.lines.is_empty() {
                            ui.label(RichText::new("The file content did not change.").color(pal::MUTED()));
                            return;
                        }
                        for l in &d.lines[range] {
                            match l {
                                None => {
                                    ui.label(RichText::new("   ⋯").font(font.clone()).color(pal::MUTED()));
                                }
                                Some((k, text)) => {
                                    let (bg, fg) = match k {
                                        '+' => (pal::OK().gamma_multiply(0.14), pal::OK()),
                                        '-' => (pal::DANGER().gamma_multiply(0.14), pal::DANGER()),
                                        _ => (Color32::TRANSPARENT, pal::TEXT().gamma_multiply(0.8)),
                                    };
                                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                                    if bg != Color32::TRANSPARENT {
                                        ui.painter().rect_filled(rect, 0.0, bg);
                                    }
                                    ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(
                                        rect.left_center() + Vec2::new(6.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        format!("{k} {text}"),
                                        font.clone(),
                                        fg,
                                    );
                                }
                            }
                        }
                    });
                });
            });
    }
    if close {
        app.pages.changes.diff = None;
    }
}

pub fn mark_modal(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("modal-shown"), pass));
}

pub fn modal_open(ctx: &egui::Context) -> bool {
    let shown: Option<u64> = ctx.data(|d| d.get_temp(egui::Id::unique("modal-shown")));
    shown.is_some_and(|at| ctx.cumulative_pass_nr() <= at + 1)
}

pub fn modal(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let screen = ctx.content_rect();
    let max_h = (screen.height() * 0.85 - 36.0).max(120.0);
    modal_fixed(ctx, id, |ui| {
        egui::ScrollArea::vertical().id_salt((id, "scroll")).max_height(max_h).min_scrolled_height(max_h).auto_shrink([false, true]).show(ui, add);
    });
}

pub fn modal_fixed(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let screen = ctx.content_rect();
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("modal-shown"), pass));
    crate::a11y::backdrop(ctx, id, 130);
    egui::Window::new(id)
        .title_bar(false)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .fixed_size([480.0_f32.min((screen.width() - 40.0).max(240.0)), 0.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(egui::Frame::window(&ctx.global_style()).inner_margin(18.0).corner_radius(12.0))
        .show(ctx, |ui| {
            add(ui);
        });
}
