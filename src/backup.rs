use crate::app::App;
use crate::job::{self, Job, SUDO};
use crate::model::{BackupJob, BackupKind, Host, Vault};
use crate::ssh::{shell_quote, SshHandle};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, bail, Result};
use egui::RichText;
use egui_phosphor::regular as icon;
use russh::ChannelMsg;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: BackupKind,
    pub container: String,
    pub db: String,
}

pub struct Finished {
    pub id: String,
    pub ok: bool,
    pub note: String,
    pub scheduled: bool,
}

#[derive(Default)]
pub struct BackupState {
    pub running: Arc<Mutex<std::collections::HashSet<String>>>,
    pub stop: Arc<tokio::sync::watch::Sender<String>>,
    pub done: Arc<Mutex<Vec<Finished>>>,
    pub edit: Option<BackupJob>,
    pub found: Job<Vec<Found>>,
    pub restore: Option<(BackupJob, Vec<(PathBuf, u64, String)>, Option<PathBuf>)>,
    pub restoring: Job<String>,
    pub no_safety_copy: bool,
    pub checked_at: Option<Instant>,
    pub delete: Option<String>,
}

pub fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn file_part(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    let t = t.trim_matches(|c| c == '.' || c == '_').to_string();
    if t.is_empty() { "backup".into() } else { t.chars().take(60).collect() }
}

pub fn root(v: &Vault) -> PathBuf {
    let d = v.settings.backup_dir.trim();
    if !d.is_empty() {
        return PathBuf::from(d);
    }
    let old = dirs::document_dir().map(|d| d.join("Burrow backups")).filter(|d| d.is_dir());
    old.unwrap_or_else(|| dirs::home_dir().unwrap_or_else(std::env::temp_dir).join("Burrow backups"))
}

fn cloud_folder(p: &Path) -> Option<&'static str> {
    let t = p.to_string_lossy().to_lowercase();
    [("onedrive", "OneDrive"), ("dropbox", "Dropbox"), ("google drive", "Google Drive"), ("googledrive", "Google Drive"), ("my drive", "Google Drive"), ("icloud", "iCloud"), ("clouddocs", "iCloud")].into_iter().find(|(k, _)| t.contains(k)).map(|(_, n)| n)
}

pub fn folder(v: &Vault, j: &BackupJob) -> PathBuf {
    let host = v.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_else(|| "server".into());
    root(v).join(file_part(&host)).join(format!("{}-{}", file_part(&j.name), &j.id[..j.id.len().min(6)]))
}

fn ext(kind: BackupKind) -> &'static str {
    match kind {
        BackupKind::Postgres => "dump",
        BackupKind::Mysql => "sql.gz",
        BackupKind::Folder => "tar.gz",
    }
}

fn split_folder(path: &str) -> (String, String) {
    let p = crate::disk::norm(path);
    (crate::disk::parent(&p), p.rsplit('/').next().unwrap_or("").to_string())
}

pub fn dump_cmd(j: &BackupJob) -> Result<String> {
    match j.kind {
        BackupKind::Folder => {
            let (parent, name) = split_folder(&j.target);
            if name.is_empty() {
                bail!("Pick a folder, not the whole disk");
            }
            Ok(format!("{SUDO}$S tar -czf - -C {} {}", shell_quote(&parent), shell_quote(&name)))
        }
        _ if !safe_name(&j.target) => bail!("The database name can only have letters, digits, _ - and ."),
        _ if !j.container.is_empty() && !safe_name(&j.container) => bail!("The container name can only have letters, digits, _ - and ."),
        BackupKind::Postgres if !j.container.is_empty() => Ok(format!("{SUDO}$S docker exec {} sh -c \"pg_dump -U \\\"\\${{POSTGRES_USER:-postgres}}\\\" -Fc '{}'\"", j.container, j.target)),
        BackupKind::Postgres => Ok(format!(
            "if [ \"$(id -u)\" = 0 ]; then runuser -u postgres -- pg_dump -Fc '{0}'; elif sudo -n true 2>/dev/null; then sudo -n -u postgres pg_dump -Fc '{0}'; else pg_dump -Fc '{0}'; fi",
            j.target
        )),
        BackupKind::Mysql if !j.container.is_empty() => Ok(format!(
            "{SUDO}$S docker exec {} sh -c \"export MYSQL_PWD=\\\"\\${{MYSQL_ROOT_PASSWORD:-\\$MARIADB_ROOT_PASSWORD}}\\\"; D=\\$(command -v mysqldump || command -v mariadb-dump); exec \\$D --single-transaction --routines --events -uroot '{}'\"",
            j.container, j.target
        )),
        BackupKind::Mysql => Ok(format!("{SUDO}D=$(command -v mysqldump || command -v mariadb-dump); $S $D --single-transaction --routines --events '{}'", j.target)),
    }
}

pub fn restore_cmd(j: &BackupJob) -> Result<String> {
    match j.kind {
        BackupKind::Folder => {
            let (parent, _) = split_folder(&j.target);
            Ok(format!("{SUDO}$S tar -xzf - -C {}", shell_quote(&parent)))
        }
        _ if !safe_name(&j.target) || (!j.container.is_empty() && !safe_name(&j.container)) => bail!("Bad database or container name"),
        BackupKind::Postgres if !j.container.is_empty() => Ok(format!("{SUDO}$S docker exec -i {} sh -c \"pg_restore -U \\\"\\${{POSTGRES_USER:-postgres}}\\\" --clean --if-exists -d '{}'\"", j.container, j.target)),
        BackupKind::Postgres => Ok(format!(
            "if [ \"$(id -u)\" = 0 ]; then runuser -u postgres -- pg_restore --clean --if-exists -d '{0}'; elif sudo -n true 2>/dev/null; then sudo -n -u postgres pg_restore --clean --if-exists -d '{0}'; else pg_restore --clean --if-exists -d '{0}'; fi",
            j.target
        )),
        BackupKind::Mysql if !j.container.is_empty() => Ok(format!(
            "{SUDO}$S docker exec -i {} sh -c \"export MYSQL_PWD=\\\"\\${{MYSQL_ROOT_PASSWORD:-\\$MARIADB_ROOT_PASSWORD}}\\\"; exec mysql -uroot '{}'\"",
            j.container, j.target
        )),
        BackupKind::Mysql => Ok(format!("{SUDO}$S mysql '{}'", j.target)),
    }
}

pub const FIND_CMD: &str = r#"if command -v psql >/dev/null 2>&1; then
  Q="select datname from pg_database where not datistemplate"
  if [ "$(id -u)" = 0 ]; then runuser -u postgres -- psql -Atc "$Q" 2>/dev/null; elif [ -n "$S" ]; then sudo -n -u postgres psql -Atc "$Q" 2>/dev/null; fi | sed 's/^/pg||/'
fi
if command -v mysql >/dev/null 2>&1; then $S mysql -N -e 'show databases' 2>/dev/null | sed 's/^/my||/'; fi
if command -v docker >/dev/null 2>&1; then
  $S docker ps --format '{{.Names}}|{{.Image}}' 2>/dev/null | while IFS='|' read n i; do
    case "$i" in
      *postgres*|*postgis*|*timescale*) $S docker exec "$n" sh -c "psql -U \"\${POSTGRES_USER:-postgres}\" -Atc 'select datname from pg_database where not datistemplate'" 2>/dev/null | sed "s/^/pg|$n|/" ;;
      *mysql*|*mariadb*) $S docker exec "$n" sh -c "export MYSQL_PWD=\"\${MYSQL_ROOT_PASSWORD:-\$MARIADB_ROOT_PASSWORD}\"; mysql -uroot -N -e 'show databases'" 2>/dev/null | sed "s/^/my|$n|/" ;;
    esac
  done
fi
true"#;

pub fn parse_found(out: &str) -> Vec<Found> {
    let skip = ["postgres", "information_schema", "performance_schema", "mysql", "sys"];
    let mut v = vec![];
    for line in out.lines() {
        let parts: Vec<&str> = line.trim().splitn(3, '|').collect();
        let [k, c, db] = parts.as_slice() else { continue };
        let kind = match *k {
            "pg" => BackupKind::Postgres,
            "my" => BackupKind::Mysql,
            _ => continue,
        };
        let db = db.trim();
        if skip.contains(&db) || !safe_name(db) {
            continue;
        }
        let f = Found { kind, container: c.to_string(), db: db.to_string() };
        if !v.contains(&f) {
            v.push(f);
        }
    }
    v
}

fn tail(err: &[u8]) -> String {
    let t = String::from_utf8_lossy(err);
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty() && !l.contains("Using a password on the command line")).collect();
    lines[lines.len().saturating_sub(3)..].join("\n")
}

fn verify(path: &Path, kind: BackupKind) -> Result<()> {
    let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
    let bad = |e: std::io::Error| anyhow!("The copy is damaged and was not kept: {e}");
    match kind {
        BackupKind::Postgres => {
            let mut magic = [0u8; 5];
            file.read_exact(&mut magic).map_err(bad)?;
            if &magic != b"PGDMP" {
                bail!("The server sent something that is not a PostgreSQL copy");
            }
        }
        BackupKind::Mysql => {
            std::io::copy(&mut flate2::read::GzDecoder::new(file), &mut std::io::sink()).map_err(bad)?;
        }
        BackupKind::Folder => {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
            for e in tar.entries().map_err(bad)? {
                e.map_err(bad)?;
            }
            std::io::copy(&mut tar.into_inner(), &mut std::io::sink()).map_err(bad)?;
        }
    }
    Ok(())
}

async fn dump_to(h: &SshHandle, cmd: &str, out: &Path, kind: BackupKind) -> Result<u64> {
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    let file = crate::secure::private_options().write(true).create(true).truncate(true).open(out).map_err(|e| anyhow!("Cannot write {}: {e}", out.display()))?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(32);
    let writer = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut file = file;
        if kind == BackupKind::Mysql {
            let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            while let Some(chunk) = rx.blocking_recv() {
                gz.write_all(&chunk)?;
            }
            file = gz.finish()?;
        } else {
            while let Some(chunk) = rx.blocking_recv() {
                file.write_all(&chunk)?;
            }
        }
        file.sync_all()?;
        Ok(())
    });
    let (mut n, mut err, mut code) = (0u64, Vec::new(), None);
    let mut broken = false;
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                n += data.len() as u64;
                if tx.send(data.to_vec()).await.is_err() {
                    broken = true;
                    break;
                }
            }
            ChannelMsg::ExtendedData { data, .. } if err.len() < 65536 => err.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    drop(tx);
    let r: Result<()> = match writer.await {
        Ok(Ok(())) if !broken => Ok(()),
        Ok(Ok(())) => Err(anyhow!("Could not write the backup file")),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(anyhow!("{e}")),
    };
    let fail = |why: String| {
        let _ = std::fs::remove_file(out);
        Err(anyhow!(why))
    };
    if let Err(e) = r {
        return fail(e.to_string());
    }
    if code != Some(0) && !(kind == BackupKind::Folder && code == Some(1)) {
        let t = tail(&err);
        return fail(if t.is_empty() { format!("The server stopped with exit code {}", code.map(|c| c.to_string()).unwrap_or("?".into())) } else { t });
    }
    if n == 0 {
        return fail("The server sent nothing".into());
    }
    let path = out.to_path_buf();
    if let Err(e) = tokio::task::spawn_blocking(move || verify(&path, kind)).await? {
        return fail(e.to_string());
    }
    Ok(n)
}

async fn feed_from(h: &SshHandle, cmd: &str, src: &Path, gunzip: bool) -> Result<()> {
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    let file = std::fs::File::open(src)?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(32);
    let reader = tokio::task::spawn_blocking(move || {
        let mut reader: Box<dyn Read + Send> = if gunzip { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.blocking_send(Ok(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    let mut writer = ch.make_writer();
    let send = async move {
        while let Some(chunk) = rx.recv().await {
            writer.write_all(&chunk?).await?;
        }
        writer.shutdown().await?;
        Ok::<(), anyhow::Error>(())
    };
    let (mut err, mut code) = (Vec::new(), None);
    let read = async {
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::ExtendedData { data, .. } if err.len() < 65536 => err.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
    };
    let (sent, _) = tokio::join!(send, read);
    let _ = reader.await;
    sent?;
    if code != Some(0) {
        let t = tail(&err);
        bail!("{}", if t.is_empty() { format!("The server stopped with exit code {}", code.map(|c| c.to_string()).unwrap_or("?".into())) } else { t });
    }
    Ok(())
}

pub fn files(dir: &Path) -> Vec<(PathBuf, u64, String)> {
    let mut v: Vec<(PathBuf, u64, String)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with("20") && !e.file_name().to_string_lossy().ends_with(".part"))
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    m.is_file().then(|| (e.path(), m.len(), e.file_name().to_string_lossy().to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.2.cmp(&a.2));
    v
}

pub fn prune(dir: &Path, keep: u32) {
    let (safety, normal): (Vec<_>, Vec<_>) = files(dir).into_iter().partition(|f| f.2.contains(SAFETY));
    for (p, _, _) in normal.into_iter().skip(keep.max(1) as usize).chain(safety.into_iter().skip(3)) {
        let _ = std::fs::remove_file(p);
    }
}

const SAFETY: &str = "_before-restore";

fn remove_unfinished(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

async fn copy_now(job: &BackupJob, host: &Host, vault: &Vault, mark: &str) -> Result<u64> {
    let dir = folder(vault, job);
    std::fs::create_dir_all(&dir).map_err(|e| anyhow!("Cannot create {}: {e}", dir.display()))?;
    crate::secure::restrict_dir(&dir);
    let cmd = dump_cmd(job)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S").to_string();
    remove_unfinished(&dir);
    let fin = dir.join(format!("{stamp}{mark}.{}", ext(job.kind)));
    let part = dir.join(format!("{stamp}{mark}.{}.part", ext(job.kind)));
    let c = job::connect(host, vault).await?;
    let n = dump_to(&c.handle, &cmd, &part, job.kind).await?;
    std::fs::rename(&part, &fin)?;
    prune(&dir, job.keep);
    Ok(std::fs::metadata(&fin).map(|m| m.len()).unwrap_or(n))
}

pub async fn run(job: BackupJob, host: Host, vault: Vault) -> Result<String> {
    let size = copy_now(&job, &host, &vault, "").await?;
    Ok(format!("Saved and checked, {}", job::human(size)))
}

pub async fn restore(job: BackupJob, host: Host, vault: Vault, file: PathBuf, safety: bool) -> Result<String> {
    let cmd = restore_cmd(&job)?;
    let (path, kind) = (file.clone(), job.kind);
    tokio::task::spawn_blocking(move || verify(&path, kind)).await??;
    if safety {
        copy_now(&job, &host, &vault, SAFETY).await.map_err(|e| anyhow!("Nothing was restored, because the safety copy failed: {e}. Untick it to restore anyway."))?;
    }
    let c = job::connect(&host, &vault).await?;
    feed_from(&c.handle, &cmd, &file, job.kind == BackupKind::Mysql).await?;
    Ok(format!("Restored {} from {}", job.target, file.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()))
}

pub fn due(j: &BackupJob, now: chrono::NaiveDateTime) -> bool {
    if j.every_hours == 0 {
        return false;
    }
    match chrono::NaiveDateTime::parse_from_str(&j.last_at, "%Y-%m-%d %H:%M:%S") {
        Ok(t) => {
            let passed = (now - t).num_minutes();
            let wait = if j.last_ok { j.every_hours as i64 * 60 - 5 } else { 60 };
            passed < 0 || passed >= wait
        }
        Err(_) => true,
    }
}

pub fn start(app: &mut App, job: &BackupJob, scheduled: bool) {
    let st = &app.pages.backups;
    if !st.running.lock().insert(job.id.clone()) {
        return;
    }
    let Some(host) = app.vault.host_by_id(&job.host_id).cloned() else {
        st.running.lock().remove(&job.id);
        return;
    };
    st.stop.send_replace(String::new());
    let mut stopped = st.stop.subscribe();
    let (running, done, ctx, vault, job) = (st.running.clone(), st.done.clone(), app.shared.ctx.clone(), app.vault.clone(), job.clone());
    app.shared.rt.spawn(async move {
        let dir = folder(&vault, &job);
        let work = run(job.clone(), host, vault);
        let work = async move { if scheduled { crate::ssh::quietly(work).await } else { work.await } };
        let r = tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(6 * 3600), work) => r.unwrap_or_else(|_| Err(anyhow!("Took longer than 6 hours"))),
            _ = stopped.wait_for(|id| *id == job.id) => Err(anyhow!("Stopped by you")),
        };
        let (ok, note) = match r {
            Ok(n) => (true, n),
            Err(e) => {
                remove_unfinished(&dir);
                (false, e.to_string())
            }
        };
        running.lock().remove(&job.id);
        done.lock().push(Finished { id: job.id.clone(), ok, note, scheduled });
        ctx.request_repaint();
    });
}

pub fn tick(app: &mut App) {
    let finished: Vec<Finished> = std::mem::take(&mut *app.pages.backups.done.lock());
    for f in finished {
        let (name, failed_before) = app.vault.backups.iter().find(|j| j.id == f.id).map(|j| (j.name.clone(), !j.last_ok && !j.last_at.is_empty())).unwrap_or_default();
        if let Some(j) = app.vault.backups.iter_mut().find(|j| j.id == f.id) {
            j.last_at = crate::model::now();
            j.last_ok = f.ok;
            j.last_note = f.note.clone();
        }
        app.save();
        if f.ok {
            if !f.scheduled {
                app.toast(format!("Backup {name}: {}", f.note), true);
            }
        } else if !(f.scheduled && failed_before) {
            app.toast(format!("Backup {name} failed: {}", f.note), false);
            if f.scheduled {
                crate::alerts::notify(&format!("Burrow: backup {name} failed"), &f.note);
            }
        }
    }
    if app.pages.backups.checked_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
        return;
    }
    if app.started_at().elapsed() < Duration::from_secs(20) {
        return;
    }
    app.pages.backups.checked_at = Some(Instant::now());
    let now = chrono::Local::now().naive_local();
    let jobs: Vec<BackupJob> = app.vault.backups.iter().filter(|j| due(j, now)).cloned().collect();
    for j in jobs {
        start(app, &j, true);
    }
}

fn every_label(h: u32) -> String {
    match h {
        0 => "Only when I click".into(),
        24 => "Every day".into(),
        168 => "Every week".into(),
        h => format!("Every {h} hours"),
    }
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    crate::pages::head(app, ui, "Copies of your databases and folders, saved on this computer. Scheduled ones run while Burrow is open, and catch up when it starts.", |app, ui| {
        if ui.add(kit::primary_button("+ New backup")).clicked() {
            let host_id = app.vault.hosts.first().map(|h| h.id.clone()).unwrap_or_default();
            app.pages.backups.edit = Some(BackupJob { host_id, ..Default::default() });
            app.pages.backups.found.reset();
        }
    });
    let dir = root(&app.vault);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{}  Saved in {}", icon::FOLDER, dir.display())).size(12.5).color(pal::MUTED()));
        if ui.small_button("Change").clicked() {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                app.vault.settings.backup_dir = p.to_string_lossy().to_string();
                app.save();
            }
        }
        if ui.small_button("Open").clicked() {
            let _ = std::fs::create_dir_all(&dir);
            crate::files::open_with_system(&dir.to_string_lossy());
        }
    });
    if let Some(cloud) = cloud_folder(&dir) {
        ui.label(RichText::new(format!("{}  These files are not encrypted and this folder is copied to {cloud}. Pick a folder outside it if the data is private.", icon::WARNING)).size(12.0).color(pal::WARN()));
    } else {
        ui.label(RichText::new("The files are not encrypted: anyone who can open this folder can read them.").size(12.0).color(pal::MUTED()));
    }
    ui.add_space(10.0);
    editor(app, ui);
    let running = app.pages.backups.running.lock().clone();
    let mut go: Option<BackupJob> = None;
    let mut restore_of: Option<BackupJob> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.vault.backups.is_empty() && app.pages.backups.edit.is_none() {
            ui.label(RichText::new("No backups yet. Click New backup, pick a server and Burrow finds its databases for you.").color(pal::MUTED()));
        }
        for j in app.vault.backups.clone() {
            let host = app.vault.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_else(|| "missing server".into());
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let ic = if j.kind == BackupKind::Folder { icon::FOLDER } else { icon::DATABASE };
                    kit::avatar(ui, ic, pal::ACCENT(), 32.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 430.0).max(140.0));
                        ui.label(RichText::new(&j.name).strong().color(pal::TEXT()));
                        let place = if j.container.is_empty() { String::new() } else { format!(" in container {}", j.container) };
                        ui.label(RichText::new(format!("{} {}{place} on {host} · {} · keeps {}", j.kind.label(), j.target, every_label(j.every_hours).to_lowercase(), j.keep)).size(12.0).color(pal::MUTED()));
                        if running.contains(&j.id) {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Backing up...").size(12.0).color(pal::ACCENT()));
                                if ui.small_button("Stop").clicked() {
                                    app.pages.backups.stop.send_replace(j.id.clone());
                                }
                            });
                        } else if !j.last_at.is_empty() {
                            let (c, mark) = if j.last_ok { (pal::OK(), icon::CHECK_CIRCLE) } else { (pal::DANGER(), icon::WARNING) };
                            ui.label(RichText::new(format!("{mark}  {}: {}", &j.last_at[..j.last_at.len().min(16)], j.last_note)).size(12.0).color(c));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(icon::TRASH).on_hover_text("Delete this backup plan (the saved files stay)").clicked() {
                            app.pages.backups.delete = Some(j.id.clone());
                        }
                        if ui.button("\u{E3B4}").on_hover_text("Edit").clicked() {
                            app.pages.backups.edit = Some(j.clone());
                        }
                        if ui.button(format!("{}  Files", icon::FOLDER_OPEN)).clicked() {
                            let d = folder(&app.vault, &j);
                            let _ = std::fs::create_dir_all(&d);
                            crate::files::open_with_system(&d.to_string_lossy());
                        }
                        if ui.button(format!("{}  Restore...", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                            restore_of = Some(j.clone());
                        }
                        if ui.add_enabled(!running.contains(&j.id), kit::primary_button("Back up now")).clicked() {
                            go = Some(j.clone());
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
    if let Some(j) = go {
        start(app, &j, false);
    }
    if let Some(j) = restore_of {
        let list = files(&folder(&app.vault, &j));
        app.pages.backups.restoring.reset();
        app.pages.backups.restore = Some((j, list, None));
    }
    if let Some(id) = app.pages.backups.delete.clone() {
        let mut answer = None;
        egui::Window::new("Delete backup plan").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ui.ctx(), |ui| {
            ui.label("Burrow stops making these backups. Files already saved on this computer stay where they are.");
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Delete").color(egui::Color32::WHITE)).fill(pal::DANGER())).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer == Some(true) {
            app.vault.backups.retain(|j| j.id != id);
            app.save();
        }
        if answer.is_some() {
            app.pages.backups.delete = None;
        }
    }
    restore_window(app, ui.ctx());
}

fn editor(app: &mut App, ui: &mut egui::Ui) {
    let Some(mut j) = app.pages.backups.edit.take() else { return };
    let mut keep = true;
    let mut find = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new("backup-edit").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label("Server");
            let current = app.vault.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_else(|| "Pick a server".into());
            egui::ComboBox::from_id_salt("backup-host").width(260.0).selected_text(current).show_ui(ui, |ui| {
                for h in &app.vault.hosts {
                    if ui.selectable_label(h.id == j.host_id, h.display_name()).clicked() {
                        j.host_id = h.id.clone();
                        app.pages.backups.found.reset();
                    }
                }
            });
            ui.end_row();
            ui.label("What");
            ui.horizontal(|ui| {
                for k in [BackupKind::Postgres, BackupKind::Mysql, BackupKind::Folder] {
                    ui.selectable_value(&mut j.kind, k, k.label());
                }
            });
            ui.end_row();
            if j.kind == BackupKind::Folder {
                ui.label("Folder");
                ui.add(kit::field(&mut j.target).hint_text("/var/www/uploads").desired_width(320.0));
                ui.end_row();
            } else {
                ui.label("Database");
                ui.horizontal(|ui| {
                    ui.add(kit::field(&mut j.target).hint_text("name").desired_width(160.0));
                    ui.label(RichText::new("container").color(pal::MUTED()));
                    ui.add(kit::field(&mut j.container).hint_text("none").desired_width(140.0));
                    if ui.add_enabled(!app.pages.backups.found.running() && !j.host_id.is_empty(), egui::Button::new(format!("{}  Find on server", icon::MAGNIFYING_GLASS))).clicked() {
                        find = true;
                    }
                });
                ui.end_row();
            }
            ui.label("When");
            egui::ComboBox::from_id_salt("backup-every").width(200.0).selected_text(every_label(j.every_hours)).show_ui(ui, |ui| {
                for h in [0, 6, 12, 24, 168] {
                    ui.selectable_value(&mut j.every_hours, h, every_label(h));
                }
            });
            ui.end_row();
            ui.label("Keep");
            ui.add(egui::DragValue::new(&mut j.keep).range(1..=365).suffix(" newest copies"));
            ui.end_row();
            ui.label("Name");
            ui.add(kit::field(&mut j.name).hint_text("shown in the list").desired_width(260.0));
            ui.end_row();
        });
        if j.kind != BackupKind::Folder {
            let found = &app.pages.backups.found;
            if found.running() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Looking for databases...").color(pal::MUTED()));
                });
            }
            match found.result() {
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(RichText::new("No databases found. Burrow looks for PostgreSQL and MySQL on the server and in Docker; it needs sudo without a password for databases owned by root.").size(12.0).color(pal::MUTED()));
                }
                Some(Ok(list)) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Found:").color(pal::MUTED()));
                        for f in list {
                            let where_ = if f.container.is_empty() { String::new() } else { format!(" ({})", f.container) };
                            let short = if f.kind == BackupKind::Postgres { "PostgreSQL" } else { "MySQL" };
                            if ui.button(format!("{short} {}{where_}", f.db)).clicked() {
                                j.kind = f.kind;
                                j.target = f.db.clone();
                                j.container = f.container.clone();
                            }
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).size(12.0).color(pal::DANGER()));
                }
                None => {}
            }
        }
        let problem = if j.host_id.is_empty() {
            Some("Pick a server")
        } else if j.target.trim().is_empty() {
            Some(if j.kind == BackupKind::Folder { "Enter a folder" } else { "Enter or find a database" })
        } else {
            dump_cmd(&j).err().map(|_| "Check the name: only letters, digits, _ - and .")
        };
        if let Some(p) = problem {
            ui.label(RichText::new(p).size(12.0).color(pal::MUTED()));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(problem.is_none(), kit::primary_button("Save")).clicked() {
                j.target = j.target.trim().to_string();
                j.container = j.container.trim().to_string();
                if j.name.trim().is_empty() {
                    j.name = j.target.rsplit('/').find(|s| !s.is_empty()).unwrap_or("backup").to_string();
                }
                match app.vault.backups.iter_mut().find(|x| x.id == j.id) {
                    Some(x) => *x = j.clone(),
                    None => app.vault.backups.push(j.clone()),
                }
                app.save();
                keep = false;
            }
            if ui.button("Cancel").clicked() {
                keep = false;
            }
        });
    });
    if find {
        if let Some(host) = app.vault.host_by_id(&j.host_id).cloned() {
            let vault = app.vault.clone();
            app.pages.backups.found.start(&app.shared.rt, &app.shared.ctx, async move {
                let out = job::sh(&host, &vault, &format!("{SUDO}{FIND_CMD}"), 60).await?;
                Ok(parse_found(&out.stdout))
            });
        }
    }
    if keep {
        app.pages.backups.edit = Some(j);
    }
    ui.add_space(10.0);
}

fn restore_window(app: &mut App, ctx: &egui::Context) {
    let Some((j, list, mut pick)) = app.pages.backups.restore.take() else { return };
    let mut open = true;
    let mut go = false;
    let busy = app.pages.backups.restoring.running();
    let host = app.vault.host_by_id(&j.host_id).map(|h| h.display_name()).unwrap_or_default();
    let production = app.vault.host_by_id(&j.host_id).is_some_and(|h| h.production);
    egui::Window::new(format!("Restore {}", j.name)).open(&mut open).collapsible(false).pivot(egui::Align2::CENTER_CENTER).default_pos(ctx.screen_rect().center()).default_width(480.0).show(ctx, |ui| {
        if production {
            ui.label(RichText::new(format!("{host} is a production server. Its users see the change right away.")).strong().color(pal::DANGER()));
        }
        let what = if j.kind == BackupKind::Folder { format!("the folder {} on {host}. Files in the copy replace the ones there; other files stay.", j.target) } else { format!("the database {} on {host}. Its current content is replaced by the copy.", j.target) };
        ui.label(RichText::new(format!("This puts a saved copy back into {what}")).color(pal::TEXT()));
        ui.add_space(6.0);
        if list.is_empty() {
            ui.label(RichText::new("No saved copies yet.").color(pal::MUTED()));
        }
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for (p, size, name) in &list {
                let sel = pick.as_ref() == Some(p);
                if ui.selectable_label(sel, format!("{name}   {}", job::human(*size))).clicked() {
                    pick = Some(p.clone());
                }
            }
        });
        ui.add_space(6.0);
        match app.pages.backups.restoring.result() {
            Some(Ok(m)) => {
                ui.label(RichText::new(m).color(pal::OK()));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal::DANGER()));
            }
            None if busy => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Restoring...");
                });
            }
            None => {}
        }
        let mut safety = !app.pages.backups.no_safety_copy;
        if ui.add_enabled(!busy, egui::Checkbox::new(&mut safety, "First save a copy of what is there now")).changed() {
            app.pages.backups.no_safety_copy = !safety;
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(pick.is_some() && !busy, egui::Button::new(RichText::new("Restore this copy").color(egui::Color32::WHITE)).fill(pal::DANGER())).clicked() {
                go = true;
            }
            if ui.button(format!("{}  Other file...", icon::FILE)).clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_file() {
                    pick = Some(p);
                }
            }
        });
    });
    if go {
        if let (Some(file), Some(h)) = (pick.clone(), app.vault.host_by_id(&j.host_id).cloned()) {
            let (vault, job) = (app.vault.clone(), j.clone());
            app.pages.backups.restoring.start(&app.shared.rt, &app.shared.ctx, restore(job, h, vault, file, !app.pages.backups.no_safety_copy));
        }
    }
    if open {
        app.pages.backups.restore = Some((j, list, pick));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_dump_commands() {
        let mut j = BackupJob { kind: BackupKind::Postgres, target: "shop".into(), ..Default::default() };
        assert!(dump_cmd(&j).unwrap().contains("sudo -n -u postgres pg_dump -Fc 'shop'"));
        j.container = "db-1".into();
        let c = dump_cmd(&j).unwrap();
        assert!(c.contains("docker exec db-1 sh -c \"pg_dump -U \\\"\\${POSTGRES_USER:-postgres}\\\" -Fc 'shop'\""), "{c}");
        let m = dump_cmd(&BackupJob { kind: BackupKind::Mysql, target: "wp".into(), container: "db".into(), ..Default::default() }).unwrap();
        assert!(m.contains("export MYSQL_PWD=") && !m.contains(" -p"), "{m}");
        let r = restore_cmd(&BackupJob { kind: BackupKind::Mysql, target: "wp".into(), container: "db".into(), ..Default::default() }).unwrap();
        assert!(r.contains("export MYSQL_PWD=") && !r.contains(" -p"), "{r}");
        j.target = "x'; rm -rf /".into();
        assert!(dump_cmd(&j).is_err());
        let f = BackupJob { kind: BackupKind::Folder, target: "/var/www/up loads/".into(), ..Default::default() };
        assert!(dump_cmd(&f).unwrap().ends_with("tar -czf - -C '/var/www' 'up loads'"));
        assert!(restore_cmd(&f).unwrap().ends_with("tar -xzf - -C '/var/www'"));
        assert!(dump_cmd(&BackupJob { kind: BackupKind::Folder, target: "/".into(), ..Default::default() }).is_err());
    }

    #[test]
    fn reads_found_databases() {
        let out = "pg||shop\npg||postgres\nmy||information_schema\nmy||blog\npg|db-1|app\nbad line\n";
        let f = parse_found(out);
        assert_eq!(f.len(), 3);
        assert_eq!(f[2], Found { kind: BackupKind::Postgres, container: "db-1".into(), db: "app".into() });
    }

    #[test]
    fn knows_when_a_backup_is_due() {
        let now = chrono::NaiveDateTime::parse_from_str("2026-12-02 12:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let mut j = BackupJob::default();
        assert!(due(&j, now));
        j.every_hours = 168;
        j.last_at = "2026-12-02 11:30:00".into();
        assert!(!due(&j, now));
        j.last_at = "2026-12-02 10:30:00".into();
        assert!(due(&j, now), "a failed copy is tried again after an hour");
        j.last_ok = true;
        assert!(!due(&j, now));
        j.every_hours = 24;
        j.last_at = "2026-12-01 12:30:00".into();
        assert!(!due(&j, now));
        j.last_at = "2026-12-01 11:00:00".into();
        assert!(due(&j, now));
        j.every_hours = 0;
        assert!(!due(&j, now));
    }

    #[test]
    fn keeps_only_the_newest_copies() {
        let dir = std::env::temp_dir().join(format!("burrow-prune-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        for d in ["2026-01-01_000000.dump", "2026-01-02_000000.dump", "2026-01-03_000000.dump", "notes.txt"] {
            std::fs::write(dir.join(d), b"x").unwrap();
        }
        prune(&dir, 2);
        let left: Vec<String> = files(&dir).into_iter().map(|f| f.2).collect();
        assert_eq!(left, ["2026-01-03_000000.dump", "2026-01-02_000000.dump"]);
        assert!(dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
