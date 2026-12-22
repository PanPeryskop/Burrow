use crate::app::App;
use crate::job::Job;
use crate::shared::{LOCKED, LOCKED_WITHOUT_AGENTS, UNLOCKED};
use crate::ui::{self as kit, pal};
use crate::vault_key::{self, Step, MIN_PASSWORD, STORE_NAME};
use crate::{changes_page, model};
use anyhow::Result;
use egui::{RichText, Vec2};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

type Work = Box<dyn FnOnce() -> Result<Step> + Send>;

#[derive(Default)]
struct Form {
    old: String,
    password: String,
    again: String,
    error: String,
    asked_focus: bool,
    forgot: bool,
}

enum Stage {
    Waiting,
    AskPassword,
    ChoosePassword(String),
    Lost(String),
    Open(Box<App>),
}

pub struct Gate {
    rt: tokio::runtime::Handle,
    stage: Stage,
    form: Form,
    job: Job<Step>,
    started: Instant,
    locked: bool,
    last_used: Instant,
    unlock: Job<()>,
    hello: Job<bool>,
}

fn prepare() -> Result<Step> {
    if cfg!(windows) {
        return vault_key::needs_password(&model::data_dir());
    }
    vault_key::prepare(&model::data_dir(), vault_key::system_store().as_ref())
}

impl Gate {
    pub fn new(ctx: &egui::Context, rt: tokio::runtime::Handle) -> Gate {
        let mut gate = Gate::at(rt, Stage::Waiting);
        if cfg!(windows) {
            gate.stage = match prepare() {
                Ok(Step::AskPassword) => Stage::AskPassword,
                Ok(Step::Lost(why)) => Stage::Lost(why),
                Ok(_) => Stage::Open(Box::new(App::new(ctx, gate.rt.clone()))),
                Err(e) => Stage::Lost(format!("{e:#}")),
            };
        }
        if !matches!(gate.stage, Stage::Open(_)) {
            kit::apply_style(ctx);
            let st = model::Settings::default();
            kit::apply_theme(ctx, st.app_theme, st.accent, st.ui_scale);
        }
        if matches!(gate.stage, Stage::Waiting) {
            gate.run(ctx, Box::new(prepare));
        }
        gate
    }

    fn at(rt: tokio::runtime::Handle, stage: Stage) -> Gate {
        Gate { rt, stage, form: Form::default(), job: Job::default(), started: Instant::now(), locked: false, last_used: Instant::now(), unlock: Job::default(), hello: Job::default() }
    }

    fn mark_used(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.events.iter().any(|e| !matches!(e, egui::Event::WindowFocused(_) | egui::Event::PointerGone))) {
            self.last_used = Instant::now();
        }
    }

    fn lock_if_due(&mut self, ctx: &egui::Context) {
        let Stage::Open(app) = &mut self.stage else { return };
        let mins = app.vault.settings.lock.after_mins;
        let idle = mins > 0 && self.last_used.elapsed() >= Duration::from_secs(mins as u64 * 60);
        if !(std::mem::take(&mut app.lock_now) || idle) {
            return;
        }
        self.last_used = Instant::now();
        if !vault_key::has_master_password() {
            return;
        }
        let state = if app.vault.settings.lock.agents_continue { LOCKED } else { LOCKED_WITHOUT_AGENTS };
        app.shared.locked.store(state, Ordering::Relaxed);
        app.close_warned = false;
        crate::sudo::forget();
        self.locked = true;
        self.form = Form::default();
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }

    fn open_again(&mut self) {
        if let Stage::Open(app) = &mut self.stage {
            app.shared.locked.store(UNLOCKED, Ordering::Relaxed);
        }
        self.locked = false;
        self.form = Form::default();
        self.last_used = Instant::now();
    }

    fn locked_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame: &eframe::Frame) {
        match self.unlock.take() {
            Some(Ok(())) => return self.open_again(),
            Some(Err(e)) => {
                self.form.error = e;
                self.form.asked_focus = false;
            }
            None => {}
        }
        match self.hello.take() {
            Some(Ok(true)) => return self.open_again(),
            Some(Err(e)) => self.form.error = format!("Windows Hello did not work: {e}"),
            _ => {}
        }
        let Stage::Open(app) = &mut self.stage else { return };
        let (with_hello, warned) = (app.vault.settings.lock.hello && crate::hello::available_for(ctx), app.close_warned);
        let (checking, asking) = (self.unlock.running(), self.hello.running());
        let form = &mut self.form;
        let (mut go, mut hello) = (false, false);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG())).show(ui, |_| {});
        changes_page::modal(ctx, "locked", |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let focus = !std::mem::replace(&mut form.asked_focus, true);
            title(ui, "Burrow is locked");
            muted(ui, "Terminals, transfers and tunnels keep running.");
            let enter = secret(ui, &mut form.password, "Master password", focus);
            problem(ui, &form.error);
            if warned {
                ui.label(RichText::new("Something is still open or running. Close the window again to quit anyway.").size(12.5).color(pal::WARN()));
            }
            let ready = !checking && !form.password.is_empty();
            go = button(ui, "Unlock", checking, ready) || (enter && ready);
            if with_hello {
                hello = ui.add_enabled(!asking, egui::Button::new("Use Windows Hello").min_size(Vec2::new(150.0, 30.0))).clicked();
            }
        });
        if go {
            self.form.error.clear();
            let password = std::mem::take(&mut self.form.password);
            self.unlock.start(&self.rt, ctx, async move { tokio::task::spawn_blocking(move || vault_key::check_password(&model::data_dir(), &password)).await? });
        }
        if let Some(window) = crate::hello::window_of(frame).filter(|_| hello) {
            self.form.error.clear();
            self.hello.start(&self.rt, ctx, async move { tokio::task::spawn_blocking(move || crate::hello::ask(window)).await? });
        }
        if checking || asking {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn run(&mut self, ctx: &egui::Context, work: Work) {
        self.started = Instant::now();
        self.job.start(&self.rt, ctx, async move { tokio::task::spawn_blocking(work).await? });
    }

    fn settle(&mut self, ctx: &egui::Context) {
        let Some(done) = self.job.take() else { return };
        self.form.asked_focus = false;
        match done {
            Ok(Step::Open(notes)) => {
                self.form = Form::default();
                let mut app = App::new(ctx, self.rt.clone());
                for (text, ok) in notes {
                    app.toast(text, ok);
                }
                self.stage = Stage::Open(Box::new(app));
            }
            Ok(Step::AskPassword) => self.stage = Stage::AskPassword,
            Ok(Step::ChoosePassword(why)) => self.stage = Stage::ChoosePassword(why),
            Ok(Step::Lost(why)) => self.stage = Stage::Lost(why),
            Err(e) if matches!(self.stage, Stage::Waiting | Stage::Lost(_)) => self.stage = Stage::Lost(e),
            Err(e) => self.form.error = e,
        }
    }

    fn screen(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<Work> {
        ui.spacing_mut().item_spacing.y = 8.0;
        let mut next: Option<Work> = None;
        let form = &mut self.form;
        let focus = !std::mem::replace(&mut form.asked_focus, true);
        match &self.stage {
            Stage::Open(_) => {}
            Stage::Waiting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Opening your saved data").size(15.0).color(pal::TEXT()));
                });
                if self.started.elapsed() > Duration::from_secs(2) {
                    muted(ui, &format!("Your system may be asking whether Burrow can use {STORE_NAME}. Look for its window and allow it."));
                }
            }
            Stage::AskPassword => {
                title(ui, "Burrow is locked");
                muted(ui, "Type your master password to open your servers, passwords and keys.");
                let enter = secret(ui, &mut form.password, "Master password", focus);
                problem(ui, &form.error);
                let ready = !busy && !form.password.is_empty();
                if button(ui, "Unlock", busy, ready) || (enter && ready) {
                    form.error.clear();
                    let password = std::mem::take(&mut form.password);
                    next = Some(Box::new(move || vault_key::unlock(&model::data_dir(), &password)));
                }
                if ui.link(RichText::new("I forgot the password").size(12.0)).clicked() {
                    form.forgot = !form.forgot;
                }
                if form.forgot {
                    muted(ui, "Nobody can recover it. If you have a .burrow export, start with empty data and import it.");
                    fresh_start(ui, busy, &mut next);
                }
            }
            Stage::ChoosePassword(why) => {
                title(ui, "Choose a master password");
                muted(ui, "Burrow now encrypts your servers, passwords and keys. It found no password store on this computer to keep the key in, so a password protects them instead. Burrow asks for it each time it starts.");
                secret(ui, &mut form.password, "Master password", focus);
                let enter = secret(ui, &mut form.again, "Type it again", false);
                let ready = !busy && new_password_hint(ui, &form.password, &form.again);
                ui.label(RichText::new(format!("{}  Write it down somewhere safe. Without it nobody can open your saved data.", egui_phosphor::regular::WARNING)).size(12.0).color(pal::WARN()));
                problem(ui, &form.error);
                if button(ui, "Encrypt and continue", busy, ready) || (enter && ready) {
                    form.error.clear();
                    let password = form.password.clone();
                    next = Some(Box::new(move || vault_key::choose_password(&model::data_dir(), &password)));
                }
                if ui.add_enabled(!busy, egui::Link::new(RichText::new("Look for a password store again").size(12.0))).on_hover_text(why).clicked() {
                    next = Some(Box::new(prepare));
                }
            }
            Stage::Lost(why) => {
                title(ui, "Burrow can't open your saved data");
                ui.label(RichText::new(why).color(pal::TEXT()));
                muted(ui, &format!("Nothing was changed or deleted. Your data is in {}", model::data_dir().display()));
                if button(ui, "Try again", busy, !busy) {
                    next = Some(Box::new(prepare));
                }
                ui.separator();
                muted(ui, "If you have a .burrow export, you can also start with empty data and import it.");
                fresh_start(ui, busy, &mut next);
            }
        }
        next
    }
}

impl eframe::App for Gate {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.settle(ctx);
        let locked = self.locked;
        if let Stage::Open(app) = &mut self.stage {
            if locked {
                app.while_locked(ctx);
            } else {
                app.logic(ctx, frame);
            }
        } else if crate::tray::attend(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.mark_used(ctx);
        if self.locked {
            return self.locked_screen(ui, ctx, frame);
        }
        if let Stage::Open(app) = &mut self.stage {
            app.ui(ui, frame);
            return self.lock_if_due(ctx);
        }
        let busy = self.job.running();
        let mut next = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG())).show(ui, |_| {});
        changes_page::modal(ctx, "lock", |ui| next = self.screen(ui, busy));
        if let Some(work) = next {
            self.run(ctx, work);
        }
        if busy {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Stage::Open(app) = &mut self.stage {
            app.on_exit(gl);
        }
        crate::tray::remove();
    }
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(17.0).color(pal::TEXT()));
}

fn muted(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(pal::MUTED()));
}

fn problem(ui: &mut egui::Ui, text: &str) {
    if !text.is_empty() {
        ui.label(RichText::new(text).color(pal::DANGER()));
    }
}

fn button(ui: &mut egui::Ui, text: &str, busy: bool, ready: bool) -> bool {
    ui.horizontal(|ui| {
        let clicked = ui.add_enabled(ready, kit::primary_button(text).min_size(Vec2::new(120.0, 32.0))).clicked();
        if busy {
            ui.spinner();
        }
        clicked
    })
    .inner
}

fn secret(ui: &mut egui::Ui, text: &mut String, hint: &str, focus: bool) -> bool {
    let r = ui.add(egui::TextEdit::singleline(text).password(true).hint_text(hint).desired_width(f32::INFINITY).margin(Vec2::new(8.0, 7.0)));
    if focus {
        r.request_focus();
    }
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn new_password_hint(ui: &mut egui::Ui, password: &str, again: &str) -> bool {
    let long = password.chars().count() >= MIN_PASSWORD;
    if !long {
        muted(ui, &format!("At least {MIN_PASSWORD} characters. A few random words are easy to remember and hard to guess."));
    } else if !again.is_empty() && again != password {
        problem(ui, "The passwords are different");
    }
    long && password == again
}

fn fresh_start(ui: &mut egui::Ui, busy: bool, next: &mut Option<Work>) {
    if ui.add_enabled(!busy, egui::Button::new("Start with empty data")).on_hover_text("Your current data file stays in the data folder under a new name").clicked() {
        *next = Some(Box::new(|| {
            vault_key::set_aside(&model::data_dir())?;
            prepare()
        }));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Task {
    Set,
    Change,
    Remove,
}

#[derive(Default)]
pub struct Change {
    task: Option<Task>,
    form: Form,
    job: Job<()>,
}

impl Change {
    pub fn start(&mut self, task: Task) {
        *self = Change { task: Some(task), ..Default::default() };
    }
}

fn run_task(task: Task, old: &str, new: &str) -> Result<()> {
    let (dir, store) = (model::data_dir(), vault_key::system_store());
    match task {
        Task::Set => vault_key::add_password(&dir, store.as_ref(), new),
        Task::Change => vault_key::change_password(&dir, old, new),
        Task::Remove => vault_key::remove_password(&dir, (!cfg!(windows)).then_some(store.as_ref()), old),
    }
}

pub fn change_window(app: &mut App, ctx: &egui::Context) {
    let rt = app.shared.rt.clone();
    let st = &mut app.pages.master;
    let Some(task) = st.task else { return };
    let (heading, yes, done) = match task {
        Task::Set => ("Set a master password", "Set password", "Master password set. Burrow asks for it at every start."),
        Task::Change => ("Change the master password", "Change", "Master password changed"),
        Task::Remove => ("Turn the master password off", "Turn off", "Master password turned off"),
    };
    match st.job.take() {
        Some(Ok(())) => {
            *st = Change::default();
            return app.toast(done, true);
        }
        Some(Err(e)) => st.form.error = e,
        None => {}
    }
    let busy = st.job.running();
    let (mut go, mut cancel) = (false, false);
    changes_page::modal(ctx, "master-password", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        title(ui, heading);
        let mut focus = !std::mem::replace(&mut st.form.asked_focus, true);
        if task == Task::Set {
            muted(ui, "Burrow will ask for it at every start, and when it is locked. It encrypts your servers, passwords and keys, so even another program running as you can't read the file while Burrow is closed. A locked Burrow still keeps them in memory, because backups and tunnels keep running. Quit Burrow to clear them.");
        }
        if task == Task::Remove {
            muted(ui, &format!("{} will protect your data again, and Burrow will open without asking.", if cfg!(windows) { "Your Windows account" } else { vault_key::STORE_NAME }));
        }
        let mut enter = false;
        if task != Task::Set {
            enter = secret(ui, &mut st.form.old, "Current password", std::mem::take(&mut focus));
        }
        let mut ready = !busy && (task == Task::Set || !st.form.old.is_empty());
        if task != Task::Remove {
            secret(ui, &mut st.form.password, "New password", focus);
            enter = secret(ui, &mut st.form.again, "Type the new one again", false);
            ready &= new_password_hint(ui, &st.form.password, &st.form.again);
            ui.label(RichText::new(format!("{}  Write it down somewhere safe. Without it nobody can open your saved data.", egui_phosphor::regular::WARNING)).size(12.0).color(pal::WARN()));
        }
        problem(ui, &st.form.error);
        ui.horizontal(|ui| {
            go = button(ui, yes, busy, ready) || (enter && ready);
            cancel = ui.add_enabled(!busy, egui::Button::new("Cancel").min_size(Vec2::new(90.0, 32.0))).clicked() || (!busy && ui.input(|i| i.key_pressed(egui::Key::Escape)));
        });
    });
    if go {
        st.form.error.clear();
        let (old, new) = (st.form.old.clone(), st.form.password.clone());
        st.job.start(&rt, ctx, async move { tokio::task::spawn_blocking(move || run_task(task, &old, &new)).await? });
    } else if cancel {
        *st = Change::default();
    }
}

pub fn card(app: &mut App, ui: &mut egui::Ui) -> bool {
    let mut changed = false;
    kit::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        kit::heading(ui, "Master password and lock");
        ui.add_space(4.0);
        if !vault_key::has_master_password() {
            muted(ui, "Optional. Burrow asks for the password when it starts, and can lock itself when you step away.");
            if ui.button("Set a master password").clicked() {
                app.pages.master.start(Task::Set);
            }
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("Lock now").on_hover_text(crate::keys::shown(&app.vault.settings, crate::keys::Action::Lock)).clicked() {
                app.lock();
            }
            if ui.button("Change password").clicked() {
                app.pages.master.start(Task::Change);
            }
            if ui.button("Turn off").clicked() {
                app.pages.master.start(Task::Remove);
            }
        });
        ui.add_space(4.0);
        let s = &mut app.vault.settings.lock;
        let name = |m: u32| if m == 0 { "Never".to_string() } else { format!("After {m} minutes") };
        ui.horizontal(|ui| {
            ui.label("Lock when Burrow is not used");
            egui::ComboBox::from_id_salt("lock-after").width(150.0).selected_text(name(s.after_mins)).show_ui(ui, |ui| {
                for m in [0, 5, 15, 30, 60] {
                    changed |= ui.selectable_value(&mut s.after_mins, m, name(m)).changed();
                }
            });
        });
        if cfg!(windows) && crate::hello::available_for(ui.ctx()) {
            changed |= ui.checkbox(&mut s.hello, "Unlock with Windows Hello too (the start always needs the password)").changed();
        }
        changed |= ui.checkbox(&mut s.agents_continue, "Let AI agents keep working while Burrow is locked").changed();
        muted(ui, "Terminals, transfers, tunnels, backups and alerts always keep running behind the lock.");
    });
    changed
}

pub fn agent_question(app: &mut App, ctx: &egui::Context) {
    let a = &app.vault.settings.agent;
    if !a.enabled || a.confirm_chosen || a.confirm != model::ConfirmLevel::Off || app.vault.broken || app.notes.state.lock().open {
        return;
    }
    let mut pick = None;
    changes_page::modal(ctx, "agent-question", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        title(ui, "Should AI agents ask you first?");
        ui.label(RichText::new("Agents that use Burrow can now delete files, stop services and change your servers without asking you. That was the default in older versions. Choose how it should work from now on.").color(pal::TEXT()));
        ui.add_space(4.0);
        for (level, text) in [
            (model::ConfirmLevel::Risky, "Recommended. Reading and ordinary commands just work. Risky actions wait for your click."),
            (model::ConfirmLevel::Changes, "The most careful choice. Only reading works without asking."),
            (model::ConfirmLevel::Off, "As before. One misread instruction, or a trap hidden in a file an agent reads, is enough to break a server."),
        ] {
            let b = if level == model::ConfirmLevel::Risky { kit::primary_button(level.label()) } else { egui::Button::new(level.label()) };
            if ui.add(b.min_size(Vec2::new(ui.available_width(), 34.0))).clicked() {
                pick = Some(level);
            }
            muted(ui, text);
        }
        muted(ui, "You can change this later in Agents > Access.");
    });
    if let Some(level) = pick {
        let a = &mut app.vault.settings.agent;
        a.confirm = level;
        a.confirm_chosen = true;
        app.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_tests::{Screen, SIZES};

    fn gate(stage: Stage) -> impl FnOnce(&egui::Context, tokio::runtime::Handle) -> Gate {
        move |ctx, rt| {
            kit::apply_style(ctx);
            Gate::at(rt, stage)
        }
    }

    #[test]
    fn a_locked_window_shows_nothing_and_stops_agents() {
        let mut v = model::Vault::default();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        v.hosts.push(model::Host { id: "h".into(), label: "secret-server".into(), address: "10.0.0.1".into(), ..Default::default() });
        for size in SIZES {
            let mut s = Screen::new(size, &v, |ctx, rt| {
                let app = App::new(ctx, rt.clone());
                Gate::at(rt, Stage::Open(Box::new(app)))
            });
            s.need("secret-server");
            let state = |s: &Screen<Gate>| match &s.app.stage {
                Stage::Open(app) => app.shared.locked.load(Ordering::Relaxed),
                _ => panic!(),
            };
            if let Stage::Open(app) = &mut s.app.stage {
                app.shared.locked.store(LOCKED_WITHOUT_AGENTS, Ordering::Relaxed);
            }
            s.app.locked = true;
            s.settle();
            s.need("Burrow is locked");
            assert!(s.seen.iter().all(|x| !x.text.contains("secret-server")));
            s.app.form.error = "Wrong password".into();
            s.settle();
            s.need("Wrong password");
            s.app.open_again();
            s.settle();
            s.need("secret-server");
            assert_eq!(state(&s), UNLOCKED);
        }
    }

    #[test]
    fn the_lock_screens_fit_and_take_a_password() {
        for size in SIZES {
            let mut s = Screen::new(size, &Default::default(), gate(Stage::ChoosePassword("no store".into())));
            s.need("Choose a master password");
            s.need("Look for a password store again");
            s.type_in("correct horse");
            let again = s.need("Type it again");
            s.click(again);
            s.type_in("correct hors");
            s.need("The passwords are different");
            s.type_in("e");
            assert!(s.find("The passwords are different").is_none());
            assert_eq!(s.app.form.password, s.app.form.again);
            assert!(s.seen.iter().all(|x| !x.text.contains("horse")));
            drop(s);

            let mut s = Screen::new(size, &Default::default(), gate(Stage::AskPassword));
            s.need("Unlock");
            s.type_in("secret words");
            assert_eq!(s.app.form.password, "secret words");
            let forgot = s.need("I forgot the password");
            s.click(forgot);
            s.need("Start with empty data");
            drop(s);

            let s = Screen::new(size, &Default::default(), gate(Stage::Lost("The key is missing.".into())));
            s.need("The key is missing.");
            s.need("Nothing was changed or deleted");
            s.need("Try again");
        }
    }
}
