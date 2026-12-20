use crate::deploy::{self, Job};
use crate::live_ssh_tests::{folder, host, runtime, vault, LIMIT};
use crate::model::{AppDef, AppKind, BackupJob, BackupKind, Host, LogKind, LogSource, Vault};
use crate::{backup, branches, dbbrowse, docker, logs, release_diff, ssh};
use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

async fn finished(job: Arc<Job>) -> Result<Value, String> {
    while !job.is_done() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    println!("{}", job.tail(200));
    job.result().unwrap()
}

async fn deploy_now(h: &Host, v: &Vault, a: &AppDef) -> Result<Value, String> {
    let (h, v, a) = (h.clone(), v.clone(), a.clone());
    finished(deploy::spawn(&tokio::runtime::Handle::current(), "Deploy", |job| deploy::deploy(job, h, v, a))).await
}

async fn sh(h: &Host, v: &Vault, cmd: &str) -> String {
    let c = ssh::connect(h, v).await.unwrap();
    ssh::exec(&c.handle, cmd, LIMIT, None).await.unwrap().stdout.trim().to_string()
}

async fn page(h: &Host, v: &Vault, port: u16) -> String {
    sh(h, v, &format!("curl -s --max-time 5 http://127.0.0.1:{port}/")).await
}

fn write_app(dir: &Path, text: &str) {
    let code = format!("require('http').createServer((q, s) => s.end('{text} ' + process.env.TOKEN)).listen(process.env.PORT, '127.0.0.1');\n");
    std::fs::write(dir.join("server.js"), code).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).status().unwrap().success();
    assert!(ok, "{args:?}");
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh and tests/ssh/apps.sh"]
fn apps_are_deployed_rolled_back_and_previewed() {
    let (v, d) = (vault(), folder("deploy"));
    let h = v.host_by_id("burrow-deploy").unwrap().clone();
    write_app(&d, "one");
    std::fs::write(d.join("package.json"), r#"{"name":"live","private":true,"scripts":{"start":"node server.js"}}"#).unwrap();
    std::fs::write(d.join("old.txt"), "old").unwrap();
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-q", "-m", "one"]);
    let token = "it's $HOME \"x\"";
    let mut app = AppDef { name: format!("Live {}", &crate::model::new_id()[..6]), host_id: h.id.clone(), kind: AppKind::Node, local_path: d.to_string_lossy().into(), port: 3911, env: vec![("TOKEN".into(), token.into())], ..Default::default() };
    app.before_command = "printf %s \"$TOKEN\" > ../../shared/before.txt".into();
    app.after_command = "curl -sf http://127.0.0.1:$PORT/ > ../../shared/after.txt".into();
    runtime().block_on(async {
        assert_eq!(release_diff::changes(&h, &v, &app).await.unwrap()["first_deploy"], true);
        let first = deploy_now(&h, &v, &app).await.unwrap();
        assert_eq!(first["after_command"], "ok");
        let base = first["folder"].as_str().unwrap().to_string();
        assert_eq!(page(&h, &v, 3911).await, format!("one {token}"));
        assert_eq!(sh(&h, &v, &format!("cat {base}/shared/before.txt")).await, token);
        assert_eq!(sh(&h, &v, &format!("cat {base}/shared/after.txt")).await, format!("one {token}"));
        assert_eq!(sh(&h, &v, &format!("stat -c %a {base}/current/.burrow {base}/current/.burrow/env.sh {base}/shared/.env")).await, "700\n600\n600");

        write_app(&d, "two");
        std::fs::remove_file(d.join("old.txt")).unwrap();
        std::fs::write(d.join("new file.txt"), "new").unwrap();
        let c = release_diff::changes(&h, &v, &app).await.unwrap();
        assert_eq!((&c["new"], &c["changed"], &c["removed"]), (&serde_json::json!(["new file.txt"]), &serde_json::json!(["server.js"]), &serde_json::json!(["old.txt"])));

        let bad = AppDef { before_command: "echo broken migration >&2; exit 3".into(), ..app.clone() };
        let e = deploy_now(&h, &v, &bad).await.unwrap_err();
        assert!(e.contains("old version keeps running") && e.contains("broken migration"), "{e}");
        assert_eq!(page(&h, &v, 3911).await, format!("one {token}"));
        assert_eq!(sh(&h, &v, &format!("ls {base}/releases | wc -l")).await, "1");

        deploy_now(&h, &v, &app).await.unwrap();
        assert_eq!(page(&h, &v, 3911).await, format!("two {token}"));
        assert!(release_diff::describe(&release_diff::changes(&h, &v, &app).await.unwrap())[0].starts_with("No changes"));

        std::fs::write(d.join("server.js"), "process.exit(1);\n").unwrap();
        let e = deploy_now(&h, &v, &app).await.unwrap_err();
        assert!(e.contains("Rolled back"), "{e}");
        assert_eq!(page(&h, &v, 3911).await, format!("two {token}"));

        let (h2, v2, a2) = (h.clone(), v.clone(), app.clone());
        finished(deploy::spawn(&tokio::runtime::Handle::current(), "Roll back", |job| deploy::rollback(job, h2, v2, a2, None))).await.unwrap();
        assert_eq!(page(&h, &v, 3911).await, format!("one {token}"));

        let mut preview = branches::make(&app, "main", 1, std::slice::from_ref(&app));
        Vault::change(|v| {
            v.apps.push(preview.clone());
            Ok(())
        })
        .unwrap();
        deploy_now(&h, &v, &preview).await.unwrap();
        preview.port = Vault::load().apps.iter().find(|a| a.id == preview.id).unwrap().port;
        assert!((4100..4400).contains(&preview.port));
        assert_eq!(page(&h, &v, preview.port).await, format!("one {token}"));
        for a in [&preview, &app] {
            deploy::remove(&h, &v, a, true).await.unwrap();
            assert_eq!(page(&h, &v, a.port).await, "");
        }
        assert_eq!(sh(&h, &v, &format!("ls -d {base} 2>/dev/null")).await, "");
    });
    let _ = std::fs::remove_dir_all(d);
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh --with-sudo and tests/ssh/apps.sh"]
fn a_database_is_copied_and_restored() {
    let (mut v, d) = (vault(), folder("backup"));
    v.settings.backup_dir = d.to_string_lossy().into();
    let h = v.host_by_id("burrow-code").unwrap().clone();
    assert_eq!(host("burrow-code", "x").address, h.address);
    let db = format!("live_{}", &crate::model::new_id()[..6]);
    let job = BackupJob { name: "Live".into(), host_id: h.id.clone(), kind: BackupKind::Postgres, target: db.clone(), ..Default::default() };
    v.backups.push(job.clone());
    let psql = |sql: &str| format!("cd /; sudo -n -u postgres psql -At -d {db} -c \"{sql}\"");
    runtime().block_on(async {
        sh(&h, &v, &format!("cd /; sudo -n -u postgres createdb {db}")).await;
        sh(&h, &v, &psql("create table t(x text); insert into t values ('zażółć')")).await;
        let note = backup::before_deploy(&job.id, &v).await.unwrap();
        assert!(note.starts_with("Live: Saved and checked"), "{note}");
        let saved = backup::files(&backup::folder(&v, &job));
        assert_eq!(saved.len(), 1);
        sh(&h, &v, &psql("delete from t; insert into t values ('wrong')")).await;
        backup::restore(job.clone(), h.clone(), v.clone(), saved[0].0.clone(), true).await.unwrap();
        assert_eq!(sh(&h, &v, &psql("select x from t")).await, "zażółć");
        assert_eq!(backup::files(&backup::folder(&v, &job)).len(), 2);
        v.backup_lock.on = true;
        assert!(backup::before_deploy(&job.id, &v).await.unwrap_err().to_string().contains("no recovery key"));
        v.backup_lock.add(crate::sealed::new_key());
        let note = backup::before_deploy(&job.id, &v).await.unwrap();
        assert!(note.contains("encrypted"), "{note}");
        let locked = backup::files(&backup::folder(&v, &job)).into_iter().find(|f| f.2.ends_with(".age")).unwrap().0;
        assert!(crate::sealed::is_sealed(&locked));
        let first = v.backup_lock.keys[0].clone();
        v.backup_lock.keys = vec![crate::sealed::new_key()];
        assert!(backup::restore(job.clone(), h.clone(), v.clone(), locked.clone(), false).await.unwrap_err().to_string().contains("another recovery key"));
        v.backup_lock.keys.push(first.clone());
        backup::restore(job.clone(), h.clone(), v.clone(), locked.clone(), true).await.unwrap();
        let plain = d.join("readable.dump");
        assert!(backup::save_readable(&locked, &plain, &v.backup_lock.keys).unwrap() > 0);
        assert!(std::fs::read(&plain).unwrap().starts_with(b"PGDMP"));
        if let Ok(tool) = std::env::var("BURROW_TEST_AGE") {
            let key = d.join("key.txt");
            std::fs::write(&key, &first).unwrap();
            let out = std::process::Command::new(tool).arg("-d").arg("-i").arg(&key).arg(&locked).output().unwrap();
            assert!(out.status.success() && out.stdout == std::fs::read(&plain).unwrap(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let missing = BackupJob { target: "no_such_database".into(), id: "m".into(), ..job.clone() };
        v.backups.push(missing);
        assert!(backup::before_deploy("m", &v).await.is_err());
        sh(&h, &v, &format!("cd /; sudo -n -u postgres dropdb {db}")).await;
    });
    let _ = std::fs::remove_dir_all(d);
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh and tests/ssh/apps.sh"]
fn databases_are_browsed_without_changing_them() {
    let v = vault();
    let h = v.host_by_id("burrow-code").unwrap().clone();
    let name = format!("live_{}", &crate::model::new_id()[..6]);
    runtime().block_on(async {
        let mut found = vec![(BackupKind::Postgres, "cd /; sudo -n -u postgres")];
        if sh(&h, &v, "sudo -n mysql -N -e 'select 1'").await == "1" {
            found.push((BackupKind::Mysql, "sudo -n"));
        } else {
            println!("MySQL was not checked: it does not run here");
        }
        for (kind, who) in found {
            let mysql = kind == BackupKind::Mysql;
            let f = backup::Found { kind, container: String::new(), db: name.clone() };
            let quote = if mysql { '`' } else { '"' };
            let setup = format!("create table {quote}Two words{quote}(id int, note text); insert into {quote}Two words{quote} values (1, 'a, \"b\"\nżółć'), (2, null)");
            let (create, fill, drop) = if mysql {
                (format!("{who} mysql -e 'create database {name}'"), format!("{who} mysql --default-character-set=utf8mb4 {name} -e {}", ssh::shell_quote(&setup)), format!("{who} mysql -e 'drop database {name}'"))
            } else {
                (format!("{who} createdb {name}"), format!("{who} psql -d {name} -c {}", ssh::shell_quote(&setup)), format!("{who} dropdb {name}"))
            };
            sh(&h, &v, &create).await;
            sh(&h, &v, &fill).await;
            let tables = dbbrowse::tables(&h, &v, &f).await.unwrap();
            assert_eq!(tables.iter().map(|t| (t.name.as_str(), t.view)).collect::<Vec<_>>(), [("Two words", false)], "{kind:?}");
            let all = format!("select * from {quote}Two words{quote} order by id");
            let rows = dbbrowse::ask(&h, &v, &f, &all).await.unwrap();
            assert_eq!(rows.head, ["id", "note"]);
            assert_eq!(rows.rows, [vec![Some("1".into()), Some("a, \"b\"\nżółć".into())], vec![Some("2".into()), None]], "{kind:?}");
            for bad in [format!("delete from {quote}Two words{quote}"), format!("drop table {quote}Two words{quote}"), "create table other(a int)".into()] {
                let e = dbbrowse::ask(&h, &v, &f, &bad).await.unwrap_err().to_string().to_lowercase();
                assert!(e.contains("read-only transaction") || e.contains("read only transaction"), "{e}");
            }
            assert!(dbbrowse::ask(&h, &v, &f, "select * from missing").await.unwrap_err().to_string().starts_with("ERROR"));
            assert_eq!(dbbrowse::ask(&h, &v, &f, &all).await.unwrap(), rows);
            sh(&h, &v, &drop).await;
        }
    });
}

async fn read_log(h: &Host, v: &Vault, kind: LogKind, name: &str, wanted: &str) -> Vec<String> {
    let mut got = vec![];
    let s = LogSource { kind, name: name.into(), ..Default::default() };
    let reading = logs::follow(h, v, &s, 5, |l| {
        let done = l.contains(wanted);
        if !l.is_empty() {
            got.push(l);
        }
        !done
    });
    tokio::time::timeout(LIMIT, reading).await.unwrap().unwrap();
    got
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh and tests/ssh/apps.sh"]
fn logs_are_followed_and_nothing_stays_behind() {
    let v = vault();
    let h = v.host_by_id("burrow-code").unwrap().clone();
    let file = format!("/var/log/burrow live {}.log", &crate::model::new_id()[..6]);
    let root = |cmd: &str| format!("sudo -n sh -c {}", ssh::shell_quote(cmd));
    runtime().block_on(async {
        sh(&h, &v, &root(&format!("echo first > '{file}'; chmod 600 '{file}'"))).await;
        let write = root(&format!("sleep 1; mv '{file}' '{file}.1'; printf '\\033[31mred\\033[0m\\nlast\\n' > '{file}'; chmod 600 '{file}'"));
        let (lines, _) = tokio::join!(read_log(&h, &v, LogKind::File, &file, "last"), sh(&h, &v, &write));
        assert_eq!(lines.first().map(String::as_str), Some("first"));
        assert!(lines.contains(&"red".to_string()), "{lines:?}");
        let count = "ps -eo args | grep '[t]ail -n 5 -F' | grep -c 'burrow live'";
        for _ in 0..50 {
            if sh(&h, &v, count).await == "0" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(sh(&h, &v, count).await, "0");
        sh(&h, &v, &root(&format!("rm -f '{file}' '{file}.1'"))).await;
        let missing = LogSource { kind: LogKind::Docker, name: "no-such-container".into(), ..Default::default() };
        assert!(logs::follow(&h, &v, &missing, 5, |_| true).await.unwrap_err().to_string().contains("ended"));
    });
}

#[test]
#[ignore = "needs the server from tests/ssh/server.sh and tests/ssh/apps.sh"]
fn docker_is_listed_and_cleaned() {
    let v = vault();
    let h = v.host_by_id("burrow-code").unwrap().clone();
    runtime().block_on(async {
        let d = docker::list(&h, &v).await.unwrap();
        let image = |name: &str| d.images.iter().find(|i| i.name == name).cloned().unwrap();
        assert!(image("burrow-live:used").used && !image("burrow-live:spare").used);
        assert!(d.volumes.iter().any(|x| x.name == "burrow-live" && x.used));
        let p = d.projects.iter().find(|p| p.name == "burrow-live").unwrap();
        assert_eq!((p.services[0].0.as_str(), p.services[0].1.as_str()), ("web", "burrow-live"));
        assert_eq!(docker::compose_file(&h, &v, &p.file).await.unwrap().trim(), "services: {}");
        assert!(docker::run(&h, &v, &docker::remove_image(&image("burrow-live:used"))).await.is_err());
        docker::run(&h, &v, &docker::remove_image(&image("burrow-live:spare"))).await.unwrap();
        assert!(!docker::list(&h, &v).await.unwrap().images.iter().any(|i| i.name == "burrow-live:spare"));
        let lines = read_log(&h, &v, LogKind::Docker, "burrow-live", "tick").await;
        assert!(lines.last().unwrap().starts_with("tick"));
        let shell = docker::shell_cmd("burrow-live").replace("exec -it", "exec -i");
        assert_eq!(sh(&h, &v, &format!("echo 'echo inside' | {}", shell.replace("echo sudo", "echo sudo -n"))).await, "inside");
    });
}
