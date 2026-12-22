use crate::app::{App, Page};
use crate::imports::{self, Source};
use crate::job::Job;
use crate::model::{Host, Vault};
use crate::ui::{self as kit, pal};
use anyhow::{anyhow, Result};
use egui::{RichText, Vec2};
use egui_phosphor::regular as icon;
use std::time::Duration;

#[derive(Default)]
pub struct State {
    looked: bool,
    looking: Job<Vec<(Source, usize)>>,
    found: Vec<(Source, usize)>,
}

pub async fn check(h: Host, vault: Vault) -> Result<String> {
    let tried = async {
        let c = crate::ssh::connect(&h, &vault).await?;
        let out = crate::ssh::exec(&c.handle, "id -un; (. /etc/os-release && echo \"$PRETTY_NAME\") 2>/dev/null || uname -s", Duration::from_secs(15), None).await;
        Ok::<_, anyhow::Error>((c.new_known, out))
    };
    let failed = match tokio::time::timeout(Duration::from_secs(45), tried).await {
        Ok(Ok((known, out))) => {
            let text = out.map(|o| o.stdout).unwrap_or_default();
            let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
            let mut said = "It works.".to_string();
            if let Some(user) = lines.next() {
                said.push_str(&format!(" Logged in as {user}"));
                said.push_str(&lines.next().map(|os| format!(" on {os}.")).unwrap_or_else(|| ".".into()));
            }
            if let Some(k) = known {
                said.push_str(&format!(" First visit, its identity is {}.", k.fingerprint));
            }
            return Ok(said);
        }
        Ok(Err(e)) => e.to_string(),
        Err(_) => "The server did not answer in 45 seconds".to_string(),
    };
    let tips = match crate::diagnose::from_error(&failed, &h) {
        Some(t) => t,
        None => crate::diagnose::probe(h).await,
    };
    let tips: Vec<String> = tips.into_iter().map(|t| t.text).collect();
    Err(anyhow!("{}", [vec![failed], tips].concat().join("\n")))
}

fn step(ui: &mut egui::Ui, width: f32, number: &str, title: &str, text: &str, add: impl FnOnce(&mut egui::Ui)) {
    kit::card_frame().show(ui, |ui| {
        ui.set_width(width - 28.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(number).size(20.0).color(pal::ACCENT()));
            ui.add(egui::Label::new(RichText::new(title).strong().size(15.0).color(pal::TEXT())).wrap());
        });
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(pal::MUTED())).wrap());
        ui.add_space(6.0);
        ui.horizontal_wrapped(add);
    });
}

pub fn welcome(app: &mut App, ui: &mut egui::Ui) {
    let st = &mut app.pages.first_run;
    if !st.looked {
        st.looked = true;
        st.looking.start(&app.shared.rt, &app.shared.ctx, async {
            let look = |s| imports::look(s, None).map(|f| (s, f.len())).ok();
            Ok(tokio::task::spawn_blocking(move || [Source::SshConfig, Source::Putty, Source::WinScp].into_iter().filter_map(look).collect()).await?)
        });
    }
    if let Some(Ok(f)) = st.looking.take() {
        st.found = f;
    }
    let found = st.found.clone();
    let wide = ui.available_width() >= 640.0;
    let gap = 12.0;
    let width = if wide { ((ui.available_width() - 2.0 * gap) / 3.0).min(380.0) } else { ui.available_width().min(560.0) };
    ui.add_space(if kit::short(ui.ctx()) { 8.0 } else { 36.0 });
    ui.label(RichText::new("Welcome to Burrow").size(20.0).strong().color(pal::TEXT()));
    ui.label(RichText::new("Save a server once, then open terminals, files and tunnels with one click.").color(pal::MUTED()));
    ui.add_space(12.0);
    let import = |app: &mut App, ui: &mut egui::Ui| {
        let text = if found.is_empty() { "Burrow can read them from other programs. You choose which ones to take.".to_string() } else { "Found on this computer. You choose which ones to take.".to_string() };
        step(ui, width, "1", "Bring your servers", &text, |ui| {
            for (s, n) in &found {
                if ui.add(kit::primary_button(&format!("{} ({n})", s.label()))).clicked() {
                    imports::start(app, *s);
                }
            }
            crate::ui::menu_button(ui, format!("{}  {}", if found.is_empty() { "Import from" } else { "More" }, icon::CARET_DOWN), |ui| imports::menu(app, ui));
        });
    };
    let by_hand = |app: &mut App, ui: &mut egui::Ui| {
        step(ui, width, "2", "Or add one yourself", "Type the address and login, then press Check connection before you save.", |ui| {
            let b = if found.is_empty() { kit::primary_button("+ New server") } else { egui::Button::new("+ New server") };
            if ui.add(b).clicked() {
                app.new_host();
            }
        });
    };
    let agent = |app: &mut App, ui: &mut egui::Ui| {
        step(ui, width, "3", "Let an AI agent help", "Optional. Claude Code or Codex can work on your servers, and you decide what needs your OK.", |ui| {
            if ui.button("Set up").clicked() {
                app.page = Page::Agents;
            }
        });
    };
    if wide {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for f in [&import as &dyn Fn(&mut App, &mut egui::Ui), &by_hand, &agent] {
                ui.allocate_ui(Vec2::new(width, 0.0), |ui| ui.vertical(|ui| f(app, ui)));
            }
        });
    } else {
        for f in [&import as &dyn Fn(&mut App, &mut egui::Ui), &by_hand, &agent] {
            f(app, ui);
            ui.add_space(4.0);
        }
    }
    ui.add_space(8.0);
    crate::cli::command_option(app, ui);
    ui.add_space(8.0);
    ui.label(RichText::new("In a hurry? Type user@address in the bar above and press Enter.").size(12.0).color(pal::MUTED()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_tests::{Screen, SIZES};

    fn empty() -> Vault {
        let mut v = Vault::starter();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v
    }

    #[test]
    fn the_first_window_shows_three_steps() {
        for size in SIZES {
            let mut s = Screen::new(size, &empty(), App::new);
            for t in ["Bring your servers", "Or add one yourself", "Let an AI agent help"] {
                s.need(t);
            }
            let cut: Vec<&str> = s.seen.iter().filter(|x| x.rect.right() > size.0 + 2.0).map(|x| x.text.as_str()).collect();
            assert!(cut.is_empty(), "{size:?} {cut:?}");
            let at = s.need("Set up");
            s.click(at);
            assert!(s.app.page == Page::Agents);
        }
    }

    #[test]
    fn a_connection_is_checked_before_saving() {
        let mut s = Screen::new(SIZES[1], &empty(), App::new);
        s.app.new_host();
        s.settle();
        s.app.editor.as_mut().unwrap().host = Host { address: "127.0.0.1".into(), port: 1, username: "x".into(), password: "y".into(), ..Default::default() };
        s.settle();
        let at = s.need("Check connection");
        s.click(at);
        let t = std::time::Instant::now();
        while s.find("nothing listens on port 1").is_none() {
            assert!(t.elapsed() < Duration::from_secs(40), "{:?}", s.seen.iter().map(|x| x.text.clone()).collect::<Vec<_>>());
            std::thread::sleep(Duration::from_millis(50));
            s.settle();
        }
        assert!(s.app.vault.hosts.is_empty() && s.app.vault.history.is_empty());
        s.app.editor.as_mut().unwrap().host.port = 2;
        s.settle();
        assert!(s.find("nothing listens on port 1").is_none());
    }
}
