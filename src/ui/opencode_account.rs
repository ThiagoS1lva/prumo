//! Conta do OpenCode: status por `opencode auth list` e login/logout num console próprio.
//! Nada aqui lê credenciais; o OpenCode cuida do login inteiro.

use std::path::{Path, PathBuf};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{self, Language};
use crate::sources::SourceError;
use crate::sources::account::{self, OpencodeIntegration};

type Status = Result<Vec<OpencodeIntegration>, SourceError>;

enum Message {
    Status(PathBuf, Status),
    /// Fim de login/logout; `chat` é a conversa que pediu o login pelo `auth_required`.
    Done {
        result: Result<(), SourceError>,
        ok: &'static str,
        chat: Option<String>,
    },
}

/// O que o app faz depois de um login/logout.
pub struct Finished {
    pub chat: Option<String>,
    pub error: Option<String>,
}

pub struct OpencodeAccountState {
    pub status: Option<Status>,
    pub busy: Option<&'static str>,
    pub feedback: Option<(String, bool)>,
    loaded: Option<PathBuf>,
    loading: bool,
    tx: Sender<Message>,
    rx: Receiver<Message>,
}

impl Default for OpencodeAccountState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            status: None,
            busy: None,
            feedback: None,
            loaded: None,
            loading: false,
            tx,
            rx,
        }
    }
}

impl OpencodeAccountState {
    pub fn ensure_loaded(&mut self, ctx: &egui::Context, binary: &Path, lang: Language) {
        if self.loaded.as_deref() != Some(binary) {
            self.loaded = Some(binary.to_path_buf());
            self.status = None;
        }
        if self.status.is_some() || self.loading || cfg!(test) {
            return;
        }
        self.loading = true;
        let binary = binary.to_path_buf();
        self.spawn(ctx, "opencode-conta", move |cwd| {
            let status = account::opencode_status(lang, &binary, &cwd);
            Message::Status(binary, status)
        });
    }

    pub fn invalidate(&mut self) {
        if !self.loading {
            self.status = None;
        }
    }

    /// `chat` presente: login pedido pela conversa (`opencode acp --login`, como o ACP indica).
    pub fn login(
        &mut self,
        ctx: &egui::Context,
        binary: PathBuf,
        cwd: Option<PathBuf>,
        chat: Option<String>,
        lang: Language,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(i18n::settings::complete_login_in_terminal(lang));
        self.feedback = None;
        let args: &'static [&'static str] = if chat.is_some() {
            &["acp", "--login"]
        } else {
            &["auth", "login"]
        };
        let ok = lang.t("Login do OpenCode concluído.", "OpenCode sign-in complete.");
        self.console(ctx, binary, cwd, args, ok, chat, lang);
    }

    /// O próprio `opencode auth logout` pergunta qual conta sair; fechar o console cancela.
    pub fn logout(&mut self, ctx: &egui::Context, binary: PathBuf, lang: Language) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(lang.t(
            "Escolha a conta no terminal para sair...",
            "Choose the account to sign out in the terminal...",
        ));
        self.feedback = None;
        let ok = lang.t("Logout do OpenCode concluído.", "Signed out of OpenCode.");
        self.console(ctx, binary, None, &["auth", "logout"], ok, None, lang);
    }

    #[allow(clippy::too_many_arguments)]
    fn console(
        &self,
        ctx: &egui::Context,
        binary: PathBuf,
        cwd: Option<PathBuf>,
        args: &'static [&'static str],
        ok: &'static str,
        chat: Option<String>,
        lang: Language,
    ) {
        self.spawn(ctx, "opencode-login", move |default_cwd| {
            let cwd = cwd.unwrap_or(default_cwd);
            let result = account::opencode_console(lang, &binary, args, &cwd);
            Message::Done { result, ok, chat }
        });
    }

    fn spawn(
        &self,
        ctx: &egui::Context,
        name: &str,
        job: impl FnOnce(PathBuf) -> Message + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cwd = std::env::current_dir().unwrap_or_default();
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = tx.send(job(cwd));
                ctx.request_repaint();
            });
    }

    /// Devolve os logins/logouts concluídos neste quadro.
    pub fn poll(&mut self) -> Vec<Finished> {
        let mut done = Vec::new();
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Status(binary, status) => {
                    self.loading = false;
                    if self.loaded.as_deref() == Some(binary.as_path()) {
                        self.status = Some(status);
                    }
                }
                Message::Done { result, ok, chat } => {
                    self.busy = None;
                    self.status = None;
                    let error = result.err().map(|e| e.message);
                    self.feedback = Some(match &error {
                        None => (ok.into(), false),
                        Some(message) => (message.clone(), true),
                    });
                    done.push(Finished { chat, error });
                }
            }
        }
        done
    }

    #[cfg(test)]
    pub(crate) fn inject_status(&mut self, binary: &Path, status: Status) {
        let _ = self.tx.send(Message::Status(binary.to_path_buf(), status));
    }

    #[cfg(test)]
    pub(crate) fn inject_done(&mut self, result: Result<(), SourceError>, chat: Option<String>) {
        self.busy = Some("teste");
        let _ = self.tx.send(Message::Done {
            result,
            ok: "ok",
            chat,
        });
    }
}
