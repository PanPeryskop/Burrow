use crate::files::human_size;
use crate::job::Job;
use crate::ssh::SftpConn;
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::{Color32, FontId, RichText, Vec2};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const TEXT_PART: u64 = 512 * 1024;
const IMAGE_MAX: u64 = 25 * 1024 * 1024;
const SIDE: u32 = 2048;
const WIDEST: usize = 60;

#[derive(Clone)]
pub enum Source {
    Local(PathBuf),
    Remote(Arc<SftpConn>, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Image { pixels: Vec<u8>, size: [usize; 2], real: [u32; 2] },
    Table(Vec<Vec<String>>),
    Json(Vec<String>),
    Text(Vec<String>),
}

#[derive(Clone)]
struct Loaded {
    shown: Shown,
    total: u64,
    part: u64,
}

pub struct View {
    key: uuid::Uuid,
    name: String,
    source: Source,
    from_end: bool,
    follow: bool,
    loaded: Option<Loaded>,
    error: Option<String>,
    texture: Option<egui::TextureHandle>,
    job: Job<Loaded>,
    at: Instant,
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

pub fn is_image(name: &str) -> bool {
    matches!(extension(name).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}

fn is_log(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".log") || n.contains(".log.") || matches!(n.as_str(), "syslog" | "messages" | "dmesg")
}

async fn read_part(source: &Source, max: u64, from_end: bool) -> Result<(Vec<u8>, u64)> {
    match source {
        Source::Local(p) => {
            let p = p.clone();
            tokio::task::spawn_blocking(move || {
                let mut f = std::fs::File::open(p)?;
                let total = f.metadata()?.len();
                if from_end {
                    f.seek(SeekFrom::Start(total.saturating_sub(max)))?;
                }
                let mut out = vec![];
                f.take(max).read_to_end(&mut out)?;
                Ok((out, total))
            })
            .await?
        }
        Source::Remote(c, p) => {
            let read = async {
                let total = c.sftp.metadata(p.clone()).await?.size.unwrap_or(0);
                let mut f = c.sftp.open(p.clone()).await?;
                if from_end && total > max {
                    f.seek(SeekFrom::Start(total - max)).await?;
                }
                let mut out = vec![];
                f.take(max).read_to_end(&mut out).await?;
                Ok::<_, anyhow::Error>((out, total))
            };
            tokio::time::timeout(Duration::from_secs(60), read).await.map_err(|_| anyhow!("The server took too long to answer"))?
        }
    }
}

pub fn decode_image(data: &[u8]) -> Result<Shown> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(400 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| anyhow!("This image can't be shown: {e}"))?;
    let real = [img.width(), img.height()];
    let img = if real[0] > SIDE || real[1] > SIDE { img.thumbnail(SIDE, SIDE) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(Shown::Image { pixels: rgba.into_raw(), size, real })
}

pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or("");
    let split = [',', ';', '\t', '|'].into_iter().max_by_key(|c| (first.matches(*c).count(), *c == ',')).unwrap_or(',');
    split_csv(text, split)
}

pub fn split_csv(text: &str, split: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            c if c == split && !quoted => row.push(std::mem::take(&mut cell)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(|l| if l.len() > 4000 { l.chars().take(4000).collect() } else { l.to_string() }).collect()
}

pub fn read_text(name: &str, data: &[u8], whole: bool, from_end: bool) -> Result<Shown> {
    if data.iter().take(8000).any(|b| *b == 0) {
        bail!("This is not a text file, so there is nothing to show");
    }
    let text = String::from_utf8_lossy(data);
    let mut text = text.trim_start_matches('\u{FEFF}');
    if from_end && !whole {
        text = text.split_once('\n').map_or(text, |(_, rest)| rest);
    }
    match extension(name).as_str() {
        "csv" | "tsv" => {
            let mut rows = parse_csv(text);
            if !whole {
                rows.pop();
            }
            return Ok(Shown::Table(rows));
        }
        "json" | "map" | "webmanifest" if whole => {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
                return Ok(Shown::Json(lines(&serde_json::to_string_pretty(&v)?)));
            }
        }
        _ => {}
    }
    Ok(Shown::Text(lines(text)))
}

async fn load(source: Source, name: String, from_end: bool) -> Result<Loaded> {
    if is_image(&name) {
        let (data, total) = read_part(&source, IMAGE_MAX, false).await?;
        if total > IMAGE_MAX {
            bail!("This image has {}. Download it to look at it.", human_size(total));
        }
        let shown = tokio::task::spawn_blocking(move || decode_image(&data)).await??;
        return Ok(Loaded { shown, total, part: total });
    }
    let (data, total) = read_part(&source, TEXT_PART, from_end).await?;
    let part = data.len() as u64;
    Ok(Loaded { shown: read_text(&name, &data, part >= total, from_end)?, total, part })
}

fn json_line(line: &str, font: FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut put = |t: &str, c: Color32| job.append(t, 0.0, egui::TextFormat::simple(font.clone(), c));
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let end = if c == '"' {
            let mut escaped = false;
            rest.char_indices().skip(1).find(|(_, c)| {
                    let stop = *c == '"' && !escaped;
                    escaped = *c == '\\' && !escaped;
                    stop
                })
                .map_or(rest.len(), |(i, _)| i + 1)
        } else if c.is_alphanumeric() || c == '-' {
            rest.find(|c: char| !c.is_alphanumeric() && !"-+.".contains(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (token, after) = rest.split_at(end);
        let color = match c {
            '"' if after.starts_with(':') => pal::ACCENT(),
            '"' => pal::OK(),
            c if c.is_alphanumeric() || c == '-' => pal::WARN(),
            _ => pal::MUTED(),
        };
        put(token, color);
        rest = after;
    }
    job
}

pub fn log_color(line: &str) -> Color32 {
    let l = line.to_lowercase();
    if ["error", "fatal", "panic", "critical"].iter().any(|w| l.contains(w)) {
        pal::DANGER()
    } else if l.contains("warn") {
        pal::WARN()
    } else {
        pal::TEXT()
    }
}

impl View {
    pub fn open(source: Source, name: String, rt: &tokio::runtime::Handle, ctx: &egui::Context) -> View {
        let from_end = is_log(&name);
        let v = View { key: uuid::Uuid::new_v4(), name, source, from_end, follow: false, loaded: None, error: None, texture: None, job: Job::default(), at: Instant::now() };
        v.reload(rt, ctx);
        v
    }

    pub fn cancel(&self) {
        self.job.cancel();
    }

    fn reload(&self, rt: &tokio::runtime::Handle, ctx: &egui::Context) {
        self.job.start(rt, ctx, load(self.source.clone(), self.name.clone(), self.from_end));
    }

    pub fn ui(&mut self, ctx: &egui::Context, rt: &tokio::runtime::Handle, id: u64) -> bool {
        match self.job.take() {
            Some(Ok(l)) => {
                if let Shown::Image { pixels, size, .. } = &l.shown {
                    self.texture = Some(ctx.load_texture("preview", egui::ColorImage::from_rgba_unmultiplied(*size, pixels), Default::default()));
                }
                self.loaded = Some(l);
                self.error = None;
                self.at = Instant::now();
            }
            Some(Err(e)) => {
                self.error = Some(e);
                self.follow = false;
            }
            None => {}
        }
        if self.follow && !self.job.running() {
            if self.at.elapsed() > Duration::from_secs(2) {
                self.reload(rt, ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let mut open = true;
        let mut again = false;
        let room = ctx.content_rect().size() * 0.86;
        egui::Window::new(format!("{}  {}", egui_phosphor::regular::EYE, self.name)).id(egui::Id::unique(("preview", id))).open(&mut open).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_size([820.0_f32.min(room.x), 520.0_f32.min(room.y)]).max_size(room).show(ctx, |ui| {
            if let Some(e) = &self.error {
                ui.colored_label(pal::DANGER(), e);
            }
            let Some(l) = &self.loaded else {
                if self.error.is_none() {
                    ui.spinner();
                }
                return;
            };
            ui.horizontal(|ui| {
                let part = if l.part < l.total { format!("{} {} of {}", if self.from_end { "last" } else { "first" }, human_size(l.part), human_size(l.total)) } else { human_size(l.total) };
                let more = match &l.shown {
                    Shown::Image { real, .. } => format!("{} x {}", real[0], real[1]),
                    Shown::Table(r) => format!("{} rows", r.len().saturating_sub(1)),
                    Shown::Json(t) | Shown::Text(t) => format!("{} lines", t.len()),
                };
                ui.label(RichText::new(format!("{more}, {part}")).size(12.0).color(pal::MUTED()));
                if !matches!(l.shown, Shown::Image { .. }) {
                    again |= ui.selectable_value(&mut self.from_end, false, "Start").changed();
                    again |= ui.selectable_value(&mut self.from_end, true, "End").changed();
                    if self.from_end {
                        ui.checkbox(&mut self.follow, "Follow").on_hover_text("Read the end again every 2 seconds");
                    }
                }
                again |= kit::ghost(ui, egui::Button::new(RichText::new(egui_phosphor::regular::ARROW_CLOCKWISE).size(14.0)).frame(false)).on_hover_text("Read the file again").clicked();
            });
            ui.separator();
            let font = FontId::monospace(12.5);
            let height = ui.fonts_mut(|f| f.row_height(&font)) + 3.0;
            let area = egui::ScrollArea::both().id_salt((self.key, self.from_end)).auto_shrink([false, false]).stick_to_bottom(self.from_end);
            ui.spacing_mut().item_spacing.y = 0.0;
            match &l.shown {
                Shown::Image { real, .. } => {
                    if let Some(t) = &self.texture {
                        let fit = ui.available_size();
                        let size = Vec2::new(real[0] as f32, real[1] as f32);
                        let scale = (fit.x / size.x).min(fit.y / size.y).min(1.0);
                        ui.centered_and_justified(|ui| ui.add(egui::Image::new(t).fit_to_exact_size(size * scale)));
                    }
                }
                Shown::Table(rows) => {
                    let columns = rows.iter().take(200).map(|r| r.len()).max().unwrap_or(0);
                    let widths: Vec<f32> = (0..columns).map(|c| rows.iter().take(200).filter_map(|r| r.get(c)).map(|t| t.chars().count()).max().unwrap_or(0).clamp(3, WIDEST) as f32 * 7.6 + 18.0).collect();
                    area.show_rows(ui, height + 4.0, rows.len(), |ui, range| {
                        for i in range {
                            let (rect, _) = ui.allocate_exact_size(Vec2::new(widths.iter().sum(), height + 4.0), egui::Sense::hover());
                            if i == 0 || i % 2 == 0 {
                                ui.painter().rect_filled(rect, 0.0, if i == 0 { pal::CARD_HOVER() } else { pal::CARD() });
                            }
                            let mut x = rect.left();
                            for (c, w) in widths.iter().enumerate() {
                                let cell = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(*w, rect.height()));
                                let text: String = rows[i].get(c).map(|t| t.chars().take(WIDEST).collect::<String>().replace('\n', " ")).unwrap_or_default();
                                ui.painter().with_clip_rect(cell.intersect(ui.clip_rect())).text(egui::pos2(x + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font.clone(), if i == 0 { pal::ACCENT() } else { pal::TEXT() });
                                x += w;
                            }
                        }
                    });
                }
                Shown::Json(t) => {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    area.show_rows(ui, height - 3.0, t.len(), |ui, range| {
                        for line in &t[range] {
                            ui.add(egui::Label::new(json_line(line, font.clone())).extend());
                        }
                    });
                }
                Shown::Text(t) => {
                    let log = is_log(&self.name);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    area.show_rows(ui, height - 3.0, t.len(), |ui, range| {
                        for line in &t[range] {
                            let color = if log { log_color(line) } else { pal::TEXT() };
                            ui.add(egui::Label::new(RichText::new(if line.is_empty() { " " } else { line }).font(font.clone()).color(color)).extend());
                        }
                    });
                }
            }
        });
        if again {
            self.reload(rt, ctx);
        }
        if !open {
            self.job.cancel();
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_keep_quotes_and_line_breaks() {
        let t = parse_csv("name;note\r\nweb;\"a; b\"\r\ndb;\"say \"\"hi\"\"\nnow\"\r\n");
        assert_eq!(t, [vec!["name", "note"], vec!["web", "a; b"], vec!["db", "say \"hi\"\nnow"]]);
        assert_eq!(parse_csv("a,b\n1,"), [vec!["a", "b"], vec!["1", ""]]);
        assert!(parse_csv("").is_empty());
    }

    #[test]
    fn files_are_shown_by_their_kind() {
        let show = |n: &str, d: &str, whole, end| read_text(n, d.as_bytes(), whole, end).unwrap();
        assert_eq!(show("a.json", "{\"a\":1}", true, false), Shown::Json(vec!["{".into(), "  \"a\": 1".into(), "}".into()]));
        assert_eq!(show("a.json", "{broken", true, false), Shown::Text(vec!["{broken".into()]));
        assert_eq!(show("app.log", "half line\nfull", false, true), Shown::Text(vec!["full".into()]));
        assert_eq!(show("a.csv", "a,b\n1,2\n3", false, false), Shown::Table(vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]));
        assert!(read_text("a.bin", &[1, 0, 2], true, false).is_err());
        assert!(is_image("Photo.JPG") && !is_image("photo") && is_log("app.log.1"));
    }

    #[test]
    fn big_images_are_made_smaller_and_bad_ones_refused() {
        let img = image::DynamicImage::new_rgb8(4000, 10);
        let mut png = std::io::Cursor::new(vec![]);
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let Shown::Image { size, real, pixels } = decode_image(png.get_ref()).unwrap() else { panic!() };
        assert_eq!((size[0], real), (2048, [4000, 10]));
        assert_eq!(pixels.len(), size[0] * size[1] * 4);
        assert!(decode_image(b"not an image").is_err());
    }

    #[test]
    fn json_colors_cover_the_whole_line() {
        for line in ["  \"a \\\" b\": -1.5e3,", "\"zażółć\": [true, null]", "\"open"] {
            assert_eq!(json_line(line, FontId::monospace(12.0)).text, line);
        }
    }
}
