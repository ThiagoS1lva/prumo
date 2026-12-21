//! Bifurcar e apagar conversas do OpenCode (`session/fork` e `session/delete`) fora da thread
//! da interface. A cópia abre sozinha quando a lista de conversas a trouxer do banco local.
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, RichText};

use super::{Action, PrumoApp};
use crate::model::Provider;
use crate::ui::style;

/// Por quanto tempo o resultado fica na sidebar e quanto se espera a cópia aparecer na lista.
const FEEDBACK: Duration = Duration::from_secs(8);
const OPEN_WAIT: Duration = Duration::from_secs(60);

enum Done {
    Forked(Result<String, String>),
    Deleted(Result<usize, String>),
}

pub struct OpencodeThreads {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// Operação em andamento, mostrada com spinner na sidebar.
    pub busy: Option<String>,
    /// Último resultado (texto, é erro, quando apareceu).
    pub feedback: Option<(String, bool, Instant)>,
    /// Cópia recém-criada, aberta quando a lista de conversas a trouxer.
    open_when_listed: Option<(String, Instant)>,
    /// Caixa "Apagar também no OpenCode" da confirmação de exclusão.
    pub delete_remote: bool,
}

impl Default for OpencodeThreads {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            busy: None,
            feedback: None,
            open_when_listed: None,
            delete_remote: false,
        }
    }
}

/// Chave `opencode:<id>` da sidebar.
fn opencode_id(key: &str) -> Option<&str> {
    key.strip_prefix("opencode:")
}

impl PrumoApp {
    /// Bifurca a conversa na pasta dela; o resultado chega por `poll_opencode_threads`.
    pub(super) fn fork_opencode_thread(&mut self, id: String, ctx: &egui::Context) {
        let lang = self.config.language;
        let (Some(binary), Some(cwd)) = (
            self.opencode_executable.clone(),
            self.threads
                .iter()
                .find(|t| t.provider == Provider::Opencode && t.id == id)
                .map(|t| t.cwd.clone()),
        ) else {
            return;
        };
        let ops = &mut self.opencode_threads;
        if ops.busy.is_some() {
            return;
        }
        ops.busy = Some(
            lang.t("Bifurcando a conversa…", "Forking the conversation…")
                .into(),
        );
        ops.feedback = None;
        self.spawn_opencode_op(ctx, move || {
            Done::Forked(
                crate::chat::opencode::fork(&binary, &cwd, &id).map_err(|e| format!("{e:#}")),
            )
        });
    }

    /// Com a caixa marcada na confirmação, apaga no OpenCode as conversas excluídas.
    pub(super) fn delete_in_opencode(&mut self, keys: &[String], ctx: &egui::Context) {
        let remote = std::mem::take(&mut self.opencode_threads.delete_remote);
        let ids: Vec<String> = keys
            .iter()
            .filter_map(|k| opencode_id(k))
            .map(str::to_owned)
            .collect();
        let Some(binary) = self.opencode_executable.clone() else {
            return;
        };
        if !remote || ids.is_empty() {
            return;
        }
        // O `session/delete` não depende da pasta; uma que ainda exista serve para o processo.
        let cwd = self
            .threads
            .iter()
            .filter(|t| t.provider == Provider::Opencode && ids.contains(&t.id))
            .map(|t| t.cwd.clone())
            .find(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let lang = self.config.language;
        self.opencode_threads.busy = Some(
            lang.t("Apagando no OpenCode…", "Deleting in OpenCode…")
                .into(),
        );
        self.opencode_threads.feedback = None;
        self.spawn_opencode_op(ctx, move || {
            Done::Deleted(
                crate::chat::opencode::delete(&binary, &cwd, &ids)
                    .map(|()| ids.len())
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    fn spawn_opencode_op(
        &mut self,
        ctx: &egui::Context,
        op: impl FnOnce() -> Done + Send + 'static,
    ) {
        // Nos testes, nunca rodar o executável da máquina.
        if cfg!(test) {
            return;
        }
        let tx = self.opencode_threads.tx.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("opencode-sessao".into())
            .spawn(move || {
                let _ = tx.send(op());
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            self.opencode_threads.busy = None;
            self.opencode_threads.feedback = Some((e.to_string(), true, Instant::now()));
        }
    }

    pub(super) fn poll_opencode_threads(&mut self) {
        let lang = self.config.language;
        let done: Vec<Done> = self.opencode_threads.rx.try_iter().collect();
        for result in done {
            let ops = &mut self.opencode_threads;
            ops.busy = None;
            let (text, failed) = match result {
                Done::Forked(Ok(id)) => {
                    ops.open_when_listed = Some((id, Instant::now()));
                    (
                        lang.t("Conversa bifurcada", "Conversation forked").into(),
                        false,
                    )
                }
                Done::Deleted(Ok(n)) => (
                    match lang {
                        crate::i18n::Language::PtBr => format!("{n} apagada(s) no OpenCode"),
                        crate::i18n::Language::En => format!("{n} deleted in OpenCode"),
                    },
                    false,
                ),
                Done::Forked(Err(e)) | Done::Deleted(Err(e)) => (e, true),
            };
            ops.feedback = Some((text, failed, Instant::now()));
        }
        let ops = &mut self.opencode_threads;
        if ops
            .feedback
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() > FEEDBACK)
        {
            ops.feedback = None;
        }
        if let Some((id, at)) = ops.open_when_listed.clone() {
            if self
                .threads
                .iter()
                .any(|t| t.provider == Provider::Opencode && t.id == id)
            {
                self.opencode_threads.open_when_listed = None;
                self.actions.push(Action::Select(Provider::Opencode, id));
            } else if at.elapsed() > OPEN_WAIT {
                self.opencode_threads.open_when_listed = None;
            }
        }
    }

    /// Linha de andamento ou resultado na sidebar, abaixo dos avisos de leitura.
    pub(crate) fn opencode_threads_ui(&self, ui: &mut egui::Ui) {
        let ops = &self.opencode_threads;
        if let Some(busy) = &ops.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(busy).color(style::TEXT_SECONDARY));
            });
        } else if let Some((text, failed, _)) = &ops.feedback {
            let color = if *failed { style::RED } else { style::GREEN };
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        }
    }

    #[cfg(test)]
    pub(super) fn inject_opencode_forked(&mut self, result: Result<String, String>) {
        let _ = self.opencode_threads.tx.send(Done::Forked(result));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Config, Workers};
    use crate::model::Thread;

    fn thread(id: &str) -> Thread {
        Thread {
            provider: Provider::Opencode,
            account_id: None,
            id: id.into(),
            title: "Conversa".into(),
            cwd: std::env::temp_dir(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        }
    }

    #[test]
    fn bifurcar_abre_a_copia_e_excluir_pergunta_antes_de_apagar() {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut app =
            PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
        app.opencode_executable = Some("opencode-inexistente.exe".into());
        app.threads.push(thread("original"));

        app.fork_opencode_thread("original".into(), &ctx);
        assert!(app.opencode_threads.busy.is_some());
        app.inject_opencode_forked(Ok("copia".into()));
        app.poll_opencode_threads();
        assert!(app.opencode_threads.busy.is_none());
        assert!(matches!(app.opencode_threads.feedback, Some((_, false, _))));
        // A cópia só abre quando a lista de conversas a trouxer.
        assert!(app.actions.is_empty());
        app.threads.push(thread("copia"));
        app.poll_opencode_threads();
        assert!(matches!(
            app.actions.as_slice(),
            [Action::Select(Provider::Opencode, id)] if id == "copia"
        ));
        app.actions.clear();
        app.inject_opencode_forked(Err("Cannot fork empty session".into()));
        app.poll_opencode_threads();
        assert!(matches!(
            &app.opencode_threads.feedback,
            Some((text, true, _)) if text.contains("empty")
        ));

        // Excluir: a caixa começa desmarcada e, sem ela, nada é apagado no OpenCode.
        app.opencode_threads.delete_remote = true;
        let keys = vec!["opencode:copia".to_string(), "claude:outra".to_string()];
        app.actions.push(Action::RequestDeleteThreads(keys.clone()));
        app.apply_actions(&ctx);
        assert!(!app.opencode_threads.delete_remote);
        let mut frame = ctx.run_ui(Default::default(), |ui| app.delete_dialog(ui.ctx()));
        frame.textures_delta.clear();
        app.opencode_threads.busy = None;
        app.actions.push(Action::ConfirmDeleteThreads);
        app.apply_actions(&ctx);
        assert!(
            app.opencode_threads.busy.is_none(),
            "sem a caixa, só some da lista"
        );
        // Com a caixa marcada, o pedido segue para o OpenCode.
        app.delete_in_opencode(&keys, &ctx);
        assert!(app.opencode_threads.busy.is_none());
        app.opencode_threads.delete_remote = true;
        app.delete_in_opencode(&keys, &ctx);
        assert!(app.opencode_threads.busy.is_some());
        assert!(!app.opencode_threads.delete_remote);
    }
}
