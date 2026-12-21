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
    title: String,
    /// Texto da conferência final ("Conferindo a conta..." nos logins).
    checking: &'static str,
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
    let request = Request {
        title: tr::title(lang, &name, logout),
        checking: tr::checking(lang),
        warn,
        lang,
        prepare: Some(Box::new(prepare)),
        finish: Box::new(finish),
    };
    send(ctx, request);
}

/// Como `request`, para atualizar o CLI (`claude update`, `agy update`...): mesmo modal, com
/// título e conferência próprios.
pub fn request_update(
    ctx: &egui::Context,
    name: &str,
    lang: Language,
    prepare: impl FnOnce() -> Result<(Command, Check), SourceError> + Send + 'static,
    finish: impl FnOnce(Outcome) + Send + 'static,
) {
    let request = Request {
        title: tr::update_title(lang, name),
        checking: tr::checking_version(lang),
        warn: false,
        lang,
        prepare: Some(Box::new(prepare)),
        finish: Box::new(finish),
    };
    send(ctx, request);
}

fn send(ctx: &egui::Context, request: Request) {
    let Some(tx) = ctx.data(|d| d.get_temp::<Sender<Request>>(id())) else {
        (request.finish)(Err(SourceError::new(tr::unavailable(request.lang))));
        return;
    };
    let _ = tx.send(request);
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
                deadline: None,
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
                // Depois de uma falha, o botão fecha o modal e entrega o motivo guardado.
                login_modal::Action::Cancel => Some(Err(login.take_failure())),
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

/// Prazo para o usuário concluir o login, contado só enquanto o CLI roda.
const LIMIT: Duration = Duration::from_secs(300);

enum Phase {
    Ready,
    Preparing(Receiver<Result<(Command, Check), SourceError>>),
    Running(Session, Check),
    Checking(Session, Receiver<Outcome>),
    /// O modal continua aberto com a saída do CLI até o usuário fechar.
    Failed(Option<Session>, SourceError),
}

pub struct Login {
    request: Request,
    phase: Phase,
    deadline: Option<Instant>,
}
impl Login {
    pub fn session(&self) -> Option<&Session> {
        match &self.phase {
            Phase::Running(session, _) | Phase::Checking(session, _) => Some(session),
            Phase::Failed(session, _) => session.as_ref(),
            Phase::Ready | Phase::Preparing(_) => None,
        }
    }
    pub fn lang(&self) -> Language {
        self.request.lang
    }
    pub fn title(&self) -> String {
        self.request.title.clone()
    }
    pub fn checking_text(&self) -> &'static str {
        self.request.checking
    }
    pub fn warning(&self) -> bool {
        self.request.warn
    }
    pub fn checking(&self) -> bool {
        matches!(self.phase, Phase::Checking(..))
    }
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running(..))
    }
    pub fn failure(&self) -> Option<&SourceError> {
        match &self.phase {
            Phase::Failed(_, error) => Some(error),
            _ => None,
        }
    }
    pub fn remaining(&self) -> Duration {
        self.deadline
            .map_or(LIMIT, |d| d.saturating_duration_since(Instant::now()))
    }

    /// O motivo da falha mostrada, ou "cancelado" se o usuário desistiu antes do fim.
    fn take_failure(&mut self) -> SourceError {
        match std::mem::replace(&mut self.phase, Phase::Ready) {
            Phase::Failed(_, error) => error,
            other => {
                self.phase = other;
                SourceError::new(tr::cancelled(self.lang()))
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        let lang = self.lang();
        let unavailable = || SourceError::new(tr::unavailable(lang));
        self.phase = match std::mem::replace(&mut self.phase, Phase::Ready) {
            Phase::Ready if self.warning() => Phase::Ready,
            Phase::Ready => match self.request.prepare.take() {
                Some(prepare) => Phase::Preparing(background(ctx, prepare)),
                None => Phase::Failed(None, unavailable()),
            },
            Phase::Preparing(rx) => match rx.try_recv() {
                Ok(Ok((cmd, check))) => match start(ctx, &cmd, lang) {
                    Some(session) => {
                        self.deadline = Some(Instant::now() + LIMIT);
                        Phase::Running(session, check)
                    }
                    None => Phase::Failed(None, unavailable()),
                },
                Ok(Err(e)) => Phase::Failed(None, e),
                Err(TryRecvError::Disconnected) => Phase::Failed(None, unavailable()),
                Err(TryRecvError::Empty) => Phase::Preparing(rx),
            },
            Phase::Running(mut session, check) => {
                if self.remaining().is_zero() {
                    session.stop();
                    Phase::Failed(Some(session), SourceError::new(tr::timeout(lang)))
                } else {
                    match session.status() {
                        Status::Exited(0) => Phase::Checking(session, background(ctx, check)),
                        Status::Exited(code) => {
                            Phase::Failed(Some(session), SourceError::new(tr::failed(lang, code)))
                        }
                        Status::Failed(_) => Phase::Failed(Some(session), unavailable()),
                        _ => Phase::Running(session, check),
                    }
                }
            }
            Phase::Checking(session, rx) => match rx.try_recv() {
                Ok(Ok(())) => return Some(Ok(())),
                Ok(Err(e)) => Phase::Failed(Some(session), e),
                Err(TryRecvError::Disconnected) => Phase::Failed(Some(session), unavailable()),
                Err(TryRecvError::Empty) => Phase::Checking(session, rx),
            },
            failed @ Phase::Failed(..) => failed,
        };
        None
    }
}

fn start(ctx: &egui::Context, cmd: &Command, lang: Language) -> Option<Session> {
    // Proteção: teste nenhum pode chegar a rodar um CLI de login de verdade.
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
    Some(Session::start_command(
        cmd.get_current_dir()?,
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
    ))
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
                "prazo" => state.active.as_mut().unwrap().deadline = Some(Instant::now()),
                "cancelar" => click(&ctx, &mut state, tr::cancel(Language::PtBr)),
                _ => frame(
                    &ctx,
                    &mut state,
                    vec![egui::Event::Paste(format!("{answer}\r"))],
                ),
            }
            if matches!(answer, "erro" | "prazo") {
                // A falha não fecha o modal: a saída do CLI continua na tela até Fechar.
                until(&ctx, &mut state, |s| {
                    s.active.as_ref().is_some_and(|l| l.failure().is_some())
                });
                assert!(result.try_recv().is_err());
                let login = state.active.as_ref().unwrap();
                assert!(
                    login
                        .session()
                        .unwrap()
                        .test_contains("https://example.com")
                );
                if answer == "erro" {
                    assert!(login.session().unwrap().test_contains("erro"));
                }
                click(&ctx, &mut state, tr::close(Language::PtBr));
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

    #[test]
    fn prazo_so_corre_com_o_cli_rodando() {
        let ctx = egui::Context::default();
        let mut state = Logins::default();
        frame(&ctx, &mut state, vec![]);
        let (tx, rx) = bounded(1);
        request(
            &ctx,
            "supabase-app".into(),
            false,
            true,
            Language::PtBr,
            || Err(SourceError::new("não deve rodar")),
            move |result| tx.send(result).unwrap(),
        );
        frame(&ctx, &mut state, vec![]);
        // Parado no aviso: o prazo ainda não começou e nada foi preparado.
        let login = state.active.as_ref().unwrap();
        assert!(login.warning() && login.deadline.is_none());
        assert_eq!(login.remaining(), LIMIT);
        click(&ctx, &mut state, tr::cancel(Language::PtBr));
        until(&ctx, &mut state, |s| s.active.is_none());
        assert_eq!(
            rx.try_recv().unwrap().unwrap_err().message,
            tr::cancelled(Language::PtBr)
        );
    }

    fn click(ctx: &egui::Context, state: &mut Logins, label: &str) {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            state.capture(ui);
            state.show(ctx);
        });
        output.textures_delta.clear();
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("botão {label} não apareceu"));
        frame(ctx, state, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                ctx,
                state,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }
}
