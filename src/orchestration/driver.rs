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
use super::journal::Action;
use super::mcp::{self, ToolCall};
use crate::chat::backend::Answer;
use crate::chat::session::{ChatSession, Notice, Outgoing};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

/// Cria as conversas que o condutor usa. No app, com a configuração do usuário; nos testes,
/// com adaptadores falsos.
pub trait SessionFactory {
    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession>;
}

/// Fim de um turno observado pelo condutor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRecord {
    pub session: SessionKey,
    pub provider: Provider,
    /// Texto final da resposta, ou o motivo da falha.
    pub outcome: Result<String, String>,
}

/// Chamada recebida pela ponte e o código do erro, quando recusada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRecord {
    pub session: SessionKey,
    pub tool: &'static str,
    pub error: Option<String>,
}

struct Slot {
    chat: ChatSession,
    /// Itens da transcrição no começo do turno corrente (a resposta final vem depois deles).
    turn_start: usize,
}

pub struct Driver<F: SessionFactory> {
    orch: Orchestrator<SystemClock>,
    bridge: Bridge,
    factory: F,
    ctx: egui::Context,
    slots: HashMap<SessionKey, Slot>,
    /// Sessões que não abriram: o envio seguinte falha com este motivo.
    open_errors: HashMap<SessionKey, String>,
    turns: Vec<TurnRecord>,
    calls: Vec<ToolCallRecord>,
    /// Envios recusados na hora (sessão e motivo), para diagnóstico.
    pub send_failures: Vec<(SessionKey, String)>,
    /// Texto acrescentado ao pedido de cada executor (contexto que só ele recebe).
    pub executor_context: Option<String>,
    pub denied_approvals: usize,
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
            },
        );
        Ok(Self {
            orch,
            bridge,
            factory,
            ctx,
            slots,
            open_errors: HashMap::new(),
            turns: Vec::new(),
            calls: Vec::new(),
            send_failures: Vec::new(),
            executor_context: None,
            denied_approvals: 0,
        })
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
        self.slots.len().saturating_sub(1)
    }

    /// Mensagem do usuário na conversa raiz.
    pub fn send_user(&mut self, text: &str) {
        let root = self.root();
        self.orch.signal(root, Signal::TurnStarted);
        self.send(root, text.to_string());
        self.drain();
    }

    /// Um passo: chamadas da ponte, eventos das conversas, prazos e as ações que resultarem.
    pub fn poll(&mut self) {
        while let Some(incoming) = self.bridge.try_recv() {
            self.answer(incoming);
            self.drain();
        }
        let keys: Vec<SessionKey> = self.slots.keys().copied().collect();
        for session in keys {
            for signal in self.poll_session(session) {
                self.orch.signal(session, signal);
            }
            self.drain();
        }
        self.orch.tick();
        self.drain();
    }

    /// Cancela a execução e encerra todas as conversas, inclusive a raiz.
    pub fn shutdown(&mut self) {
        self.orch.cancel_run();
        self.drain();
        for (session, slot) in self.slots.iter_mut() {
            slot.chat.shutdown();
            self.bridge.revoke(*session);
        }
        self.slots.clear();
    }

    /// Cancelamento pedido pelo usuário (fora da ponte).
    pub fn cancel_task(&mut self, task: TaskId) -> Result<TaskState, ToolError> {
        let state = self.orch.cancel_task(Actor::User, task);
        self.drain();
        state
    }

    fn answer(&mut self, incoming: Incoming) {
        let from = incoming.session;
        let tool = match &incoming.call {
            Ok(ToolCall::ListAgents) => "list_agents",
            Ok(ToolCall::Delegate(_)) => "delegate_task",
            Ok(ToolCall::Status(_)) => "get_status",
            Ok(ToolCall::Cancel(_)) => "cancel_task",
            Err(_) => "invalida",
        };
        let result = match incoming.call.clone() {
            Err(e) => Err(e),
            Ok(ToolCall::ListAgents) => Ok(mcp::agents_json(&self.orch.list_agents(from))),
            Ok(ToolCall::Delegate(req)) => self
                .orch
                .delegate(from, req)
                .map(|r| mcp::receipt_json(&r)),
            Ok(ToolCall::Status(task)) => self
                .orch
                .status(Actor::Session(from), task)
                .map(|s| mcp::status_json(&s)),
            Ok(ToolCall::Cancel(task)) => self
                .orch
                .cancel_task(Actor::Session(from), task)
                .map(|state| serde_json::json!({ "task_id": task.to_string(), "state": mcp::state_json(&state) })),
        };
        let code = result.as_ref().err().map(|e| e.code().to_string());
        self.calls.push(ToolCallRecord {
            session: from,
            tool,
            error: code,
        });
        incoming.respond(result);
    }

    /// Executa as ações pendentes do núcleo até não sobrar nenhuma.
    fn drain(&mut self) {
        loop {
            let actions = self.orch.take_actions();
            if actions.is_empty() {
                return;
            }
            for action in actions {
                self.perform(action);
            }
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::OpenSession {
                session,
                provider,
                cwd,
            } => match self.factory.open(provider, &cwd) {
                Ok(chat) => {
                    self.slots.insert(
                        session,
                        Slot {
                            chat,
                            turn_start: 0,
                        },
                    );
                }
                Err(e) => {
                    self.open_errors.insert(session, format!("{e:#}"));
                }
            },
            Action::SendTask { session, text, .. } => {
                let text = match &self.executor_context {
                    Some(extra) => format!("{text}\n\n{extra}"),
                    None => text,
                };
                self.send(session, text);
            }
            Action::Deliver { session, text, .. } => self.send(session, text),
            Action::Interrupt { session } => {
                if let Some(slot) = self.slots.get_mut(&session) {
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
    }

    /// Começa um turno; recusa imediata vira `SendFailed` no núcleo.
    fn send(&mut self, session: SessionKey, text: String) {
        let Some(slot) = self.slots.get_mut(&session) else {
            let reason = self
                .open_errors
                .get(&session)
                .cloned()
                .unwrap_or_else(|| "sessão não está aberta".into());
            self.orch.signal(session, Signal::SendFailed(reason));
            return;
        };
        slot.turn_start = slot.chat.items().len();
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
            return;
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
        }
    }

    fn poll_session(&mut self, session: SessionKey) -> Vec<Signal> {
        let Some(slot) = self.slots.get_mut(&session) else {
            return Vec::new();
        };
        let mut signals = Vec::new();
        for notice in slot.chat.poll(&self.ctx) {
            match notice {
                Notice::NeedsApproval(_) => {
                    while !slot.chat.approvals.is_empty() {
                        slot.chat.approvals[0].reason =
                            "Esta execução da orquestração não aceita aprovações.".into();
                        slot.chat.answer(0, Answer::Deny, &self.ctx);
                        self.denied_approvals += 1;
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
                    self.turns.push(TurnRecord {
                        session,
                        provider: slot.chat.provider,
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
