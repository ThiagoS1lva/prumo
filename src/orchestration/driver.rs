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
use super::state::RunState;
use super::store::Store;
use crate::chat::backend::Answer;
use crate::chat::session::{ChatSession, Notice, Outgoing};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

/// Conta de um provider vista pela política, sem esperar processo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStatus {
    Known(String),
    /// Leitura ainda em andamento: não exclui o destino.
    Pending,
    /// Sem login ou sem identidade: o destino é excluído.
    Unavailable(String),
}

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
    /// Conta para a política de roteamento; no app vem de um cache e nunca bloqueia.
    fn account_status(&self, provider: Provider, cwd: &Path) -> AccountStatus {
        match self.account(provider, cwd) {
            Ok(account) => AccountStatus::Known(account),
            Err(e) => AccountStatus::Unavailable(format!("{e:#}")),
        }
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
    /// Identidade do turno, independente da troca de ID da conversa e do contador local.
    pub event_id: String,
    pub session: SessionKey,
    pub provider: Provider,
    pub effective_model: Option<String>,
    pub effort: Option<String>,
    /// Tokens gastos no turno, quando o provider informa (o tamanho do contexto não serve).
    pub tokens: Option<u64>,
    pub active_ms: u64,
    /// Espera na fila antes do primeiro turno da tentativa (0 nos demais turnos e na raiz).
    pub wait_ms: u64,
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
    /// Total de tokens da conversa no começo do turno (`None`: desconhecido).
    pub(super) tokens_at_start: Option<u64>,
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
    pub(super) routing_log: Vec<String>,
    pub(super) base_snapshot: Option<super::workspace::BaseSnapshot>,
    pub(super) pool: super::pool::Pool,
    pub(super) task_worktrees: HashMap<SessionKey, PathBuf>,
    /// Sessões de tarefa esperando a worktree (criada em thread).
    pub(super) preparing: HashMap<SessionKey, super::driver_open::Preparing>,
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
    /// Subagentes em Acesso total: pedidos de permissão que ainda chegarem (OpenCode, que não
    /// tem esse modo) são aprovados sem passar pelo usuário. Perguntas e planos continuam na UI.
    pub full_access: bool,
    /// Começo do turno corrente da raiz externa (o turno roda na conversa visível).
    pub(super) root_turn_started_at: Option<std::time::Instant>,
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
        root.private_mcp = vec![bridge.grant_tools(orch.root(), &mcp::ROOT_TOOLS)];
        let mut slots = HashMap::new();
        slots.insert(
            orch.root(),
            Slot {
                chat: root,
                turn_start: 0,
                turn_started_at: None,
                tokens_at_start: None,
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
            routing_log: Vec::new(),
            base_snapshot: None,
            pool: Default::default(),
            task_worktrees: HashMap::new(),
            preparing: HashMap::new(),
            open_errors: HashMap::new(),
            turns: Vec::new(),
            calls: Vec::new(),
            send_failures: Vec::new(),
            executor_context: None,
            denied_approvals: 0,
            interactive_approvals: false,
            full_access: false,
            root_turn_started_at: None,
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
        self.finish_persist()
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
        self.slots.keys().filter(|k| **k != root).count() + self.preparing.len()
    }

    /// Mensagem do usuário na conversa raiz.
    pub fn send_user(&mut self, text: &str) {
        let root = self.root();
        if self.orch.paused()
            || self.orch.budget_spent()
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
        if self.preparing.is_empty() {
            self.pool.clean_idle();
        }
        if self.storage_error.is_some() || self.orch.paused() {
            return;
        }
        if !self.orch.is_canceled() && self.orch.budget_spent() {
            self.orch.tick();
            self.drain();
            self.pending_root_deliveries.clear();
        }
        while let Some(incoming) = self.bridge.try_recv() {
            if self.storage_error.is_some() {
                return;
            }
            self.answer(incoming);
            self.drain();
        }
        self.poll_preparing();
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

    pub(super) fn close_sessions(&mut self) {
        let waiting: Vec<SessionKey> = self.preparing.keys().copied().collect();
        for session in waiting {
            self.discard_preparing(session, "execução encerrada");
        }
        for (session, slot) in self.slots.iter_mut() {
            slot.chat.shutdown();
            self.bridge.revoke(*session);
        }
        self.slots.clear();
        self.finish_all_worktrees();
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
            Ok(ToolCall::Cancel { .. }) => "cancel_task",
            Err(_) => "invalida",
        };
        let result = match incoming.call.clone() {
            Err(e) => Err(e),
            Ok(ToolCall::ListAgents) => Ok(mcp::agents_json(&self.orch.list_agents(from))),
            Ok(ToolCall::Delegate(mut req)) => {
                // Repetição do mesmo pedido responde antes da política: a rota não muda nem
                // gasta nada na segunda vez.
                let fingerprint = req.fingerprint();
                match self.orch.seen_request(from, &req.request_id, &fingerprint) {
                    Some(seen) => seen.map(|r| mcp::receipt_json(&r)),
                    None => match self.apply_delegation_policy(from, &mut req) {
                        Ok(()) => self
                            .orch
                            .delegate_with_fingerprint(from, *req, fingerprint)
                            .map(|r| mcp::receipt_json(&r)),
                        Err(e) => Err(e),
                    },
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
                let body = if references.is_empty() {
                    body
                } else {
                    format!("{body}\nReferências: {}", references.join(", "))
                };
                self.orch
                    .send_message(from, recipient, &topic, &body)
                    .map(|to| {
                        serde_json::json!({
                            "status": "queued",
                            "recipient": to.to_string(),
                            "topic": topic,
                            "delivery": "na próxima mensagem do destinatário, quando o turno dele estiver livre",
                        })
                    })
            }
            Ok(ToolCall::SubmitResult {
                attempt,
                submission,
            }) => self
                .orch
                .submit_result(from, attempt, submission)
                .map(|task| {
                    serde_json::json!({
                        "accepted": true,
                        "task_id": task.to_string(),
                        "attempt": attempt.to_string(),
                        "next": "Termine a resposta; o resultado vale quando o turno acabar.",
                    })
                }),
            Ok(ToolCall::Cancel { task, reason }) => self
                .orch
                .cancel_task_because(Actor::Session(from), task, reason)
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

    pub(super) fn bind(&mut self, session: SessionKey) {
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
                return self.begin_open(seq, session, provider, &cwd);
            }
            Action::SendTask { session, text, .. } => {
                let text = match &self.executor_context {
                    Some(extra) => format!("{text}\n\n{extra}"),
                    None => text,
                };
                if self.queue_while_preparing(seq, session, &text) {
                    return false;
                }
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
                if self.preparing.contains_key(&session) {
                    self.discard_preparing(session, "tarefa interrompida antes de abrir");
                } else if self.external_root && session == self.root() {
                    self.pending_root_interrupt = true;
                } else if let Some(slot) = self.slots.get_mut(&session) {
                    slot.chat.interrupt();
                }
            }
            Action::CloseSession { session } => {
                self.discard_preparing(session, "sessão encerrada");
                if let Some(mut slot) = self.slots.remove(&session) {
                    slot.chat.shutdown();
                }
                self.finish_worktree(session);
                self.bridge.revoke(session);
                self.open_errors.remove(&session);
            }
        }
        true
    }

    /// Começa um turno; recusa imediata vira `SendFailed` no núcleo.
    pub(super) fn send(&mut self, session: SessionKey, text: String) -> bool {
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
        // Conversa nova começa do zero; retomada sem total conhecido fica sem medida.
        slot.tokens_at_start = slot.chat.thread_tokens.or(slot.chat.is_new.then_some(0));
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
                    } else if self.full_access {
                        allow_permissions(&mut slot.chat, &self.ctx);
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
                    let first_turn = !self.turns.iter().any(|t| t.session == session);
                    self.turns.push(TurnRecord {
                        event_id: uuid::Uuid::new_v4().to_string(),
                        session,
                        provider: slot.chat.provider,
                        effective_model,
                        effort,
                        tokens: slot
                            .chat
                            .thread_tokens
                            .zip(slot.tokens_at_start.take())
                            .map(|(now, start)| now.saturating_sub(start)),
                        active_ms,
                        wait_ms: if first_turn {
                            self.orch.queue_wait_ms(session)
                        } else {
                            0
                        },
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
pub(crate) fn final_text(items: &[Item]) -> String {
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

/// Aprova os pedidos de permissão pendentes da conversa; perguntas, planos e formulários ficam
/// para o usuário.
pub(super) fn allow_permissions(chat: &mut ChatSession, ctx: &egui::Context) {
    use crate::chat::request::RequestKind;
    while let Some(index) = chat
        .approvals
        .iter()
        .position(|a| matches!(a.kind, RequestKind::Permission | RequestKind::Choice { .. }))
    {
        chat.answer(index, Answer::Allow, ctx);
    }
}
