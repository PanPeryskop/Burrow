use crate::job::{self, SUDO};
use crate::model::{BackupJob, BackupKind, BackupLock, Host, Vault};
use crate::sealed::{self, Sink};
use crate::ssh::{shell_quote, SshHandle};
use anyhow::{anyhow, bail, Result};
use russh::ChannelMsg;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use parking_lot::Mutex;
use std::time::Duration;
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
    if let Some(p) = crate::platform::current() {
        return p.files_dir().join("Backups");
    }
    let old = dirs::document_dir().map(|d| d.join("Burrow backups")).filter(|d| d.is_dir());
    old.unwrap_or_else(|| dirs::home_dir().unwrap_or_else(std::env::temp_dir).join("Burrow backups"))
}

pub fn cloud_folder(p: &Path) -> Option<&'static str> {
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
        BackupKind::Postgres if !j.container.is_empty() => Ok(format!("{SUDO}$S docker exec -i {} sh -c \"pg_restore -U \\\"\\${{POSTGRES_USER:-postgres}}\\\" --clean --if-exists --single-transaction --exit-on-error -d '{}'\"", j.container, j.target)),
        BackupKind::Postgres => Ok(format!(
            "if [ \"$(id -u)\" = 0 ]; then runuser -u postgres -- pg_restore --clean --if-exists --single-transaction --exit-on-error -d '{0}'; elif sudo -n true 2>/dev/null; then sudo -n -u postgres pg_restore --clean --if-exists --single-transaction --exit-on-error -d '{0}'; else pg_restore --clean --if-exists --single-transaction --exit-on-error -d '{0}'; fi",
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

fn verify(path: &Path, kind: BackupKind, keys: &[String]) -> Result<()> {
    let mut file = sealed::reader(path, keys)?;
    let bad = |e: std::io::Error| anyhow!("The copy is damaged and was not kept: {e}");
    match kind {
        BackupKind::Postgres => {
            let mut magic = [0u8; 5];
            file.read_exact(&mut magic).map_err(bad)?;
            if &magic != b"PGDMP" {
                bail!("The server sent something that is not a PostgreSQL copy");
            }
            std::io::copy(&mut file, &mut std::io::sink()).map_err(bad)?;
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

async fn dump_to(h: &SshHandle, cmd: &str, out: &Path, kind: BackupKind, lock: &BackupLock) -> Result<u64> {
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    let file = crate::secure::private_options().write(true).create(true).truncate(true).open(out).map_err(|e| anyhow!("Cannot write {}: {e}", out.display()))?;
    let sink = Sink::new(file, lock.current())?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(32);
    let writer = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut file = sink;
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
        file.finish()?.sync_all()?;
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
    let (path, keys) = (out.to_path_buf(), lock.keys.clone());
    if let Err(e) = tokio::task::spawn_blocking(move || verify(&path, kind, &keys)).await? {
        return fail(e.to_string());
    }
    Ok(n)
}

async fn feed_from(h: &SshHandle, cmd: &str, src: &Path, gunzip: bool, keys: &[String]) -> Result<()> {
    let file = sealed::reader(src, keys)?;
    let mut ch = h.channel_open_session().await?;
    ch.exec(true, cmd).await?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(32);
    let reader = tokio::task::spawn_blocking(move || {
        let mut reader: Box<dyn Read + Send> = if gunzip { Box::new(flate2::read::GzDecoder::new(file)) } else { file };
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

pub fn prune(dir: &Path, keep: u32, wanted: Option<&Path>) {
    let (safety, normal): (Vec<_>, Vec<_>) = files(dir).into_iter().partition(|f| f.2.contains(SAFETY));
    let old = normal.into_iter().skip(keep.max(1) as usize).chain(safety.into_iter().skip(3));
    for (p, _, _) in old.filter(|f| Some(f.0.as_path()) != wanted) {
        let _ = std::fs::remove_file(p);
    }
}

const SAFETY: &str = "_before-restore";

static COPYING: Mutex<Vec<String>> = Mutex::new(vec![]);

pub struct Copying(String);

impl Copying {
    pub fn start(id: &str) -> Result<Copying> {
        let mut all = COPYING.lock();
        if all.iter().any(|x| x == id) {
            bail!("This backup is running already. Try again when it ends.");
        }
        all.push(id.into());
        Ok(Copying(id.into()))
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        COPYING.lock().retain(|x| *x != self.0);
    }
}

const ABANDONED: Duration = Duration::from_secs(15 * 60);

fn remove_unfinished(dir: &Path, idle: Duration) {
    let still = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default() >= idle;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part") && still(e)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn copy_now(job: &BackupJob, host: &Host, vault: &Vault, mark: &str, wanted: Option<&Path>) -> Result<u64> {
    let dir = folder(vault, job);
    std::fs::create_dir_all(&dir).map_err(|e| anyhow!("Cannot create {}: {e}", dir.display()))?;
    crate::secure::restrict_dir(&dir);
    let cmd = dump_cmd(job)?;
    let _copying = Copying::start(&job.id)?;
    let stamp = crate::clock::text("%Y-%m-%d_%H%M%S");
    remove_unfinished(&dir, ABANDONED);
    if vault.backup_lock.on && vault.backup_lock.keys.is_empty() {
        bail!("Encryption is on but there is no recovery key. Open Backups and make one.");
    }
    let name = format!("{stamp}{mark}.{}{}", ext(job.kind), if vault.backup_lock.on { sealed::EXT } else { "" });
    let fin = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let _unfinished = Unfinished(part.clone());
    let c = job::connect(host, vault).await?;
    let n = dump_to(&c.handle, &cmd, &part, job.kind, &vault.backup_lock).await?;
    std::fs::rename(&part, &fin)?;
    prune(&dir, job.keep, wanted);
    Ok(std::fs::metadata(&fin).map(|m| m.len()).unwrap_or(n))
}

pub async fn run(job: BackupJob, host: Host, vault: Vault) -> Result<String> {
    let size = copy_now(&job, &host, &vault, "", None).await?;
    Ok(format!("Saved{} and checked, {}", if vault.backup_lock.on { ", encrypted" } else { "" }, job::human(size)))
}

pub async fn before_deploy(id: &str, vault: &Vault) -> Result<String> {
    let job = vault.backups.iter().find(|b| b.id == id).cloned().ok_or_else(|| anyhow!("The backup chosen for this app no longer exists. Edit the app and pick another one."))?;
    let host = vault.host_by_id(&job.host_id).cloned().ok_or_else(|| anyhow!("The server of the backup {} no longer exists", job.name))?;
    let r = run(job.clone(), host, vault.clone()).await;
    let (ok, note) = match &r {
        Ok(n) => (true, n.clone()),
        Err(e) => (false, e.to_string()),
    };
    let _ = Vault::change(|v| {
        if let Some(j) = v.backups.iter_mut().find(|j| j.id == job.id) {
            j.last_at = crate::model::now();
            j.last_ok = ok;
            j.last_note = note.clone();
        }
        Ok(())
    });
    r.map(|n| format!("{}: {n}", job.name))
}

pub async fn restore(job: BackupJob, host: Host, vault: Vault, file: PathBuf, safety: bool) -> Result<String> {
    let cmd = restore_cmd(&job)?;
    let (path, kind, keys) = (file.clone(), job.kind, vault.backup_lock.keys.clone());
    tokio::task::spawn_blocking(move || verify(&path, kind, &keys)).await??;
    if safety {
        copy_now(&job, &host, &vault, SAFETY, Some(&file)).await.map_err(|e| anyhow!("Nothing was restored, because the safety copy failed: {e}. Untick it to restore anyway."))?;
    }
    let c = job::connect(&host, &vault).await?;
    feed_from(&c.handle, &cmd, &file, job.kind == BackupKind::Mysql, &vault.backup_lock.keys).await?;
    Ok(format!("Restored {} from {}", job.target, file.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()))
}

pub fn save_readable(from: &Path, to: &Path, keys: &[String]) -> Result<u64> {
    let mut data = sealed::reader(from, keys)?;
    let part = PathBuf::from(format!("{}.part", to.display()));
    let mut out = crate::secure::private_options().write(true).create(true).truncate(true).open(&part).map_err(|e| anyhow!("Cannot write {}: {e}", part.display()))?;
    let done = std::io::copy(&mut data, &mut out).and_then(|n| out.sync_all().map(|_| n));
    drop(out);
    match done.and_then(|n| std::fs::rename(&part, to).map(|_| n)) {
        Ok(n) => Ok(n),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            bail!("The readable copy was not saved: {e}")
        }
    }
}

pub fn due(j: &BackupJob, now: jiff::civil::DateTime) -> bool {
    if j.every_hours == 0 {
        return false;
    }
    match crate::clock::read(&j.last_at) {
        Some(t) => {
            let passed = crate::clock::minutes_between(t, now);
            let wait = if j.last_ok { j.every_hours as i64 * 60 - 5 } else { 60 };
            passed < 0 || passed >= wait
        }
        None => true,
    }
}

pub fn save_key_file(path: &Path, key: &str) -> Result<()> {
    let text = format!("# Burrow backup recovery key\n# Open a copy without Burrow (needs age 1.3 or newer, age-encryption.org):\n#   age -d -i this-file.txt -o copy copy.age\n{key}\n");
    crate::secure::write_private(path, text.as_bytes())?;
    Ok(())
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
        let now = crate::clock::read("2026-12-02 12:00:00").unwrap();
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
        prune(&dir, 2, None);
        let left: Vec<String> = files(&dir).into_iter().map(|f| f.2).collect();
        assert_eq!(left, ["2026-01-03_000000.dump", "2026-01-02_000000.dump"]);
        assert!(dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_copy_being_restored_is_never_cleaned_up() {
        let dir = crate::test_shell::Folder::new();
        let names = ["2026-01-01_000000.dump", "2026-01-02_000000.dump", "2026-01-01_000000_before-restore.dump", "2026-01-02_000000_before-restore.dump", "2026-01-03_000000_before-restore.dump", "2026-01-04_000000_before-restore.dump"];
        for wanted in [names[0], names[2]] {
            names.iter().for_each(|n| dir.write(n, "x"));
            prune(&dir.0, 1, Some(&dir.0.join(wanted)));
            assert!(dir.has(wanted), "{wanted}");
            assert_eq!(files(&dir.0).len(), 5);
        }
    }

    #[test]
    fn a_failed_postgres_restore_changes_nothing() {
        for container in ["", "db"] {
            let c = restore_cmd(&BackupJob { kind: BackupKind::Postgres, target: "shop".into(), container: container.into(), ..Default::default() }).unwrap();
            assert_eq!(c.matches("pg_restore").count(), c.matches("--single-transaction --exit-on-error").count(), "{c}");
        }
    }
}
