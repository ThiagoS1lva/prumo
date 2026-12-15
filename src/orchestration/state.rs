//! Estado de uma execução como dobra do diário: `RunState::apply` é a única função que muda o
//! estado, e o núcleo só o altera registrando um `Entry`. Assim, reler o diário gravado
//! reconstrói exatamente o estado que a execução tinha (base da recuperação da etapa 3).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::clock::Tick;
use super::core::Limits;
use super::domain::{AgentInfo, AttemptId, Outcome, SessionKey, TaskId, TaskState};
use super::journal::{Action, Entry, Record};
use crate::model::Provider;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Session {
    /// Tarefa executada nesta sessão (`None` na raiz).
    pub(super) task: Option<TaskId>,
    pub(super) busy: bool,
    pub(super) open: bool,
    /// Resultados prontos aguardando a sessão ficar livre.
    pub(super) inbox: Vec<TaskId>,
}

impl Session {
    fn new(task: Option<TaskId>) -> Self {
        Self {
            task,
            busy: false,
            open: true,
            inbox: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Task {
    pub(super) parent: SessionKey,
    pub(super) child: SessionKey,
    pub(super) attempt: AttemptId,
    pub(super) target: Provider,
    pub(super) state: TaskState,
    pub(super) deadline: Tick,
    /// Como terminou a tentativa corrente (`None` enquanto roda).
    pub(super) outcome: Option<Outcome>,
    /// Pedido enviado ao executor, guardado para uma nova tentativa.
    pub(super) prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RunState {
    pub(super) agents: Vec<AgentInfo>,
    pub(super) limits: Limits,
    pub(super) cwd: PathBuf,
    pub(super) root: SessionKey,
    pub(super) sessions: BTreeMap<SessionKey, Session>,
    pub(super) tasks: BTreeMap<TaskId, Task>,
    /// `(remetente, request_id)` → conteúdo e tarefa, para repetir sem efeito.
    pub(super) requests: HashMap<(SessionKey, String), (String, TaskId)>,
    pub(super) next_id: u64,
    pub(super) canceled: bool,
}

impl RunState {
    pub(super) const ROOT: SessionKey = SessionKey(1);

    pub(super) fn new(agents: Vec<AgentInfo>, limits: Limits, cwd: PathBuf) -> Self {
        let mut sessions = BTreeMap::new();
        sessions.insert(Self::ROOT, Session::new(None));
        Self {
            agents,
            limits,
            cwd,
            root: Self::ROOT,
            sessions,
            tasks: BTreeMap::new(),
            requests: HashMap::new(),
            next_id: 2,
            canceled: false,
        }
    }

    /// Reconstrói o estado a partir do diário, que começa por `RunStarted`.
    pub(super) fn replay(records: &[Record]) -> Option<Self> {
        let (first, rest) = records.split_first()?;
        let Entry::RunStarted {
            agents,
            limits,
            cwd,
        } = &first.entry
        else {
            return None;
        };
        let mut state = Self::new(agents.clone(), limits.clone(), cwd.clone());
        for r in rest {
            state.apply(&r.entry);
        }
        Some(state)
    }

    fn see_id(&mut self, id: u64) {
        self.next_id = self.next_id.max(id + 1);
    }

    fn task_of_attempt(&self, attempt: AttemptId) -> Option<TaskId> {
        let mut tasks = self.tasks.iter();
        tasks.find(|(_, t)| t.attempt == attempt).map(|(id, _)| *id)
    }

    pub(super) fn apply(&mut self, entry: &Entry) {
        match entry {
            Entry::RunStarted { .. } | Entry::Ignored { .. } => {}
            Entry::RunCanceled => self.canceled = true,
            Entry::TurnStarted { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                }
            }
            Entry::TaskCreated {
                task,
                parent,
                child,
                attempt,
                target,
                request_id,
                fingerprint,
                deadline,
                prompt,
            } => {
                for id in [task.0, child.0, attempt.0] {
                    self.see_id(id);
                }
                self.tasks.insert(
                    *task,
                    Task {
                        parent: *parent,
                        child: *child,
                        attempt: *attempt,
                        target: *target,
                        state: TaskState::Running,
                        deadline: *deadline,
                        outcome: None,
                        prompt: prompt.clone(),
                    },
                );
                self.sessions.insert(*child, Session::new(Some(*task)));
                let key = (*parent, request_id.clone());
                self.requests.insert(key, (fingerprint.clone(), *task));
            }
            Entry::AttemptEnded { attempt, outcome } => {
                let Some(id) = self.task_of_attempt(*attempt) else {
                    return;
                };
                let t = self.tasks.get_mut(&id).expect("tarefa encontrada");
                t.state = match outcome {
                    Outcome::Done(_) => TaskState::Done,
                    Outcome::Failed(e) => TaskState::Failed(e.clone()),
                };
                t.outcome = Some(outcome.clone());
                let parent = t.parent;
                if let Some(p) = self.sessions.get_mut(&parent) {
                    p.inbox.push(id);
                }
            }
            Entry::TurnEnded { session } => {
                let Some(s) = self.sessions.get_mut(session) else {
                    return;
                };
                s.busy = false;
                if let Some(t) = s.task.and_then(|id| self.tasks.get_mut(&id))
                    && t.state == TaskState::Canceling
                {
                    t.state = TaskState::Canceled;
                }
            }
            Entry::TaskCanceled { task } => {
                let Some(t) = self.tasks.get(task) else {
                    return;
                };
                let (parent, child) = (t.parent, t.child);
                if let Some(p) = self.sessions.get_mut(&parent) {
                    p.inbox.retain(|id| id != task);
                }
                let busy = self.sessions.get(&child).is_some_and(|s| s.busy);
                let t = self.tasks.get_mut(task).expect("tarefa conferida");
                t.state = if busy {
                    TaskState::Canceling
                } else {
                    TaskState::Canceled
                };
            }
            Entry::Action(action) => self.apply_action(action),
        }
    }

    fn apply_action(&mut self, action: &Action) {
        match action {
            Action::OpenSession { .. } | Action::Interrupt { .. } => {}
            Action::SendTask { session, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                }
            }
            Action::Deliver {
                session,
                delivery,
                items,
                ..
            } => {
                self.see_id(delivery.0);
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                    s.inbox.retain(|id| !items.iter().any(|(t, _)| t == id));
                }
            }
            Action::CloseSession { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.open = false;
                }
            }
        }
    }
}
