use crate::a11y::Named;
use crate::app::App;
use crate::backup::Found;
use crate::job::{self, Job, SUDO};
use crate::model::{BackupKind, Host, Vault};
use crate::ssh::shell_quote as q;
use crate::ui::{self as kit, pal};
use anyhow::{bail, Result};
use egui::{FontId, RichText, Sense, Vec2};
use egui_phosphor::regular as icon;

const PAGE: usize = 100;
const MOST: usize = 1000;
const WIDEST: usize = 48;
const NULL: &str = "\u{1}";
const CUT: &str = "\n[output cut at ";

pub type Cell = Option<String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub head: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub view: bool,
    pub size: u64,
}

impl Table {
    fn label(&self) -> String {
        if self.schema.is_empty() || self.schema == "public" {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }
}

pub struct View {
    host: Host,
    db: Found,
    tables: Job<Vec<Table>>,
    filter: String,
    table: Option<Table>,
    sort: Option<(String, bool)>,
    page: usize,
    sql: String,
    rows: Job<Rows>,
    export: Job<Rows>,
}

fn mysql(f: &Found) -> bool {
    f.kind == BackupKind::Mysql
}

fn name(f: &Found, s: &str) -> String {
    let c = if mysql(f) { '`' } else { '"' };
    format!("{c}{}{c}", s.replace(c, &format!("{c}{c}")))
}

fn table_sql(f: &Found, t: &Table, sort: Option<&(String, bool)>) -> String {
    let from = if t.schema.is_empty() { name(f, &t.name) } else { format!("{}.{}", name(f, &t.schema), name(f, &t.name)) };
    let order = sort.map(|(c, down)| format!(" ORDER BY {}{}", name(f, c), if *down { " DESC" } else { "" })).unwrap_or_default();
    format!("SELECT * FROM {from}{order}")
}

pub fn check(sql: &str, backslash: bool) -> Result<String> {
    let sql = sql.trim().trim_end_matches(';').trim();
    let first = sql.trim_start_matches(['(', ' ', '\n']).split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("").to_uppercase();
    if !["SELECT", "WITH", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "TABLE", "VALUES"].contains(&first.as_str()) {
        bail!("Only reading is possible here. Start with SELECT, WITH, SHOW or EXPLAIN. To change data, open the database in a terminal.");
    }
    let mut bare = String::new();
    let mut quote: Option<char> = None;
    let mut chars = sql.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(_) if c == '\\' && backslash => {
                chars.next();
            }
            Some(open) if c == open => quote = None,
            Some('\'') => {}
            Some('"') if backslash => {}
            Some(_) => bare.push(c),
            None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
            None if c == ';' => bail!("Run one question at a time, without ; in the middle."),
            None if c == '\\' => bail!("Commands that start with \\ do not work here."),
            None => bare.push(c),
        }
    }
    only_reads(&bare)?;
    Ok(sql.to_string())
}

const SERVER_FUNCTIONS: [&str; 19] = [
    "PG_TERMINATE_BACKEND", "PG_CANCEL_BACKEND", "PG_RELOAD_CONF", "PG_ROTATE_LOGFILE", "PG_PROMOTE", "PG_SWITCH_WAL", "PG_READ_FILE", "PG_READ_BINARY_FILE", "PG_LS_DIR", "PG_STAT_FILE", "PG_DROP_REPLICATION_SLOT", "PG_CREATE_RESTORE_POINT", "SET_CONFIG", "LO_IMPORT",
    "LO_EXPORT", "LOAD_FILE", "SYS_EXEC", "SYS_EVAL", "KILL",
];

fn only_reads(bare: &str) -> Result<()> {
    if bare.contains("/*!") || bare.contains("/*M!") {
        bail!("Comments that start with /*! do not work here.");
    }
    let mut plain = String::new();
    let mut rest = bare;
    while let Some(i) = rest.find("/*") {
        plain.push_str(&rest[..i]);
        plain.push(' ');
        rest = rest[i..].find("*/").map_or("", |j| &rest[i + j + 2..]);
    }
    plain.push_str(rest);
    let words: Vec<String> = plain.replace('(', " ( ").to_uppercase().split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ')')).filter(|w| !w.is_empty()).map(String::from).collect();
    for w in words.windows(2) {
        if w[0] == "INTO" && matches!(w[1].as_str(), "OUTFILE" | "DUMPFILE") {
            bail!("Only reading is possible here. This would write a file on the server.");
        }
        if w[1] == "(" && (SERVER_FUNCTIONS.contains(&w[0].as_str()) || w[0].starts_with("DBLINK")) {
            bail!("Only reading is possible here. {} can change the server or read its files. Use a terminal for that.", w[0].to_lowercase());
        }
    }
    Ok(())
}

pub fn command(f: &Found, sql: &str) -> String {
    let limited = format!("SET SESSION /*!50708 MAX_EXECUTION_TIME=25000, */ /*M!100101 max_statement_time=25, */ wait_timeout=600; {sql}");
    let sql = if mysql(f) { limited.as_str() } else { sql };
    let pg_options = "-c default_transaction_read_only=on -c statement_timeout=25000";
    let pg = format!("-X --csv -v ON_ERROR_STOP=1 -v FETCH_COUNT=500 -P {}", q(&format!("null={NULL}")));
    let my = "--batch --default-character-set=utf8mb4 --init-command=\"SET SESSION TRANSACTION READ ONLY\"";
    match (mysql(f), f.container.is_empty()) {
        (false, true) => format!("{SUDO}cd /; if [ \"$(id -u)\" = 0 ]; then R='runuser -u postgres --'; else R='sudo -n -u postgres'; fi; $R env PGOPTIONS={} psql {pg} -d {} -c {}", q(pg_options), q(&f.db), q(sql)),
        (true, true) => format!("{SUDO}$S mysql {my} -D {} -e {}", q(&f.db), q(sql)),
        (false, false) => {
            let inner = format!("exec psql -U \"${{POSTGRES_USER:-postgres}}\" {pg} -d \"$BURROW_DB\" -c \"$BURROW_SQL\"");
            format!("{SUDO}$S docker exec -e PGOPTIONS={} -e BURROW_DB={} -e BURROW_SQL={} {} sh -c {}", q(pg_options), q(&f.db), q(sql), q(&f.container), q(&inner))
        }
        (true, false) => {
            let inner = format!("export MYSQL_PWD=\"${{MYSQL_ROOT_PASSWORD:-$MARIADB_ROOT_PASSWORD}}\"; exec \"$(command -v mysql || command -v mariadb)\" -uroot {my} -D \"$BURROW_DB\" -e \"$BURROW_SQL\"");
            format!("{SUDO}$S docker exec -e BURROW_DB={} -e BURROW_SQL={} {} sh -c {}", q(&f.db), q(sql), q(&f.container), q(&inner))
        }
    }
}

fn unescape(s: &str) -> Cell {
    if s == "NULL" {
        return None;
    }
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('0') => '\0',
                Some(c) => c,
                None => '\\',
            }),
            c => out.push(c),
        }
    }
    Some(out)
}

pub fn parse(out: &str, mysql: bool) -> Rows {
    let (text, cut) = match out.rfind(CUT) {
        Some(i) => (&out[..i], true),
        None => (out, false),
    };
    let mut all: Vec<Vec<Cell>> = if mysql {
        text.lines().map(|l| l.split('\t').map(unescape).collect()).collect()
    } else {
        crate::preview::split_csv(text, ',').into_iter().map(|r| r.into_iter().map(|c| (c != NULL).then_some(c)).collect()).collect()
    };
    if cut {
        all.pop();
    }
    if all.is_empty() {
        return Rows::default();
    }
    let head = all.remove(0).into_iter().map(|c| c.unwrap_or("NULL".into())).collect();
    Rows { head, rows: all, cut }
}

pub async fn ask(host: &Host, vault: &Vault, f: &Found, sql: &str) -> Result<Rows> {
    let r = job::sh(host, vault, &command(f, sql), 40).await?;
    if r.exit_code != Some(0) {
        let e = r.stderr.lines().find_map(|l| l.find("ERROR").map(|i| l[i..].to_string())).unwrap_or_else(|| r.stderr.trim().to_string());
        bail!("{}", if e.is_empty() { "The database gave no answer.".into() } else { e });
    }
    Ok(parse(&r.stdout, mysql(f)))
}

const PG_TABLES: &str = "select n.nspname, c.relname, c.relkind in ('v','m'), pg_total_relation_size(c.oid) from pg_class c join pg_namespace n on n.oid = c.relnamespace where c.relkind in ('r','p','v','m','f') and n.nspname <> 'information_schema' and n.nspname not like 'pg\\_%' order by n.nspname <> 'public', 1, 2";
const MY_TABLES: &str = "select '', table_name, table_type <> 'BASE TABLE', coalesce(data_length + index_length, 0) from information_schema.tables where table_schema = database() order by 2";

pub async fn tables(host: &Host, vault: &Vault, f: &Found) -> Result<Vec<Table>> {
    let r = ask(host, vault, f, if mysql(f) { MY_TABLES } else { PG_TABLES }).await?;
    Ok(r.rows
        .into_iter()
        .filter_map(|r| {
            let [schema, name, view, size] = <[Cell; 4]>::try_from(r).ok()?;
            Some(Table { schema: schema.unwrap_or_default(), name: name?, view: matches!(view.as_deref(), Some("t" | "1")), size: size.and_then(|s| s.parse().ok()).unwrap_or(0) })
        })
        .collect())
}

pub fn to_csv(r: &Rows) -> String {
    let cell = |s: &str| if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let line = |cells: Vec<String>| cells.join(",") + "\r\n";
    let mut out = line(r.head.iter().map(|h| cell(h)).collect());
    for row in &r.rows {
        out += &line(row.iter().map(|c| c.as_deref().map(cell).unwrap_or_default()).collect());
    }
    out
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_questions_are_allowed() {
        assert_eq!(check(" select ';' ; ", false).unwrap(), "select ';'");
        assert!(check("(select 1) union (select 2)", false).is_ok() && check("with a as (select 1) select * from a", false).is_ok());
        for bad in ["delete from t", "", "select 1; delete from t", "\\! id", "select 1 \\! id", "update t set a = 1", "select '\\'; drop table t"] {
            assert!(check(bad, false).is_err(), "{bad}");
        }
        assert!(check(r"select 'it\'s; fine'", true).is_ok());
    }

    #[test]
    fn answers_are_read() {
        let pg = parse("a,b,c;d\n1,\u{1},\"x,\ny\"\n2,,\"\"\"q\"\"\"\n", false);
        assert_eq!(pg.head, ["a", "b", "c;d"]);
        assert_eq!(pg.rows, [vec![Some("1".into()), None, Some("x,\ny".into())], vec![Some("2".into()), Some(String::new()), Some("\"q\"".into())]]);
        assert_eq!(to_csv(&pg), "a,b,c;d\r\n1,,\"x,\ny\"\r\n2,,\"\"\"q\"\"\"\r\n");
        let my = parse("a\tb\n1\tx\\ty\\nz\n2\tNULL\n", true);
        assert_eq!(my.rows, [vec![Some("1".into()), Some("x\ty\nz".into())], vec![Some("2".into()), None]]);
        assert!(parse("a\n1\n2\n[output cut at 16 MB]", true).cut && parse("", false) == Rows::default());
    }

    #[test]
    fn names_are_quoted() {
        let pg = Found { kind: BackupKind::Postgres, container: String::new(), db: "it's".into() };
        let t = Table { schema: "my\"s".into(), name: "T".into(), view: false, size: 0 };
        assert_eq!(table_sql(&pg, &t, Some(&("a b".into(), true))), "SELECT * FROM \"my\"\"s\".\"T\" ORDER BY \"a b\" DESC");
        assert!(command(&pg, "select 1").contains(r"-d 'it'\''s'") && command(&pg, "select 1").contains("default_transaction_read_only=on"));
        let my = Found { kind: BackupKind::Mysql, container: "db".into(), db: "x".into() };
        assert_eq!(table_sql(&my, &Table { schema: String::new(), name: "a`b".into(), view: false, size: 0 }, None), "SELECT * FROM `a``b`");
        assert!(command(&my, "select 1").contains("READ ONLY"));
    }

    #[test]
    fn reading_only_blocks_files_and_server_functions() {
        for bad in ["select * from t into outfile '/tmp/x'", "SELECT a INTO  DUMPFILE '/tmp/x' FROM t", "select pg_terminate_backend(12)", "select PG_CANCEL_BACKEND (12)", "select lo_export(1, '/tmp/x')", "select pg_read_file('/etc/passwd')", "select load_file('/etc/passwd')", "select pg_reload_conf()", "select dblink_exec('x', 'drop table t')", "with a as (select 1) select sys_exec('id')"] {
            assert!(check(bad, false).is_err(), "{bad}");
        }
        for ok in ["select 'into outfile'", "select outfile from t", "select pg_size_pretty(1)", "select load_file_count from t"] {
            assert!(check(ok, false).is_ok(), "{ok}");
        }
    }

    #[test]
    fn mysql_questions_have_a_time_limit() {
        for container in ["", "db"] {
            let c = command(&Found { kind: BackupKind::Mysql, db: "shop".into(), container: container.into() }, "select 1");
            assert!(c.contains("MAX_EXECUTION_TIME=25000") && c.contains("max_statement_time=25"), "{c}");
        }
    }
}
