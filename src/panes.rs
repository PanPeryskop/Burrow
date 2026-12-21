use crate::a11y::Named;
use crate::app::{App, HeldCmd, Tab, TabKey};
use crate::keys::{self, Action};
use crate::model::Host;
use crate::ssh::{SessState, TermSession};
use crate::term::{self, TermView};
use crate::ui::{self as kit, pal};
use egui::{Pos2, Rect, RichText, Vec2};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MOST: usize = 4;
const HEAD: f32 = 26.0;

pub struct Pane {
    pub sess: u64,
    pub view: TermView,
    pub was_connected: bool,
}

pub struct Panes {
    pub all: Vec<Pane>,
    pub focus: usize,
    pub together: bool,
}

impl Panes {
    pub fn new(sess: u64, view: TermView) -> Panes {
        Panes { all: vec![Pane { sess, view, was_connected: false }], focus: 0, together: false }
    }

    pub fn has(&self, id: u64) -> bool {
        self.all.iter().any(|p| p.sess == id)
    }

    pub fn ids(&self) -> Vec<u64> {
        self.all.iter().map(|p| p.sess).collect()
    }

    pub fn current(&self) -> Option<&Pane> {
        self.all.get(self.focus).or(self.all.first())
    }

    pub fn current_mut(&mut self) -> Option<&mut Pane> {
        let i = self.focus.min(self.all.len().saturating_sub(1));
        self.all.get_mut(i)
    }

    pub fn keep(&mut self, wanted: impl Fn(u64) -> bool) {
        let now = self.current().map(|p| p.sess);
        self.all.retain(|p| wanted(p.sess));
        self.focus = self.all.iter().position(|p| Some(p.sess) == now).unwrap_or(self.focus.min(self.all.len().saturating_sub(1)));
        if self.all.len() < 2 {
            self.together = false;
        }
    }
}

pub fn areas(rect: Rect, count: usize) -> Vec<Rect> {
    let beside = |r: Rect| {
        let x = r.center().x.round();
        [Rect::from_min_max(r.min, Pos2::new(x - 1.0, r.max.y)), Rect::from_min_max(Pos2::new(x + 1.0, r.min.y), r.max)]
    };
    let below = |r: Rect| {
        let y = r.center().y.round();
        [Rect::from_min_max(r.min, Pos2::new(r.max.x, y - 1.0)), Rect::from_min_max(Pos2::new(r.min.x, y + 1.0), r.max)]
    };
    let narrow = rect.width() < 560.0;
    match count {
        0 | 1 => vec![rect],
        2 if narrow => below(rect).to_vec(),
        2 => beside(rect).to_vec(),
        3 if narrow => {
            let third = ((rect.height() - 4.0) / 3.0).floor();
            (0..3).map(|i| Rect::from_min_size(rect.min + Vec2::new(0.0, i as f32 * (third + 2.0)), Vec2::new(rect.width(), third))).collect()
        }
        3 => {
            let [left, right] = beside(rect);
            let [top, bottom] = below(right);
            vec![left, top, bottom]
        }
        _ => {
            let [top, bottom] = below(rect);
            let ([a, b], [c, d]) = (beside(top), beside(bottom));
            vec![a, b, c, d]
        }
    }
}

struct Head {
    close: bool,
    reconnect: bool,
}

pub fn record_dot(ui: &egui::Ui, center: Pos2) {
    ui.painter().circle_filled(center, 4.0, pal::DANGER());
}

fn head(ui: &mut egui::Ui, rect: Rect, s: &TermSession, focused: bool, production: bool) -> Head {
    let mut out = Head { close: false, reconnect: false };
    ui.painter().rect_filled(rect, 0.0, if focused { pal::CARD() } else { pal::PANEL2() });
    if focused {
        ui.painter().rect_filled(Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.max), 0.0, pal::ACCENT());
    }
    let inside = rect.shrink2(Vec2::new(8.0, 2.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inside).layout(egui::Layout::right_to_left(egui::Align::Center)).id_salt(("pane-head", s.id)));
    child.spacing_mut().button_padding = Vec2::new(6.0, 0.0);
    child.spacing_mut().interact_size.y = 20.0;
    out.close = kit::ghost(&mut child, egui::Button::new(RichText::new(egui_phosphor::regular::X).size(12.0)).frame(false)).on_hover_text("Close this terminal").clicked();
    if let SessState::Closed(why) = s.state() {
        out.reconnect = child.button(RichText::new("Reconnect").size(12.0)).on_hover_text(why).clicked();
        child.label(RichText::new("Disconnected").size(12.0).color(pal::DANGER()));
    }
    if production {
        kit::prod_badge(&mut child);
    }
    if s.recorder.lock().is_some() {
        let (spot, _) = child.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
        record_dot(&child, spot.center());
    }
    child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().rect_filled(dot, 3.0, kit::host_color(&s.host));
        ui.add(egui::Label::new(RichText::new(s.host.display_name()).size(12.5).color(if focused { pal::TEXT() } else { pal::MUTED() })).truncate());
    });
    out
}

pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    let width = 270.0;
    ui.set_width(width);
    let idx = app.active;
    let Some(Tab::Term(panes)) = app.tabs.get(idx) else { return };
    let (count, mut together) = (panes.all.len(), panes.together);
    let Some(s) = app.active_session() else { return };
    let mut add: Option<Host> = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Terminals side by side").strong().color(pal::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(format!("{count} of {MOST}")).size(12.0).color(pal::MUTED())));
    });
    ui.add_space(4.0);
    if count < MOST {
        if s.local.is_none() {
            let text = format!("{}  Another one on {}", egui_phosphor::regular::PLUS, s.host.display_name());
            let button = egui::Button::new(text).truncate().min_size(Vec2::new(width, 28.0));
            if ui.add(button).on_hover_text(keys::shown(&app.vault.settings, Action::Split)).clicked() {
                add = Some(app.saved_host(&s));
            }
            ui.add_space(4.0);
        }
        ui.add(kit::field(&mut app.pages.pane_filter).hint_text("Or a different server").desired_width(width));
        ui.add_space(2.0);
        let q = app.pages.pane_filter.to_lowercase();
        let hosts: Vec<Host> = app.vault.hosts.iter().filter(|h| q.is_empty() || h.display_name().to_lowercase().contains(&q) || h.address.contains(&q)).cloned().collect();
        egui::ScrollArea::vertical().id_salt("pane-hosts").max_height(190.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for h in hosts {
                let (row, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), egui::Sense::click());
                let resp = resp.button(&h.display_name());
                if resp.hovered() {
                    ui.painter().rect_filled(row, 5.0, pal::CARD_HOVER());
                }
                ui.painter().rect_filled(Rect::from_center_size(Pos2::new(row.left() + 12.0, row.center().y), Vec2::splat(10.0)), 3.0, kit::host_color(&h));
                let mut job = egui::text::LayoutJob::simple_singleline(h.display_name(), egui::FontId::proportional(13.0), pal::TEXT());
                job.wrap = egui::text::TextWrapping::truncate_at_width(row.width() - 34.0);
                let text = ui.painter().layout_job(job);
                ui.painter().galley(Pos2::new(row.left() + 26.0, row.center().y - text.size().y / 2.0), text, pal::TEXT());
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(h.target()).clicked() {
                    add = Some(h);
                }
            }
        });
    }
    if count > 1 {
        ui.separator();
        if ui.checkbox(&mut together, "Type into all of these at once").changed() {
            if let Some(Tab::Term(p)) = app.tabs.get_mut(idx) {
                p.together = together;
            }
        }
        if ui.button("Close the others").clicked() {
            app.close_other_panes(idx);
            egui::Popup::close_all(ui.ctx());
        }
    }
    if let Some(h) = add {
        app.pages.pane_filter.clear();
        app.add_pane(idx, h, None, None);
        egui::Popup::close_all(ui.ctx());
    }
}

impl App {
    pub fn broadcast_targets(&self) -> Vec<Arc<TermSession>> {
        self.shared.sessions.lock().iter().filter(|o| o.state() == SessState::Connected && o.local.is_none()).cloned().collect()
    }

    pub fn set_broadcast(&mut self, on: bool) {
        if !on {
            self.broadcast = false;
            return;
        }
        let items: Vec<(String, bool)> = self.broadcast_targets().iter().map(|s| (s.host.display_name(), self.is_production(s))).collect();
        if items.len() < 2 {
            self.toast("Open terminals to at least two servers first", false);
            return;
        }
        let text = format!("Everything you type in one terminal goes to all {} at the same time:", items.len());
        self.confirm = Some(crate::confirm::Ask::new("Type into all open terminals?", text, "Turn on", crate::confirm::Act::Broadcast).items(items));
    }

    pub fn receivers(&self, target: &Arc<TermSession>) -> Vec<Arc<TermSession>> {
        if target.local.is_some() {
            return vec![target.clone()];
        }
        if self.broadcast {
            return self.broadcast_targets();
        }
        let together = self.tabs.iter().find_map(|t| match t {
            Tab::Term(p) if p.together && p.has(target.id) => Some(p.ids()),
            _ => None,
        });
        match together {
            Some(ids) if target.state() == SessState::Connected => {
                ids.iter().filter_map(|id| self.shared.session(*id)).filter(|s| s.state() == SessState::Connected && s.local.is_none()).collect()
            }
            _ => vec![target.clone()],
        }
    }

    pub fn split_active(&mut self) {
        let idx = self.active;
        let Some(s) = self.active_session().filter(|s| s.local.is_none()) else { return };
        let (host, tmux) = (self.saved_host(&s), s.tmux.as_ref().map(|_| crate::persist::new_name()));
        self.add_pane(idx, host, None, tmux);
    }

    pub fn add_pane(&mut self, idx: usize, host: Host, initial: Option<String>, tmux: Option<String>) {
        let Some(Tab::Term(p)) = self.tabs.get(idx) else { return };
        if p.all.len() >= MOST {
            self.toast(format!("A tab holds up to {MOST} terminals"), false);
            return;
        }
        let tmux = tmux.or_else(|| self.vault.settings.persistent_terminals.then(crate::persist::new_name));
        let ns = self.shared.open_session(host, self.vault.clone(), false, initial, tmux);
        if let Some(Tab::Term(p)) = self.tabs.get_mut(idx) {
            p.all.push(Pane { sess: ns.id, view: TermView::focused(), was_connected: false });
            p.focus = p.all.len() - 1;
        }
    }

    fn begin_recording(&self, s: &TermSession) {
        if let Err(e) = crate::record::start(s) {
            let _ = self.shared.events.send(crate::ssh::AppEvent::Toast(format!("Could not start the recording: {e}"), false));
        }
    }

    pub fn toggle_recording(&mut self) {
        let Some(s) = self.active_session() else { return };
        match crate::record::stop(&s) {
            Some(_) => self.toast("Recording saved. Find it under Recordings in the Session panel.", true),
            None => self.begin_recording(&s),
        }
    }

    fn end_session(&mut self, id: u64) {
        self.diag.remove(&id);
        self.shared.close_session(id);
        if let Some(agent) = self.side_agents.remove(&id) {
            self.shared.close_session(agent);
            self.side_views.remove(&agent);
        }
    }

    pub fn end_tab_sessions(&mut self, i: usize) {
        let Some(Tab::Term(p)) = self.tabs.get(i) else { return };
        for id in p.ids() {
            self.end_session(id);
        }
    }

    pub fn close_pane(&mut self, id: u64) {
        let Some(i) = self.tab_index(TabKey::Term(id)) else { return };
        match &mut self.tabs[i] {
            Tab::Term(p) if p.all.len() > 1 => {
                p.keep(|s| s != id);
                if let Some(now) = p.current_mut() {
                    now.view.focus_next = true;
                }
                self.end_session(id);
            }
            _ => self.close_tab(i),
        }
    }

    fn close_other_panes(&mut self, idx: usize) {
        let Some(Tab::Term(p)) = self.tabs.get(idx) else { return };
        let Some(stays) = p.current().map(|p| p.sess) else { return };
        let others: Vec<u64> = p.ids().into_iter().filter(|id| *id != stays).collect();
        self.ask_to_close_panes(others);
    }

    pub fn ask_to_close_panes(&mut self, ids: Vec<u64>) {
        let live: Vec<(String, bool)> = ids
            .iter()
            .filter_map(|id| self.shared.session(*id))
            .filter(|s| s.state() == SessState::Connected && s.tmux.is_none())
            .map(|s| (s.host.display_name(), self.is_production(&s)))
            .collect();
        if live.is_empty() || !self.must_ask(live.iter().any(|l| l.1)) {
            for id in ids {
                self.close_pane(id);
            }
            return;
        }
        let title = if live.len() == 1 { "Close this terminal?" } else { "Close these terminals?" };
        let text = "It ends, with anything still running in it:";
        let can_skip = !live.iter().any(|l| l.1);
        let mut ask = crate::confirm::Ask::new(title, text, "Close", crate::confirm::Act::ClosePanes(ids)).items(live);
        ask.dont_ask = can_skip.then_some(false);
        self.confirm = Some(ask);
    }

    pub fn reconnect(&mut self, old: u64) {
        let Some(idx) = self.tab_index(TabKey::Term(old)) else { return };
        self.diag.remove(&old);
        let Some(s) = self.shared.session(old) else { return };
        let carry = Some(term::carry_over(&s));
        self.shared.close_session(old);
        let agent = self.side_agents.remove(&old);
        let ns = match s.local.clone() {
            Some(spec) => self.shared.open_local(spec, carry),
            None => self.shared.open_session_with(self.saved_host(&s), self.vault.clone(), false, None, s.tmux.clone(), carry),
        };
        if let Some(a) = agent {
            self.side_agents.insert(ns.id, a);
        }
        if let Tab::Term(p) = &mut self.tabs[idx] {
            if let Some(pane) = p.all.iter_mut().find(|p| p.sess == old) {
                *pane = Pane { sess: ns.id, view: TermView::focused(), was_connected: false };
            }
        }
    }

    pub fn terminal_tab(&mut self, ui: &mut egui::Ui, idx: usize) {
        let Some(Tab::Term(panes)) = self.tabs.get_mut(idx) else { return };
        let mut fresh = vec![];
        for p in panes.all.iter_mut().filter(|p| !p.was_connected) {
            if let Some(s) = self.shared.session(p.sess).filter(|s| s.state() == SessState::Connected) {
                p.was_connected = true;
                fresh.push(s);
            }
        }
        let (count, ids) = (panes.all.len(), panes.ids());
        let Some(current) = panes.current() else { return };
        let was_connected = current.was_connected;
        let Some(s) = self.shared.session(current.sess) else { return };
        let state = s.state();
        self.collect_ports(&ids);
        let st = &self.vault.settings;
        if st.record_terminals && st.record_production {
            for s in fresh.iter().filter(|s| s.local.is_none() && self.is_production(s)) {
                self.begin_recording(s);
            }
        }

        if self.side_panel {
            let avail = ui.available_width();
            let base_min: f32 = if self.side_tab == 3 { 340.0 } else { 220.0 };
            let min_w = base_min.min((avail * 0.45).max(180.0));
            let max_w = (avail * 0.55).max(min_w);
            let def_w: f32 = if kit::compact(ui.ctx()) { 250.0 } else { 280.0 };
            egui::Panel::right(egui::Id::unique("term-side"))
                .resizable(true)
                .min_size(min_w)
                .max_size(max_w)
                .default_size(def_w.clamp(min_w, max_w))
                .frame(egui::Frame::new().fill(pal::SIDEBAR()).inner_margin(12.0))
                .show(ui, |ui| crate::pages::terminal_side(self, ui, &s));
        }

        let mut rect = ui.available_rect_before_wrap();
        if count == 1 {
            if !was_connected {
                self.connection_screen(ui, rect, &s, &state);
                return;
            }
            if let SessState::Closed(why) = &state {
                let banner = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 38.0));
                rect.min.y += 38.0;
                if closed_banner(ui, banner, why) {
                    self.reconnect(s.id);
                    return;
                }
            }
        }
        self.port_offer(ui, rect, &s);
        let everyone = self.receivers(&s);
        if everyone.len() > 1 {
            let banner = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 32.0));
            rect.min.y += 32.0;
            let production = everyone.iter().any(|t| self.is_production(t));
            if broadcast_banner(ui, banner, &everyone, production) {
                self.broadcast = false;
                if let Some(Tab::Term(p)) = self.tabs.get_mut(idx) {
                    p.together = false;
                }
            }
        }
        self.pane_grid(ui, idx, rect, count);
        self.take_drops(ui, &s);
    }

    fn collect_ports(&mut self, ids: &[u64]) {
        for s in ids.iter().filter_map(|id| self.shared.session(*id)).filter(|s| s.local.is_none()) {
            let ports = std::mem::take(&mut s.observer.lock().ports);
            if self.vault.settings.offer_forwards {
                for p in ports {
                    if !self.port_offers.iter().any(|o| o.0 == s.id && o.1 == p) {
                        self.port_offers.push((s.id, p, Instant::now()));
                    }
                }
            }
        }
        let shared = self.shared.clone();
        self.port_offers.retain(|o| o.2.elapsed() < Duration::from_secs(120) && shared.session(o.0).is_some());
    }

    fn connection_screen(&mut self, ui: &mut egui::Ui, rect: Rect, s: &Arc<TermSession>, state: &SessState) {
        ui.painter().rect_filled(rect, 0.0, pal::TOP());
        let w = 400.0f32.min(rect.width() - 40.0);
        let area = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, rect.top() + 90.0), Vec2::new(w, rect.height() - 100.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let err = match state {
            SessState::Closed(e) => Some(e.clone()),
            _ => None,
        };
        let log: Vec<String> = s.screen_text().lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_string()).collect();
        let mut show_log = self.pages.show_conn_log;
        let mut out = kit::CardOut::default();
        let elapsed = crate::clock::seconds_since(&s.started).unwrap_or(1.0);
        kit::connect_card(&mut child, &s.host, *state == SessState::Connecting, err.as_deref(), elapsed, &mut show_log, &log, &mut out);
        self.pages.show_conn_log = show_log;
        let act = match err.as_deref() {
            Some(e) if *state != SessState::Connecting => self.diagnosis(&mut child, s, e),
            _ => {
                self.diag.remove(&s.id);
                None
            }
        };
        if let Some(a) = act {
            let host = self.saved_host(s);
            match a {
                crate::diagnose::Act::Edit => out.edit = true,
                crate::diagnose::Act::Wake => crate::wol::wake_ui(self, &host),
                crate::diagnose::Act::ForgetKnown => {
                    let text = format!("{} shows a different identity than last time. That is normal right after you reinstalled the server or moved the address to a new one.\n\nIf nothing like that happened, press Cancel: someone may be sitting between you and the server and could read your password.", host.display_name());
                    let act = crate::confirm::Act::ForgetKnown { host: host.address.clone(), port: host.port, retry: Some(s.id) };
                    self.confirm = Some(crate::confirm::Ask::new("Trust the new identity?", text, "Trust and connect", act).code(err.clone().unwrap_or_default()));
                }
                crate::diagnose::Act::UsePort(p) => match self.vault.hosts.iter_mut().find(|h| h.id == host.id) {
                    Some(h) => {
                        h.port = p;
                        self.save();
                        out.retry = true;
                    }
                    None => {
                        let mut h = host.clone();
                        h.port = p;
                        self.close_pane(s.id);
                        self.connect(&h);
                        return;
                    }
                },
            }
        }
        if *state == SessState::Connecting {
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        if out.close {
            self.close_pane(s.id);
        } else if out.retry {
            self.reconnect(s.id);
        } else if out.edit {
            self.edit_host(&s.host.id);
        }
    }

    fn port_offer(&mut self, ui: &mut egui::Ui, rect: Rect, s: &Arc<TermSession>) {
        if s.state() != SessState::Connected {
            return;
        }
        let Some(&(_, port, _)) = self.port_offers.iter().find(|o| o.0 == s.id) else { return };
        let (mut open, mut dismiss) = (false, false);
        egui::Area::new(egui::Id::unique(("port-offer", s.id)))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(rect.right_top() + Vec2::new(-14.0, 10.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new().fill(pal::CARD()).stroke((1.0, pal::ACCENT())).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_max_width((rect.width() - 36.0).max(200.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{}  Something on this server listens on port {port}.", egui_phosphor::regular::PLUGS)).color(pal::TEXT()));
                        open = ui.add(kit::primary_button("Open on this computer")).on_hover_text("Forward it through SSH and open it in your browser").clicked();
                        dismiss = ui.button(egui_phosphor::regular::X).on_hover_text("Dismiss").clicked();
                    });
                });
            });
        if open || dismiss {
            self.port_offers.retain(|o| !(o.0 == s.id && o.1 == port));
        }
        if open {
            let host = self.saved_host(s);
            self.forward_port(&host, port, "");
        }
    }

    fn pane_grid(&mut self, ui: &mut egui::Ui, idx: usize, rect: Rect, count: usize) {
        let floating = self.palette.is_some()
            || self.snippet_ask.is_some()
            || self.disk.is_some()
            || self.cron.is_some()
            || self.dbview.is_some()
            || self.pages.database.is_some()
            || self.pages.docker.is_some()
            || self.pages.access.is_some()
            || self.pages.recordings.is_some()
            || self.pages.history.is_some()
            || self.pages.bundle.import.is_some()
            || self.pages.backups.restore.is_some()
            || self.pages.backups.lock_window.is_some()
            || self.pages.backups.delete.is_some()
            || self.pages.apps.confirm_remove.is_some()
            || self.notes.state.lock().open;
        let frozen = floating || crate::ask::open() || crate::changes_page::modal_open(ui.ctx()) || self.held.is_some() || self.paste_confirm.is_some() || self.confirm.is_some();
        if count > 1 {
            ui.painter().rect_filled(rect, 0.0, pal::LINE());
        }
        let mut close = None;
        for (k, area) in areas(rect, count).into_iter().enumerate() {
            let Some(Tab::Term(panes)) = self.tabs.get_mut(idx) else { return };
            let focused = panes.focus == k;
            let Some(pane) = panes.all.get_mut(k) else { break };
            let Some(s) = self.shared.session(pane.sess) else { continue };
            let mut view = std::mem::take(&mut pane.view);
            let mut body = area;
            let mut again = false;
            if count > 1 {
                body.min.y += HEAD;
                let h = head(ui, Rect::from_min_max(area.min, Pos2::new(area.max.x, body.min.y)), &s, focused, self.is_production(&s));
                again = h.reconnect;
                if h.close {
                    close = Some(s.id);
                }
            }
            let guard = self.receivers(&s).iter().any(|t| self.guarded(t));
            let find = |typed: &str| self.commands.suggest(&s.host.id, typed);
            let st = &self.vault.settings;
            let suggest: Option<&dyn Fn(&str) -> Option<String>> = if st.suggest_commands && st.remember_commands && s.local.is_none() { Some(&find) } else { None };
            let opts = term::TermOpts { suggest, guard, ai: self.vault.settings.ai.enabled, frozen, confirm_paste: self.vault.settings.confirm_paste || self.receivers(&s).iter().any(|t| self.is_production(t)), ..term::TermOpts::from_settings(&self.vault.settings) };
            let theme = self.vault.settings.term_theme.min(self.themes.len() - 1);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
            let out = term::show(&mut child, &s, &mut view, &self.themes[theme], self.vault.settings.font_size, opts);
            if let Some(Tab::Term(panes)) = self.tabs.get_mut(idx) {
                if out.focused {
                    panes.focus = k;
                    self.in_terminal = true;
                }
                panes.all[k].view = view;
            }
            let closed = matches!(s.state(), SessState::Closed(_));
            if closed {
                crate::record::stop(&s);
            }
            let nothing_else = count == 1 && ui.memory(|m| m.focused()).is_none();
            again |= closed && !frozen && (out.focused || nothing_else) && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if again {
                self.reconnect(s.id);
            } else {
                self.after_terminal(ui, s, out);
            }
        }
        if let Some(id) = close {
            self.ask_to_close_panes(vec![id]);
        }
    }

    fn after_terminal(&mut self, ui: &mut egui::Ui, target: Arc<TermSession>, out: term::TermResult) {
        if let Some(t) = out.copied {
            ui.ctx().copy_text(t);
            self.toast("Copied", true);
        }
        if let Some(text) = out.paste_to_confirm {
            self.paste_confirm = Some((target.id, text, false));
        }
        let targets = self.receivers(&target);
        if !out.input.is_empty() {
            for t in &targets {
                t.send(out.input.clone());
            }
        }
        if let Some(h) = out.held {
            let hosts = targets.iter().map(|t| (t.host.display_name(), self.is_production(t))).collect();
            self.held = Some(HeldCmd { targets: targets.iter().map(|t| t.id).collect(), send: h.send, command: h.command, reasons: h.reasons, hosts });
        }
        if let Some(text) = out.explain {
            self.ask_ai(target.id, crate::ai::Ask::Explain(text));
        }
        if let Some(line) = out.ran.filter(|_| target.local.is_none()) {
            for t in &targets {
                self.done.started(t.id, &line);
            }
            if self.vault.settings.remember_commands {
                self.commands.record(&target.host.id, &line);
            }
        }
        if let Some(link) = out.open_link {
            self.open_link(&target, &link);
        }
        if out.open_files {
            self.open_files_here(&target, vec![]);
        }
        if let Some(name) = out.download {
            self.download_from(&target, &name);
        }
    }

    fn take_drops(&mut self, ui: &mut egui::Ui, s: &Arc<TermSession>) {
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if dropped.is_empty() {
            return;
        }
        if s.local.is_some() {
            let paths: Vec<String> = dropped.iter().map(|p| shell_words::quote(&p.to_string_lossy()).into_owned()).collect();
            s.send(format!("{} ", paths.join(" ")));
        } else {
            self.open_files_here(s, dropped);
        }
    }
}

fn closed_banner(ui: &mut egui::Ui, rect: Rect, why: &str) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(12.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    child.painter().rect_filled(rect, 0.0, pal::DANGER().gamma_multiply(0.2));
    let again = child.add(kit::primary_button("Reconnect")).clicked();
    child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(RichText::new(format!("Disconnected: {why}")).color(pal::TEXT())).truncate());
    });
    again
}

fn broadcast_banner(ui: &mut egui::Ui, rect: Rect, everyone: &[Arc<TermSession>], production: bool) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(12.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    child.painter().rect_filled(rect, 0.0, pal::WARN().gamma_multiply(0.22));
    let stop = child.button("Stop").clicked();
    if production {
        kit::prod_badge(&mut child);
    }
    child.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let names: Vec<String> = everyone.iter().map(|t| t.host.display_name()).collect();
        ui.add(egui::Label::new(RichText::new(format!("{}  What you type goes to {} terminals: {}", egui_phosphor::regular::BROADCAST, names.len(), names.join(", "))).color(pal::TEXT())).truncate());
    });
    stop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_fill_the_tab_without_overlapping() {
        for size in [Vec2::new(1280.0, 560.0), Vec2::new(520.0, 480.0)] {
            let rect = Rect::from_min_size(Pos2::new(10.0, 40.0), size);
            for n in 1..=MOST {
                let all = areas(rect, n);
                assert_eq!(all.len(), n);
                let covered: f32 = all.iter().map(|r| r.area()).sum();
                assert!(covered > rect.area() * 0.97, "{n}: {covered}");
                for (i, a) in all.iter().enumerate() {
                    assert!(rect.expand(0.5).contains_rect(*a) && a.width() > 100.0 && a.height() > 100.0, "{n}: {a:?}");
                    assert!(all.iter().skip(i + 1).all(|b| !a.shrink(0.5).intersects(b.shrink(0.5))), "{n}");
                }
            }
        }
    }

    fn connected(app: &App, id: u64) -> Arc<TermSession> {
        let s = app.shared.session(id).unwrap();
        while s.state() == SessState::Connecting {
            std::thread::sleep(Duration::from_millis(10));
        }
        *s.state.lock() = SessState::Connected;
        s.parser.lock().process(b"\x1b[2J\x1b[Hme@web:~$ ");
        s
    }

    #[test]
    fn up_to_four_terminals_share_a_tab() {
        let mut v = crate::model::Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        for name in ["web", "db"] {
            v.hosts.push(Host { id: name.into(), label: name.into(), address: "127.0.0.1".into(), port: 0, ..Default::default() });
        }
        for size in crate::ui_tests::SIZES {
            let mut s = crate::ui_tests::Screen::new(size, &v, App::new);
            let (web, db) = (s.app.vault.hosts[0].clone(), s.app.vault.hosts[1].clone());
            s.app.connect(&web);
            s.app.add_pane(1, db.clone(), None, None);
            s.app.split_active();
            s.app.split_active();
            s.app.split_active();
            let Tab::Term(p) = &mut s.app.tabs[1] else { panic!() };
            assert_eq!((p.all.len(), p.focus), (MOST, 3));
            p.together = true;
            let ids = p.ids();
            let all: Vec<_> = ids.iter().map(|id| connected(&s.app, *id)).collect();
            assert_eq!(all.iter().map(|x| x.host.label.as_str()).collect::<Vec<_>>(), ["web", "db", "db", "db"]);
            s.settle();
            s.need("What you type goes to 4 terminals: web, db, db, db");
            assert_eq!(s.app.receivers(&all[0]).len(), 4);
            *all[1].state.lock() = SessState::Closed("lost".into());
            s.settle();
            assert_eq!(s.app.receivers(&all[0]).len(), 3);
            assert_eq!(s.app.receivers(&all[1]).len(), 1);
            s.need("Disconnected");
            s.app.close_pane(ids[0]);
            s.app.close_pane(ids[1]);
            s.app.close_pane(ids[2]);
            s.settle();
            let Tab::Term(p) = &s.app.tabs[1] else { panic!() };
            assert_eq!((p.ids(), p.together), (vec![ids[3]], false));
            s.app.close_pane(ids[3]);
            assert_eq!((s.app.tabs.len(), s.app.shared.sessions.lock().len()), (1, 0));
        }
    }

    #[test]
    fn a_used_command_is_suggested_and_accepted() {
        let mut v = crate::model::Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.hosts.push(Host { id: "web".into(), label: "web".into(), address: "127.0.0.1".into(), port: 0, ..Default::default() });
        let mut s = crate::ui_tests::Screen::new(crate::ui_tests::SIZES[0], &v, App::new);
        s.app.commands.entries.clear();
        s.app.commands.add("web", "git push origin main");
        let h = s.app.vault.hosts[0].clone();
        s.app.connect(&h);
        let Tab::Term(p) = &s.app.tabs[1] else { panic!() };
        let t = connected(&s.app, p.all[0].sess);
        s.settle();
        s.type_in("git pu");
        t.parser.lock().process(b"git pu");
        *t.last_output.lock() = Instant::now();
        s.settle();
        s.need("sh origin main");
        s.key(egui::Key::ArrowRight);
        assert_eq!(s.app.active_pane().unwrap().view.typed, "git push origin main");
        t.parser.lock().process(b"sh origin main");
        *t.last_output.lock() = Instant::now();
        s.settle();
        assert!(!s.seen.iter().any(|x| x.text == "sh origin main"));
    }

    #[test]
    fn focus_follows_the_pane_that_stays() {
        let mut p = Panes::new(1, TermView::default());
        for id in 2..=4 {
            p.all.push(Pane { sess: id, view: TermView::default(), was_connected: true });
        }
        (p.focus, p.together) = (2, true);
        p.keep(|id| id != 1);
        assert_eq!((p.ids(), p.focus, p.together), (vec![2, 3, 4], 1, true));
        p.keep(|id| id != 3);
        assert_eq!(p.current().map(|x| x.sess), Some(4));
        p.keep(|id| id == 2);
        assert_eq!((p.current().map(|x| x.sess), p.together), (Some(2), false));
    }
}
