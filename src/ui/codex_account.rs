//! Conta Codex nas configurações: status pelo app-server e login/logout pelo CLI oficial.

use std::path::{Path, PathBuf};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{self, Language};
use crate::sources::SourceError;
use crate::sources::account::{self, CodexAuthStatus};

enum Message {
    Status(Result<CodexAuthStatus, SourceError>),
    Login(Result<(), SourceError>),
    Logout(Result<(), SourceError>),
}

pub struct CodexAccountState {
    pub status: Option<Result<CodexAuthStatus, SourceError>>,
    pub busy: Option<&'static str>,
    pub feedback: Option<(String, bool)>,
    pub binary_draft: String,
    loaded_binary: Option<PathBuf>,
    loading: bool,
    cwd: PathBuf,
    tx: Sender<Message>,
    rx: Receiver<Message>,
}

impl Default for CodexAccountState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            status: None,
            busy: None,
            feedback: None,
            binary_draft: String::new(),
            loaded_binary: None,
            loading: false,
            cwd: std::env::current_dir().unwrap_or_default(),
            tx,
            rx,
        }
    }
}

impl CodexAccountState {
    pub fn ensure_loaded(&mut self, ctx: &egui::Context, binary: Option<&Path>) {
        let binary = binary.map(Path::to_path_buf);
        if self.loaded_binary != binary {
            self.loaded_binary = binary.clone();
            self.status = None;
        }
        if self.status.is_some() || self.loading {
            return;
        }
        self.loading = true;
        self.spawn(ctx, "codex-account-status", move |cwd| {
            Message::Status(account::codex_status(binary.as_deref(), &cwd))
        });
    }

    pub fn invalidate(&mut self) {
        if !self.loading {
            self.status = None;
        }
    }

    pub fn login(&mut self, ctx: &egui::Context, binary: Option<PathBuf>, lang: Language) {
        self.busy = Some(i18n::settings::complete_login_in_terminal(lang));
        self.feedback = None;
        self.action(ctx, binary, lang, false);
    }

    pub fn logout(&mut self, ctx: &egui::Context, binary: Option<PathBuf>, lang: Language) {
        self.busy = Some(lang.t("Saindo da conta Codex...", "Signing out of Codex..."));
        self.feedback = None;
        self.action(ctx, binary, lang, true);
    }

    fn action(&self, ctx: &egui::Context, binary: Option<PathBuf>, lang: Language, logout: bool) {
        let tx = self.tx.clone();
        let cwd = self.cwd.clone();
        crate::app::cli_login::request(
            ctx,
            "Codex".into(),
            logout,
            false,
            lang,
            move || {
                let path = crate::sources::codex_bin::find(binary.as_deref())
                    .ok_or_else(|| SourceError::new(i18n::sources::codex_not_found(lang)))?;
                let mut cmd = std::process::Command::new(&path);
                cmd.current_dir(&cwd)
                    .arg(if logout { "logout" } else { "login" });
                Ok((
                    cmd,
                    Box::new(move || {
                        account::codex_status(Some(&path), &cwd)
                            .is_ok_and(|s| s.logged_in != logout)
                            .then_some(())
                            .ok_or_else(|| SourceError::new(i18n::login::unverified(lang)))
                    }),
                ))
            },
            move |result| {
                let _ = tx.send(if logout {
                    Message::Logout(result)
                } else {
                    Message::Login(result)
                });
            },
        );
    }

    fn spawn(
        &self,
        ctx: &egui::Context,
        name: &str,
        job: impl FnOnce(PathBuf) -> Message + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cwd = self.cwd.clone();
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = tx.send(job(cwd));
                ctx.request_repaint();
            });
    }

    pub fn poll(&mut self, ctx: &egui::Context, lang: Language) -> bool {
        let mut changed = false;
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Status(result) => {
                    self.loading = false;
                    self.status = Some(result);
                }
                Message::Login(result) => {
                    changed |= self.finish(
                        result,
                        lang.t("Login do Codex concluído.", "Codex sign-in complete."),
                        ctx,
                    )
                }
                Message::Logout(result) => {
                    changed |= self.finish(
                        result,
                        lang.t(
                            "Você saiu da conta do Codex.",
                            "Signed out of Codex account.",
                        ),
                        ctx,
                    )
                }
            }
        }
        changed
    }

    fn finish(&mut self, result: Result<(), SourceError>, ok: &str, ctx: &egui::Context) -> bool {
        self.busy = None;
        let changed = result.is_ok();
        self.feedback = Some(match result {
            Ok(()) => (ok.into(), false),
            Err(error) => (error.message, true),
        });
        self.status = None;
        // Usa o binário atual; a próxima leitura é iniciada pela página de configurações.
        let _ = ctx;
        changed
    }
}
