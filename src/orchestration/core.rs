//! Núcleo em memória de uma execução: valida as chamadas de ferramenta da sessão raiz, cria uma
//! sessão por tarefa, recolhe o fim do turno do executor e entrega o resultado ao coordenador
//! quando a sessão dele estiver livre. Tudo que sai daqui é uma `Action` no diário.
//!
//! Nesta etapa só a raiz delega (sem recursão), cada tarefa tem uma tentativa ativa por vez e não há
//! dependências entre tarefas. O estado (`RunState`) só muda por `log`, que registra o fato e
//! o aplica; a mesma dobra reconstrói a execução a partir do diário.

use std::path::PathBuf;

use super::clock::Clock;
use super::domain::{
    Actor, AgentInfo, AttemptId, DelegateRequest, Outcome, Receipt, SessionKey, TaskId, TaskState,
    TaskStatus, ToolError,
};
use super::journal::{Action, Entry, Journal};
use super::state::{RunState, Task};

/// Tamanho máximo do objetivo e do contexto de um pedido.
const MAX_REQUEST_CHARS: usize = 16_000;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Tarefas além da raiz.
    pub max_tasks: usize,
    /// Prazo padrão de cada tentativa.
    pub default_deadline_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tasks: 12,
            default_deadline_ms: 60 * 60 * 1000,
        }
    }
}

pub struct Orchestrator<C: Clock> {
    pub(super) clock: C,
    pub(super) state: RunState,
    pub(super) journal: Journal,
    pub(super) outbox: Vec<(u64, Action)>,
}

impl<C: Clock> Orchestrator<C> {
    /// Execução nova sobre a conversa raiz já aberta pelo usuário.
    pub fn new(clock: C, limits: Limits, agents: Vec<AgentInfo>, cwd: PathBuf) -> Self {
        let state = RunState::new(agents.clone(), limits.clone(), cwd.clone());
        let mut orch = Self {
            clock,
            state,
            journal: Journal::default(),
            outbox: Vec::new(),
        };
        orch.log(Entry::RunStarted {
            agents,
            limits,
            cwd,
        });
        orch
    }

    pub fn root(&self) -> SessionKey {
        self.state.root
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Ações pendentes para o adaptador, na ordem em que foram decididas.
    #[cfg(test)]
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.outbox)
            .into_iter()
            .map(|(_, action)| action)
            .collect()
    }

    /// Reserva um identificador. O `apply` do registro que o usa também avança o contador, para
    /// que a releitura do diário chegue ao mesmo valor.
    pub(super) fn fresh_id(&mut self) -> u64 {
        let id = self.state.next_id;
        self.state.next_id += 1;
        id
    }

    /// Registra o fato e o aplica ao estado. É o único caminho que muda o estado.
    pub(super) fn log(&mut self, entry: Entry) {
        let now = self.clock.now();
        self.state
            .apply(self.journal.records().len() as u64 + 1, &entry);
        self.journal.push(now, entry);
    }

    /// O estado reconstruído do diário é igual ao estado vivo (conferido nas simulações).
    #[cfg(test)]
    pub fn replay_matches(&self) -> bool {
        RunState::replay(self.journal.records()).as_ref() == Some(&self.state)
    }

    pub(super) fn act(&mut self, action: Action) {
        self.log(Entry::Action(action.clone()));
        self.outbox
            .push((self.journal.records().len() as u64, action));
    }

    // --- Ferramentas da ponte -------------------------------------------------------------

    pub fn list_agents(&self, _from: SessionKey) -> Vec<AgentInfo> {
        self.state.agents.clone()
    }

    pub fn delegate(
        &mut self,
        from: SessionKey,
        req: DelegateRequest,
    ) -> Result<Receipt, ToolError> {
        if self.state.paused {
            return Err(ToolError::Forbidden("execução pausada".into()));
        }
        let key = (from, req.request_id.clone());
        let fingerprint = req.fingerprint();
        if let Some((seen, task)) = self.state.requests.get(&key) {
            return if *seen == fingerprint {
                Ok(self.receipt(*task))
            } else {
                Err(ToolError::Conflict(format!(
                    "request_id {} já usado com outro conteúdo",
                    req.request_id
                )))
            };
        }
        self.validate(from, &req)?;

        let task = TaskId(self.fresh_id());
        let child = SessionKey(self.fresh_id());
        let attempt = AttemptId(self.fresh_id());
        let timeout_ms = req
            .deadline_ms
            .unwrap_or(self.state.limits.default_deadline_ms);
        let deadline = self.clock.now().plus_ms(timeout_ms);
        let prompt = task_prompt(task, &req);
        self.log(Entry::TaskCreated {
            task,
            parent: from,
            child,
            attempt,
            target: req.target,
            request_id: key.1,
            fingerprint,
            timeout_ms,
            deadline,
            prompt: prompt.clone(),
            role: req.role.trim().to_string(),
            objective: req.objective.trim().to_string(),
        });
        self.act(Action::OpenSession {
            session: child,
            provider: req.target,
            cwd: self.state.cwd.clone(),
        });
        self.act(Action::SendTask {
            session: child,
            attempt,
            text: prompt,
        });
        Ok(self.receipt(task))
    }

    fn validate(&self, from: SessionKey, req: &DelegateRequest) -> Result<(), ToolError> {
        if self.state.canceled {
            return Err(ToolError::Forbidden("execução cancelada".into()));
        }
        if from != self.state.root {
            return Err(ToolError::Forbidden(
                "só a conversa raiz delega nesta versão".into(),
            ));
        }
        if req.request_id.trim().is_empty()
            || req.role.trim().is_empty()
            || req.objective.trim().is_empty()
        {
            return Err(ToolError::InvalidRequest(
                "request_id, role e objective são obrigatórios".into(),
            ));
        }
        if req.objective.len() + req.context.len() > MAX_REQUEST_CHARS {
            return Err(ToolError::InvalidRequest(format!(
                "objetivo e contexto passam de {MAX_REQUEST_CHARS} caracteres"
            )));
        }
        if !self.state.agents.iter().any(|a| a.provider == req.target) {
            return Err(ToolError::Unavailable(format!(
                "{} não está disponível nesta execução",
                req.target.label()
            )));
        }
        if self.state.tasks.len() >= self.state.limits.max_tasks {
            return Err(ToolError::LimitReached(format!(
                "limite de {} tarefas atingido",
                self.state.limits.max_tasks
            )));
        }
        Ok(())
    }

    fn receipt(&self, task: TaskId) -> Receipt {
        let t = &self.state.tasks[&task];
        Receipt {
            task,
            target: t.target,
            state: t.state.clone(),
        }
    }

    pub fn status(&self, actor: Actor, task: TaskId) -> Result<TaskStatus, ToolError> {
        let t = self.authorized(actor, task)?;
        Ok(TaskStatus {
            task,
            target: t.target,
            attempt: t.attempt,
            state: t.state.clone(),
            result: match (&t.state, &t.outcome) {
                (TaskState::Done, Some(Outcome::Done(text))) => Some(text.clone()),
                _ => None,
            },
        })
    }

    fn authorized(&self, actor: Actor, task: TaskId) -> Result<&Task, ToolError> {
        let t = self
            .state
            .tasks
            .get(&task)
            .ok_or_else(|| ToolError::InvalidRequest(format!("tarefa {task} não existe")))?;
        match actor {
            Actor::User => Ok(t),
            Actor::Session(s) if s == t.parent => Ok(t),
            Actor::Session(_) => Err(ToolError::Forbidden(format!(
                "a tarefa {task} pertence a outra sessão"
            ))),
        }
    }

    /// Pede o cancelamento. O estado final só vira `Canceled` quando o executor confirmar o fim
    /// do turno; nada da tarefa é entregue depois deste pedido.
    pub fn cancel_task(&mut self, actor: Actor, task: TaskId) -> Result<TaskState, ToolError> {
        let state = self.authorized(actor, task)?.state.clone();
        if state.is_final() || state == TaskState::Canceling {
            return Ok(state);
        }
        // O `apply` tira o resultado da caixa do pai e decide entre `Canceling` (executor em
        // turno, a interromper) e `Canceled`.
        self.log(Entry::TaskCanceled { task });
        let t = &self.state.tasks[&task];
        let (child, new_state) = (t.child, t.state.clone());
        if new_state == TaskState::Canceling {
            self.act(Action::Interrupt { session: child });
        } else {
            self.close(child);
        }
        Ok(new_state)
    }

    /// Cancela a execução: recusa novas delegações e cancela as tarefas em andamento.
    pub fn cancel_run(&mut self) {
        if !self.state.canceled {
            self.log(Entry::RunCanceled);
        }
        let live: Vec<TaskId> = self
            .state
            .tasks
            .iter()
            .filter(|(_, t)| !t.state.is_final())
            .map(|(id, _)| *id)
            .collect();
        for task in live {
            let _ = self.cancel_task(Actor::User, task);
        }
    }

    pub fn is_canceled(&self) -> bool {
        self.state.canceled
    }

    pub(super) fn close(&mut self, session: SessionKey) {
        if self.state.sessions.get(&session).is_some_and(|s| s.open) {
            self.act(Action::CloseSession { session });
        }
    }
}

/// Pedido enviado ao executor: papel, objetivo, instruções do papel, contexto e a forma esperada
/// da resposta. O texto é só para o executor: papel e objetivo ficam guardados à parte na tarefa.
fn task_prompt(task: TaskId, req: &DelegateRequest) -> String {
    let mut text = format!(
        "[Prumo] Tarefa {task} delegada pelo coordenador.\nPapel: {}\nObjetivo: {}\n",
        req.role.trim(),
        req.objective.trim()
    );
    if !req.role_instructions.trim().is_empty() {
        text.push_str(&format!(
            "Instruções do papel:\n{}\n",
            req.role_instructions.trim()
        ));
    }
    if !req.context.trim().is_empty() {
        text.push_str(&format!("Contexto:\n{}\n", req.context));
    }
    text.push_str(
        "Responda ao final com a síntese do resultado em até dez linhas. \
         Não delegue esta tarefa a outro agente.",
    );
    text
}
