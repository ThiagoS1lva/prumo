//! Ciclo de vida de execuções ao vivo do Modo Orquestração no `PrumoApp`.

use std::path::Path;

use eframe::egui;

use crate::chat::session::Outgoing;
use crate::model::Provider;
use crate::orchestration::core::Limits;
use crate::orchestration::domain::AgentInfo;
use crate::orchestration::driver::Driver;
use crate::orchestration::memory::MemoryStore;
use crate::orchestration::metrics::AttemptMetric;
use crate::orchestration::projection::{ApprovalView, RunStatus};
use crate::orchestration::recovery::DeliveryDecision;
use crate::orchestration::store;
use crate::orchestration::teams::TeamLimits;
use crate::sources::claude_transcript::Item;
use crate::ui::side_pane::SidePane;

use super::{AppSessionFactory, LiveRun, RecoveryChoices};
use crate::app::PrumoApp;

impl PrumoApp {
    /// Inicia uma execução real de orquestração reutilizando a conversa já aberta (`chat_id`)
    /// como raiz: preserva o provider/modelo/esforço escolhidos no compositor, não cria chat
    /// duplicado e exibe respostas/perguntas do coordenador ao vivo na transcrição principal.
    pub(crate) fn start_orchestration_run(
        &mut self,
        chat_id: &str,
        team_id: &str,
        objective: &str,
        ctx: &egui::Context,
    ) {
        let objective = objective.trim();
        if objective.is_empty() {
            self.orch.last_error = Some(
                self.config
                    .language
                    .t(
                        "Digite o objetivo antes de iniciar a orquestração.",
                        "Enter an objective before starting orchestration.",
                    )
                    .into(),
            );
            return;
        }
        // Garante que a sessão visível desta conversa exista e reutiliza-a como raiz.
        self.ensure_chat(chat_id);
        let (root_provider, cwd, root_account, real_chat_id) = match self.chats.get(chat_id) {
            Some(c) => (
                c.provider,
                c.cwd.clone(),
                c.agy_account.clone(),
                c.id.clone(),
            ),
            None => (
                self.config.last_provider,
                self.active_cwd(chat_id)
                    .or_else(|| self.current_working_directory())
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
                self.config.agy_default_account.clone(),
                chat_id.to_string(),
            ),
        };
        let Some(template) = self
            .orch
            .teams
            .get(team_id)
            .or_else(|| self.orch.teams.default_for(&cwd))
            .cloned()
        else {
            self.orch.last_error = Some("Nenhuma equipe ativa encontrada.".into());
            return;
        };
        let frozen = template.freeze(&cwd, &TeamLimits::app_ceiling());
        let agents: Vec<AgentInfo> = Provider::chat_providers(self.opencode_executable.is_some())
            .iter()
            .map(|&provider| AgentInfo {
                provider,
                model: self.model_for_provider(provider),
            })
            .collect();
        let limits = Limits {
            max_tasks: frozen.limits.max_tasks,
            default_deadline_ms: frozen.limits.active_budget_ms,
        };
        let base_snapshot = crate::orchestration::workspace::inspect_base(&cwd).ok();
        // Aplica overrides explícitos do papel Coordenação diretamente no chat aberto (mantendo o
        // modelo/esforço escolhidos pelo usuário no compositor quando o papel não fixar override).
        if let Some(coord) = frozen.coordinator()
            && (coord.preferred_model.is_some() || coord.preferred_effort.is_some())
            && let Some(chat) = self.chats.get_mut(chat_id)
        {
            let m = coord.preferred_model.clone().or_else(|| chat.model.clone());
            let e = coord
                .preferred_effort
                .clone()
                .or_else(|| chat.effort.clone());
            chat.set_model_effort(m, e);
        }
        let factory = AppSessionFactory::new(self.config.clone(), self.opencode_executable.clone());
        match Driver::start_external_root(factory, cwd, agents.clone(), limits, ctx.clone()) {
            Ok((mut driver, grant)) => {
                let root_acc_label = root_account
                    .clone()
                    .or_else(|| self.config.agy_default_account.clone())
                    .unwrap_or_else(|| "padrao".into());
                driver.attach_team(frozen.clone(), root_acc_label);
                if let Some(base) = base_snapshot {
                    driver.enable_worktrees(base.clone());
                    let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
                    ds.base = Some(base);
                }
                let mut db_path = None;
                let mut persisted = false;
                let mut notice = None;
                if let Ok(path) = store::new_path() {
                    match driver.persist_external(&path, root_provider, &real_chat_id, root_account)
                    {
                        Ok(()) => {
                            db_path = Some(path);
                            persisted = true;
                        }
                        Err(e) => {
                            notice = Some(format!("Execução em memória ({e})"));
                        }
                    }
                }
                let draft = self
                    .orch
                    .draft_objective
                    .get(chat_id)
                    .cloned()
                    .unwrap_or_default();
                let source = match draft.kind {
                    super::LaunchSourceKind::Objective => {
                        crate::orchestration::github_flow::RunSource::Objective(
                            objective.to_string(),
                        )
                    }
                    super::LaunchSourceKind::Issue => {
                        let num = draft.number.trim().parse::<u64>().unwrap_or(0);
                        let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
                        ds.publish.issue_ref = (num > 0).then_some(num);
                        crate::orchestration::github_flow::RunSource::Issue {
                            repo: "local".into(),
                            number: num,
                            title: objective.to_string(),
                            body: String::new(),
                            revision: driver
                                .base_snapshot()
                                .map(|b| b.base_rev.clone())
                                .unwrap_or_else(|| "HEAD".into()),
                            read_at_ms: 0,
                        }
                    }
                    super::LaunchSourceKind::PullRequest => {
                        let num = draft.number.trim().parse::<u64>().unwrap_or(0);
                        crate::orchestration::github_flow::RunSource::PullRequest {
                            repo: "local".into(),
                            number: num,
                            title: objective.to_string(),
                            body: String::new(),
                            head_branch: "pr".into(),
                            base_branch: "main".into(),
                            revision: driver
                                .base_snapshot()
                                .map(|b| b.base_rev.clone())
                                .unwrap_or_else(|| "HEAD".into()),
                            read_at_ms: 0,
                        }
                    }
                };
                let user_context = crate::orchestration::github_flow::untrusted_context(&source);
                let initial_prompt = frozen.coordinator_kickoff(&agents, &user_context);
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    // Se o processo já estava aberto antes de armar a orquestração, reinicia só o
                    // backend para injetar a ponte privada na mesma conversa sem criar chat novo.
                    if chat.uses_working_directory() && chat.private_mcp.is_empty() {
                        chat.shutdown();
                    }
                    chat.private_mcp = vec![grant];
                    chat.send(
                        Outgoing {
                            text: initial_prompt.clone(),
                            display_text: Some(objective.to_string()),
                            ..Default::default()
                        },
                        ctx,
                    );
                }
                driver.notify_external_root_turn_started(Some(&initial_prompt));
                let view = driver.view(chat_id, &frozen.team_name, root_provider, Vec::new());
                self.orch.views.insert(chat_id.to_string(), view);
                self.orch.live.insert(
                    chat_id.to_string(),
                    LiveRun {
                        driver,
                        db_path,
                        team: frozen,
                        root_provider,
                        persisted,
                        turns_recorded: 0,
                        notice,
                    },
                );
                self.orch.armed.remove(chat_id);
                self.orch.draft_objective.remove(chat_id);
                self.orch.last_error = None;
                self.side_pane = Some(SidePane::Orchestration);
                ctx.request_repaint();
            }
            Err(e) => {
                self.orch.last_error = Some(format!("{e:#}"));
            }
        }
    }

    pub(super) fn model_for_provider(&self, provider: Provider) -> Option<String> {
        match provider {
            Provider::Claude => self.config.model.clone(),
            Provider::Codex => self.config.codex_model.clone(),
            Provider::Antigravity => self.config.agy_model.clone(),
            Provider::Opencode => self.config.opencode_model.clone(),
        }
    }

    /// Atualiza todas as execuções de orquestração ao vivo a cada quadro e sincroniza métricas.
    pub(in crate::app) fn poll_orchestration(&mut self, ctx: &egui::Context) {
        if self.orch.live.is_empty() {
            return;
        }
        let mut any_active = false;
        let ids: Vec<String> = self.orch.live.keys().cloned().collect();
        for chat_id in ids {
            let Some(run) = self.orch.live.get_mut(&chat_id) else {
                continue;
            };
            run.driver.poll();
            if run.driver.take_root_interrupt()
                && let Some(chat) = self.chats.get_mut(&chat_id)
            {
                chat.interrupt();
            }
            if let Some((seq, text)) = run.driver.pop_root_delivery() {
                self.deliver_to_root(&chat_id, seq, text, ctx);
            }
            let Some(run) = self.orch.live.get_mut(&chat_id) else {
                continue;
            };
            let new_turns = run.driver.turns().len();
            if new_turns > run.turns_recorded {
                let project_id = MemoryStore::project_identity(&run.team.project);
                for (idx, turn) in run.driver.turns()[run.turns_recorded..].iter().enumerate() {
                    let seq = run.turns_recorded + idx + 1;
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    self.orch.metrics.record(AttemptMetric {
                        event_id: format!("{chat_id}:turn:{seq}"),
                        run_id: chat_id.clone(),
                        project_id: project_id.clone(),
                        team_id: run.team.team_id.clone(),
                        provider: turn.provider,
                        effective_model: turn
                            .effective_model
                            .clone()
                            .unwrap_or_else(|| "padrao".into()),
                        effort: turn.effort.clone(),
                        role: if turn.session == run.driver.root() {
                            "coordenacao".into()
                        } else {
                            "executor".into()
                        },
                        task_class: "orquestracao".into(),
                        wait_ms: 0,
                        active_ms: turn.active_ms,
                        approvals: run.driver.denied_approvals as u32,
                        tokens: turn.tokens,
                        equivalent_cost_usd: None,
                        measurement_source: "local".into(),
                        already_included_in_parent: false,
                        failed: turn.outcome.is_err(),
                        corrections: 0,
                        accepted_first_review: None,
                        timestamp_ms: now_ms,
                    });
                }
                run.turns_recorded = new_turns;
            }
            let bound_children = run.driver.bound_children();
            let mut links_dirty = false;
            for child in bound_children {
                links_dirty |= self.orch.links.record_child(&chat_id, child);
            }
            if links_dirty && let Some(path) = self.orch.links_path.as_deref() {
                let _ = self.orch.links.save(path);
            }
            let approvals: Vec<ApprovalView> = run.driver.pending_approvals(&chat_id);
            let view = run
                .driver
                .view(&chat_id, &run.team.team_name, run.root_provider, approvals);
            if matches!(
                view.status,
                RunStatus::Active | RunStatus::NeedsIntervention
            ) {
                any_active = true;
            }
            self.orch.views.insert(chat_id, view);
        }
        if any_active {
            ctx.request_repaint();
        }
    }

    /// Entrega os resultados à conversa raiz visível. A ação só é confirmada no diário quando o
    /// turno de fato começa; conversa ocupada devolve à fila, e envio recusado (ou conversa
    /// que não abre) volta com espera e aviso, sem travar a raiz.
    fn deliver_to_root(&mut self, chat_id: &str, seq: u64, text: String, ctx: &egui::Context) {
        if !self.chats.contains_key(chat_id) {
            self.ensure_chat(chat_id);
        }
        let lang = self.config.language;
        let sent = match self.chats.get_mut(chat_id) {
            None => Err(lang
                .t(
                    "a conversa do coordenador não está aberta",
                    "the coordinator chat is not open",
                )
                .to_string()),
            Some(chat)
                if chat.running || chat.pending_send.is_some() || !chat.approvals.is_empty() =>
            {
                if let Some(run) = self.orch.live.get_mut(chat_id) {
                    run.driver.requeue_root_delivery(seq, text);
                }
                return;
            }
            Some(chat) => {
                chat.send(
                    Outgoing {
                        text: text.clone(),
                        ..Default::default()
                    },
                    ctx,
                );
                if chat.running {
                    Ok(())
                } else {
                    Err(chat
                        .error
                        .clone()
                        .unwrap_or_else(|| lang.t("envio recusado", "send refused").to_string()))
                }
            }
        };
        let Some(run) = self.orch.live.get_mut(chat_id) else {
            return;
        };
        match sent {
            Ok(()) => {
                run.driver.confirm_root_delivery(seq);
                run.notice = None;
            }
            Err(reason) => {
                run.notice = Some(format!(
                    "{} {reason}",
                    lang.t(
                        "Entrega ao coordenador adiada:",
                        "Delivery to the coordinator postponed:"
                    )
                ));
                run.driver.fail_root_delivery(seq, text, reason);
                ctx.request_repaint_after(std::time::Duration::from_secs(5));
            }
        }
    }

    /// Reabre uma execução `.sqlite` salva em disco, pausada, com a raiz na conversa visível:
    /// a do diário, se ainda existir, ou a selecionada (do mesmo projeto). Recusa sem conversa
    /// ou quando a conversa já tem execução ativa. Equipe e base vêm do próprio `.sqlite`.
    pub(super) fn reopen_saved_run(
        &mut self,
        selected: Option<String>,
        path: &Path,
        ctx: &egui::Context,
    ) {
        let lang = self.config.language;
        let factory = AppSessionFactory::new(self.config.clone(), self.opencode_executable.clone());
        let (mut driver, grant) =
            match Driver::reopen_external(factory, path, ctx.clone(), &self.threads) {
                Ok(pair) => pair,
                Err(e) => {
                    self.orch.last_error = Some(format!("{e:#}"));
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
            self.orch.last_error = Some(
                lang.t(
                    "Selecione a conversa do projeto onde reabrir a execução.",
                    "Select the project conversation where the run should reopen.",
                )
                .into(),
            );
            return;
        };
        if self.orch.live.contains_key(&chat_id) {
            self.orch.last_error = Some(
                lang.t(
                    "Essa conversa já tem uma execução ativa.",
                    "That conversation already has an active run.",
                )
                .into(),
            );
            return;
        }
        self.ensure_chat(&chat_id);
        let same_project = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let Some(chat) = self
            .chats
            .get_mut(&chat_id)
            .filter(|c| same_project(&c.cwd, driver.cwd()))
        else {
            self.orch.last_error = Some(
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
        let root_acc = root_account
            .or_else(|| self.config.agy_default_account.clone())
            .unwrap_or_else(|| "padrao".into());
        driver.attach_team(team.clone(), root_acc);
        if let Some(base) = driver.base_snapshot().cloned() {
            self.orch.delivery.entry(chat_id.clone()).or_default().base = Some(base);
        }
        let approvals = driver.pending_approvals(&chat_id);
        let view = driver.view(&chat_id, &team.team_name, root_provider, approvals);
        self.orch.views.insert(chat_id.clone(), view);
        self.orch
            .recovery_choices
            .insert(chat_id.clone(), RecoveryChoices::default());
        self.orch.live.insert(
            chat_id,
            LiveRun {
                driver,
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
        self.orch.last_error = None;
        self.side_pane = Some(SidePane::Orchestration);
        ctx.request_repaint();
    }

    /// Aplica as escolhas explícitas do usuário para tarefas/entregas incertas e retoma a fila.
    pub(super) fn confirm_recovery_resume(&mut self, chat_id: &str) {
        let choices = self
            .orch
            .recovery_choices
            .get(chat_id)
            .cloned()
            .unwrap_or_default();
        let Some(run) = self.orch.live.get_mut(chat_id) else {
            return;
        };
        let uncertain = run.driver.orchestrator().uncertain_tasks();
        let mut retry = Vec::new();
        for tid in uncertain {
            if choices.retry_tasks.contains(&tid) {
                retry.push(tid);
            } else {
                let _ = run.driver.cancel_task(tid);
            }
        }
        let decision = run.driver.orchestrator().uncertain_delivery().map(|_| {
            if choices.redeliver {
                DeliveryDecision::Redeliver
            } else {
                DeliveryDecision::Dismiss
            }
        });
        match run.driver.resume(&retry, decision) {
            Ok(()) => {
                run.notice = None;
                self.orch.recovery_choices.remove(chat_id);
                self.orch.last_error = None;
                let approvals = run.driver.pending_approvals(chat_id);
                let view =
                    run.driver
                        .view(chat_id, &run.team.team_name, run.root_provider, approvals);
                self.orch.views.insert(chat_id.to_string(), view);
            }
            Err(e) => {
                self.orch.last_error = Some(format!("{e:#}"));
            }
        }
    }

    /// Reindexa todos os mapas de orquestração quando o provider (ex.: ACP) atribui o ID real da
    /// conversa após o primeiro turno.
    pub(in crate::app) fn rekey_orchestration(&mut self, old_id: &str, new_id: &str) {
        if old_id == new_id {
            return;
        }
        if let Some(mut run) = self.orch.live.remove(old_id) {
            if let Some(chat) = self.chats.get(new_id) {
                run.driver.notify_external_root_bound(
                    new_id,
                    chat.provider,
                    chat.agy_account.clone(),
                );
            }
            self.orch.live.insert(new_id.to_string(), run);
        }
        if let Some(mut view) = self.orch.views.remove(old_id) {
            view.run_id = new_id.to_string();
            for ap in &mut view.approvals {
                ap.run_id = new_id.to_string();
            }
            self.orch.views.insert(new_id.to_string(), view);
        }
        if let Some(st) = self.orch.ui_state.remove(old_id) {
            self.orch.ui_state.insert(new_id.to_string(), st);
        }
        if let Some(d) = self.orch.delivery.remove(old_id) {
            self.orch.delivery.insert(new_id.to_string(), d);
        }
        if let Some(a) = self.orch.armed.remove(old_id) {
            self.orch.armed.insert(new_id.to_string(), a);
        }
        if let Some(o) = self.orch.draft_objective.remove(old_id) {
            self.orch.draft_objective.insert(new_id.to_string(), o);
        }
        if let Some(rc) = self.orch.recovery_choices.remove(old_id) {
            self.orch.recovery_choices.insert(new_id.to_string(), rc);
        }
        if self.orch.links.rekey_root(old_id, new_id)
            && let Some(path) = self.orch.links_path.as_deref()
        {
            let _ = self.orch.links.save(path);
        }
        if self.orch.expanded_groups.remove(old_id) {
            self.orch.expanded_groups.insert(new_id.to_string());
        }
        if let Some((rid, _)) = &mut self.orch.inspecting_task
            && rid == old_id
        {
            *rid = new_id.to_string();
        }
    }

    /// Notifica o `Driver` quando o usuário envia uma nova mensagem na conversa raiz (ex.:
    /// respondendo a uma pergunta do coordenador no compositor principal).
    pub(in crate::app) fn notify_orchestration_root_user_message(&mut self, id: &str, text: &str) {
        if let Some(run) = self.orch.live.get_mut(id) {
            run.driver.notify_external_root_turn_started(Some(text));
        }
    }

    /// Notifica o `Driver` quando a conversa raiz externa termina um turno em `poll_chats`.
    pub(in crate::app) fn on_orchestration_root_turn_done(&mut self, id: &str, failed: bool) {
        let Some(run) = self.orch.live.get_mut(id) else {
            return;
        };
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        let outcome = if failed {
            Err(chat
                .error
                .clone()
                .unwrap_or_else(|| "o turno falhou".into()))
        } else {
            let reply = chat
                .items()
                .iter()
                .rev()
                .find_map(|item| match item {
                    Item::Assistant { text } => Some(text.trim().to_string()),
                    _ => None,
                })
                .unwrap_or_default();
            Ok(reply)
        };
        let model = chat.active_model.clone().or_else(|| chat.model.clone());
        let effort = chat.effort.clone();
        let tokens = chat.context.map(|(used, _)| used);
        run.driver
            .notify_external_root_turn_done(chat.provider, model, effort, tokens, 0, outcome);
    }

    /// Pausa e salva execuções persistentes ao encerrar o Prumo.
    pub(in crate::app) fn shutdown_orchestration(&mut self) {
        for (chat_id, run) in self.orch.live.iter_mut() {
            if let Some(chat) = self.chats.get_mut(chat_id) {
                chat.private_mcp.clear();
            }
            run.driver.revoke_root_bridge();
            if run.persisted {
                let _ = run.driver.pause_and_save();
            } else {
                run.driver.shutdown();
            }
        }
        self.orch.live.clear();
    }

    /// A conversa raiz saiu do app (apagada ou recarregada): a execução ligada a ela não pode
    /// seguir com filhas e ponte órfãs. Persistida, pausa e salva (pode ser reaberta); em
    /// memória, cancela. O estado de interface da conversa também sai.
    pub(in crate::app) fn end_orchestration_for_chat(&mut self, chat_id: &str) {
        if let Some(mut run) = self.orch.live.remove(chat_id) {
            run.driver.revoke_root_bridge();
            if run.persisted {
                let _ = run.driver.pause_and_save();
            } else {
                run.driver.shutdown();
            }
        }
        self.orch.views.remove(chat_id);
        self.orch.ui_state.remove(chat_id);
        self.orch.delivery.remove(chat_id);
        self.orch.armed.remove(chat_id);
        self.orch.draft_objective.remove(chat_id);
        self.orch.recovery_choices.remove(chat_id);
        self.orch.expanded_groups.remove(chat_id);
        if self
            .orch
            .inspecting_task
            .as_ref()
            .is_some_and(|(rid, _)| rid == chat_id)
        {
            self.orch.inspecting_task = None;
        }
    }

    /// Execuções com sessões filhas abertas cuja conversa raiz está parada: também contam como
    /// trabalho em andamento (manter a máquina acordada, confirmar ao fechar).
    pub(in crate::app) fn orchestration_runs_working(&self) -> usize {
        self.orch
            .live
            .iter()
            .filter(|(id, run)| {
                run.driver.open_children() > 0
                    && !self
                        .chats
                        .get(id.as_str())
                        .is_some_and(|c| c.running || c.tasks.has_active())
            })
            .count()
    }

    /// Desativa o Modo Orquestração com segurança: pausa e salva execuções persistentes, encerra
    /// execuções em memória (revogando todas as pontes MCP privadas) e preserva histórico/arquivos.
    pub(in crate::app) fn disable_orchestration_safely(&mut self) {
        for (chat_id, run) in self.orch.live.iter_mut() {
            if let Some(chat) = self.chats.get_mut(chat_id) {
                chat.private_mcp.clear();
            }
            run.driver.revoke_root_bridge();
            if run.persisted {
                let _ = run.driver.pause_and_save();
                if let Some(v) = self.orch.views.get_mut(chat_id) {
                    v.status = RunStatus::Paused;
                }
            } else {
                run.driver.shutdown();
                if let Some(v) = self.orch.views.get_mut(chat_id) {
                    v.status = RunStatus::Canceled;
                }
            }
        }
        self.orch.live.clear();
        self.orch.armed.clear();
        self.orch.draft_objective.clear();
        self.orch.pending.clear();
        if self.side_pane == Some(SidePane::Orchestration) {
            self.side_pane = None;
        }
    }
}
