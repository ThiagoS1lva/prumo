//! Estado de uma execução como dobra do diário: `RunState::apply` é a única função que muda o
//! estado, e o núcleo só o altera registrando um `Entry`. Assim, reler o diário gravado
//! reconstrói exatamente o estado que a execução tinha (base da recuperação da etapa 3).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::clock::Tick;
use super::core::Limits;
use super::domain::{
    AgentInfo, AttemptId, DeliveryId, Outcome, SessionKey, Submission, TaskId, TaskState,
};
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
    /// Entrega cujo turno ainda não terminou.
    pub(super) delivery: Option<InFlight>,
    /// Entrega interrompida por um reinício: aguarda decisão do usuário.
    pub(super) uncertain_delivery: Option<InFlight>,
    /// Nível de delegação (0 na raiz).
    pub(super) depth: u8,
    /// Mensagens laterais aguardando o próximo turno livre da sessão.
    pub(super) messages: Vec<String>,
}

/// Entrega de resultados em andamento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InFlight {
    pub(super) delivery: DeliveryId,
    pub(super) tasks: Vec<TaskId>,
    /// Registro da ação, para casar com a confirmação.
    pub(super) seq: u64,
    pub(super) confirmed: bool,
}

impl Session {
    fn new(task: Option<TaskId>, depth: u8, open: bool) -> Self {
        Self {
            task,
            busy: false,
            open,
            inbox: Vec::new(),
            delivery: None,
            uncertain_delivery: None,
            depth,
            messages: Vec::new(),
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
    pub(super) timeout_ms: u64,
    /// Como terminou a tentativa corrente (`None` enquanto roda).
    pub(super) outcome: Option<Outcome>,
    /// Pedido enviado ao executor, guardado para uma nova tentativa.
    pub(super) prompt: String,
    /// Papel resolvido e objetivo, estruturados (vazios em diários antigos).
    pub(super) role: String,
    pub(super) objective: String,
    /// Registro do envio da tentativa corrente e se o adaptador o confirmou.
    pub(super) sent: Option<u64>,
    pub(super) send_confirmed: bool,
    /// Escopo de escrita, pré-requisitos, delegação permitida ao papel e conta do destino.
    pub(super) paths: Vec<String>,
    pub(super) depends_on: Vec<TaskId>,
    pub(super) can_delegate: bool,
    pub(super) account: String,
    /// Tentativas despachadas (a primeira e as repetições).
    pub(super) attempts: u8,
    /// Resultado estruturado da tentativa corrente (`submit_result`).
    pub(super) submitted: Option<Submission>,
    /// Motivo do cancelamento, quando houver.
    pub(super) cancel_reason: String,
}

impl Task {
    /// Papel para exibição. Em diários antigos (sem o campo) lê só o cabeçalho do prompt, antes
    /// do contexto, e nunca usa o resultado para decidir privilégios.
    pub(super) fn display_role(&self) -> String {
        if !self.role.trim().is_empty() {
            return self.role.clone();
        }
        legacy_header(&self.prompt, "Papel: ").unwrap_or_else(|| "executor".into())
    }

    pub(super) fn display_objective(&self) -> String {
        if !self.objective.trim().is_empty() {
            return self.objective.clone();
        }
        legacy_header(&self.prompt, "Objetivo: ").unwrap_or_default()
    }
}

/// Campo do cabeçalho de um prompt antigo: só as três primeiras linhas, que o Prumo monta.
fn legacy_header(prompt: &str, key: &str) -> Option<String> {
    prompt
        .lines()
        .take(3)
        .find_map(|l| l.strip_prefix(key))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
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
    /// Depois de um reinício nada é despachado até o usuário decidir e retomar.
    pub(super) paused: bool,
    /// Turnos começados na execução (raiz, executores e entregas).
    pub(super) turns_used: usize,
    active_ms: u64,
    last_at: Tick,
}

impl RunState {
    pub(super) const ROOT: SessionKey = SessionKey(1);

    pub(super) fn new(agents: Vec<AgentInfo>, limits: Limits, cwd: PathBuf) -> Self {
        let mut sessions = BTreeMap::new();
        sessions.insert(Self::ROOT, Session::new(None, 0, true));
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
            paused: false,
            turns_used: 0,
            active_ms: 0,
            last_at: Tick(0),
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
            state.apply(r.seq, r.at, &r.entry);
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

    pub(super) fn active_at(&self, now: Tick) -> u64 {
        if self.paused || self.canceled || self.limits.active_budget_ms.is_none() {
            return self.active_ms;
        }
        // Abrir worktree e esperar a conversa externa ficar livre não são turnos.
        let busy = self
            .sessions
            .values()
            .filter(|s| {
                s.open
                    && s.busy
                    && match &s.delivery {
                        Some(delivery) => delivery.confirmed,
                        None => s.task.is_none_or(|task| self.tasks[&task].send_confirmed),
                    }
            })
            .count() as u64;
        self.active_ms
            .saturating_add(now.0.saturating_sub(self.last_at.0).saturating_mul(busy))
    }

    /// Acumula antes de alterar as sessões. Reiniciar troca a origem do relógio.
    pub(super) fn apply(&mut self, seq: u64, now: Tick, entry: &Entry) {
        if !matches!(entry, Entry::Restarted) {
            self.active_ms = self.active_at(now);
        }
        self.last_at = now;
        match entry {
            Entry::RunStarted { .. }
            | Entry::Bound { .. }
            | Entry::Scope(_)
            | Entry::UserMessage(_)
            | Entry::Ignored { .. } => {}
            Entry::RunCanceled => self.canceled = true,
            Entry::Confirmed { seq: action } => self.confirm(*action),
            Entry::Restarted | Entry::Paused => self.restart(),
            Entry::Resumed => self.paused = false,
            Entry::AttemptRetried {
                task,
                child,
                attempt,
                deadline,
            } => {
                for id in [child.0, attempt.0] {
                    self.see_id(id);
                }
                let mut depth = 1;
                if let Some(t) = self.tasks.get_mut(task) {
                    t.child = *child;
                    t.attempt = *attempt;
                    t.state = TaskState::Running;
                    t.deadline = *deadline;
                    t.outcome = None;
                    t.sent = None;
                    t.send_confirmed = false;
                    t.submitted = None;
                    t.attempts = t.attempts.saturating_add(1);
                    depth = self.sessions.get(&t.parent).map_or(0, |p| p.depth) + 1;
                }
                self.sessions
                    .insert(*child, Session::new(Some(*task), depth, true));
            }
            Entry::DeliveryReturned { session, .. } => {
                if let Some(s) = self.sessions.get_mut(session)
                    && let Some(d) = s.uncertain_delivery.take()
                {
                    let mut inbox = d.tasks;
                    inbox.append(&mut s.inbox);
                    s.inbox = inbox;
                }
            }
            Entry::DeliveryDismissed { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.uncertain_delivery = None;
                }
            }
            Entry::TurnStarted { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                }
                self.turns_used += 1;
            }
            Entry::TaskDispatched { task, deadline } => {
                if let Some(t) = self.tasks.get_mut(task) {
                    t.state = TaskState::Running;
                    t.deadline = *deadline;
                    t.attempts = t.attempts.saturating_add(1);
                    if let Some(s) = self.sessions.get_mut(&t.child) {
                        s.open = true;
                    }
                }
            }
            Entry::ResultSubmitted {
                task, submission, ..
            } => {
                if let Some(t) = self.tasks.get_mut(task) {
                    t.submitted = Some(submission.clone());
                }
            }
            Entry::MessageQueued { to, text, .. } => {
                if let Some(s) = self.sessions.get_mut(to) {
                    s.messages.push(text.clone());
                }
            }
            Entry::ReviewRequested { session, .. } => self.see_id(session.0),
            Entry::TaskCreated {
                task,
                parent,
                child,
                attempt,
                target,
                request_id,
                fingerprint,
                timeout_ms,
                deadline,
                prompt,
                role,
                objective,
                paths,
                depends_on,
                can_delegate,
                account,
                queued,
            } => {
                for id in [task.0, child.0, attempt.0] {
                    self.see_id(id);
                }
                let depth = self.sessions.get(parent).map_or(0, |p| p.depth) + 1;
                self.tasks.insert(
                    *task,
                    Task {
                        parent: *parent,
                        child: *child,
                        attempt: *attempt,
                        target: *target,
                        state: if *queued {
                            TaskState::Waiting
                        } else {
                            TaskState::Running
                        },
                        deadline: *deadline,
                        timeout_ms: *timeout_ms,
                        outcome: None,
                        prompt: prompt.clone(),
                        role: role.clone(),
                        objective: objective.clone(),
                        sent: None,
                        send_confirmed: false,
                        paths: paths.clone(),
                        depends_on: depends_on.clone(),
                        can_delegate: *can_delegate,
                        account: account.clone(),
                        attempts: u8::from(!*queued),
                        submitted: None,
                        cancel_reason: String::new(),
                    },
                );
                self.sessions
                    .insert(*child, Session::new(Some(*task), depth, !*queued));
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
                s.delivery = None;
                if let Some(t) = s.task.and_then(|id| self.tasks.get_mut(&id))
                    && t.state == TaskState::Canceling
                {
                    t.state = TaskState::Canceled;
                }
            }
            Entry::TaskCanceled { task, reason } => {
                let Some(t) = self.tasks.get(task) else {
                    return;
                };
                let (parent, child) = (t.parent, t.child);
                if let Some(p) = self.sessions.get_mut(&parent) {
                    p.inbox.retain(|id| id != task);
                }
                let busy = self.sessions.get(&child).is_some_and(|s| s.busy);
                let t = self.tasks.get_mut(task).expect("tarefa conferida");
                t.cancel_reason = reason.clone();
                t.state = if busy {
                    TaskState::Canceling
                } else {
                    TaskState::Canceled
                };
            }
            Entry::Action(action) => self.apply_action(seq, action),
        }
    }

    fn confirm(&mut self, action: u64) {
        if let Some(t) = self.tasks.values_mut().find(|t| t.sent == Some(action)) {
            t.send_confirmed = true;
        }
        for s in self.sessions.values_mut() {
            if let Some(d) = s.delivery.as_mut().filter(|d| d.seq == action) {
                d.confirmed = true;
            }
        }
    }

    /// O Prumo voltou: os processos das conversas morreram com ele. Turnos em andamento ficam
    /// incertos (o efeito pode ou não ter acontecido) e nada é despachado até o usuário decidir.
    fn restart(&mut self) {
        self.paused = true;
        for s in self.sessions.values_mut() {
            s.busy = false;
            if s.task.is_some() {
                s.open = false;
            }
            if let Some(d) = s.delivery.take() {
                s.uncertain_delivery = Some(d);
            }
        }
        for t in self.tasks.values_mut() {
            t.state = match &t.state {
                TaskState::Running if t.send_confirmed => {
                    TaskState::Uncertain("turno interrompido pelo reinício".into())
                }
                TaskState::Running => TaskState::Uncertain("envio sem confirmação".into()),
                TaskState::Canceling => TaskState::Canceled,
                other => other.clone(),
            };
        }
    }

    fn apply_action(&mut self, seq: u64, action: &Action) {
        match action {
            Action::OpenSession { .. } | Action::Interrupt { .. } => {}
            Action::SendTask { session, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                    if let Some(t) = s.task.and_then(|id| self.tasks.get_mut(&id)) {
                        t.sent = Some(seq);
                        t.send_confirmed = false;
                    }
                }
                self.turns_used += 1;
            }
            Action::Deliver {
                session,
                delivery,
                items,
                messages,
                ..
            } => {
                self.see_id(delivery.0);
                self.turns_used += 1;
                if let Some(s) = self.sessions.get_mut(session) {
                    s.busy = true;
                    let n = (*messages).min(s.messages.len());
                    s.messages.drain(..n);
                    s.inbox.retain(|id| !items.iter().any(|(t, _)| t == id));
                    s.delivery = Some(InFlight {
                        delivery: *delivery,
                        tasks: items.iter().map(|(t, _)| *t).collect(),
                        seq,
                        confirmed: false,
                    });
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
