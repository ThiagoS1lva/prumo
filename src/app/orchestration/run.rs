//! Ciclo de vida de execuções ao vivo do Modo Orquestração no `PrumoApp`.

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

use super::{AppSessionFactory, LiveRun, now_ms};
use crate::app::PrumoApp;

/// Executores em turno ao mesmo tempo no app inteiro (cada um é um processo de CLI).
const APP_SLOTS: usize = 4;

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
        // As contas entram na identidade da execução: sem elas a execução cairia para memória.
        // A leitura roda em segundo plano; o início continua sozinho quando ela terminar.
        let providers = self.orchestration_providers(root_provider);
        if !self.orch.accounts.ready(providers.iter().copied()) {
            self.orch.accounts.request_all(providers, &cwd, ctx);
            self.orch.last_error = None;
            self.orch.deferred = Some(super::Deferred::Start {
                chat_id: chat_id.to_string(),
                team_id: team_id.to_string(),
                objective: objective.to_string(),
            });
            return;
        }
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
        let limits = Limits::from_team(&frozen.limits, APP_SLOTS);
        let base_snapshot = crate::orchestration::workspace::inspect_base(&cwd).ok();
        // Decisões aprovadas do projeto: entram no pedido do coordenador e no de cada executor.
        // Os arquivos alterados são os desta pasta (não os de outra execução aberta).
        let memory_note = match &self.orch.memory {
            Some(store) => {
                let dirty = base_snapshot
                    .as_ref()
                    .map(|b| b.dirty_files.iter().cloned().collect())
                    .unwrap_or_default();
                store
                    .lookup_reusable(&MemoryStore::project_identity(&cwd), &dirty, now_ms())
                    .map(|lookup| crate::orchestration::memory::prompt_section(&lookup))
                    .map_err(|e| format!("Memória do projeto indisponível ({e:#})"))
            }
            None => Ok(None),
        };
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
        // Execução anterior desta conversa (já terminada): encerra antes de abrir a nova.
        if let Some(mut old) = self.orch.live.remove(chat_id) {
            old.driver.revoke_root_bridge();
            if old.persisted {
                let _ = old.driver.pause_and_save();
            } else {
                old.driver.shutdown();
            }
        }
        let factory = self.session_factory();
        match Driver::start_external_root(factory, cwd, agents.clone(), limits, ctx.clone()) {
            Ok((mut driver, grant)) => {
                driver.attach_team(frozen.clone());
                driver.executor_context = memory_note.as_ref().ok().cloned().flatten();
                if let Some(base) = base_snapshot {
                    driver.enable_worktrees(base.clone());
                    let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
                    ds.base = Some(base);
                }
                let mut db_path = None;
                let mut persisted = false;
                let mut notice = memory_note.as_ref().err().cloned();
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
                let initial_prompt = frozen.coordinator_kickoff_with_memory(
                    &agents,
                    &user_context,
                    memory_note.as_ref().ok().and_then(|m| m.as_deref()),
                );
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    // Se o processo já estava aberto antes de armar a orquestração, reinicia só o
                    // backend para injetar a ponte privada na mesma conversa sem criar chat novo.
                    // Também com um token velho de outra execução: o processo só lê a
                    // configuração da ponte ao subir.
                    if chat.uses_working_directory() {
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
                        team: frozen,
                        root_provider,
                        run_tag: super::run_tag(db_path.as_deref()),
                        db_path,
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
                let mut fresh = Vec::new();
                let project_id = MemoryStore::project_identity(&run.team.project);
                for (idx, turn) in run.driver.turns()[run.turns_recorded..].iter().enumerate() {
                    let seq = run.turns_recorded + idx + 1;
                    let metric = AttemptMetric {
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
                        wait_ms: turn.wait_ms,
                        active_ms: turn.active_ms,
                        approvals: run.driver.denied_approvals as u32,
                        tokens: turn.tokens,
                        equivalent_cost_usd: None,
                        measurement_source: "local".into(),
                        already_included_in_parent: false,
                        failed: turn.outcome.is_err(),
                        corrections: 0,
                        accepted_first_review: None,
                        timestamp_ms: now_ms(),
                    };
                    if self.orch.metrics.record(metric.clone()) {
                        fresh.push(metric);
                    }
                }
                run.turns_recorded = new_turns;
                if let Some(path) = &self.orch.metrics_path
                    && let Err(e) =
                        crate::orchestration::metrics::MetricsLedger::append(path, &fresh)
                {
                    run.notice = Some(format!("Métricas não gravadas ({e})"));
                }
            }
            let bound_children = run.driver.bound_children();
            let mut links_dirty = false;
            let run_tag = run.run_tag.clone();
            for mut child in bound_children {
                child.run = run_tag.clone();
                links_dirty |= self.orch.links.record_child(&chat_id, child);
            }
            if links_dirty
                && let Some(path) = self.orch.links_path.as_deref()
                && let Err(e) = self.orch.links.save(path)
            {
                run.notice = Some(format!("{e:#}"));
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

    pub(super) fn session_factory(&self) -> AppSessionFactory {
        AppSessionFactory::new(
            self.config.clone(),
            self.opencode_executable.clone(),
            self.orch.accounts.clone(),
        )
    }

    /// Raiz e agentes disponíveis, cujas contas a execução registra.
    pub(super) fn orchestration_providers(&self, root: Provider) -> Vec<Provider> {
        std::iter::once(root)
            .chain(
                Provider::chat_providers(self.opencode_executable.is_some())
                    .iter()
                    .copied(),
            )
            .collect()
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
        if let Some(q) = self.orch.queued_root_messages.remove(old_id) {
            self.orch.queued_root_messages.insert(new_id.to_string(), q);
        }
        if self.orch.metrics.rekey_run(old_id, new_id)
            && let Some(path) = &self.orch.metrics_path
        {
            let _ = self.orch.metrics.save(path);
        }
        for cmd in &mut self.orch.pending {
            let run_id = cmd.run_id_mut();
            if run_id == old_id {
                *run_id = new_id.to_string();
            }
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
    /// respondendo a uma pergunta do coordenador no compositor principal). Se a mensagem só
    /// entrou na fila da conversa ocupada, o aviso espera o turno dela começar.
    pub(in crate::app) fn notify_orchestration_root_user_message(
        &mut self,
        id: &str,
        text: &str,
        queued: bool,
    ) {
        if !self.orch.live.contains_key(id) {
            return;
        }
        if queued {
            self.orch
                .queued_root_messages
                .entry(id.to_string())
                .or_default()
                .push_back(text.to_string());
        } else if let Some(run) = self.orch.live.get_mut(id) {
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
        run.driver
            .notify_external_root_turn_done(chat.provider, model, effort, outcome);
        // A conversa já começou a próxima mensagem da fila (no mesmo `poll`): agora ela conta.
        if chat.running
            && let Some(text) = self
                .orch
                .queued_root_messages
                .get_mut(id)
                .and_then(|q| q.pop_front())
            && let Some(run) = self.orch.live.get_mut(id)
        {
            run.driver.notify_external_root_turn_started(Some(&text));
        }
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
