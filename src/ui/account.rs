//! Conta do Claude nas configurações: status, Entrar e Sair pelo `claude auth`. Tudo em thread,
//! porque o login espera o usuário concluir no navegador.

use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{self, Language};
use crate::sources::SourceError;
use crate::sources::account::{self, ClaudeAuthStatus};

enum AccountMsg {
    Status(Result<ClaudeAuthStatus, SourceError>),
    LoginDone(Result<(), SourceError>),
    LogoutDone(Result<(), SourceError>),
}

pub struct AccountState {
    /// Último `claude auth status`; `None` até a primeira leitura (ou depois de `invalidate`).
    pub status: Option<Result<ClaudeAuthStatus, SourceError>>,
    pub loading: bool,
    /// Login ou logout em andamento, com o texto para mostrar.
    pub busy: Option<&'static str>,
    /// Resultado da última ação: texto e se é erro.
    pub feedback: Option<(String, bool)>,
    cwd: PathBuf,
    tx: Sender<AccountMsg>,
    rx: Receiver<AccountMsg>,
}

impl AccountState {
    /// `cwd`: pasta onde o `claude` roda (a de sondagem, ignorada na sidebar).
    pub fn new(cwd: PathBuf) -> Self {
        let (tx, rx) = unbounded();
        Self {
            status: None,
            loading: false,
            busy: None,
            feedback: None,
            cwd,
            tx,
            rx,
        }
    }

    /// Lê o status de novo na próxima vez que a página aparecer.
    pub fn invalidate(&mut self) {
        if !self.loading {
            self.status = None;
        }
    }

    pub fn ensure_loaded(&mut self, ctx: &egui::Context) {
        if self.status.is_none() && !self.loading {
            self.refresh(ctx);
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.loading = true;
        self.spawn("conta-status", ctx, |cwd| {
            AccountMsg::Status(account::claude_status(&cwd))
        });
    }

    pub fn login(&mut self, ctx: &egui::Context, lang: Language) {
        self.busy = Some(i18n::settings::complete_login_in_terminal(lang));
        self.feedback = None;
        self.action(ctx, lang, false);
    }

    pub fn logout(&mut self, ctx: &egui::Context, lang: Language) {
        self.busy = Some(lang.t("Saindo da conta...", "Signing out..."));
        self.feedback = None;
        self.action(ctx, lang, true);
    }

    fn action(&self, ctx: &egui::Context, lang: Language, logout: bool) {
        let tx = self.tx.clone();
        let cwd = self.cwd.clone();
        crate::app::cli_login::request(
            ctx,
            "Claude".into(),
            logout,
            false,
            lang,
            move || {
                let mut cmd =
                    std::process::Command::new(crate::sources::probe::resolve_binary("claude"));
                cmd.current_dir(&cwd).args(if logout {
                    &["auth", "logout"]
                } else {
                    &crate::sources::login_args::AUTH
                });
                Ok((
                    cmd,
                    Box::new(move || {
                        account::claude_status_for(lang, &cwd)
                            .is_ok_and(|s| s.logged_in != logout)
                            .then_some(())
                            .ok_or_else(|| SourceError::new(i18n::login::unverified(lang)))
                    }),
                ))
            },
            move |result| {
                let _ = tx.send(if logout {
                    AccountMsg::LogoutDone(result)
                } else {
                    AccountMsg::LoginDone(result)
                });
            },
        );
    }

    fn spawn(
        &self,
        name: &str,
        ctx: &egui::Context,
        job: impl FnOnce(PathBuf) -> AccountMsg + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cwd = self.cwd.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = tx.send(job(cwd));
                ctx.request_repaint();
            })
            .ok();
    }

    /// Lê os resultados. Devolve `true` quando a conta mudou (entrou ou saiu), para as cotas
    /// serem consultadas de novo.
    pub fn poll(&mut self, ctx: &egui::Context, lang: Language) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                AccountMsg::Status(res) => {
                    self.loading = false;
                    self.status = Some(res);
                }
                AccountMsg::LoginDone(res) => {
                    changed |=
                        self.finish(res, lang.t("Login concluído.", "Sign-in complete."), ctx);
                }
                AccountMsg::LogoutDone(res) => {
                    changed |= self.finish(
                        res,
                        lang.t(
                            "Você saiu da conta do Claude.",
                            "Signed out of Claude account.",
                        ),
                        ctx,
                    );
                }
            }
        }
        changed
    }

    /// Fim de um login/logout: mostra o resultado e lê o status de novo. `true` se deu certo.
    fn finish(&mut self, res: Result<(), SourceError>, ok: &str, ctx: &egui::Context) -> bool {
        self.busy = None;
        let done = res.is_ok();
        self.feedback = Some(match res {
            Ok(()) => (ok.to_string(), false),
            Err(e) => (e.message, true),
        });
        self.refresh(ctx);
        done
    }
}
