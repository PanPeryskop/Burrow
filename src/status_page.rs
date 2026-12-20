use crate::app::{App, Page};
use crate::job::Job;
use crate::model::{self, AppDef, AppKind, Vault};
use crate::ui::{self as kit, pal};
use anyhow::Result;
use egui::RichText;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub up: bool,
}

#[derive(Default)]
pub struct State {
    open: bool,
    publish: bool,
    job: Job<Vec<Entry>>,
}

fn folder() -> PathBuf {
    model::data_dir().join("status-page")
}

fn html_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const STYLE: &str = ":root{color-scheme:light dark;--bg:#f5f6fa;--card:#fff;--text:#1b1e2b;--muted:#656b80;--line:#e3e6ef;--ok:#138a4b;--bad:#c62f3b}\
@media(prefers-color-scheme:dark){:root{--bg:#1a1d2b;--card:#25293b;--text:#eef0f7;--muted:#9aa1b8;--line:#33384e;--ok:#3ddc84;--bad:#ff6b76}}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:16px/1.5 system-ui,sans-serif}\
main{max-width:640px;margin:0 auto;padding:40px 16px}h1{font-size:1.6rem;margin:0 0 16px}\
.sum{background:var(--card);border-left:4px solid var(--ok);border-radius:8px;padding:14px 18px;margin-bottom:20px;font-weight:600}.sum.bad{border-color:var(--bad)}\
ul{list-style:none;margin:0;padding:0;background:var(--card);border-radius:8px}li{display:flex;justify-content:space-between;gap:16px;padding:12px 18px;border-top:1px solid var(--line)}li:first-child{border:0}\
li span:first-child{overflow-wrap:anywhere}.up{color:var(--ok)}.down{color:var(--bad);font-weight:600}footer{color:var(--muted);font-size:.85rem;margin-top:16px}";

pub fn html(title: &str, entries: &[Entry], at: &str) -> String {
    let down = entries.iter().filter(|e| !e.up).count();
    let (class, sum) = match down {
        0 => ("sum", "Everything works".to_string()),
        1 => ("sum bad", "1 thing does not work".into()),
        n => ("sum bad", format!("{n} things do not work")),
    };
    let rows: String = entries.iter().map(|e| format!("<li><span>{}</span><span class=\"{}\">{}</span></li>", html_text(&e.name), if e.up { "up" } else { "down" }, if e.up { "Works" } else { "Down" })).collect();
    let title = html_text(title);
    format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>{STYLE}</style></head><body><main><h1>{title}</h1><p class=\"{class}\">{sum}</p><ul>{rows}</ul><footer>Checked {}</footer></main></body></html>\n", html_text(at))
}

fn candidates(v: &Vault) -> Vec<(String, String)> {
    let apps = v.apps.iter().filter(|a| !a.domain.trim().is_empty() && a.id != v.settings.status_page.app_id).map(|a| (a.id.clone(), a.name.clone()));
    apps.chain(v.hosts.iter().map(|h| (h.id.clone(), h.display_name()))).collect()
}

async fn check(v: Vault) -> Result<Vec<Entry>> {
    let mut tasks = tokio::task::JoinSet::new();
    for (n, id) in v.settings.status_page.items.iter().enumerate() {
        if let Some(a) = v.apps.iter().find(|a| a.id == *id).cloned() {
            tasks.spawn(async move {
                let domain = a.domain.trim().to_string();
                let up = tokio::task::spawn_blocking(move || crate::alerts::check_site(domain).is_none()).await.unwrap_or(false);
                (n, Entry { name: a.name, up })
            });
        } else if let Some(h) = v.hosts.iter().find(|h| h.id == *id).cloned() {
            let v = v.clone();
            tasks.spawn(async move {
                let up = tokio::time::timeout(Duration::from_secs(25), crate::ssh::quietly(crate::job::connect(&h, &v))).await.is_ok_and(|r| r.is_ok());
                (n, Entry { name: h.display_name(), up })
            });
        }
    }
    let mut out = vec![];
    while let Some(r) = tasks.join_next().await {
        out.push(r?);
    }
    out.sort_by_key(|e| e.0);
    Ok(out.into_iter().map(|e| e.1).collect())
}

fn write(app: &App, entries: &[Entry]) -> Result<PathBuf> {
    let dir = folder();
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("index.html");
    let at = crate::clock::text("%Y-%m-%d %H:%M %:z");
    std::fs::write(&file, html(&app.vault.settings.status_page.title, entries, &at))?;
    Ok(file)
}

pub fn open(app: &mut App) {
    app.pages.status_page.open = true;
}

fn ready(app: &mut App, entries: Vec<Entry>) {
    let file = match write(app, &entries) {
        Ok(f) => f,
        Err(e) => return app.toast(format!("Could not write the page: {e}"), false),
    };
    if !std::mem::take(&mut app.pages.status_page.publish) {
        return crate::files::open_with_system(&file.to_string_lossy());
    }
    app.pages.status_page.open = false;
    app.page = Page::Apps;
    let saved = app.vault.settings.status_page.app_id.clone();
    if let Some(a) = app.vault.apps.iter().find(|a| a.id == saved).cloned() {
        let rt = app.shared.rt.clone();
        return crate::apps_page::start_deploy(app, &a, &rt);
    }
    let a = AppDef {
        name: "Status page".into(),
        kind: AppKind::Static,
        local_path: folder().to_string_lossy().into(),
        port: 8090,
        host_id: app.vault.hosts.first().map(|h| h.id.clone()).unwrap_or_default(),
        ..Default::default()
    };
    app.vault.settings.status_page.app_id = a.id.clone();
    app.save();
    crate::apps_page::edit_new(app, a);
    app.toast("Pick a server and a domain for the page, then Save and deploy", true);
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.pages.status_page.open {
        return;
    }
    match app.pages.status_page.job.take() {
        Some(Ok(e)) => {
            ready(app, e);
            return;
        }
        Some(Err(e)) => app.toast(format!("Could not check the servers: {e}"), false),
        None => {}
    }
    let running = app.pages.status_page.job.running();
    let all = candidates(&app.vault);
    let published = app.vault.apps.iter().any(|a| a.id == app.vault.settings.status_page.app_id);
    let mut s = app.vault.settings.status_page.clone();
    let (mut close, mut look, mut publish) = (ctx.input(|i| i.key_pressed(egui::Key::Escape)), false, false);
    crate::changes_page::modal(ctx, "status-page", |ui| {
        kit::heading(ui, "Status page");
        ui.label(RichText::new("One page that says what works. It has only the names you tick: no addresses, no logins. Burrow checks everything from this computer, at the moment you make the page.").color(pal::MUTED()));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Title");
            ui.add(kit::field(&mut s.title).desired_width(300.0));
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
            for (id, name) in &all {
                let mut on = s.items.contains(id);
                if ui.checkbox(&mut on, name).changed() {
                    if on {
                        s.items.push(id.clone());
                    } else {
                        s.items.retain(|x| x != id);
                    }
                }
            }
            if all.is_empty() {
                ui.label(RichText::new("Add a server or an app with a domain first.").color(pal::MUTED()));
            }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ok = !running && !s.title.trim().is_empty() && all.iter().any(|(id, _)| s.items.contains(id));
            publish = ui.add_enabled(ok, kit::primary_button(if published { "Update on the server" } else { "Put on a server..." })).clicked();
            look = ui.add_enabled(ok, egui::Button::new("Open in the browser")).clicked();
            close |= ui.button("Close").clicked();
            if running {
                ui.spinner();
            }
        });
    });
    if s != app.vault.settings.status_page {
        app.vault.settings.status_page = s;
        app.save();
    }
    if look || publish {
        app.pages.status_page.publish = publish;
        app.pages.status_page.job.start(&app.shared.rt, ctx, check(app.vault.clone()));
    } else if close {
        app.pages.status_page.job.cancel();
        app.pages.status_page = State::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_shows_only_names_and_states() {
        let e = |n: &str, up| Entry { name: n.into(), up };
        let t = html("My <shop>", &[e("Web & API", true), e("Mail", false)], "2026-12-20 02:00");
        assert!(t.contains("<h1>My &lt;shop&gt;</h1>") && t.contains("Web &amp; API") && t.contains("1 thing does not work") && !t.contains("<shop>"));
        assert!(html("A", &[e("x", true)], "").contains("Everything works"));
    }

    #[test]
    fn the_status_page_does_not_check_itself() {
        let app = |id: &str, domain: &str| AppDef { id: id.into(), name: id.into(), domain: domain.into(), ..Default::default() };
        let mut v = Vault { apps: vec![app("me", "status.example"), app("shop", "shop.example"), app("no-domain", "")], ..Default::default() };
        v.settings.status_page.app_id = "me".into();
        assert_eq!(candidates(&v), [("shop".to_string(), "shop".to_string())]);
    }
}
