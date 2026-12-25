pub use burrow_core::history::*;
use crate::app::App;
use crate::model::Host;
use crate::ui::pal;
use crate::clock::{self, local};
use jiff::{ToSpan, ZonedDateTime};
use egui::{FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icon;
use std::time::{Duration, Instant};

pub struct View {
    host: Host,
    days: i64,
    all: Vec<Sample>,
    read: Instant,
    loading: crate::job::Job<Vec<Sample>>,
}

pub fn open(app: &mut App, host: &Host) {
    let loading = crate::job::Job::default();
    let hid = host.id.clone();
    let since = clock::unix() - KEEP;
    loading.start(&app.shared.rt, &app.shared.ctx, async move {
        Ok(tokio::task::spawn_blocking(move || load_from(&folder(), &hid, since)).await?)
    });
    app.pages.history = Some(View { host: host.clone(), days: 1, all: vec![], read: Instant::now(), loading });
}

fn ticks(from: i64, to: i64, days: i64) -> Vec<(i64, String)> {
    let (hours, format) = match days {
        1 => (6, "%H:%M"),
        7 => (24, "%a %d"),
        _ => (120, "%m-%d"),
    };
    let Some(midnight) = local(from).and_then(|t| t.start_of_day().ok()) else { return vec![] };
    let at = |t: ZonedDateTime| (t.timestamp().as_second(), t.strftime(format).to_string());
    (0..40).filter_map(|n| midnight.datetime().checked_add((hours * n).hours()).ok()?.to_zoned_datetime(midnight.time_zone().clone()).ok()).map(at).filter(|t| (from..=to).contains(&t.0)).collect()
}

fn chart(ui: &mut egui::Ui, title: &str, points: &[(i64, f32)], (from, to): (i64, i64), days: i64, height: f32) {
    let peak = points.iter().map(|p| p.1).fold(0.0, f32::max);
    let top = if peak <= 100.0 { 100.0 } else { (peak / 100.0).ceil() * 100.0 };
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(pal::TEXT()));
        if let Some(l) = points.last() {
            ui.label(RichText::new(format!("last {:.0}%, highest {peak:.0}%", l.1)).size(12.0).color(pal::MUTED()));
        }
    });
    let (all, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let plot = Rect::from_min_max(all.min + Vec2::new(40.0, 4.0), all.max - Vec2::new(8.0, 18.0));
    let x = |t: i64| plot.left() + (t - from) as f32 / (to - from).max(1) as f32 * plot.width();
    let y = |v: f32| plot.bottom() - (v / top).clamp(0.0, 1.0) * plot.height();
    let p = ui.painter();
    let small = FontId::proportional(11.0);
    for v in [0.0, top / 2.0, top] {
        p.hline(plot.x_range(), y(v), Stroke::new(1.0_f32, pal::LINE()));
        p.text(Pos2::new(plot.left() - 6.0, y(v)), egui::Align2::RIGHT_CENTER, format!("{v:.0}%"), small.clone(), pal::MUTED());
    }
    for (t, text) in ticks(from, to, days) {
        let at = x(t).clamp(plot.left() + 14.0, plot.right() - 14.0);
        p.text(Pos2::new(at, plot.bottom() + 10.0), egui::Align2::CENTER_CENTER, text, small.clone(), pal::MUTED());
    }
    let step = ((to - from) as f32 / plot.width() * 2.0) as i64;
    for run in runs(points) {
        let line: Vec<Pos2> = thin(run, step.max(1)).into_iter().map(|(t, v)| Pos2::new(x(t), y(v))).collect();
        if let [one] = line.as_slice() {
            p.circle_filled(*one, 2.0, pal::ACCENT());
        } else {
            p.add(egui::Shape::line(line, Stroke::new(2.0_f32, pal::ACCENT())));
        }
    }
    let Some(pointer) = resp.hover_pos().filter(|h| plot.expand(8.0).contains(*h)) else { return };
    let Some(near) = points.iter().min_by(|a, b| (x(a.0) - pointer.x).abs().total_cmp(&(x(b.0) - pointer.x).abs())).filter(|n| (x(n.0) - pointer.x).abs() < 24.0) else { return };
    let dot = Pos2::new(x(near.0), y(near.1));
    p.vline(dot.x, plot.y_range(), Stroke::new(1.0_f32, pal::MUTED()));
    p.circle(dot, 4.0, pal::ACCENT(), Stroke::new(2.0_f32, pal::PANEL()));
    resp.on_hover_text_at_pointer(format!("{:.0}%  ·  {}", near.1, clock::text_of(near.0, "%a %Y-%m-%d %H:%M")));
}

fn to_csv(all: &[Sample]) -> String {
    let rows = all.iter().map(|s| format!("{},{},{},{},{},{},{}\n", clock::text_of(s.at, "%Y-%m-%d %H:%M:%S"), s.load, s.cpus, s.mem.0, s.mem.1, s.disk.0, s.disk.1));
    "time,load,cpus,memory_bytes,memory_used_bytes,disk_bytes,disk_used_bytes\n".to_string() + &rows.collect::<String>()
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut v) = app.pages.history.take() else { return };
    if let Some(Ok(all)) = v.loading.take() {
        v.all = all;
        v.read = Instant::now();
    }
    let now = clock::unix();
    if !v.loading.running() && v.read.elapsed() > Duration::from_secs(60) {
        let hid = v.host.id.clone();
        v.read = Instant::now();
        v.loading.start(&app.shared.rt, ctx, async move {
            Ok(tokio::task::spawn_blocking(move || load_from(&folder(), &hid, now - KEEP)).await?)
        });
    }
    let room = ctx.content_rect().size() - Vec2::new(40.0, 90.0);
    let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut save = false;
    egui::Window::new(format!("{}  History of {}", icon::CHART_LINE, v.host.display_name())).id(egui::Id::unique("load-history")).open(&mut open).collapsible(false).resizable(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center() + Vec2::new(0.0, 12.0)).fixed_size([760.0_f32.min(room.x), 470.0_f32.min(room.y)]).show(ctx, |ui| {
        ui.horizontal(|ui| {
            for (d, name) in [(1, "24 hours"), (7, "7 days"), (30, "30 days")] {
                ui.selectable_value(&mut v.days, d, name);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                save = ui.add_enabled(!v.all.is_empty(), egui::Button::new(format!("{}  Save as CSV", icon::DOWNLOAD_SIMPLE))).clicked();
            });
        });
        let from = now - v.days * DAY;
        let shown: Vec<&Sample> = v.all.iter().filter(|s| s.at >= from).collect();
        if let Some(d) = days_left(&v.all) {
            ui.label(RichText::new(format!("{}  {} Counted from the last 14 days.", icon::HARD_DRIVES, forecast_text(d))).color(if d < 30.0 { pal::WARN() } else { pal::TEXT() }));
        }
        ui.label(RichText::new("Noted every 5 minutes while Burrow runs with the Overview open or watches your servers. A break means no data.").size(12.0).color(pal::MUTED()));
        ui.add_space(4.0);
        if shown.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Nothing noted in this time.").color(pal::MUTED())));
            return;
        }
        egui::ScrollArea::vertical().id_salt("history-charts").auto_shrink([false, false]).show(ui, |ui| {
            let row = ui.spacing().interact_size.y + 2.0 * ui.spacing().item_spacing.y;
            let height = ((room.y.min(470.0) - ui.min_rect().height()) / 3.0 - row).clamp(56.0, 130.0);
            for (what, title) in [(What::Cpu, "CPU load"), (What::Memory, "Memory"), (What::Disk, "Disk")] {
                let points: Vec<(i64, f32)> = shown.iter().map(|s| (s.at, s.share(what))).collect();
                chart(ui, title, &points, (from, now), v.days, height);
            }
        });
    });
    if save {
        let name = format!("{}-load.csv", v.host.display_name());
        let data = to_csv(&v.all);
        let fut = rfd::AsyncFileDialog::new().set_file_name(name).add_filter("CSV", &["csv"]).save_file();
        let events = app.shared.events.clone();
        let ctx2 = ctx.clone();
        app.shared.rt.spawn(async move {
            if let Some(h) = fut.await {
                let p = h.path().to_path_buf();
                let res = tokio::task::spawn_blocking(move || std::fs::write(&p, data).map(|()| p)).await;
                let msg = match res {
                    Ok(Ok(p)) => (format!("Saved {}", p.display()), true),
                    Ok(Err(e)) => (format!("Could not save the file: {e}"), false),
                    Err(e) => (format!("Could not save the file: {e}"), false),
                };
                let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
                ctx2.request_repaint();
            }
        });
    }
    if open {
        app.pages.history = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn at(hours: i64, used: u64) -> Sample {
        Sample { at: hours * 3600, load: 0.5, cpus: 2, mem: (100, 40), disk: (1000, used) }
    }

    #[test]
    fn samples_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("burrow-load-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        for h in 0..3 {
            save_to(&dir, "a-1", &at(h, 10)).unwrap();
        }
        std::fs::OpenOptions::new().append(true).open(dir.join("a-1.csv")).unwrap().write_all(b"broken\n").unwrap();
        assert_eq!(load_from(&dir, "a-1", 3600), [at(1, 10), at(2, 10)]);
        assert!(save_to(&dir, "../x", &at(0, 1)).is_ok() && !dir.parent().unwrap().join("x.csv").exists());
        assert!(to_csv(&[at(1, 10)]).ends_with(",0.5,2,100,40,1000,10\n"));
        std::fs::remove_dir_all(dir).unwrap();
        let (s, up) = parse("0.42\n4\n8 2\n50 10\n123\n").unwrap();
        assert!(s.cpus == 4 && s.disk == (50, 10) && up == 123);
    }
}
