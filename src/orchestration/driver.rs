//! Condutor de uma execução: liga o núcleo, a ponte e as conversas (`ChatSession`). Atende as
//! chamadas da ponte, transforma as ações do núcleo em operações de chat e devolve ao núcleo o
//! fim de cada turno. É o adaptador da seção 3 do plano; roda na thread de quem chama `poll`
//! (a da interface, no app), e a ponte acorda essa thread quando chega uma chamada.
//!
//! Nesta etapa o condutor não tem interface de aprovação: pedidos de aprovação das sessões são
//! negados e contados em `denied_approvals`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;

use super::bridge::{Bridge, Incoming};
use super::clock::SystemClock;
use super::core::{Limits, Orchestrator};
use super::domain::{Actor, AgentInfo, SessionKey, Signal, TaskId, TaskState, ToolError};
use super::journal::{Action, Entry};
use super::mcp::{self, ToolCall};
use super::recovery::DeliveryDecision;
use super::state::RunState;
use super::store::Store;
use crate::chat::backend::Answer;
use crate::chat::session::{ChatSession, Notice, Outgoing};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

/// Cria as conversas que o condutor usa. No app, com a configuração do usuário; nos testes,
/// com adaptadores falsos.
pub trait SessionFactory {
    /// Identidade de conta fornecida pelo CLI oficial. Não aceitar identidade desconhecida.
    fn account(&self, provider: Provider, cwd: &Path) -> anyhow::Result<String> {
        let email = match provider {
            Provider::Claude => crate::sources::account::claude_status(cwd)?.email,
            Provider::Codex => crate::sources::account::codex_status(None, cwd)?.email,
            _ => None,
        };
        email.ok_or_else(|| anyhow::anyhow!("conta indisponível para {}", provider.label()))
    }
    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession>;
    /// Abre uma sessão aplicando overrides opcionais de modelo e esforço definidos no papel.
    fn open_with_overrides(
        &mut self,
        provider: Provider,
        cwd: &Path,
        _model: Option<&str>,
        _effort: Option<&str>,
    ) -> anyhow::Result<ChatSession> {
        self.open(provider, cwd)
    }
}

/// Fim de um turno observado pelo condutor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRecord {
    pub session: SessionKey,
    pub provider: Provider,
    pub effective_model: Option<String>,
    pub effort: Option<String>,
    pub tokens: Option<u64>,
    pub active_ms: u64,
    /// Texto final da resposta, ou o motivo da falha.
    pub outcome: Result<String, String>,
}

/// Chamada recebida pela ponte e o código/motivo do erro, quando recusada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRecord {
    pub session: SessionKey,
    pub tool: &'static str,
    pub error: Option<String>,
    pub error_reason: Option<String>,
}

pub(super) struct Slot {
    pub(super) chat: ChatSession,
    /// Itens da transcrição no começo do turno corrente (a resposta final vem depois deles).
    pub(super) turn_start: usize,
    pub(super) turn_started_at: Option<std::time::Instant>,
}

pub struct Driver<F: SessionFactory> {
    pub(super) orch: Orchestrator<SystemClock>,
    pub(super) store: Option<Store>,
    pub(super) storage_error: Option<String>,
    pub previous: Vec<super::reconcile::Link>,
    pub recovery_summary: String,
    pub(super) bound: HashMap<SessionKey, String>,
    pub(super) bridge: Bridge,
    pub(super) factory: F,
    pub(super) ctx: egui::Context,
    pub(super) slots: HashMap<SessionKey, Slot>,
    pub(super) external_root: bool,
    /// Entregas à raiz externa ainda não enviadas: `(registro da ação, texto)`.
    pub(super) pending_root_deliveries: std::collections::VecDeque<(u64, String)>,
    /// Depois de um envio recusado, a próxima tentativa espera até aqui.
    pub(super) root_delivery_retry_at: Option<std::time::Instant>,
    pub(super) pending_root_interrupt: bool,
    /// Execução encerrada (`shutdown`) ou pausada e fechada (`pause_and_save`).
    pub(super) closed: bool,
    pub(super) team: Option<super::teams::FrozenTeam>,
    pub(super) scheduler: Option<super::scheduler::Scheduler>,
    pub(super) routing_log: Vec<String>,
    pub(super) base_snapshot: Option<super::workspace::BaseSnapshot>,
    pub(super) task_worktrees: HashMap<SessionKey, PathBuf>,
    /// Sessões que não abriram: o envio seguinte falha com este motivo.
    pub(super) open_errors: HashMap<SessionKey, String>,
    pub(super) turns: Vec<TurnRecord>,
    pub(super) calls: Vec<ToolCallRecord>,
    /// Envios recusados na hora (sessão e motivo), para diagnóstico.
    pub send_failures: Vec<(SessionKey, String)>,
    /// Texto acrescentado ao pedido de cada executor (contexto que só ele recebe).
    pub executor_context: Option<String>,
    pub denied_approvals: usize,
    /// Quando `true`, encaminha pedidos de aprovação para a UI em vez de negar automaticamente.
    pub interactive_approvals: bool,
}

impl<F: SessionFactory> Driver<F> {
    /// Abre a conversa raiz com a ponte privada. Nenhum processo sobe antes da primeira mensagem.
    pub fn start(
        mut factory: F,
        root_provider: Provider,
        cwd: PathBuf,
        agents: Vec<AgentInfo>,
        limits: Limits,
        ctx: egui::Context,
    ) -> anyhow::Result<Self> {
        let bridge = Bridge::start()?;
        bridge.set_repaint(ctx.clone());
        let orch = Orchestrator::new(SystemClock::new(), limits, agents, cwd.clone());
        let mut root = factory.open(root_provider, &cwd)?;
        root.private_mcp = vec![bridge.grant(orch.root())];
        let mut slots = HashMap::new();
        slots.insert(
            orch.root(),
            Slot {
                chat: root,
                turn_start: 0,
                turn_started_at: None,
            },
        );
        Ok(Self {
            orch,
            store: None,
            storage_error: None,
            previous: Vec::new(),
            recovery_summary: String::new(),
            bound: HashMap::new(),
            bridge,
            factory,
            ctx,
            slots,
            external_root: false,
            pending_root_deliveries: std::collections::VecDeque::new(),
            root_delivery_retry_at: None,
            pending_root_interrupt: false,
            closed: false,
            team: None,
            scheduler: None,
            routing_log: Vec::new(),
            base_snapshot: None,
            task_worktrees: HashMap::new(),
            open_errors: HashMap::new(),
            turns: Vec::new(),
            calls: Vec::new(),
            send_failures: Vec::new(),
            executor_context: None,
            denied_approvals: 0,
            interactive_approvals: false,
        })
    }

    /// Ativa a gravação antes da primeira mensagem.
    pub fn persist(&mut self, path: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.store.is_none() && self.orch.journal().records().len() == 1,
            "execução já iniciada"
        );
        let provider = self
            .chat(self.root())
            .ok_or_else(|| anyhow::anyhow!("raiz encerrada"))?
            .provider;
        let scope = super::reconcile::Scope::capture(
            &self.factory,
            &self.orch.state.cwd,
            std::iter::once(provider).chain(self.orch.state.agents.iter().map(|a| a.provider)),
        )?;
        self.orch.log(Entry::Scope(scope));
        self.bind(self.root());
        match Store::create(path, provider, self.orch.journal()) {
            Ok(store) => self.store = Some(store),
            Err(error) => {
                self.orch.journal.records.truncate(1);
                self.bound.clear();
                return Err(error);
            }
        }
        Ok(())
    }

    /// Abre uma raiz nova com credencial nova. A fila fica parada até a retomada explícita.
    pub fn reopen(factory: F, path: &Path, ctx: egui::Context) -> anyhow::Result<Self> {
        Self::reopen_with_history(factory, path, ctx, &[])
    }

    pub fn reopen_with_history(
        factory: F,
        path: &Path,
        ctx: egui::Context,
        threads: &[crate::model::Thread],
    ) -> anyhow::Result<Self> {
        let (mut store, provider, journal) = Store::open(path)?;
        let previous = super::reconcile::history(&journal, threads)?;
        let orch = Orchestrator::recover(SystemClock::new(), journal)?;
        let state = &orch.state;
        anyhow::ensure!(state.cwd.is_dir(), "pasta da execução indisponível");
        super::reconcile::scope(orch.journal())
            .ok_or_else(|| anyhow::anyhow!("diário sem identidade de projeto"))?
            .verify(&factory, &state.cwd)?;
        let mut driver = Self::start(
            factory,
            provider,
            state.cwd.clone(),
            state.agents.clone(),
            state.limits.clone(),
            ctx,
        )?;
        store.append(orch.journal())?;
        driver.previous = previous;
        driver.recovery_summary = super::reconcile::summary(orch.journal());
        driver.orch = orch;
        driver.store = Some(store);
        Ok(driver)
    }

    pub fn resume(
        &mut self,
        retry: &[TaskId],
        decision: Option<DeliveryDecision>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.storage_error.is_none() && self.store.is_some(),
            "reabra a execução após corrigir a gravação"
        );
        super::reconcile::scope(self.orch.journal())
            .ok_or_else(|| anyhow::anyhow!("execução sem projeto"))?
            .verify(&self.factory, &self.orch.state.cwd)?;
        self.orch.resume(retry, decision)?;
        self.bind(self.root());
        self.drain();
        if let Some(error) = &self.storage_error {
            anyhow::bail!("{error}");
        }
        Ok(())
    }

    /// Envia o resumo aprovado da sessão anterior para a nova raiz após a retomada.
    pub fn send_recovery_summary(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.orch.paused() && !self.orch.is_canceled(),
            "retome a execução antes de enviar o resumo"
        );
        anyhow::ensure!(self.storage_error.is_none(), "gravação interrompida");
        anyhow::ensure!(
            !self.recovery_summary.trim().is_empty(),
            "nenhum resumo de retomada pendente"
        );
        let root = self.root();
        anyhow::ensure!(
            !self.orch.state.sessions[&root].busy,
            "a sessão raiz está ocupada"
        );
        let text = format!(
            "Retomada de execução interrompida (resumo aprovado pelo usuário):\n\n{}",
            self.recovery_summary
        );
        self.send_user(&text);
        if let Some(error) = &self.storage_error {
            anyhow::bail!("{error}");
        }
        self.recovery_summary.clear();
        Ok(())
    }

    pub fn storage_error(&self) -> Option<&str> {
        self.storage_error.as_deref()
    }

    /// A transição e suas intenções são um lote. Se falhar, só fica visível o último
    /// estado gravado. Nenhuma ação do lote pode sair para uma conversa.
    pub(super) fn checkpoint(&mut self) -> bool {
        if self.storage_error.is_some() {
            return false;
        }
        if let Some(store) = &mut self.store
            && let Err(error) = store.append(self.orch.journal())
        {
            self.orch.outbox.clear();
            self.orch.journal.records.truncate(store.saved);
            self.orch.state =
                RunState::replay(self.orch.journal().records()).expect("diário iniciado");
            self.storage_error = Some(format!(
                "Gravação interrompida ({error}). Corrija o armazenamento e reabra a execução."
            ));
            return false;
        }
        true
    }

    pub fn orchestrator(&self) -> &Orchestrator<SystemClock> {
        &self.orch
    }

    pub fn turns(&self) -> &[TurnRecord] {
        &self.turns
    }

    /// Chamadas recebidas pela ponte, na ordem.
    pub fn calls(&self) -> &[ToolCallRecord] {
        &self.calls
    }

    pub fn root(&self) -> SessionKey {
        self.orch.root()
    }

    /// Conversa de uma sessão ainda aberta.
    pub fn chat(&self, session: SessionKey) -> Option<&ChatSession> {
        self.slots.get(&session).map(|s| &s.chat)
    }

    /// Sessões filhas ainda abertas.
    pub fn open_children(&self) -> usize {
        let root = self.root();
        self.slots.keys().filter(|k| **k != root).count()
    }

    /// Mensagem do usuário na conversa raiz.
    pub fn send_user(&mut self, text: &str) {
        let root = self.root();
        if self.orch.paused()
            || self.orch.is_canceled()
            || self.storage_error.is_some()
            || self.orch.state.sessions[&root].busy
        {
            return;
        }
        if self.store.is_some() {
            self.orch.log(Entry::UserMessage(text.to_owned()));
        }
        self.orch.signal(root, Signal::TurnStarted);
        if !self.checkpoint() {
            return;
        }
        self.send(root, text.to_string());
        self.drain();
    }

    /// Um passo: chamadas da ponte, eventos das conversas, prazos e as ações que resultarem.
    pub fn poll(&mut self) {
        if self.storage_error.is_some() || self.orch.paused() {
            return;
        }
        while let Some(incoming) = self.bridge.try_recv() {
            if self.storage_error.is_some() {
                return;
            }
            self.answer(incoming);
            self.drain();
        }
        let keys: Vec<SessionKey> = self.slots.keys().copied().collect();
        for session in keys {
            if self.storage_error.is_some() {
                return;
            }
            let signals = self.poll_session(session);
            self.bind(session);
            for signal in signals {
                self.orch.signal(session, signal);
            }
            self.drain();
        }
        if self.storage_error.is_some() {
            return;
        }
        self.orch.tick();
        self.drain();
    }

    /// Cancela a execução e encerra todas as conversas, inclusive a raiz.
    pub fn shutdown(&mut self) {
        // Na raiz externa não há slot da raiz: `slots` vazio não quer dizer execução fechada.
        if self.storage_error.is_none() && !self.closed {
            self.orch.cancel_run();
        }
        self.drain();
        self.close_sessions();
        self.pending_root_deliveries.clear();
        self.closed = true;
    }

    /// Fecha sem cancelar. A próxima abertura marca os turnos interrompidos como incertos.
    pub fn pause_and_save(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(self.store.is_some(), "execução sem persistência");
        anyhow::ensure!(self.checkpoint(), "falha ao salvar a execução");
        self.orch.log(Entry::Paused);
        anyhow::ensure!(self.checkpoint(), "falha ao salvar a pausa");
        self.close_sessions();
        self.store = None;
        self.closed = true;
        Ok(())
    }

    fn close_sessions(&mut self) {
        for (session, slot) in self.slots.iter_mut() {
            slot.chat.shutdown();
            self.bridge.revoke(*session);
        }
        self.slots.clear();
    }

    /// Cancelamento pedido pelo usuário (fora da ponte).
    pub fn cancel_task(&mut self, task: TaskId) -> Result<TaskState, ToolError> {
        if self.closed || (!self.external_root && self.slots.is_empty()) {
            return Err(ToolError::Forbidden("execução fechada".into()));
        }
        if self.storage_error.is_some() {
            return Err(ToolError::Forbidden("gravação interrompida".into()));
        }
        let state = self.orch.cancel_task(Actor::User, task);
        self.drain();
        if self.storage_error.is_some() {
            return Err(ToolError::Forbidden("gravação interrompida".into()));
        }
        state
    }

    fn answer(&mut self, incoming: Incoming) {
        let from = incoming.session;
        let tool = match &incoming.call {
            Ok(ToolCall::ListAgents) => "list_agents",
            Ok(ToolCall::Delegate(_)) => "delegate_task",
            Ok(ToolCall::Status(_)) => "get_status",
            Ok(ToolCall::Result(_)) => "get_result",
            Ok(ToolCall::SendMessage { .. }) => "send_message",
            Ok(ToolCall::SubmitResult { .. }) => "submit_result",
            Ok(ToolCall::Cancel(_)) => "cancel_task",
            Err(_) => "invalida",
        };
        let result = match incoming.call.clone() {
            Err(e) => Err(e),
            Ok(ToolCall::ListAgents) => Ok(mcp::agents_json(&self.orch.list_agents(from))),
            Ok(ToolCall::Delegate(mut req)) => {
                match self.apply_delegation_policy(from, &mut req) {
                    Ok(()) => self
                        .orch
                        .delegate(from, req)
                        .map(|r| mcp::receipt_json(&r)),
                    Err(e) => Err(e),
                }
            }
            Ok(ToolCall::Status(task)) | Ok(ToolCall::Result(task)) => self
                .orch
                .status(Actor::Session(from), task)
                .map(|s| mcp::status_json(&s)),
            Ok(ToolCall::SendMessage {
                recipient,
                topic,
                body,
                references,
            }) => {
                if !self.orch.state.sessions.contains_key(&recipient) || recipient == from {
                    Err(ToolError::Forbidden("destinatário não autorizado".into()))
                } else {
                    let _ = self.record_lateral_message(
                        from,
                        recipient,
                        topic.clone(),
                        body,
                        references,
                    );
                    Ok(serde_json::json!({
                        "status": "queued",
                        "recipient": recipient.to_string(),
                        "topic": topic,
                    }))
                }
            }
            Ok(ToolCall::SubmitResult {
                attempt,
                accepted,
                summary,
                ..
            }) => {
                let task_opt = self
                    .orch
                    .state
                    .sessions
                    .get(&from)
                    .and_then(|s| s.task)
                    .and_then(|id| self.orch.state.tasks.get(&id));
                match task_opt {
                    Some(t) if t.attempt == attempt && !t.state.is_final() => {
                        let signal = if accepted {
                            Signal::TurnDone {
                                final_text: summary,
                            }
                        } else {
                            Signal::TurnFailed(summary)
                        };
                        self.orch.signal(from, signal);
                        Ok(serde_json::json!({ "accepted": true, "attempt": attempt.to_string() }))
                    }
                    Some(_) => Err(ToolError::StaleAttempt(format!(
                        "tentativa {attempt} não está ativa"
                    ))),
                    None => Err(ToolError::Forbidden(
                        "sessão não está vinculada a uma tarefa".into(),
                    )),
                }
            }
            Ok(ToolCall::Cancel(task)) => self
                .orch
                .cancel_task(Actor::Session(from), task)
                .map(|state| {
                    serde_json::json!({ "task_id": task.to_string(), "state": mcp::state_json(&state) })
                }),
        };
        let result = if self.checkpoint() {
            result
        } else {
            Err(ToolError::Forbidden("gravação interrompida".into()))
        };
        let code = result.as_ref().err().map(|e| e.code().to_string());
        let error_reason = result.as_ref().err().map(|e| e.message().to_string());
        self.calls.push(ToolCallRecord {
            session: from,
            tool,
            error: code,
            error_reason,
        });
        incoming.respond(result);
    }

    /// Executa as ações pendentes do núcleo até não sobrar nenhuma.
    pub(super) fn drain(&mut self) {
        loop {
            if !self.checkpoint() {
                return;
            }
            let actions = std::mem::take(&mut self.orch.outbox);
            if actions.is_empty() {
                return;
            }
            for (seq, action) in actions {
                if self.perform(seq, action) {
                    self.orch.log(Entry::Confirmed { seq });
                }
                if !self.checkpoint() {
                    return;
                }
            }
        }
    }

    fn bind(&mut self, session: SessionKey) {
        let Some(slot) = self.slots.get(&session) else {
            return;
        };
        let chat = &slot.chat;
        if self.bound.get(&session) != Some(&chat.id) {
            self.bound.insert(session, chat.id.clone());
            self.orch.log(Entry::Bound {
                session,
                id: chat.id.clone(),
                provider: chat.provider,
                account: chat.agy_account.clone(),
            });
        }
    }

    fn perform(&mut self, seq: u64, action: Action) -> bool {
        match action {
            Action::OpenSession {
                session,
                provider,
                cwd,
            } => {
                let effective_cwd = match self.prepare_session_cwd(session, &cwd) {
                    Ok(dir) => dir,
                    Err(e) => {
                        self.open_errors.insert(session, format!("{e:#}"));
                        return false;
                    }
                };
                let (role_model, role_effort) = self.role_overrides_for_session(session);
                match self.factory.open_with_overrides(
                    provider,
                    &effective_cwd,
                    role_model.as_deref(),
                    role_effort.as_deref(),
                ) {
                    Ok(mut chat) => {
                        if self.should_grant_child_bridge(session) {
                            chat.private_mcp = vec![self.bridge.grant(session)];
                        }
                        self.slots.insert(
                            session,
                            Slot {
                                chat,
                                turn_start: 0,
                                turn_started_at: None,
                            },
                        );
                        self.bind(session);
                    }
                    Err(e) => {
                        self.open_errors.insert(session, format!("{e:#}"));
                        return false;
                    }
                }
            }
            Action::SendTask { session, text, .. } => {
                let text = match &self.executor_context {
                    Some(extra) => format!("{text}\n\n{extra}"),
                    None => text,
                };
                return self.send(session, text);
            }
            Action::Deliver { session, text, .. } => {
                if self.external_root && session == self.root() {
                    // Só confirma quando a conversa visível começar o turno
                    // (`confirm_root_delivery`).
                    self.pending_root_deliveries.push_back((seq, text));
                    return false;
                }
                return self.send(session, text);
            }
            Action::Interrupt { session } => {
                if self.external_root && session == self.root() {
                    self.pending_root_interrupt = true;
                } else if let Some(slot) = self.slots.get_mut(&session) {
                    slot.chat.interrupt();
                }
            }
            Action::CloseSession { session } => {
                if let Some(mut slot) = self.slots.remove(&session) {
                    slot.chat.shutdown();
                }
                self.bridge.revoke(session);
                self.open_errors.remove(&session);
            }
        }
        true
    }

    /// Começa um turno; recusa imediata vira `SendFailed` no núcleo.
    fn send(&mut self, session: SessionKey, text: String) -> bool {
        let Some(slot) = self.slots.get_mut(&session) else {
            let reason = self
                .open_errors
                .get(&session)
                .cloned()
                .unwrap_or_else(|| "sessão não está aberta".into());
            self.orch.signal(session, Signal::SendFailed(reason));
            return false;
        };
        slot.turn_start = slot.chat.items().len();
        slot.turn_started_at = Some(std::time::Instant::now());
        let msg = Outgoing {
            text,
            ..Default::default()
        };
        let queued = slot.chat.queue.len();
        slot.chat.send(msg, &self.ctx);
        if slot.chat.queue.len() > queued {
            // A conversa ainda se via ocupada (turno ou envio sem confirmação) e enfileirou a
            // mensagem. O núcleo é quem ordena os turnos: não deixa a mensagem presa na fila.
            slot.chat.queue.pop_back();
            let reason = "a conversa ainda estava ocupada".to_string();
            self.send_failures.push((session, reason.clone()));
            self.orch.signal(session, Signal::SendFailed(reason));
            return false;
        }
        if !slot.chat.running {
            // Codex guarda a mensagem para "Tentar novamente"; aqui quem decide é o núcleo.
            slot.chat.pending_send = None;
            let reason = slot
                .chat
                .error
                .take()
                .unwrap_or_else(|| "envio recusado".into());
            self.send_failures.push((session, reason.clone()));
            self.orch.signal(session, Signal::SendFailed(reason));
            return false;
        }
        true
    }

    fn poll_session(&mut self, session: SessionKey) -> Vec<Signal> {
        let Some(slot) = self.slots.get_mut(&session) else {
            return Vec::new();
        };
        let mut signals = Vec::new();
        for notice in slot.chat.poll(&self.ctx) {
            match notice {
                Notice::NeedsApproval(_) => {
                    if !self.interactive_approvals {
                        while !slot.chat.approvals.is_empty() {
                            slot.chat.approvals[0].reason =
                                "Esta execução da orquestração não aceita aprovações.".into();
                            slot.chat.answer(0, Answer::Deny, &self.ctx);
                            self.denied_approvals += 1;
                        }
                    }
                }
                Notice::TurnDone { failed } => {
                    let outcome = if failed {
                        Err(slot
                            .chat
                            .error
                            .clone()
                            .unwrap_or_else(|| "o turno falhou".into()))
                    } else {
                        Ok(final_text(
                            &slot.chat.items()[slot.turn_start.min(slot.chat.items().len())..],
                        ))
                    };
                    let active_ms = slot
                        .turn_started_at
                        .take()
                        .map(|t| t.elapsed().as_millis() as u64)
                        .unwrap_or(0);
                    let effective_model = slot
                        .chat
                        .active_model
                        .clone()
                        .or_else(|| slot.chat.model.clone());
                    let effort = slot.chat.effort.clone();
                    let tokens = slot.chat.context.map(|(used, _)| used);
                    self.turns.push(TurnRecord {
                        session,
                        provider: slot.chat.provider,
                        effective_model,
                        effort,
                        tokens,
                        active_ms,
                        outcome: outcome.clone(),
                    });
                    signals.push(match outcome {
                        Ok(final_text) => Signal::TurnDone { final_text },
                        Err(e) => Signal::TurnFailed(e),
                    });
                }
                _ => {}
            }
        }
        signals
    }
}

/// Última resposta em texto do turno.
fn final_text(items: &[Item]) -> String {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            Item::Assistant { text } => Some(text.trim().to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
impl<F: SessionFactory> Driver<F> {
    pub(super) fn fail_writes(&self) {
        self.store
            .as_ref()
            .unwrap()
            .db
            .execute_batch("PRAGMA query_only=ON")
            .unwrap();
    }
}
