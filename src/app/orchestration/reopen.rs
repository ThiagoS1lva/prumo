//! Reabertura de execuções salvas e o início ou reabertura que esperam as contas dos agentes.

use std::path::Path;

use eframe::egui;

use crate::orchestration::driver::Driver;
use crate::orchestration::teams::TeamLimits;
use crate::ui::side_pane::SidePane;

use super::{LiveRun, RecoveryChoices};
use crate::app::PrumoApp;

impl PrumoApp {
    /// Reabre uma execução `.sqlite` salva em disco, pausada, com a raiz na conversa visível:
    /// a do diário, se ainda existir, ou a selecionada (do mesmo projeto). Recusa sem conversa
    /// ou quando a conversa já tem execução ativa. Equipe e base vêm do próprio `.sqlite`.
    pub(super) fn reopen_saved_run(
        &mut self,
        selected: Option<String>,
        path: &Path,
        ctx: &egui::Context,
    ) {
        let origin = selected.clone().unwrap_or_else(|| "nova".into());
        let lang = self.config.language;
        // Já aberta (o `.sqlite` fica travado pela execução viva): só leva à conversa raiz.
        if let Some((chat_id, run)) = self
            .orch
            .live
            .iter()
            .find(|(_, run)| run.db_path.as_deref() == Some(path))
        {
            self.actions.push(crate::app::Action::Select(
                run.root_provider,
                chat_id.clone(),
            ));
            self.orch.errors.remove(&origin);
            self.side_pane = Some(SidePane::Orchestration);
            return;
        }
        let providers = self.orchestration_providers(self.config.last_provider);
        if !self.orch.accounts.ready(providers.iter().copied()) {
            let cwd = self
                .current_working_directory()
                .unwrap_or_else(std::env::temp_dir);
            self.orch.accounts.request_all(providers, &cwd, ctx);
            self.orch.errors.remove(&origin);
            self.orch.deferred = Some(super::Deferred::Reopen {
                selected,
                path: path.to_path_buf(),
            });
            return;
        }
        let factory = self.session_factory();
        let (mut driver, grant) =
            match Driver::reopen_external(factory, path, ctx.clone(), &self.threads) {
                Ok(pair) => pair,
                Err(e) => {
                    self.orch
                        .errors
                        .insert(origin.to_string(), format!("{e:#}"));
                    return;
                }
            };
        let known = |app: &Self, id: &str| {
            app.chats.contains_key(id) || app.threads.iter().any(|t| t.id == id)
        };
        let target = driver
            .bound_root_chat()
            .filter(|id| known(self, id))
            .map(str::to_string)
            .or_else(|| selected.filter(|id| known(self, id)));
        let Some(chat_id) = target else {
            self.orch.errors.insert(
                origin.to_string(),
                lang.t(
                    "Selecione a conversa do projeto onde reabrir a execução.",
                    "Select the project conversation where the run should reopen.",
                )
                .into(),
            );
            return;
        };
        if self.orch.live.contains_key(&chat_id) {
            self.orch.errors.insert(
                origin.to_string(),
                lang.t(
                    "Essa conversa já tem uma execução ativa.",
                    "That conversation already has an active run.",
                )
                .into(),
            );
            return;
        }
        // Sem a conversa aberta, o chat nasce sem histórico (ele vem do painel em foco). O
        // histórico é lido em segundo plano e entra depois (`poll_root_history`).
        let has_history = self.chats.contains_key(&chat_id)
            || self
                .workspace
                .focused()
                .transcript
                .as_ref()
                .is_some_and(|t| t.id == chat_id && t.items.is_some());
        self.ensure_chat(&chat_id);
        if !has_history && let Some(thread) = self.threads.iter().find(|t| t.id == chat_id) {
            self.orch.root_history = Some(crate::transcript::Transcript::new(
                thread,
                self.config.codex_binary.clone(),
            ));
        }
        let same_project = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let Some(chat) = self
            .chats
            .get_mut(&chat_id)
            .filter(|c| same_project(&c.cwd, driver.cwd()))
        else {
            self.orch.errors.insert(
                origin.to_string(),
                lang.t(
                    "A conversa escolhida não é do projeto desta execução.",
                    "The chosen conversation is not from this run's project.",
                )
                .into(),
            );
            return;
        };
        // A raiz é a conversa visível: ela recebe a ponte nova (reinicia só o backend aberto).
        if chat.uses_working_directory() && chat.private_mcp.is_empty() {
            chat.shutdown();
        }
        chat.private_mcp = vec![grant];
        let root_provider = chat.provider;
        let root_account = chat.agy_account.clone();
        driver.interactive_approvals = true;
        driver.notify_external_root_bound(&chat_id, root_provider, root_account.clone());
        let cwd = driver.cwd().to_path_buf();
        let team = driver.frozen_team().cloned().unwrap_or_else(|| {
            self.orch
                .teams
                .default_for(&cwd)
                .cloned()
                .unwrap_or_else(|| {
                    crate::orchestration::teams::TeamRegistry::with_defaults().teams[0].clone()
                })
                .freeze(&cwd, &TeamLimits::app_ceiling())
        });
        driver.attach_team(team.clone());
        if let Some(base) = driver.base_snapshot().cloned() {
            self.orch.delivery.entry(chat_id.clone()).or_default().base = Some(base);
        }
        let approvals = driver.pending_approvals(&chat_id);
        let view = driver.view(&chat_id, &team.team_name, root_provider, approvals);
        self.orch.views.insert(chat_id.clone(), view);
        self.orch
            .recovery_choices
            .insert(chat_id.clone(), RecoveryChoices::default());
        let chat_id_for_select = chat_id.clone();
        self.orch.live.insert(
            chat_id,
            LiveRun {
                driver,
                run_tag: super::run_tag(Some(path)),
                db_path: Some(path.to_path_buf()),
                team,
                root_provider,
                persisted: true,
                turns_recorded: 0,
                notice: Some(
                    lang.t(
                        "Execução reaberta pausada. Revise tarefas incertas antes de retomar.",
                        "Run reopened paused. Review uncertain tasks before resuming.",
                    )
                    .into(),
                ),
            },
        );
        self.orch.errors.remove(&origin);
        // O painel mostra a execução da conversa selecionada: sem selecionar a raiz, a
        // reabertura não aparecia quando nenhuma (ou outra) conversa estava aberta.
        self.actions.push(crate::app::Action::Select(
            root_provider,
            chat_id_for_select,
        ));
        self.side_pane = Some(SidePane::Orchestration);
        ctx.request_repaint();
    }

    /// Põe o histórico lido no chat da raiz reaberta, enquanto ele não começou a ser usado.
    fn poll_root_history(&mut self, ctx: &egui::Context) {
        let Some(transcript) = self.orch.root_history.as_mut() else {
            return;
        };
        let id = transcript.id.clone();
        let Some(thread) = self.threads.iter().find(|t| t.id == id).cloned() else {
            self.orch.root_history = None;
            return;
        };
        transcript.refresh(&thread, ctx, self.config.language);
        let Some(result) = transcript.items.clone() else {
            return;
        };
        let (cache, context) = (transcript.cache, transcript.context);
        self.orch.root_history = None;
        let Ok(items) = result else {
            return;
        };
        let untouched = self.chats.get(&id).is_some_and(|c| {
            c.items().is_empty()
                && !c.running
                && c.queue.is_empty()
                && c.pending_send.is_none()
                && c.approvals.is_empty()
        });
        if !untouched || items.is_empty() {
            return;
        }
        // O chat ainda não subiu processo: recriá-lo com o histórico não perde nada além da
        // ponte da orquestração, que é devolvida.
        let Some(old) = self.chats.remove(&id) else {
            return;
        };
        self.ensure_chat_seeded(&id, Some((items.as_ref().clone(), cache, context)));
        if let Some(chat) = self.chats.get_mut(&id) {
            chat.private_mcp = old.private_mcp;
            chat.draft = old.draft;
            chat.quotes = old.quotes;
            chat.attachments = old.attachments;
        } else {
            self.chats.insert(id, old);
        }
        ctx.request_repaint();
    }

    /// Retoma o início ou a reabertura que esperava as contas (chamado a cada quadro).
    pub(in crate::app) fn resume_deferred_orchestration(&mut self, ctx: &egui::Context) {
        self.poll_root_history(ctx);
        let root = match &self.orch.deferred {
            Some(super::Deferred::Start { chat_id, .. }) => self
                .chats
                .get(chat_id)
                .map(|c| c.provider)
                .unwrap_or(self.config.last_provider),
            Some(super::Deferred::Reopen { .. }) => self.config.last_provider,
            None => return,
        };
        let providers = self.orchestration_providers(root);
        if !self.orch.accounts.ready(providers) {
            return;
        }
        match self.orch.deferred.take() {
            Some(super::Deferred::Start {
                chat_id,
                team_id,
                objective,
            }) => self.start_orchestration_run(&chat_id, &team_id, &objective, ctx),
            Some(super::Deferred::Reopen { selected, path }) => {
                self.reopen_saved_run(selected, &path, ctx)
            }
            None => {}
        }
    }
}
