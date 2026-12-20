use crate::ui::pal;
use egui::accesskit::{Action, ActionRequest, Live, Node, NodeId, Role, TreeId};
use egui::{Context, Event, FullOutput, Id, Key, RawInput, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo};

pub trait Named: Sized {
    fn button(self, name: &str) -> Self;
    fn choice(self, role: Role, name: &str, selected: bool) -> Self;
}

impl Named for Response {
    fn button(self, name: &str) -> Self {
        self.widget_info(|| WidgetInfo::labeled(Role::Button, self.enabled(), name));
        self
    }

    fn choice(self, role: Role, name: &str, selected: bool) -> Self {
        self.widget_info(|| WidgetInfo::selected(role, self.enabled(), selected, name));
        self.ctx.accesskit_node_builder(self.id, |n| match role {
            Role::Tab | Role::ListBoxOption => {
                n.clear_toggled();
                n.set_selected(selected);
            }
            Role::Button | Role::ListBox | Role::Row if !selected => n.clear_toggled(),
            _ => {}
        });
        self
    }
}

pub fn announce(resp: &Response, text: &str, urgent: bool) {
    resp.ctx.accesskit_node_builder(resp.id, |n| {
        n.set_role(if urgent { Role::Alert } else { Role::Status });
        n.set_label(text);
        n.set_live(if urgent { Live::Assertive } else { Live::Polite });
    });
}

pub fn enter(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Enter)) && ui.memory(|m| m.focused()).is_none()
}

fn quiet_key() -> Id {
    Id::unique("focus-without-ring")
}

pub fn without_ring(ctx: &Context, id: Id) {
    ctx.data_mut(|d| d.insert_temp(quiet_key(), id));
}

fn backdrop_key() -> Id {
    Id::unique("backdrop-shown")
}

pub fn backdrop(ctx: &Context, id: &str, dark: u8) -> bool {
    let screen = ctx.content_rect();
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(backdrop_key(), pass));
    egui::Area::new(Id::unique((id, "backdrop")))
        .order(egui::Order::Middle)
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            ui.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
            ui.painter().rect_filled(screen, 0.0, egui::Color32::from_black_alpha(dark));
            ui.allocate_rect(screen, Sense::CLICK).clicked()
        })
        .inner
}

#[derive(Default)]
pub struct Helper {
    keyboard: bool,
    last: Option<Id>,
    bring: Option<Id>,
    covered: bool,
    before: Option<Id>,
    pub ring: Option<Rect>,
}

fn icon(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}')
}

fn readable(text: &str) -> String {
    text.split_whitespace().map(|w| w.chars().filter(|c| !icon(*c)).collect::<String>()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn says_something(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

fn tidy(node: &mut Node) {
    if node.role() == Role::Label {
        if let Some(v) = node.value().filter(|v| v.chars().any(icon)).map(readable) {
            node.set_value(v);
        }
        return;
    }
    let label = node.label().unwrap_or_default().to_string();
    let clean = readable(&label);
    let hint = node.description().map(readable).filter(|d| says_something(d));
    let name = if says_something(&clean) { clean } else { hint.clone().unwrap_or(clean) };
    if name != label {
        node.set_label(name.clone());
    }
    if hint.as_deref() == Some(name.as_str()) {
        node.clear_description();
    }
}

const FIELDS: [Role; 9] = [Role::ComboBox, Role::Slider, Role::SpinButton, Role::TextInput, Role::MultilineTextInput, Role::PasswordInput, Role::ColorWell, Role::CheckBox, Role::Switch];

fn named(n: &Node) -> bool {
    !n.labelled_by().is_empty() || [n.label(), n.placeholder()].into_iter().flatten().any(says_something)
}

fn name_fields(nodes: &mut [(NodeId, Node)]) {
    let labels: Vec<(NodeId, egui::accesskit::Rect)> = nodes.iter().filter(|(_, n)| n.role() == Role::Label && n.value().is_some_and(says_something)).filter_map(|(id, n)| Some((*id, n.bounds()?))).collect();
    for (_, n) in nodes.iter_mut().filter(|(_, n)| FIELDS.contains(&n.role()) && !named(n)) {
        let Some(at) = n.bounds() else { continue };
        let middle = (at.y0 + at.y1) / 2.0;
        let beside = labels.iter().filter(|(_, l)| l.x1 <= at.x0 + 4.0 && l.y0 <= middle && l.y1 >= middle).max_by(|a, b| a.1.x1.total_cmp(&b.1.x1));
        let right = matches!(n.role(), Role::CheckBox | Role::Switch)
            .then(|| labels.iter().filter(|(_, l)| l.x0 >= at.x1 - 4.0 && l.x0 - at.x1 < 48.0 && l.y0 <= middle && l.y1 >= middle).min_by(|a, b| a.1.x0.total_cmp(&b.1.x0)))
            .flatten();
        let above = labels.iter().filter(|(_, l)| l.y1 <= at.y0 + 4.0 && at.y0 - l.y1 < 40.0 && l.x0 <= at.x0 + 24.0 && l.x1 >= at.x0).max_by(|a, b| a.1.y1.total_cmp(&b.1.y1));
        if let Some((id, _)) = beside.or(right).or(above) {
            n.set_labelled_by(vec![*id]);
        }
    }
}

impl egui::Plugin for Helper {
    fn debug_name(&self) -> &'static str {
        "accessibility"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        for e in &input.events {
            match e {
                Event::Key { key: Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::F6, pressed: true, .. } => self.keyboard = true,
                Event::PointerButton { pressed: true, .. } | Event::Touch { .. } => self.keyboard = false,
                _ => {}
            }
        }
        if let Some(id) = self.bring.take() {
            input.events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::ScrollIntoView, target_tree: TreeId::ROOT, target_node: id.accesskit_id(), data: None }));
        }
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let pass = ctx.cumulative_pass_nr();
        let covered = ctx.data(|d| d.get_temp::<u64>(backdrop_key())) == Some(pass);
        if covered && !self.covered {
            self.before = self.last;
            if ctx.memory(|m| m.focused()) == self.last {
                ctx.memory_mut(|m| m.stop_text_input());
            }
        }
        if !covered && self.covered {
            if let Some(id) = self.before.take().filter(|_| ctx.memory(|m| m.focused()).is_none()) {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        self.covered = covered;
        let focused = ctx.memory(|m| m.focused());
        let moved = focused != self.last;
        self.last = focused;
        self.ring = None;
        let Some(resp) = focused.filter(|_| self.keyboard).and_then(|id| ctx.read_response(id)) else { return };
        if moved && !resp.interact_rect.contains_rect(resp.rect.shrink(1.0)) {
            self.bring = Some(resp.id);
            ctx.request_repaint();
        }
        let quiet = ctx.data(|d| d.get_temp::<Id>(quiet_key())) == Some(resp.id);
        if quiet || ctx.text_edit_focused() || !resp.interact_rect.is_positive() {
            return;
        }
        let around = resp.rect.expand(2.0);
        let p = ctx.layer_painter(resp.layer_id).with_clip_rect(resp.interact_rect.expand(4.0));
        p.rect_stroke(around, 6.0, Stroke::new(4.0_f32, pal::BG()), StrokeKind::Middle);
        p.rect_stroke(around, 6.0, Stroke::new(2.0_f32, pal::TEXT()), StrokeKind::Middle);
        self.ring = Some(around);
    }

    fn output_hook(&mut self, _ctx: &Context, output: &mut FullOutput) {
        if let Some(update) = &mut output.platform_output.accesskit_update {
            update.nodes.iter_mut().for_each(|(_, n)| tidy(n));
            name_fields(&mut update.nodes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_not_read_aloud() {
        let button = |label: &str, hint: &str| {
            let mut n = Node::new(Role::Button);
            n.set_label(label);
            n.set_description(hint);
            tidy(&mut n);
            (n.label().unwrap_or_default().to_string(), n.description().map(str::to_string))
        };
        assert_eq!(button("\u{E30C}  Search", "Find anything"), ("Search".into(), Some("Find anything".into())));
        assert_eq!(button("\u{E4F6}", "Close (Esc)"), ("Close (Esc)".into(), None));
        assert_eq!(button("+", "New connection"), ("New connection".into(), None));
        assert_eq!(button("Zażółć \u{E13C}", "x"), ("Zażółć".into(), Some("x".into())));
    }

    use crate::app::{App, Page};
    use crate::model::{AppDef, HistoryEntry, KnownHost, PortForward, Snippet, SshKey, Vault};
    use crate::ui_tests::{vault, Screen, SIZES};

    fn full() -> Vault {
        let mut v = vault();
        v.snippets = vec![Snippet { name: "Disk".into(), command: "df -h".into(), ..Default::default() }];
        v.keys = vec![SshKey { name: "laptop".into(), ..Default::default() }];
        v.forwards = vec![PortForward { name: "db".into(), host_id: "h1".into(), ..Default::default() }];
        v.known_hosts = vec![KnownHost { host: "10.0.0.1".into(), port: 22, ..Default::default() }];
        v.history = vec![HistoryEntry { host_id: "h1".into(), label: "server-1".into(), ..Default::default() }];
        v.apps = vec![AppDef { name: "shop".into(), host_id: "h1".into(), ..Default::default() }];
        v.hosts.truncate(3);
        v
    }

    fn nameless(s: &Screen<App>) -> Vec<String> {
        let used = [Role::Button, Role::DefaultButton, Role::Link, Role::CheckBox, Role::RadioButton, Role::Switch, Role::Tab, Role::ComboBox, Role::Slider, Role::SpinButton, Role::TextInput, Role::MultilineTextInput, Role::PasswordInput, Role::ListBox, Role::ListBoxOption, Role::ColorWell, Role::Unknown];
        s.nodes.iter().filter(|n| used.contains(&n.role()) && n.supports_action(Action::Focus)).filter(|n| !named(n) && n.label() != Some("/")).map(|n| format!("{:?} {:?} {:?} {:?}", n.role(), n.label(), n.value(), n.bounds())).collect()
    }

    #[test]
    fn every_control_has_a_name_for_screen_readers() {
        let mut s = Screen::new(SIZES[3], &full(), App::new);
        let mut bad = vec![];
        for (_, _, pages) in crate::pages::MENU.iter() {
            for (page, title) in pages.iter() {
                s.app.page = *page;
                s.settle();
                bad.extend(nameless(&s).into_iter().map(|b| format!("{title}: {b}")));
            }
        }
        s.app.page = Page::Settings;
        for name in ["Appearance", "Terminal", "Files and safety", "AI helper", "Sync and export", "Updates and data"] {
            let at = s.need(name);
            s.click(at);
            bad.extend(nameless(&s).into_iter().map(|b| format!("Settings, {name}: {b}")));
        }
        s.app.page = Page::Hosts;
        s.settle();
        let at = s.need("New server");
        s.click(at);
        bad.extend(nameless(&s).into_iter().map(|b| format!("New server: {b}")));
        s.app.open_sftp(None);
        s.settle();
        bad.extend(nameless(&s).into_iter().map(|b| format!("Files: {b}")));
        assert!(bad.is_empty(), "{} without a name:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn the_keyboard_alone_is_enough() {
        for size in SIZES {
            let mut s = Screen::new(size, &full(), App::new);
            assert!(s.ring().is_none());
            let mut names = vec![];
            for _ in 0..40 {
                s.key(Key::Tab);
                names.push(s.focused_name());
                if names.last().is_some_and(|n| n.starts_with("server-2,")) {
                    break;
                }
            }
            assert!(names.last().unwrap().starts_with("server-2,"), "{names:?}");
            let ring = s.ring().expect("the focused card has a ring");
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into()).contains_rect(ring), "{ring:?} at {size:?}");
            let at = s.need("server-0");
            s.pass(vec![Event::PointerMoved(at), Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() }]);
            assert!(s.ring().is_none(), "the ring is for the keyboard only");
        }
    }

    #[test]
    fn tab_stays_inside_an_open_window() {
        let mut s = Screen::new(SIZES[1], &full(), App::new);
        s.keys(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::K);
        assert!(s.app.palette.is_some());
        s.key(Key::Escape);
        assert!(s.app.palette.is_none());
        for _ in 0..3 {
            s.key(Key::Tab);
        }
        let before = s.focused_name();
        assert!(!before.is_empty());
        s.app.confirm = crate::confirm::delete_host(&s.app, "h0");
        s.settle();
        let mut inside = std::collections::BTreeSet::new();
        for _ in 0..6 {
            s.key(Key::Tab);
            inside.insert(s.focused_name());
        }
        assert!(inside.iter().all(|n| ["Delete", "Cancel", ""].contains(&n.as_str())), "{inside:?}");
        s.key(Key::Escape);
        assert_eq!(s.focused_name(), before);
    }

    #[test]
    fn the_keyboard_can_leave_the_terminal_and_come_back() {
        let mut s = Screen::new(SIZES[1], &full(), App::new);
        let custom = if cfg!(windows) { "cmd.exe" } else { "sh" };
        s.app.open_agent(crate::local::LocalSpec { kind: crate::model::AgentKind::Custom, cwd: std::env::temp_dir(), prompt: String::new(), custom: custom.into() });
        for _ in 0..100 {
            s.settle();
            if s.focused_name().starts_with("Terminal,") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(s.focused_name().starts_with("Terminal,"), "{}", s.focused_name());
        s.key(Key::Tab);
        assert!(s.focused_name().starts_with("Terminal,"), "Tab belongs to the shell");
        assert!(s.ring().is_none());
        s.keys(egui::Modifiers::CTRL | egui::Modifiers::COMMAND, Key::F6);
        assert!(!s.focused_name().is_empty() && !s.focused_name().starts_with("Terminal,"), "{}", s.focused_name());
        assert!(s.ring().is_some());
        s.keys(egui::Modifiers::CTRL | egui::Modifiers::COMMAND, Key::F6);
        assert!(s.focused_name().starts_with("Terminal,"));
    }

    #[test]
    fn files_can_be_picked_with_the_keyboard() {
        let dir = crate::model::data_dir().join("keyboard-files");
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let mut s = Screen::new(SIZES[1], &full(), App::new);
        s.app.open_sftp(None);
        s.settle();
        let crate::app::Tab::Files(f) = &mut s.app.tabs[1] else { panic!("no files tab") };
        f.load(0, dir.to_string_lossy().into_owned());
        for _ in 0..100 {
            if s.find("b.txt").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            s.settle();
        }
        for _ in 0..60 {
            s.key(Key::Tab);
            if s.focused_name().starts_with("Files,") {
                break;
            }
        }
        assert!(s.focused_name().starts_with("Files,"));
        s.key(Key::ArrowDown);
        s.key(Key::ArrowDown);
        let chosen: Vec<&str> = s.nodes.iter().filter(|n| n.role() == Role::ListBoxOption && n.is_selected() == Some(true)).filter_map(|n| n.label()).collect();
        assert_eq!(chosen.len(), 1);
        assert!(chosen[0].starts_with("b.txt,"), "{chosen:?}");
        s.key(Key::Tab);
        assert!(!s.focused_name().starts_with("Files, Local"));
    }
}
