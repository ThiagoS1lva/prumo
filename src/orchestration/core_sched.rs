//! Agendamento dentro do núcleo: fila de tarefas com pré-requisitos (grafo sem ciclos, só entre
//! irmãs), vagas por execução e por conta, teto de turnos, recursão (uma sessão de tarefa delega
//! e fica estacionada até os resultados chegarem), mensagens laterais e `submit_result`.
//!
//! Tudo passa pelo diário (`TaskDispatched`, `ResultSubmitted`, `MessageQueued`), então a
//! releitura reconstrói a fila. Substitui o antigo `Scheduler`, que tinha outro espaço de chaves
//! e não era chamado fora dos testes.

use super::clock::Clock;
use super::core::Orchestrator;
use super::domain::{Outcome, Recipient, SessionKey, Submission, TaskId, TaskState, ToolError};
use super::journal::{Action, Entry};

/// Mensagens laterais pendentes por sessão.
const MAX_PENDING_MESSAGES: usize = 20;

impl<C: Clock> Orchestrator<C> {
    /// Despacha as tarefas da fila cujos pré-requisitos terminaram, enquanto houver vaga.
    /// Pré-requisito que falhou ou foi cancelado faz a dependente falhar com o motivo.
    pub(super) fn dispatch(&mut self) {
        if self.state.paused || self.state.canceled {
            return;
        }
        let waiting: Vec<TaskId> = self
            .state
            .tasks
            .iter()
            .filter(|(_, t)| t.state == TaskState::Waiting)
            .map(|(id, _)| *id)
            .collect();
        for task in waiting {
            let t = &self.state.tasks[&task];
            let broken = t.depends_on.iter().copied().find(|dep| {
                matches!(
                    self.state.tasks[dep].state,
                    TaskState::Failed(_) | TaskState::Canceled
                )
            });
            if let Some(dep) = broken {
                let attempt = t.attempt;
                self.log(Entry::AttemptEnded {
                    attempt,
                    outcome: Outcome::Failed(format!("pré-requisito {dep} não foi concluído")),
                });
                continue;
            }
            let ready = t
                .depends_on
                .iter()
                .all(|dep| self.state.tasks[dep].state == TaskState::Done);
            if !ready || !self.has_slot(&t.account) || !self.has_worktree(t.paths.is_empty()) {
                continue;
            }
            if self.state.turns_used + 2 > self.state.limits.max_turns {
                let attempt = t.attempt;
                self.log(Entry::AttemptEnded {
                    attempt,
                    outcome: Outcome::Failed("limite de turnos da execução atingido".into()),
                });
                continue;
            }
            let (child, attempt, target) = (t.child, t.attempt, t.target);
            let deadline = self.clock.now().plus_ms(t.timeout_ms);
            let text = self.send_text(task);
            self.log(Entry::TaskDispatched { task, deadline });
            self.act(Action::OpenSession {
                session: child,
                provider: target,
                cwd: self.state.cwd.clone(),
            });
            self.act(Action::SendTask {
                session: child,
                attempt,
                text,
            });
        }
    }

    fn has_worktree(&self, reader: bool) -> bool {
        let Some(writers) = self.writers else {
            return true;
        };
        let active = self
            .state
            .tasks
            .values()
            .filter(|t| {
                matches!(t.state, TaskState::Running | TaskState::Canceling)
                    && t.paths.is_empty() == reader
            })
            .count();
        active < if reader { 1 } else { writers }
    }

    /// Há vaga para mais um executor em turno (na execução e na conta).
    fn has_slot(&self, account: &str) -> bool {
        let busy: Vec<&str> = self
            .state
            .tasks
            .values()
            .filter(|t| {
                t.state == TaskState::Running
                    && self.state.sessions.get(&t.child).is_some_and(|s| s.busy)
            })
            .map(|t| t.account.as_str())
            .collect();
        let same_account = busy
            .iter()
            .filter(|a| !account.is_empty() && **a == account)
            .count();
        busy.len() < self.state.limits.max_concurrent
            && same_account < self.state.limits.max_concurrent_per_account
    }

    /// Tempo que a tarefa da sessão esperou na fila (da criação ao despacho), pelo diário.
    pub fn queue_wait_ms(&self, session: SessionKey) -> u64 {
        let Some(task) = self.state.sessions.get(&session).and_then(|s| s.task) else {
            return 0;
        };
        let mut created = None;
        let mut dispatched = None;
        for r in self.journal.records() {
            match &r.entry {
                Entry::TaskCreated { task: t, .. } if *t == task => created = Some(r.at),
                Entry::TaskDispatched { task: t, .. } if *t == task => dispatched = Some(r.at),
                _ => {}
            }
        }
        match (created, dispatched) {
            (Some(c), Some(d)) => d.0.saturating_sub(c.0),
            _ => 0,
        }
    }

    /// Por que a tarefa ainda está na fila.
    pub fn waiting_reason(&self, task: TaskId) -> String {
        let t = &self.state.tasks[&task];
        match t
            .depends_on
            .iter()
            .find(|dep| self.state.tasks[*dep].state != TaskState::Done)
        {
            Some(dep) => format!("aguardando {dep}"),
            None if !self.has_worktree(t.paths.is_empty()) => "aguardando worktree".into(),
            None => "aguardando vaga de execução".into(),
        }
    }

    /// Pedido de uma tentativa: o texto guardado, os resultados dos pré-requisitos e a
    /// identificação da tentativa para o `submit_result`.
    pub(super) fn send_text(&self, task: TaskId) -> String {
        let t = &self.state.tasks[&task];
        let mut text = t.prompt.clone();
        for dep in &t.depends_on {
            if let Some(Outcome::Done(body)) = &self.state.tasks[dep].outcome {
                text.push_str(&format!("\n\nResultado do pré-requisito {dep}:\n{body}"));
            }
        }
        text.push_str(&format!(
            "\n\n[Prumo] Tentativa {}. Se a ferramenta submit_result estiver disponível, \
             registre o resultado com attempt_id {} antes de encerrar.",
            t.attempt, t.attempt
        ));
        text
    }

    /// Tarefas ainda vivas delegadas pela sessão.
    pub(super) fn live_children(&self, session: SessionKey) -> Vec<TaskId> {
        self.state
            .tasks
            .iter()
            .filter(|(_, t)| t.parent == session && !t.state.is_final())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Cancela as subtarefas vivas da sessão (e as delas).
    pub(super) fn cancel_descendants(&mut self, session: SessionKey, reason: &str) {
        for task in self.live_children(session) {
            let _ = self.cancel_task_because(super::domain::Actor::User, task, reason.into());
        }
    }

    /// Mensagem lateral: espera o próximo turno livre do destinatário, que a recebe numa
    /// mensagem nova. Executor que ainda tem mensagem pendente não encerra a tarefa no fim do
    /// turno: recebe a mensagem primeiro.
    pub fn send_message(
        &mut self,
        from: SessionKey,
        to: Recipient,
        topic: &str,
        body: &str,
    ) -> Result<SessionKey, ToolError> {
        if self.state.paused || self.state.canceled {
            return Err(ToolError::Forbidden("execução pausada ou cancelada".into()));
        }
        let to = match to {
            Recipient::Session(s) => s,
            Recipient::Task(id) => self
                .state
                .tasks
                .get(&id)
                .map(|t| t.child)
                .ok_or_else(|| ToolError::InvalidRequest(format!("tarefa {id} não existe")))?,
        };
        if to == from {
            return Err(ToolError::InvalidRequest(
                "a mensagem não pode ir para a própria sessão".into(),
            ));
        }
        if !self.state.sessions.contains_key(&from) {
            return Err(ToolError::Forbidden("remetente fora da execução".into()));
        }
        let Some(dest) = self.state.sessions.get(&to) else {
            return Err(ToolError::Forbidden("destinatário fora da execução".into()));
        };
        let finished = dest
            .task
            .is_some_and(|id| self.state.tasks[&id].state.is_final());
        let canceling = dest
            .task
            .is_some_and(|id| self.state.tasks[&id].state == TaskState::Canceling);
        if finished || canceling || (!dest.open && dest.task.is_none()) {
            return Err(ToolError::Unavailable(format!(
                "{to} já encerrou e não recebe mensagens"
            )));
        }
        if dest.messages.len() >= MAX_PENDING_MESSAGES {
            return Err(ToolError::LimitReached(format!(
                "{to} já tem {MAX_PENDING_MESSAGES} mensagens esperando"
            )));
        }
        self.log(Entry::MessageQueued {
            from,
            to,
            text: format!("[{topic}] (de {from}) {body}"),
        });
        self.pump();
        Ok(to)
    }

    /// Resultado estruturado da tentativa ativa. Não encerra o turno: vale quando o executor
    /// terminar a resposta (a sessão não é morta no meio do turno).
    pub fn submit_result(
        &mut self,
        from: SessionKey,
        attempt: super::domain::AttemptId,
        submission: Submission,
    ) -> Result<TaskId, ToolError> {
        let Some(task) = self.state.sessions.get(&from).and_then(|s| s.task) else {
            return Err(ToolError::Forbidden(
                "só a sessão de uma tarefa envia submit_result".into(),
            ));
        };
        let t = &self.state.tasks[&task];
        if t.attempt != attempt {
            return Err(ToolError::StaleAttempt(format!(
                "tentativa {attempt} substituída pela {}",
                t.attempt
            )));
        }
        if t.state != TaskState::Running {
            return Err(ToolError::StaleAttempt(format!(
                "a tarefa {task} não está mais em execução"
            )));
        }
        self.log(Entry::ResultSubmitted {
            task,
            attempt,
            submission,
        });
        Ok(task)
    }
}
