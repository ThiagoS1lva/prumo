//! Uma operação por janela. A sessão só nasce depois do aviso de revogação.
use crate::{
    i18n::{Language, login as tr},
    sources::SourceError,
    terminal::embedded::{Session, Status},
    ui::login_modal,
};
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded, unbounded};
use eframe::egui;
use portable_pty::PtySize;
use std::{
    process::Command,
    time::{Duration, Instant},
};

type Outcome = Result<(), SourceError>;
pub type Check = Box<dyn FnOnce() -> Outcome + Send>;
type Prepare = Box<dyn FnOnce() -> Result<(Command, Check), SourceError> + Send>;
type Finish = Box<dyn FnOnce(Outcome) + Send>;

struct Request {
    name: String,
    logout: bool,
    warn: bool,
    lang: Language,
    prepare: Option<Prepare>,
    finish: Finish,
}
fn id() -> egui::Id {
    egui::Id::unique("cli-login-requests")
}

pub fn request(
    ctx: &egui::Context,
    name: String,
    logout: bool,
    warn: bool,
    lang: Language,
    prepare: impl FnOnce() -> Result<(Command, Check), SourceError> + Send + 'static,
    finish: impl FnOnce(Outcome) + Send + 'static,
) {
    let Some(tx) = ctx.data(|d| d.get_temp::<Sender<Request>>(id())) else {
        finish(Err(SourceError::new(tr::unavailable(lang))));
        return;
    };
    let _ = tx.send(Request {
        name,
        logout,
        warn,
        lang,
        prepare: Some(Box::new(prepare)),
        finish: Box::new(finish),
    });
    ctx.request_repaint();
}

pub struct Logins {
    tx: Sender<Request>,
    rx: Receiver<Request>,
    active: Option<Login>,
}
impl Default for Logins {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            active: None,
        }
    }
}
impl Logins {
    pub fn capture(&self, ui: &egui::Ui) -> bool {
        ui.data_mut(|d| d.insert_temp(id(), self.tx.clone()));
        let Some(login) = &self.active else {
            return false;
        };
        login_modal::capture(ui, login.session());
        true
    }
    fn receive(&mut self) {
        for request in self.rx.try_iter() {
            if self.active.is_some() {
                (request.finish)(Err(SourceError::new(tr::busy(request.lang))));
                continue;
            }
            self.active = Some(Login {
                deadline: Instant::now() + Duration::from_secs(300),
                phase: Phase::Ready,
                request,
            });
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        self.receive();
        let Some(login) = &mut self.active else {
            return;
        };
        let result = login.poll(ctx).or_else(|| {
            let action = login_modal::show(ctx, login);
            match action {
                login_modal::Action::Cancel => {
                    Some(Err(SourceError::new(tr::cancelled(login.request.lang))))
                }
                login_modal::Action::Continue => {
                    login.request.warn = false;
                    ctx.request_repaint();
                    None
                }
                login_modal::Action::Wait => None,
            }
        });
        if let Some(result) = result {
            let mut login = self.active.take().unwrap();
            if let Phase::Running(ref mut session, _) = login.phase {
                session.stop();
            }
            (login.request.finish)(result);
            ctx.request_repaint();
        }
    }
}

enum Phase {
    Ready,
    Preparing(Receiver<Result<(Command, Check), SourceError>>),
    Running(Session, Check),
    Checking(Receiver<Outcome>),
}

pub struct Login {
    request: Request,
    phase: Phase,
    deadline: Instant,
}
impl Login {
    pub fn session(&self) -> Option<&Session> {
        if let Phase::Running(session, _) = &self.phase {
            Some(session)
        } else {
            None
        }
    }
    pub fn lang(&self) -> Language {
        self.request.lang
    }
    pub fn title(&self) -> String {
        tr::title(self.lang(), &self.request.name, self.request.logout)
    }
    pub fn warning(&self) -> bool {
        self.request.warn
    }
    pub fn checking(&self) -> bool {
        matches!(self.phase, Phase::Checking(_))
    }
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        let lang = self.lang();
        if self.remaining().is_zero() {
            return Some(Err(SourceError::new(tr::timeout(lang))));
        }
        let failed = || Some(Err(SourceError::new(tr::unavailable(lang))));
        match &self.phase {
            Phase::Ready if self.warning() => {}
            Phase::Ready => {
                let prepare = self.request.prepare.take().unwrap();
                self.phase = Phase::Preparing(background(ctx, prepare));
            }
            Phase::Preparing(rx) => match rx.try_recv() {
                Ok(Ok((cmd, check))) => {
                    #[cfg(test)]
                    assert_eq!(cmd.get_program(), std::ffi::OsStr::new("powershell.exe"));
                    let args = cmd
                        .get_args()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect::<Vec<_>>();
                    let envs = cmd
                        .get_envs()
                        .map(|(k, v)| (k.to_owned(), v.map(ToOwned::to_owned)))
                        .collect::<Vec<_>>();
                    let Some(cwd) = cmd.get_current_dir() else {
                        return failed();
                    };
                    let session = Session::start_command(
                        cwd,
                        cmd.get_program().as_ref(),
                        &args,
                        &envs,
                        PtySize {
                            cols: 200,
                            rows: 18,
                            ..Default::default()
                        },
                        ctx.clone(),
                        lang,
                    );
                    self.phase = Phase::Running(session, check);
                }
                Ok(Err(e)) => return Some(Err(e)),
                Err(TryRecvError::Disconnected) => return failed(),
                Err(TryRecvError::Empty) => {}
            },
            Phase::Running(session, _) => match session.status() {
                Status::Exited(0) => {
                    let Phase::Running(_, check) = std::mem::replace(&mut self.phase, Phase::Ready)
                    else {
                        unreachable!()
                    };
                    self.phase = Phase::Checking(background(ctx, check));
                }
                Status::Exited(code) => return Some(Err(SourceError::new(tr::failed(lang, code)))),
                Status::Failed(_) => return failed(),
                _ => {}
            },
            Phase::Checking(rx) => match rx.try_recv() {
                Ok(result) => return Some(result),
                Err(TryRecvError::Disconnected) => return failed(),
                Err(TryRecvError::Empty) => {}
            },
        }
        None
    }
}

fn background<T: Send + 'static>(
    ctx: &egui::Context,
    job: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (tx, rx) = bounded(1);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(job());
        ctx.request_repaint();
    });
    rx
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn fake(ctx: &egui::Context, script: &'static str) -> Receiver<Outcome> {
        let (tx, rx) = bounded(1);
        request(
            ctx,
            "supabase-app".into(),
            false,
            false,
            Language::PtBr,
            move || {
                let mut command = Command::new("powershell.exe");
                command
                    .current_dir(std::env::temp_dir())
                    .args(["-NoProfile", "-Command", script]);
                Ok((command, Box::new(|| Ok(()))))
            },
            move |result| {
                tx.send(result).unwrap();
            },
        );
        rx
    }
    fn frame(ctx: &egui::Context, state: &mut Logins, events: Vec<egui::Event>) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                state.capture(ui);
                state.show(ctx);
            },
        );
        output.textures_delta.clear();
    }
    fn until(ctx: &egui::Context, state: &mut Logins, done: impl Fn(&Logins) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(state) {
            assert!(Instant::now() < deadline);
            frame(ctx, state, vec![]);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn menu_recebe_setas_enter_e_escape() {
        let ctx = egui::Context::default();
        let mut state = Logins::default();
        frame(&ctx, &mut state, vec![]);
        let result = fake(
            &ctx,
            "Write-Host 'MENU'; foreach($key in @('DownArrow','UpArrow','Escape','Enter')) { if ([Console]::ReadKey($true).Key.ToString() -ne $key) {exit 1} };exit 0",
        );
        until(&ctx, &mut state, |s| {
            s.active
                .as_ref()
                .and_then(Login::session)
                .is_some_and(|s| s.test_contains("MENU"))
        });
        for key in [
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
            egui::Key::Escape,
            egui::Key::Enter,
        ] {
            frame(
                &ctx,
                &mut state,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        until(&ctx, &mut state, |s| s.active.is_none());
        result.try_recv().unwrap().unwrap();
    }

    #[test]
    fn cli_interativo() {
        let ctx = egui::Context::default();
        let mut state = Logins::default();
        frame(&ctx, &mut state, vec![]);
        for answer in ["ok", "erro", "prazo", "cancelar"] {
            let result = fake(
                &ctx,
                "Write-Host https://example.com; $a=Read-Host; if ($a -eq 'ok'){exit 0}; Write-Host 'erro'; exit 1",
            );
            let second = fake(&ctx, "exit 3");
            until(&ctx, &mut state, |s| {
                s.active
                    .as_ref()
                    .and_then(Login::session)
                    .is_some_and(|s| s.test_contains("https://example.com"))
            });
            assert_eq!(
                second.try_recv().unwrap().unwrap_err().message,
                tr::busy(Language::PtBr)
            );
            match answer {
                "prazo" => state.active.as_mut().unwrap().deadline = Instant::now(),
                "cancelar" => {
                    let mut output = ctx.run_ui(Default::default(), |ui| {
                        state.capture(ui);
                        state.show(&ctx);
                    });
                    output.textures_delta.clear();
                    let pos = output
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Text(t) if t.galley.text() == "Cancelar" => {
                                Some(t.visual_bounding_rect().center())
                            }
                            _ => None,
                        })
                        .unwrap();
                    frame(&ctx, &mut state, vec![egui::Event::PointerMoved(pos)]);
                    for pressed in [true, false] {
                        frame(
                            &ctx,
                            &mut state,
                            vec![egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            }],
                        );
                    }
                }
                _ => frame(
                    &ctx,
                    &mut state,
                    vec![egui::Event::Paste(format!("{answer}\r"))],
                ),
            }
            until(&ctx, &mut state, |s| s.active.is_none());
            let outcome = result.try_recv().unwrap();
            match answer {
                "ok" => outcome.unwrap(),
                "prazo" => assert_eq!(outcome.unwrap_err().message, tr::timeout(Language::PtBr)),
                "cancelar" => {
                    assert_eq!(outcome.unwrap_err().message, tr::cancelled(Language::PtBr))
                }
                _ => assert_eq!(outcome.unwrap_err().message, tr::failed(Language::PtBr, 1)),
            }
        }
    }
}
