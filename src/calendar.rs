use crate::app::App;
use crate::job::Job;
use crate::model::{AppDef, Vault};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, Result};
use crate::clock;
use jiff::civil::Date;
use jiff::ToSpan;
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use std::time::Duration;

const KEY_DAYS: i64 = 365;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Certificate,
    Domain,
    Key,
    Preview,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub date: Date,
    pub kind: Kind,
    pub text: String,
    pub detail: String,
}

impl Kind {
    fn look(self) -> (&'static str, &'static str) {
        match self {
            Kind::Certificate => (icon::CERTIFICATE, "Certificate"),
            Kind::Domain => (icon::GLOBE, "Domain"),
            Kind::Key => (icon::KEY, "Key"),
            Kind::Preview => (icon::GIT_BRANCH, "Preview"),
        }
    }
}

#[derive(Default)]
pub struct State {
    asked: bool,
    domains_asked: Vec<String>,
    on_servers: Job<Vec<(String, String, Date)>>,
    registered: Job<Vec<(String, Result<Date, String>)>>,
}

fn cert_date(text: &str) -> Option<Date> {
    Some(clock::read_openssl(text)?.date())
}

fn from_scans(v: &Vault) -> Vec<(String, String, Date)> {
    let mut out = vec![];
    for h in &v.hosts {
        if let Some(s) = crate::inventory::load(&h.id).last() {
            out.extend(s.certs.iter().filter_map(|(name, until)| Some((h.display_name(), name.clone(), cert_date(until)?))));
        }
    }
    out
}

pub fn key_due(created: &str) -> Option<Date> {
    clock::read_day(created)?.checked_add(KEY_DAYS.days()).ok()
}

fn preview_due(a: &AppDef) -> Option<Date> {
    (a.remove_at > 0 && !a.branch.is_empty()).then(|| clock::local(a.remove_at)).flatten().map(|t| t.date())
}

pub fn names_to_ask(domain: &str) -> Vec<String> {
    let host = domain.split(':').next().unwrap_or("").trim_start_matches("*.").trim_end_matches('.');
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 || host.parse::<std::net::IpAddr>().is_ok() {
        return vec![];
    }
    (2..=parts.len().min(3)).map(|n| parts[parts.len() - n..].join(".")).collect()
}

pub fn read_rdap(v: &serde_json::Value) -> Option<Date> {
    let end = v["events"].as_array()?.iter().find(|e| e["eventAction"] == "expiration")?;
    clock::read_day(end["eventDate"].as_str()?)
}

fn ask_registry(domain: &str) -> Result<(String, Date), String> {
    let mut last = "the registry does not say".to_string();
    for name in names_to_ask(domain) {
        match ureq::get(&format!("https://rdap.org/domain/{name}")).timeout(Duration::from_secs(15)).call() {
            Ok(r) => match r.into_json::<serde_json::Value>().ok().and_then(|v| read_rdap(&v)) {
                Some(d) => return Ok((name, d)),
                None => last = "the registry does not publish the date".into(),
            },
            Err(ureq::Error::Status(404, _)) => {}
            Err(ureq::Error::Status(code, _)) => last = format!("the registry answered with error {code}"),
            Err(_) => last = "no connection to the registry".into(),
        }
    }
    Err(last)
}

async fn ask_all(domains: Vec<String>) -> Result<Vec<(String, Result<Date, String>)>> {
    tokio::task::spawn_blocking(move || {
        let mut out: Vec<(String, Result<Date, String>)> = vec![];
        for d in domains {
            if out.iter().any(|(n, r)| r.is_ok() && names_to_ask(&d).contains(n)) {
                continue;
            }
            match ask_registry(&d) {
                Ok((n, date)) => out.push((n, Ok(date))),
                Err(e) => out.push((d, Err(e))),
            }
        }
        out
    })
    .await
    .map_err(|e| anyhow!("{e}"))
}

pub fn collect(app: &App) -> Vec<Due> {
    let mut out: Vec<Due> = vec![];
    for c in &app.certs.lock().results {
        if let Some(date) = c.expires.and_then(clock::utc_day) {
            out.push(Due { date, kind: Kind::Certificate, text: c.domain.clone(), detail: "HTTPS certificate seen from this computer".into() });
        }
    }
    for (host, name, date) in app.pages.calendar.on_servers.result().and_then(Result::ok).unwrap_or_default() {
        if !out.iter().any(|d| d.kind == Kind::Certificate && d.text == name) {
            out.push(Due { date, kind: Kind::Certificate, text: name, detail: format!("On {host}, from its last scan") });
        }
    }
    for (name, r) in app.pages.calendar.registered.result().and_then(Result::ok).unwrap_or_default() {
        if let Ok(date) = r {
            out.push(Due { date, kind: Kind::Domain, text: name, detail: "The registration ends".into() });
        }
    }
    for k in &app.vault.keys {
        if let Some(date) = crate::ssh_cert::info_of(k).and_then(Result::ok).and_then(|i| clock::utc_day(i.until?)) {
            out.push(Due { date, kind: Kind::Certificate, text: k.name.clone(), detail: "SSH certificate of this key ends".into() });
        }
        if let Some(date) = key_due(&k.created) {
            out.push(Due { date, kind: Kind::Key, text: k.name.clone(), detail: "A year old, a good moment to replace it".into() });
        }
    }
    for a in &app.vault.apps {
        if let Some(date) = preview_due(a) {
            out.push(Due { date, kind: Kind::Preview, text: a.name.clone(), detail: "Burrow removes this preview".into() });
        }
    }
    out.sort_by(|a, b| (a.date, a.kind, &a.text).cmp(&(b.date, b.kind, &b.text)));
    out
}

fn escaped(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace(['\n', '\r'], " ")
}

fn folded(line: &str) -> String {
    let mut out = String::new();
    let mut width = 0;
    for c in line.chars() {
        if width + c.len_utf8() > 73 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out + "\r\n"
}

pub fn to_ics(items: &[Due], stamp: &str) -> String {
    use sha2::Digest;
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Burrow//Dates//EN\r\n");
    for d in items {
        let (_, label) = d.kind.look();
        let uid: String = sha2::Sha256::digest(format!("{label}|{}", d.text))[..12].iter().map(|b| format!("{b:02x}")).collect();
        let next = d.date.tomorrow().unwrap_or(d.date);
        let title = match d.kind {
            Kind::Certificate => format!("Certificate of {} expires", d.text),
            Kind::Domain => format!("Domain {} expires", d.text),
            Kind::Key => format!("Replace the SSH key {}", d.text),
            Kind::Preview => format!("Preview {} is removed", d.text),
        };
        for line in [
            "BEGIN:VEVENT".to_string(),
            format!("UID:{uid}@burrow"),
            format!("DTSTAMP:{stamp}"),
            format!("DTSTART;VALUE=DATE:{}", d.date.strftime("%Y%m%d")),
            format!("DTEND;VALUE=DATE:{}", next.strftime("%Y%m%d")),
            format!("SUMMARY:{}", escaped(&title)),
            format!("DESCRIPTION:{}", escaped(&d.detail)),
            "BEGIN:VALARM".into(),
            "ACTION:DISPLAY".into(),
            format!("DESCRIPTION:{}", escaped(&title)),
            "TRIGGER:-P7D".into(),
            "END:VALARM".into(),
            "END:VEVENT".into(),
        ] {
            out.push_str(&folded(&line));
        }
    }
    out + "END:VCALENDAR\r\n"
}

fn start(app: &mut App) {
    let domains = crate::certs::domains(&app.vault);
    let st = &mut app.pages.calendar;
    if !st.asked {
        st.asked = true;
        let v = app.vault.clone();
        st.on_servers.start(&app.shared.rt, &app.shared.ctx, async move { Ok(tokio::task::spawn_blocking(move || from_scans(&v)).await?) });
    }
    if app.vault.settings.check_domain_dates && st.domains_asked != domains && !domains.is_empty() {
        st.domains_asked = domains.clone();
        st.registered.start(&app.shared.rt, &app.shared.ctx, ask_all(domains));
    }
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    start(app);
    let items = collect(app);
    crate::pages::head(app, ui, "Everything that runs out: certificates, domains, old SSH keys and branch previews.", |app, ui| {
        if ui.add_enabled(!items.is_empty(), egui::Button::new(format!("{}  Save as calendar file", icon::CALENDAR_PLUS))).on_hover_text("An .ics file for Google Calendar, Outlook or Apple Calendar, with a reminder 7 days before").clicked() {
            let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();
            let count = items.len();
            let data = to_ics(&items, &stamp);
            let fut = rfd::AsyncFileDialog::new().set_file_name("burrow-dates.ics").add_filter("Calendar", &["ics"]).save_file();
            let events = app.shared.events.clone();
            let ctx = ui.ctx().clone();
            app.shared.rt.spawn(async move {
                if let Some(h) = fut.await {
                    let p = h.path().to_path_buf();
                    let res = tokio::task::spawn_blocking(move || std::fs::write(&p, data).map(|()| p)).await;
                    let msg = match res {
                        Ok(Ok(p)) => (format!("Saved {count} dates to {}", p.display()), true),
                        Ok(Err(e)) => (format!("Could not save the file: {e}"), false),
                        Err(e) => (format!("Could not save the file: {e}"), false),
                    };
                    let _ = events.send(crate::ssh::AppEvent::Toast(msg.0, msg.1));
                    ctx.request_repaint();
                }
            });
        }
    });
    ui.horizontal(|ui| {
        let mut on = app.vault.settings.check_domain_dates;
        if ui.checkbox(&mut on, "Also show when domain names end").on_hover_text("Asks the public registry at rdap.org about your domain names. Off by default, because the names leave this computer.").changed() {
            app.vault.settings.check_domain_dates = on;
            app.pages.calendar.domains_asked.clear();
            app.pages.calendar.registered = Job::default();
            app.save();
        }
        if app.pages.calendar.registered.running() || app.pages.calendar.on_servers.running() {
            ui.spinner();
        }
    });
    for (name, r) in app.pages.calendar.registered.result().and_then(Result::ok).unwrap_or_default() {
        if let Err(e) = r {
            ui.label(RichText::new(format!("{name}: {e}")).size(12.0).color(pal::MUTED()));
        }
    }
    ui.add_space(8.0);
    let today = clock::today();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if items.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                kit::big_icon(ui, icon::CALENDAR_CHECK);
                ui.add_space(8.0);
                ui.label(RichText::new("No dates yet").size(17.0).strong().color(pal::TEXT()));
                ui.label(RichText::new("Add a domain to watch on the Overview page, scan a server, or add a key.").color(pal::MUTED()));
            });
            return;
        }
        for d in &items {
            let days = d.date.duration_since(today).as_hours() / 24;
            let (left, color) = match days {
                i64::MIN..=-1 => (format!("{} days ago", -days), pal::DANGER()),
                0 => ("today".into(), pal::DANGER()),
                1..=13 => (format!("in {days} days"), pal::DANGER()),
                14..=29 => (format!("in {days} days"), pal::WARN()),
                _ => (format!("in {days} days"), pal::MUTED()),
            };
            let color = if d.kind == Kind::Key || d.kind == Kind::Preview { if days < 0 { pal::WARN() } else { pal::MUTED() } } else { color };
            let (symbol, label) = d.kind.look();
            kit::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    kit::avatar(ui, symbol, pal::CARD_HOVER(), 32.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.allocate_ui_with_layout(Vec2::new(110.0, 32.0), egui::Layout::top_down(egui::Align::Max), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(d.date.strftime("%Y-%m-%d").to_string()).color(pal::TEXT()));
                            ui.label(RichText::new(left).size(12.0).color(color));
                        });
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(RichText::new(&d.text).strong().color(pal::TEXT())).truncate());
                            ui.add(egui::Label::new(RichText::new(format!("{label}  ·  {}", d.detail)).size(12.0).color(pal::MUTED())).truncate());
                        });
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i16, m: i8, d: i8) -> Option<Date> {
        Date::new(y, m, d).ok()
    }

    #[test]
    fn calendar_files_are_valid() {
        let d = Due { date: day(2026, 12, 31).unwrap(), kind: Kind::Certificate, text: format!("{}.example", "ż".repeat(40)), detail: "a, b; c".into() };
        let t = to_ics(std::slice::from_ref(&d), "20261220T000000Z");
        assert!(t.contains("DTSTART;VALUE=DATE:20261231\r\nDTEND;VALUE=DATE:20270101\r\n") && t.contains("DESCRIPTION:a\\, b\\; c\r\n"));
        assert!(t.split("\r\n").all(|l| l.len() <= 75) && !t.replace("\r\n", "").contains('\n'));
        assert!(t.replace("\r\n ", "").contains(&format!("SUMMARY:Certificate of {} expires", d.text)));
        assert_eq!(t.matches("BEGIN:").count(), t.matches("END:").count());
        assert_eq!(t, to_ics(&[d], "20261220T000000Z"));
    }

    #[test]
    fn finds_the_registered_name() {
        assert_eq!(names_to_ask("www.shop.co.uk:8443"), ["co.uk", "shop.co.uk"]);
        assert_eq!(names_to_ask("shop.pl"), ["shop.pl"]);
        assert!(names_to_ask("10.0.0.1").is_empty() && names_to_ask("localhost").is_empty());
        let v = serde_json::json!({"events": [{"eventAction": "registration", "eventDate": "2020-01-01T00:00:00Z"}, {"eventAction": "expiration", "eventDate": "2027-03-04T05:06:07Z"}]});
        assert_eq!(read_rdap(&v), day(2027, 3, 4));
        assert_eq!(read_rdap(&serde_json::json!({})), None);
    }

    #[test]
    fn reads_dates_kept_by_burrow() {
        assert_eq!(key_due("2025-12-20 10:00:00"), day(2026, 12, 20));
        assert_eq!(key_due(""), None);
        assert_eq!(cert_date("Mar  1 12:00:00 2027 GMT"), day(2027, 3, 1));
        assert_eq!(preview_due(&AppDef::default()), None);
    }
}
