//! Núcleo em memória de uma execução: valida as chamadas de ferramenta da sessão raiz, cria uma
//! sessão por tarefa, recolhe o fim do turno do executor e entrega o resultado ao coordenador
//! quando a sessão dele estiver livre. Tudo que sai daqui é uma `Action` no diário.
//!
//! Nesta etapa só a raiz delega (sem recursão), cada tarefa tem uma tentativa e não há
//! dependências entre tarefas.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::clock::{Clock, Tick};
use super::domain::{
    Actor, AgentInfo, AttemptId, DelegateRequest, Outcome, Receipt, SessionKey, TaskId, TaskState,
    TaskStatus, ToolError,
};
use super::journal::{Action, Entry, Journal};
use crate::model::Provider;

/// Tamanho máximo do objetivo e do contexto de um pedido.
const MAX_REQUEST_CHARS: usize = 16_000;

#[derive(Debug, Clone)]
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

pub(super) struct Session {
    /// Tarefa executada nesta sessão (`None` na raiz).
    pub(super) task: Option<TaskId>,
    pub(super) busy: bool,
    pub(super) open: bool,
    /// Resultados prontos aguardando a sessão ficar livre.
    pub(super) inbox: Vec<TaskId>,
}

pub(super) struct Task {
    pub(super) parent: SessionKey,
    pub(super) child: SessionKey,
    pub(super) attempt: AttemptId,
    pub(super) target: Provider,
    pub(super) state: TaskState,
    pub(super) deadline: Tick,
    /// Como terminou a tentativa corrente (`None` enquanto roda).
    pub(super) outcome: Option<Outcome>,
}

pub struct Orchestrator<C: Clock> {
    pub(super) clock: C,
    pub(super) limits: Limits,
    pub(super) agents: Vec<AgentInfo>,
    pub(super) cwd: PathBuf,
    pub(super) root: SessionKey,
    pub(super) sessions: BTreeMap<SessionKey, Session>,
    pub(super) tasks: BTreeMap<TaskId, Task>,
    /// `(remetente, request_id)` → conteúdo e recibo, para repetir sem efeito.
    pub(super) requests: HashMap<(SessionKey, String), (String, TaskId)>,
    pub(super) next_id: u64,
    pub(super) canceled: bool,
    pub(super) journal: Journal,
    pub(super) outbox: Vec<Action>,
}

impl<C: Clock> Orchestrator<C> {
    /// Execução nova sobre a conversa raiz já aberta pelo usuário.
    pub fn new(clock: C, limits: Limits, agents: Vec<AgentInfo>, cwd: PathBuf) -> Self {
        let root = SessionKey(1);
        let mut sessions = BTreeMap::new();
        sessions.insert(
            root,
            Session {
                task: None,
                busy: false,
                open: true,
                inbox: Vec::new(),
            },
        );
        Self {
            clock,
            limits,
            agents,
            cwd,
            root,
            sessions,
            tasks: BTreeMap::new(),
            requests: HashMap::new(),
            next_id: 2,
            canceled: false,
            journal: Journal::default(),
            outbox: Vec::new(),
        }
    }

    pub fn root(&self) -> SessionKey {
        self.root
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Ações pendentes para o adaptador, na ordem em que foram decididas.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.outbox)
    }

    pub(super) fn fresh_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(super) fn log(&mut self, entry: Entry) {
        let now = self.clock.now();
        self.journal.push(now, entry);
    }

    pub(super) fn act(&mut self, action: Action) {
        self.log(Entry::Action(action.clone()));
        self.outbox.push(action);
    }

    // --- Ferramentas da ponte -------------------------------------------------------------

    pub fn list_agents(&self, _from: SessionKey) -> Vec<AgentInfo> {
        self.agents.clone()
    }

    pub fn delegate(
        &mut self,
        from: SessionKey,
        req: DelegateRequest,
    ) -> Result<Receipt, ToolError> {
        let key = (from, req.request_id.clone());
        let fingerprint = req.fingerprint();
        if let Some((seen, task)) = self.requests.get(&key) {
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
        let deadline = self
            .clock
            .now()
            .plus_ms(req.deadline_ms.unwrap_or(self.limits.default_deadline_ms));
        self.tasks.insert(
            task,
            Task {
                parent: from,
                child,
                attempt,
                target: req.target,
                state: TaskState::Running,
                deadline,
                outcome: None,
            },
        );
        self.sessions.insert(
            child,
            Session {
                task: Some(task),
                busy: true,
                open: true,
                inbox: Vec::new(),
            },
        );
        self.requests.insert(key, (fingerprint, task));
        self.log(Entry::TaskCreated {
            task,
            parent: from,
            child,
            attempt,
        });
        self.act(Action::OpenSession {
            session: child,
            provider: req.target,
            cwd: self.cwd.clone(),
        });
        self.act(Action::SendTask {
            session: child,
            attempt,
            text: task_prompt(task, &req),
        });
        Ok(self.receipt(task))
    }

    fn validate(&self, from: SessionKey, req: &DelegateRequest) -> Result<(), ToolError> {
        if self.canceled {
            return Err(ToolError::Forbidden("execução cancelada".into()));
        }
        if from != self.root {
            return Err(ToolError::Forbidden(
                "só a conversa raiz delega nesta versão".into(),
            ));
        }
        if req.request_id.trim().is_empty() || req.objective.trim().is_empty() {
            return Err(ToolError::InvalidRequest(
                "request_id e objective são obrigatórios".into(),
            ));
        }
        if req.objective.len() + req.context.len() > MAX_REQUEST_CHARS {
            return Err(ToolError::InvalidRequest(format!(
                "objetivo e contexto passam de {MAX_REQUEST_CHARS} caracteres"
            )));
        }
        if !self.agents.iter().any(|a| a.provider == req.target) {
            return Err(ToolError::Unavailable(format!(
                "{} não está disponível nesta execução",
                req.target.label()
            )));
        }
        if self.tasks.len() >= self.limits.max_tasks {
            return Err(ToolError::LimitReached(format!(
                "limite de {} tarefas atingido",
                self.limits.max_tasks
            )));
        }
        Ok(())
    }

    fn receipt(&self, task: TaskId) -> Receipt {
        let t = &self.tasks[&task];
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
        self.log(Entry::TaskCanceled { task });
        let (parent, child) = {
            let t = &self.tasks[&task];
            (t.parent, t.child)
        };
        if let Some(p) = self.sessions.get_mut(&parent) {
            p.inbox.retain(|t| *t != task);
        }
        let busy = self.sessions.get(&child).is_some_and(|s| s.busy);
        let new_state = if busy {
            self.act(Action::Interrupt { session: child });
            TaskState::Canceling
        } else {
            self.close(child);
            TaskState::Canceled
        };
        self.tasks.get_mut(&task).expect("tarefa existe").state = new_state.clone();
        Ok(new_state)
    }

    /// Cancela a execução: recusa novas delegações e cancela as tarefas em andamento.
    pub fn cancel_run(&mut self) {
        self.canceled = true;
        let live: Vec<TaskId> = self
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
        self.canceled
    }

    pub(super) fn close(&mut self, session: SessionKey) {
        if let Some(s) = self.sessions.get_mut(&session)
            && s.open
        {
            s.open = false;
            self.act(Action::CloseSession { session });
        }
    }
}

/// Pedido enviado ao executor: objetivo, contexto e a forma esperada da resposta.
fn task_prompt(task: TaskId, req: &DelegateRequest) -> String {
    let mut text = format!(
        "[Prumo] Tarefa {task} delegada pelo coordenador.\nPapel: {}\nObjetivo: {}\n",
        req.role, req.objective
    );
    if !req.context.trim().is_empty() {
        text.push_str(&format!("Contexto:\n{}\n", req.context));
    }
    text.push_str(
        "Responda ao final com a síntese do resultado em até dez linhas. \
         Não delegue esta tarefa a outro agente.",
    );
    text
}
