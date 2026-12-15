//! Agendador de Etapa 5: recursão até nível 2, grafo acíclico de dependências (DAG), fila de
//! vagas por execução/conta/aplicativo, mensagens laterais e `submit_result` explícito.
//!
//! Invariante chave: liberar a vaga do coordenador ao encerrar o turno de delegação permite que
//! uma equipe de 3 níveis (raiz → filho → neto) execute com apenas 1 vaga sem deadlock.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::domain::{AttemptId, SessionKey, TaskId, ToolError};
use super::teams::TeamLimits;
use crate::model::Provider;

/// Estado de uma tarefa no agendador completo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduledState {
    Blocked(String),
    Ready,
    Running,
    Done,
    Failed(String),
    Canceled,
}

impl ScheduledState {
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Failed(_) | Self::Canceled)
    }
}

/// Mensagem lateral entre membros autorizados da mesma execução (não concede acesso nem cria
/// dependências).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateralMessage {
    pub seq: u64,
    pub from: SessionKey,
    pub to: SessionKey,
    pub topic: String,
    pub body: String,
    pub references: Vec<String>,
    pub delivered: bool,
}

/// Submissão estruturada de resultado (`submit_result`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultSubmission {
    pub attempt: AttemptId,
    pub accepted: bool,
    pub summary: String,
    pub tests: Vec<String>,
    pub files: Vec<String>,
    pub pending: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ScheduledTask {
    pub id: TaskId,
    pub parent: SessionKey,
    pub child: SessionKey,
    pub depth: u8,
    pub target: Provider,
    pub account: String,
    pub can_delegate: bool,
    pub depends_on: Vec<TaskId>,
    pub state: ScheduledState,
    pub attempt: AttemptId,
    pub attempts_used: u8,
    pub result: Option<ResultSubmission>,
}

#[derive(Debug, Clone)]
struct SessionSlot {
    depth: u8,
    parent: Option<SessionKey>,
    task: Option<TaskId>,
    can_delegate: bool,
    account: String,
    busy: bool,
    inbox: Vec<String>,
}

/// Agendador com controle de vagas, DAG, recursão e mensagens laterais.
pub struct Scheduler {
    pub limits: TeamLimits,
    pub app_slot_limit: usize,
    pub root: SessionKey,
    next_id: u64,
    next_msg_seq: u64,
    turns_used: usize,
    sessions: BTreeMap<SessionKey, SessionSlot>,
    tasks: BTreeMap<TaskId, ScheduledTask>,
    ready_queue: VecDeque<TaskId>,
    pub messages: Vec<LateralMessage>,
}

impl Scheduler {
    pub fn new(limits: TeamLimits, app_slot_limit: usize, root_account: String) -> Self {
        let root = SessionKey(0);
        let mut sessions = BTreeMap::new();
        sessions.insert(
            root,
            SessionSlot {
                depth: 0,
                parent: None,
                task: None,
                can_delegate: true,
                account: root_account,
                busy: false,
                inbox: Vec::new(),
            },
        );
        Self {
            limits,
            app_slot_limit,
            root,
            next_id: 1,
            next_msg_seq: 1,
            turns_used: 0,
            sessions,
            tasks: BTreeMap::new(),
            ready_queue: VecDeque::new(),
            messages: Vec::new(),
        }
    }

    fn fresh_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn task(&self, id: TaskId) -> Option<&ScheduledTask> {
        self.tasks.get(&id)
    }

    pub fn active_slots(&self) -> usize {
        self.sessions.values().filter(|s| s.busy).count()
    }

    pub fn turns_used(&self) -> usize {
        self.turns_used
    }

    /// Inicia ou encerra o turno da raiz (liberando a vaga ao encerrar).
    pub fn set_session_busy(&mut self, session: SessionKey, busy: bool) -> Result<(), ToolError> {
        let Some(slot) = self.sessions.get_mut(&session) else {
            return Err(ToolError::Forbidden("sessão desconhecida".into()));
        };
        if busy && slot.busy {
            return Err(ToolError::Conflict(
                "sessão já está com turno em andamento".into(),
            ));
        }
        if busy {
            self.turns_used += 1;
        }
        slot.busy = busy;
        Ok(())
    }

    /// Delega uma tarefa, validando autoridade, profundidade, limites e ausência de ciclos no DAG
    /// (incluindo esperas implícitas de ancestrais pela própria subárvore).
    #[allow(clippy::too_many_arguments)]
    pub fn delegate(
        &mut self,
        from: SessionKey,
        target: Provider,
        account: String,
        can_delegate: bool,
        depends_on: Vec<TaskId>,
    ) -> Result<TaskId, ToolError> {
        let Some(parent_slot) = self.sessions.get(&from).cloned() else {
            return Err(ToolError::Forbidden("sessão remetente desconhecida".into()));
        };
        if !parent_slot.can_delegate {
            return Err(ToolError::Forbidden(
                "este papel não tem permissão para delegar".into(),
            ));
        }
        let depth = parent_slot.depth + 1;
        if depth > self.limits.max_depth {
            return Err(ToolError::LimitReached(format!(
                "profundidade máxima ({}) atingida",
                self.limits.max_depth
            )));
        }
        if self.tasks.len() >= self.limits.max_tasks {
            return Err(ToolError::LimitReached(format!(
                "limite de {} tarefas atingido",
                self.limits.max_tasks
            )));
        }
        // Reserva 1 turno de síntese para a raiz.
        if self.turns_used + 1 >= self.limits.max_turns {
            return Err(ToolError::LimitReached(
                "limite de turnos atingido (reservado turno de síntese)".into(),
            ));
        }

        // Valida existência das dependências e impede ciclos / espera implícita por ancestral.
        let ancestors = self.ancestor_tasks(from);
        for &dep in &depends_on {
            if !self.tasks.contains_key(&dep) {
                return Err(ToolError::InvalidRequest(format!(
                    "dependência desconhecida: {dep}"
                )));
            }
            if ancestors.contains(&dep) {
                return Err(ToolError::Cycle(format!(
                    "dependência {dep} cria ciclo implícito com ancestral que aguarda esta subárvore"
                )));
            }
        }

        let id = TaskId(self.fresh_id());
        let child = SessionKey(self.fresh_id());
        let attempt = AttemptId(self.fresh_id());

        let initial_state = self.compute_initial_state(&depends_on);
        if initial_state == ScheduledState::Ready {
            self.ready_queue.push_back(id);
        }

        self.tasks.insert(
            id,
            ScheduledTask {
                id,
                parent: from,
                child,
                depth,
                target,
                account: account.clone(),
                can_delegate,
                depends_on,
                state: initial_state,
                attempt,
                attempts_used: 0,
                result: None,
            },
        );
        self.sessions.insert(
            child,
            SessionSlot {
                depth,
                parent: Some(from),
                task: Some(id),
                can_delegate,
                account,
                busy: false,
                inbox: Vec::new(),
            },
        );
        Ok(id)
    }

    /// Adiciona uma dependência extra entre tarefas existentes, rejeitando ciclos diretos ou
    /// indiretos.
    pub fn add_dependency(&mut self, task: TaskId, prereq: TaskId) -> Result<(), ToolError> {
        if task == prereq {
            return Err(ToolError::Cycle(
                "tarefa não pode depender de si mesma".into(),
            ));
        }
        if !self.tasks.contains_key(&task) || !self.tasks.contains_key(&prereq) {
            return Err(ToolError::InvalidRequest("tarefa desconhecida".into()));
        }
        if self.reaches(prereq, task) {
            return Err(ToolError::Cycle(format!(
                "dependência {task} → {prereq} fecha um ciclo"
            )));
        }
        let parent = self.tasks[&task].parent;
        if self.ancestor_tasks(parent).contains(&prereq) {
            return Err(ToolError::Cycle(format!(
                "dependência {prereq} aguarda ancestral de {task}"
            )));
        }
        let t = self.tasks.get_mut(&task).unwrap();
        if !t.depends_on.contains(&prereq) {
            t.depends_on.push(prereq);
        }
        let new_state = self.compute_initial_state(&self.tasks[&task].depends_on);
        if !matches!(self.tasks[&task].state, ScheduledState::Running)
            && !self.tasks[&task].state.is_final()
        {
            self.tasks.get_mut(&task).unwrap().state = new_state;
        }
        Ok(())
    }

    fn reaches(&self, start: TaskId, target: TaskId) -> bool {
        let mut stack = vec![start];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if cur == target {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(t) = self.tasks.get(&cur) {
                stack.extend(t.depends_on.iter().copied());
            }
        }
        false
    }

    fn ancestor_tasks(&self, mut session: SessionKey) -> BTreeSet<TaskId> {
        let mut set = BTreeSet::new();
        while let Some(slot) = self.sessions.get(&session) {
            if let Some(tid) = slot.task {
                set.insert(tid);
            }
            match slot.parent {
                Some(p) => session = p,
                None => break,
            }
        }
        set
    }

    fn compute_initial_state(&self, depends_on: &[TaskId]) -> ScheduledState {
        for &dep in depends_on {
            match &self.tasks[&dep].state {
                ScheduledState::Done => {}
                ScheduledState::Failed(r) => {
                    return ScheduledState::Blocked(format!("pré-requisito {dep} falhou: {r}"));
                }
                ScheduledState::Canceled => {
                    return ScheduledState::Blocked(format!("pré-requisito {dep} foi cancelado"));
                }
                _ => {
                    return ScheduledState::Blocked(format!("aguardando {dep}"));
                }
            }
        }
        ScheduledState::Ready
    }

    /// Despacha tarefas prontas respeitando os tetos de concorrência (execução, conta e app) e
    /// o limite de turnos (reservando o turno de síntese da raiz).
    pub fn dispatch_ready(&mut self) -> Vec<(TaskId, SessionKey, AttemptId)> {
        let mut dispatched = Vec::new();
        let max_slots = self.limits.max_concurrent_per_run.min(self.app_slot_limit);
        let mut remaining = VecDeque::new();

        while let Some(tid) = self.ready_queue.pop_front() {
            let Some(t) = self.tasks.get(&tid) else {
                continue;
            };
            if t.state != ScheduledState::Ready {
                continue;
            }
            let account_busy = self
                .sessions
                .values()
                .filter(|s| s.busy && s.account == t.account)
                .count();
            if self.active_slots() >= max_slots
                || account_busy >= self.limits.max_concurrent_per_account
                || self.turns_used + 1 >= self.limits.max_turns
            {
                remaining.push_back(tid);
                continue;
            }
            let child = t.child;
            let attempt = t.attempt;
            self.turns_used += 1;
            let t_mut = self.tasks.get_mut(&tid).unwrap();
            t_mut.state = ScheduledState::Running;
            t_mut.attempts_used += 1;
            if let Some(s) = self.sessions.get_mut(&child) {
                s.busy = true;
            }
            dispatched.push((tid, child, attempt));
        }
        self.ready_queue = remaining;
        dispatched
    }

    /// Registra o fim de turno de um executor que delegou filhos e agora aguarda (libera vaga!).
    pub fn park_waiting_for_children(&mut self, session: SessionKey) -> Result<(), ToolError> {
        let Some(slot) = self.sessions.get_mut(&session) else {
            return Err(ToolError::Forbidden("sessão desconhecida".into()));
        };
        slot.busy = false;
        Ok(())
    }

    /// Submissão explícita de resultado (`submit_result`), validando a tentativa ativa.
    pub fn submit_result(
        &mut self,
        from: SessionKey,
        submission: ResultSubmission,
    ) -> Result<TaskId, ToolError> {
        let Some(task_id) = self.sessions.get(&from).and_then(|s| s.task) else {
            return Err(ToolError::Forbidden(
                "apenas tarefas delegadas enviam submit_result".into(),
            ));
        };
        let task = self.tasks.get_mut(&task_id).unwrap();
        if task.attempt != submission.attempt {
            return Err(ToolError::StaleAttempt(format!(
                "tentativa {} substituída pela {}",
                submission.attempt, task.attempt
            )));
        }
        if task.state.is_final() {
            return Err(ToolError::StaleAttempt("tarefa já encerrada".into()));
        }
        let accepted = submission.accepted;
        let summary = submission.summary.clone();
        task.result = Some(submission);
        task.state = if accepted {
            ScheduledState::Done
        } else {
            ScheduledState::Failed(summary)
        };
        if let Some(s) = self.sessions.get_mut(&from) {
            s.busy = false;
        }
        self.unblock_dependents();
        Ok(task_id)
    }

    fn unblock_dependents(&mut self) {
        let ids: Vec<TaskId> = self.tasks.keys().copied().collect();
        for id in ids {
            if matches!(self.tasks[&id].state, ScheduledState::Blocked(_)) {
                let next = self.compute_initial_state(&self.tasks[&id].depends_on);
                self.tasks.get_mut(&id).unwrap().state = next.clone();
                if next == ScheduledState::Ready && !self.ready_queue.contains(&id) {
                    self.ready_queue.push_back(id);
                }
            }
        }
    }

    /// Cancela uma subárvore (só pai/ancestral ou usuário), preservando irmãos independentes.
    pub fn cancel_subtree(
        &mut self,
        actor: Option<SessionKey>,
        task: TaskId,
    ) -> Result<Vec<TaskId>, ToolError> {
        let Some(t) = self.tasks.get(&task) else {
            return Err(ToolError::InvalidRequest("tarefa desconhecida".into()));
        };
        if let Some(caller) = actor
            && caller != self.root
            && t.parent != caller
            && !self.is_ancestor_session(caller, t.child)
        {
            return Err(ToolError::Forbidden(
                "sem autoridade sobre esta subárvore".into(),
            ));
        }
        let mut canceled = Vec::new();
        let mut stack = vec![task];
        while let Some(cur) = stack.pop() {
            let child_sess = self.tasks[&cur].child;
            if !self.tasks[&cur].state.is_final() {
                self.tasks.get_mut(&cur).unwrap().state = ScheduledState::Canceled;
                if let Some(s) = self.sessions.get_mut(&child_sess) {
                    s.busy = false;
                }
                canceled.push(cur);
            }
            let children: Vec<TaskId> = self
                .tasks
                .values()
                .filter(|other| other.parent == child_sess)
                .map(|other| other.id)
                .collect();
            stack.extend(children);
        }
        self.unblock_dependents();
        Ok(canceled)
    }

    fn is_ancestor_session(&self, ancestor: SessionKey, mut session: SessionKey) -> bool {
        while let Some(parent) = self.sessions.get(&session).and_then(|s| s.parent) {
            if parent == ancestor {
                return true;
            }
            session = parent;
        }
        false
    }

    /// Mensagem lateral entre membros autorizados da mesma execução.
    pub fn send_message(
        &mut self,
        from: SessionKey,
        to: SessionKey,
        topic: String,
        body: String,
        references: Vec<String>,
    ) -> Result<u64, ToolError> {
        if !self.sessions.contains_key(&from) || !self.sessions.contains_key(&to) {
            return Err(ToolError::Forbidden(
                "remetente ou destinatário fora da execução".into(),
            ));
        }
        if from == to {
            return Err(ToolError::InvalidRequest(
                "não é permitido enviar mensagem para a própria sessão".into(),
            ));
        }
        if topic.trim().is_empty() || body.trim().is_empty() || body.chars().count() > 4000 {
            return Err(ToolError::InvalidRequest(
                "tópico vazio ou mensagem fora do limite".into(),
            ));
        }
        let seq = self.next_msg_seq;
        self.next_msg_seq += 1;
        if let Some(slot) = self.sessions.get_mut(&to) {
            slot.inbox.push(format!("[{topic}] {body}"));
        }
        self.messages.push(LateralMessage {
            seq,
            from,
            to,
            topic,
            body,
            references,
            delivered: false,
        });
        Ok(seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equipe_tres_niveis_executa_com_uma_vaga_sem_deadlock() {
        let limits = TeamLimits {
            max_concurrent_per_run: 1,
            max_concurrent_per_account: 1,
            max_depth: 2,
            ..TeamLimits::default()
        };
        let mut sched = Scheduler::new(limits, 1, "conta-unica".into());

        // Nível 0 (raiz) delega para nível 1 (filho) e encerra turno liberando a única vaga.
        sched.set_session_busy(sched.root, true).unwrap();
        let t_child = sched
            .delegate(
                sched.root,
                Provider::Codex,
                "conta-unica".into(),
                true,
                vec![],
            )
            .unwrap();
        assert!(sched.dispatch_ready().is_empty()); // vaga ainda ocupada pela raiz
        sched.set_session_busy(sched.root, false).unwrap();

        // Filho pega a única vaga, delega para nível 2 (neto) e libera a vaga aguardando.
        let dispatched = sched.dispatch_ready();
        assert_eq!(dispatched.len(), 1);
        let (_, child_sess, child_attempt) = dispatched[0];
        let t_grand = sched
            .delegate(
                child_sess,
                Provider::Opencode,
                "conta-unica".into(),
                false,
                vec![],
            )
            .unwrap();
        // Nível 3 seria recusado (max_depth = 2).
        let grand_sess = sched.task(t_grand).unwrap().child;
        assert!(matches!(
            sched.delegate(
                grand_sess,
                Provider::Claude,
                "conta-unica".into(),
                false,
                vec![]
            ),
            Err(ToolError::Forbidden(_))
        ));
        sched.park_waiting_for_children(child_sess).unwrap();

        // Neto pega a única vaga e conclui.
        let dispatched = sched.dispatch_ready();
        assert_eq!(dispatched.len(), 1);
        let (tid, g_sess, g_attempt) = dispatched[0];
        assert_eq!(tid, t_grand);
        sched
            .submit_result(
                g_sess,
                ResultSubmission {
                    attempt: g_attempt,
                    accepted: true,
                    summary: "testes analisados".into(),
                    tests: vec!["cargo test".into()],
                    files: vec![],
                    pending: vec![],
                },
            )
            .unwrap();
        assert_eq!(sched.active_slots(), 0);

        // Filho retoma e conclui.
        sched
            .submit_result(
                child_sess,
                ResultSubmission {
                    attempt: child_attempt,
                    accepted: true,
                    summary: "implementação pronta".into(),
                    tests: vec![],
                    files: vec!["src/events.rs".into()],
                    pending: vec![],
                },
            )
            .unwrap();
        assert_eq!(sched.task(t_child).unwrap().state, ScheduledState::Done);
        assert_eq!(sched.task(t_grand).unwrap().state, ScheduledState::Done);
    }

    #[test]
    fn dag_bloqueia_ciclos_diretos_indiretos_e_espera_de_ancestral() {
        let mut sched = Scheduler::new(TeamLimits::default(), 4, "a".into());
        let t1 = sched
            .delegate(sched.root, Provider::Codex, "a".into(), true, vec![])
            .unwrap();
        let t2 = sched
            .delegate(sched.root, Provider::Claude, "b".into(), false, vec![t1])
            .unwrap();
        assert!(matches!(
            sched.task(t2).unwrap().state,
            ScheduledState::Blocked(_)
        ));
        // Ciclo direto e indireto recusados.
        assert!(matches!(
            sched.add_dependency(t1, t1),
            Err(ToolError::Cycle(_))
        ));
        assert!(matches!(
            sched.add_dependency(t1, t2),
            Err(ToolError::Cycle(_))
        ));

        // Filho de t1 não pode depender do próprio ancestral t1.
        let child_sess = sched.task(t1).unwrap().child;
        assert!(matches!(
            sched.delegate(child_sess, Provider::Opencode, "c".into(), false, vec![t1]),
            Err(ToolError::Cycle(_))
        ));

        // Falha de pré-requisito mantém dependente bloqueado com motivo visível.
        let d = sched.dispatch_ready();
        sched
            .submit_result(
                d[0].1,
                ResultSubmission {
                    attempt: d[0].2,
                    accepted: false,
                    summary: "compilação quebrou".into(),
                    tests: vec![],
                    files: vec![],
                    pending: vec![],
                },
            )
            .unwrap();
        assert!(matches!(
            &sched.task(t2).unwrap().state,
            ScheduledState::Blocked(reason) if reason.contains("falhou")
        ));
    }

    #[test]
    fn mensagens_laterais_e_cancelamento_de_subarvore_preservam_irmaos() {
        let mut sched = Scheduler::new(TeamLimits::default(), 4, "a".into());
        let t1 = sched
            .delegate(sched.root, Provider::Codex, "a".into(), true, vec![])
            .unwrap();
        let t2 = sched
            .delegate(sched.root, Provider::Claude, "b".into(), false, vec![])
            .unwrap();
        let s1 = sched.task(t1).unwrap().child;
        let s2 = sched.task(t2).unwrap().child;
        let t1_sub = sched
            .delegate(s1, Provider::Opencode, "c".into(), false, vec![])
            .unwrap();

        let seq = sched
            .send_message(
                s1,
                s2,
                "contrato".into(),
                "evento NotificationSent publicado".into(),
                vec!["src/events.rs".into()],
            )
            .unwrap();
        assert_eq!(seq, 1);

        // s2 não tem autoridade para cancelar subárvore de t1.
        assert!(matches!(
            sched.cancel_subtree(Some(s2), t1),
            Err(ToolError::Forbidden(_))
        ));

        // Raiz cancela t1 (e seu filho t1_sub), preservando irmão t2.
        let canceled = sched.cancel_subtree(Some(sched.root), t1).unwrap();
        assert!(canceled.contains(&t1));
        assert!(canceled.contains(&t1_sub));
        assert_eq!(sched.task(t2).unwrap().state, ScheduledState::Ready);
    }
}
