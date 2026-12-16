//! Projeção somente-leitura do núcleo para a interface (faixa, árvore, quadro, detalhe e
//! aprovações). A UI nunca lê estruturas mutáveis internas nem executa I/O na thread de desenho.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::domain::{AttemptId, SessionKey, TaskId, TaskState};
use super::state::RunState;
use crate::model::Provider;

/// Colunas do quadro por estado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BoardColumn {
    Blocked,
    Running,
    Waiting,
    Done,
    Failed,
    Canceled,
}

/// Estado resumido de uma execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Conversa sem execução (só o painel aberto): nada a pausar, retomar ou cancelar.
    Idle,
    Active,
    Paused,
    NeedsIntervention,
    Completed,
    Canceled,
}

/// Item de tarefa projetado para árvore, quadro e painel de detalhe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskView {
    pub id: TaskId,
    pub parent: SessionKey,
    pub depth: u8,
    pub role: String,
    pub objective: String,
    pub target: Provider,
    pub model: Option<String>,
    pub attempt: AttemptId,
    pub state: TaskState,
    pub column: BoardColumn,
    pub depends_on: Vec<TaskId>,
    pub cwd: PathBuf,
    pub result_summary: Option<String>,
}

/// Pedido de aprovação pendente vinculado à tentativa e ao alvo exato.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalView {
    pub id: String,
    pub run_id: String,
    pub task: Option<TaskId>,
    pub attempt: Option<AttemptId>,
    pub provider: Provider,
    pub account: Option<String>,
    pub action: String,
    pub target_path: PathBuf,
    pub scope: String,
    /// Pergunta ao usuário (não é permitir/negar): responde-se na conversa da tarefa.
    pub is_question: bool,
}

/// Projeção completa de uma execução de orquestração para um painel/conversa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestrationView {
    pub run_id: String,
    pub team_name: String,
    pub root_provider: Provider,
    pub cwd: PathBuf,
    pub status: RunStatus,
    pub tasks: Vec<TaskView>,
    pub approvals: Vec<ApprovalView>,
    pub storage_error: Option<String>,
    pub recovery_summary: Option<String>,
}

/// Ações que a interface emite sempre apontando para uma execução específica.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    OpenPanel { run_id: String },
    PauseRun { run_id: String },
    ResumeRun { run_id: String },
    CancelRun { run_id: String },
    CancelTask { run_id: String, task: TaskId },
    ApproveItem { run_id: String, approval_id: String },
    DenyItem { run_id: String, approval_id: String },
    OpenTaskChat { run_id: String, task: TaskId },
    SendRecoverySummary { run_id: String },
}

impl UiCommand {
    /// Execução a que o comando se refere.
    pub fn run_id_mut(&mut self) -> &mut String {
        match self {
            Self::OpenPanel { run_id }
            | Self::PauseRun { run_id }
            | Self::ResumeRun { run_id }
            | Self::CancelRun { run_id }
            | Self::CancelTask { run_id, .. }
            | Self::ApproveItem { run_id, .. }
            | Self::DenyItem { run_id, .. }
            | Self::OpenTaskChat { run_id, .. }
            | Self::SendRecoverySummary { run_id } => run_id,
        }
    }
}

impl OrchestrationView {
    pub(super) fn from_state(
        run_id: impl Into<String>,
        team_name: impl Into<String>,
        root_provider: Provider,
        state: &RunState,
        approvals: Vec<ApprovalView>,
        storage_error: Option<String>,
        recovery_summary: Option<String>,
    ) -> Self {
        let mut session_task: BTreeMap<SessionKey, TaskId> = BTreeMap::new();
        for (id, t) in &state.tasks {
            session_task.insert(t.child, *id);
        }

        let mut tasks = Vec::with_capacity(state.tasks.len());
        for (id, t) in &state.tasks {
            let depth = compute_depth(t.parent, state, &session_task);
            let (role, objective) = (t.display_role(), t.display_objective());
            let has_approval = approvals.iter().any(|a| a.task == Some(*id));
            let column = match &t.state {
                TaskState::Running if has_approval => BoardColumn::Waiting,
                TaskState::Running => BoardColumn::Running,
                TaskState::Waiting | TaskState::Uncertain(_) | TaskState::Canceling => {
                    BoardColumn::Waiting
                }
                TaskState::Done => BoardColumn::Done,
                TaskState::Failed(_) => BoardColumn::Failed,
                TaskState::Canceled => BoardColumn::Canceled,
            };
            let result_summary = t.outcome.as_ref().map(|o| match o {
                super::domain::Outcome::Done(s) | super::domain::Outcome::Failed(s) => {
                    s.lines().take(10).collect::<Vec<_>>().join("\n")
                }
            });
            tasks.push(TaskView {
                id: *id,
                parent: t.parent,
                depth,
                role,
                objective,
                target: t.target,
                model: state
                    .agents
                    .iter()
                    .find(|a| a.provider == t.target)
                    .and_then(|a| a.model.clone()),
                attempt: AttemptId(t.attempts.max(1).into()),
                state: t.state.clone(),
                column,
                depends_on: t.depends_on.clone(),
                cwd: state.cwd.clone(),
                result_summary,
            });
        }

        let has_uncertain = tasks
            .iter()
            .any(|t| matches!(t.state, TaskState::Uncertain(_)));
        let all_final = !tasks.is_empty() && tasks.iter().all(|t| t.state.is_final());
        let status = if state.canceled {
            RunStatus::Canceled
        } else if storage_error.is_some() || has_uncertain || !approvals.is_empty() {
            RunStatus::NeedsIntervention
        } else if state.paused {
            RunStatus::Paused
        } else if all_final {
            RunStatus::Completed
        } else {
            RunStatus::Active
        };

        Self {
            run_id: run_id.into(),
            team_name: team_name.into(),
            root_provider,
            cwd: state.cwd.clone(),
            status,
            tasks,
            approvals,
            storage_error,
            recovery_summary,
        }
    }

    pub fn running_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.column == BoardColumn::Running)
            .count()
    }

    pub fn waiting_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| matches!(t.column, BoardColumn::Waiting | BoardColumn::Blocked))
            .count()
            // A tarefa com aprovação já está na coluna Aguardando: conta só a aprovação solta.
            + self
                .approvals
                .iter()
                .filter(|a| {
                    a.task.is_none_or(|id| {
                        !self.tasks.iter().any(|t| {
                            t.id == id
                                && matches!(t.column, BoardColumn::Waiting | BoardColumn::Blocked)
                        })
                    })
                })
                .count()
    }

    /// Próximo bloqueio ou atenção imediata para exibir na faixa compacta.
    pub fn next_blocker(&self) -> Option<String> {
        if let Some(err) = &self.storage_error {
            return Some(err.clone());
        }
        if let Some(a) = self.approvals.first() {
            return Some(format!("{} · {}", a.provider.label(), a.action));
        }
        if let Some(t) = self
            .tasks
            .iter()
            .find(|t| matches!(t.state, TaskState::Uncertain(_)))
        {
            return Some(format!("{} · {}", t.id, t.role));
        }
        None
    }

    /// Pré-requisitos diretos e dependentes diretos de uma tarefa selecionada.
    pub fn related(&self, selected: TaskId) -> (BTreeSet<TaskId>, BTreeSet<TaskId>) {
        let mut prereqs = BTreeSet::new();
        let mut dependents = BTreeSet::new();
        for t in &self.tasks {
            if t.id == selected {
                prereqs.extend(t.depends_on.iter().copied());
            } else if t.depends_on.contains(&selected) {
                dependents.insert(t.id);
            }
        }
        (prereqs, dependents)
    }
}

fn compute_depth(
    mut parent: SessionKey,
    state: &RunState,
    session_task: &BTreeMap<SessionKey, TaskId>,
) -> u8 {
    let mut depth = 1u8;
    let mut guard = 0;
    while parent != state.root && guard < 16 {
        guard += 1;
        if let Some(tid) = session_task.get(&parent)
            && let Some(task) = state.tasks.get(tid)
        {
            parent = task.parent;
            depth = depth.saturating_add(1);
            continue;
        }
        break;
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::clock::ManualClock;
    use crate::orchestration::core::{Limits, Orchestrator};
    use crate::orchestration::domain::AgentInfo;
    use crate::orchestration::sim::request;

    #[test]
    fn projecao_calcula_contadores_bloqueio_e_relacoes() {
        let mut orch = Orchestrator::new(
            ManualClock::default(),
            Limits::default(),
            vec![AgentInfo {
                provider: Provider::Codex,
                model: Some("gpt-5".into()),
            }],
            PathBuf::from(r"D:\projetos\exemplo"),
        );
        let t1 = orch
            .delegate(orch.root(), request("r1", Provider::Codex))
            .unwrap()
            .task;
        let mut view = OrchestrationView::from_state(
            "run-1",
            "Desenvolvimento",
            Provider::Claude,
            &orch.state,
            vec![],
            None,
            None,
        );
        assert_eq!(view.status, RunStatus::Active);
        assert_eq!(view.running_count(), 1);
        assert_eq!(view.tasks[0].attempt, AttemptId(1));
        assert_eq!(view.waiting_count(), 0);
        assert_eq!(view.tasks[0].model.as_deref(), Some("gpt-5"));

        // Simula dependência t2 -> t1 e valida realce.
        let mut t2 = view.tasks[0].clone();
        t2.id = TaskId(99);
        t2.depends_on = vec![t1];
        view.tasks.push(t2);
        let (prereqs, deps) = view.related(t1);
        assert!(prereqs.is_empty());
        assert!(deps.contains(&TaskId(99)));
        let (prereqs2, _) = view.related(TaskId(99));
        assert!(prereqs2.contains(&t1));
    }
}
