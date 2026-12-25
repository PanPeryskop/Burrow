pub use burrow_core::alerts::*;
use crate::model::Vault;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Watcher {
    pub vault: Arc<Mutex<Option<Vault>>>,
    pub status: Arc<Mutex<Status>>,
    pub kick: Arc<tokio::sync::Notify>,
}

pub fn start(rt: &tokio::runtime::Handle, ctx: &egui::Context) -> Watcher {
    let w = Watcher { vault: Default::default(), status: Default::default(), kick: Default::default() };
    let (w2, ctx) = (w.clone(), ctx.clone());
    rt.spawn(async move {
        let mut last: Option<Instant> = None;
        let mut memory = Memory::default();
        loop {
            let kicked = tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => false,
                _ = w2.kick.notified() => true,
            };
            crate::job::drop_idle_links();
            let Some(v) = w2.vault.lock().clone() else { continue };
            let a = v.settings.alerts.clone();
            if !a.enabled {
                continue;
            }
            let every = Duration::from_secs(a.every_mins.clamp(1, 1440) as u64 * 60);
            if !kicked && last.is_some_and(|t| t.elapsed() < every) {
                continue;
            }
            last = Some(Instant::now());
            w2.status.lock().checking = true;
            ctx.request_repaint();
            let round = round(&v, kicked, &mut memory).await;
            for (title, body) in &round.messages {
                notify(title, body);
            }
            {
                let mut s = w2.status.lock();
                s.checking = false;
                s.problems = round.problems;
                s.last = Some(crate::clock::text("%H:%M"));
            }
            ctx.request_repaint();
        }
    });
    w
}

#[cfg(windows)]
fn windows_toast(title: &str, body: &str) -> windows::core::Result<()> {
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    const SENDER: &str = r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(toast_xml(title, body)))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(SENDER))?.Show(&toast)
}

#[cfg(any(windows, test))]
fn toast_xml(title: &str, body: &str) -> String {
    let clean = |t: &str| t.chars().filter(|c| !c.is_control() || *c == '\n').collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
    format!("<toast><visual><binding template='ToastGeneric'><text>{}</text><text>{}</text></binding></visual></toast>", clean(title), clean(body))
}

#[cfg(test)]
pub static SENT: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(vec![]);

pub fn notify(title: &str, body: &str) {
    #[cfg(test)]
    if !title.is_empty() {
        SENT.lock().push(format!("{title}: {body}"));
        return;
    }
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        #[cfg(windows)]
        {
            let _ = windows_toast(&title, &body);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("osascript")
                .args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run", &title, &body])
                .status();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("notify-send").args(["-a", "Burrow", &title, &body]).status();
        }
    });
}

pub fn card(app: &mut crate::app::App, ui: &mut egui::Ui) {
    use crate::ui::{self as kit, pal};
    use egui::RichText;
    let (checking, last, problems) = {
        let s = app.alerts.status.lock();
        (s.checking, s.last.clone(), s.problems.clone())
    };
    let mut changed = false;
    let mut check_now = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let a = &mut app.vault.settings.alerts;
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut a.enabled, RichText::new("Watch my servers in the background").strong()).changed();
            if a.enabled {
                if checking {
                    ui.spinner();
                    ui.label(RichText::new("checking").size(12.0).color(pal::MUTED()));
                } else if let Some(t) = &last {
                    ui.label(RichText::new(format!("last check {t}")).size(12.0).color(pal::MUTED()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
                        check_now = true;
                    }
                });
            }
        });
        ui.label(RichText::new("While Burrow runs, it checks your servers and tells you with a system notification when one stops answering, a disk fills up, a service or container fails, a site shows errors or a certificate is about to expire.").size(12.0).color(pal::MUTED()));
        if !a.enabled {
            return;
        }
        if problems.is_empty() && last.is_some() {
            ui.label(RichText::new(format!("{}  All good", egui_phosphor::regular::CHECK_CIRCLE)).color(pal::OK()));
        }
        let shown: Vec<&Problem> = problems.iter().filter(|p| !a.ignore.contains(&p.key)).collect();
        for p in shown {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}  {}", egui_phosphor::regular::WARNING, p.text)).color(pal::WARN()));
                if crate::ui::small_button(ui, "Ignore").on_hover_text("Don't warn about this again").clicked() {
                    a.ignore.push(p.key.clone());
                    changed = true;
                }
            });
        }
        ui.collapsing(RichText::new("Options").size(12.5), |ui| {
            ui.horizontal(|ui| {
                ui.label("Check every");
                changed |= ui.add(egui::DragValue::new(&mut a.every_mins).range(1..=240).suffix(" min")).changed();
                ui.add_space(12.0);
                ui.label("Warn when a disk is");
                changed |= ui.add(egui::DragValue::new(&mut a.disk_percent).range(50..=99).suffix("% full")).changed();
            });
            ui.horizontal_wrapped(|ui| {
                changed |= ui.checkbox(&mut a.down, "Server stops answering").changed();
                changed |= ui.checkbox(&mut a.disk, "Disk filling up").changed();
                changed |= ui.checkbox(&mut a.services, "Failed services and containers").changed();
                changed |= ui.checkbox(&mut a.apps, "Sites of your apps").changed();
                changed |= ui.checkbox(&mut a.certs, "Certificates").changed();
            });
            if !a.keep_running {
                ui.label(RichText::new("Closing the window stops the alerts. You can change this in Settings > General.").size(12.0).color(pal::WARN()));
            }
            if !a.ignore.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} ignored", a.ignore.len())).size(12.5).color(pal::MUTED()));
                    if crate::ui::small_button(ui, "Warn about them again").clicked() {
                        a.ignore.clear();
                        changed = true;
                    }
                });
            }
            ui.label(RichText::new("Servers to watch").size(12.5).color(pal::MUTED()));
            ui.horizontal_wrapped(|ui| {
                for h in &app.vault.hosts {
                    let mut on = !a.skip_hosts.contains(&h.id);
                    if ui.checkbox(&mut on, h.display_name()).changed() {
                        changed = true;
                        if on {
                            a.skip_hosts.retain(|x| x != &h.id);
                        } else {
                            a.skip_hosts.push(h.id.clone());
                        }
                    }
                }
            });
        });
    });
    if changed {
        app.save();
    }
    if check_now || (changed && app.vault.settings.alerts.enabled && last.is_none() && !checking) {
        *app.alerts.vault.lock() = Some(app.vault.clone());
        app.alerts.kick.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_cannot_break_a_notification() {
        assert_eq!(toast_xml("a<b & \u{1b}'c'", "x\ny"), "<toast><visual><binding template='ToastGeneric'><text>a&lt;b &amp; &apos;c&apos;</text><text>x\ny</text></binding></visual></toast>");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "shows a real notification"]
    fn windows_shows_a_notification() {
        windows_toast("Burrow", "Test notification").unwrap();
    }
}
