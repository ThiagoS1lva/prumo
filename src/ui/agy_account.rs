//! Estado assíncrono de login das contas do Antigravity (`agy acp --login`).
//!
//! Tudo roda em thread dedicada porque o login abre um console e aguarda o navegador.

use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{self, Language};
use crate::sources::{SourceError, agy_accounts};

enum AgyAccountMsg {
    LoginDone(Result<(), SourceError>),
}

pub struct AgyAccountState {
    /// Login em andamento: conta (`None` = padrão) e texto de status.
    pub busy: Option<(Option<String>, &'static str)>,
    /// Resultado da última ação: texto e se é erro.
    pub feedback: Option<(String, bool)>,
    /// Texto do campo "+ Adicionar conta" em Configurações → Antigravity.
    pub new_label: String,
    /// ID de conta extra aguardando confirmação de remoção (apaga também a pasta isolada).
    pub confirm_remove: Option<String>,
    cwd: PathBuf,
    tx: Sender<AgyAccountMsg>,
    rx: Receiver<AgyAccountMsg>,
}

impl AgyAccountState {
    pub fn new(cwd: PathBuf) -> Self {
        let (tx, rx) = unbounded();
        Self {
            busy: None,
            feedback: None,
            new_label: String::new(),
            confirm_remove: None,
            cwd,
            tx,
            rx,
        }
    }

    pub fn login(&mut self, account_id: Option<String>, ctx: &egui::Context, lang: Language) {
        self.busy = Some((
            account_id.clone(),
            i18n::settings::complete_login_in_terminal(lang),
        ));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cwd = self.cwd.clone();
        std::thread::Builder::new()
            .name("agy-conta-login".into())
            .spawn(move || {
                let res = agy_accounts::login(lang, account_id.as_deref(), &cwd);
                let _ = tx.send(AgyAccountMsg::LoginDone(res));
                ctx.request_repaint();
            })
            .ok();
    }

    /// Lê os resultados. Devolve `true` quando um login terminou com sucesso (para re-sondar cotas).
    pub fn poll(&mut self, lang: Language) -> bool {
        let mut changed = false;
        while let Ok(AgyAccountMsg::LoginDone(res)) = self.rx.try_recv() {
            self.busy = None;
            match res {
                Ok(()) => {
                    self.feedback = Some((
                        lang.t("Login concluído.", "Sign-in complete.").to_string(),
                        false,
                    ));
                    changed = true;
                }
                Err(e) => {
                    self.feedback = Some((e.message, true));
                }
            }
        }
        changed
    }
}
