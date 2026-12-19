use crate::app::App;
use crate::job::Job;
use crate::ui::{self as kit, pal};
use crate::vault_key::{self, Step, MIN_PASSWORD, STORE_NAME};
use crate::{changes_page, model};
use anyhow::Result;
use egui::{RichText, Vec2};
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
}

fn prepare() -> Result<Step> {
    vault_key::prepare(&model::data_dir(), vault_key::system_store().as_ref())
}

impl Gate {
    pub fn new(ctx: &egui::Context, rt: tokio::runtime::Handle) -> Gate {
        let stage = if cfg!(windows) { Stage::Open(Box::new(App::new(ctx, rt.clone()))) } else { Stage::Waiting };
        let mut gate = Gate { rt, stage, form: Form::default(), job: Job::default(), started: Instant::now() };
        if matches!(gate.stage, Stage::Waiting) {
            kit::apply_style(ctx);
            let st = model::Settings::default();
            kit::apply_theme(ctx, st.app_theme, st.accent, st.ui_scale);
            gate.run(ctx, Box::new(prepare));
        }
        gate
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
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.settle(ctx);
        if let Stage::Open(app) = &mut self.stage {
            return app.update(ctx, frame);
        }
        let busy = self.job.running();
        let mut next = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal::BG())).show(ctx, |_| {});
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

#[derive(Default)]
pub struct Change {
    open: bool,
    form: Form,
    job: Job<()>,
}

impl Change {
    pub fn start(&mut self) {
        *self = Change { open: true, ..Default::default() };
    }
}

pub fn change_window(app: &mut App, ctx: &egui::Context) {
    let rt = app.shared.rt.clone();
    let st = &mut app.pages.master;
    if !st.open {
        return;
    }
    match st.job.take() {
        Some(Ok(())) => {
            *st = Change::default();
            return app.toast("Master password changed", true);
        }
        Some(Err(e)) => st.form.error = e,
        None => {}
    }
    let busy = st.job.running();
    let (mut go, mut cancel) = (false, false);
    changes_page::modal(ctx, "master-password", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        title(ui, "Change the master password");
        let focus = !std::mem::replace(&mut st.form.asked_focus, true);
        secret(ui, &mut st.form.old, "Current password", focus);
        secret(ui, &mut st.form.password, "New password", false);
        secret(ui, &mut st.form.again, "Type the new one again", false);
        let ready = new_password_hint(ui, &st.form.password, &st.form.again) && !st.form.old.is_empty() && !busy;
        problem(ui, &st.form.error);
        ui.horizontal(|ui| {
            go = button(ui, "Change", busy, ready);
            cancel = ui.add_enabled(!busy, egui::Button::new("Cancel").min_size(Vec2::new(90.0, 32.0))).clicked() || (!busy && ui.input(|i| i.key_pressed(egui::Key::Escape)));
        });
    });
    if go {
        st.form.error.clear();
        let (old, new) = (st.form.old.clone(), st.form.password.clone());
        st.job.start(&rt, ctx, async move { tokio::task::spawn_blocking(move || vault_key::change_password(&model::data_dir(), &old, &new)).await? });
    } else if cancel {
        *st = Change::default();
    }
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
            Gate { rt, stage, form: Form::default(), job: Job::default(), started: Instant::now() }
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
