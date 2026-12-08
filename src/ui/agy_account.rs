//! Conta do Antigravity nas configurações: login pelo `agy acp --login` oficial em thread,
//! sem ler, copiar nem guardar token (regra do `CLAUDE.md`).

use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{self, Language};
use crate::sources::{SourceError, account};

pub struct AgyAccountState {
    /// Login em andamento, com o texto exibido junto ao spinner.
    pub busy: Option<&'static str>,
    /// Resultado da última tentativa: texto e se falhou.
    pub feedback: Option<(String, bool)>,
    cwd: PathBuf,
    tx: Sender<Result<(), SourceError>>,
    rx: Receiver<Result<(), SourceError>>,
}

impl AgyAccountState {
    pub fn new(cwd: PathBuf) -> Self {
        let (tx, rx) = unbounded();
        Self {
            busy: None,
            feedback: None,
            cwd,
            tx,
            rx,
        }
    }

    pub fn login(&mut self, ctx: &egui::Context, lang: Language) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(i18n::settings::complete_login_in_terminal(lang));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cwd = self.cwd.clone();
        let _ = std::thread::Builder::new()
            .name("agy-login".into())
            .spawn(move || {
                let _ = tx.send(account::agy_login_for(lang, &cwd));
                ctx.request_repaint();
            });
    }

    /// Drena resultados do login. Retorna `true` quando concluiu com sucesso, para sondar as cotas.
    pub fn poll(&mut self, lang: Language) -> bool {
        let mut changed = false;
        while let Ok(res) = self.rx.try_recv() {
            self.busy = None;
            match res {
                Ok(()) => {
                    self.feedback = Some((
                        lang.t(
                            "Login do Antigravity concluído.",
                            "Antigravity sign-in complete.",
                        )
                        .to_string(),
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
