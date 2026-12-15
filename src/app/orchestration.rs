//! Adaptador do Modo Orquestração no `PrumoApp`: gerencia projeções por conversa, estado visual
//! isolado por painel, catálogo local de equipes e despacho de `UiCommand`.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::model::Provider;
use crate::orchestration::domain::TaskState;
use crate::orchestration::projection::{BoardColumn, OrchestrationView, RunStatus, UiCommand};
use crate::orchestration::teams::TeamRegistry;
use crate::ui::orchestration::{OrchUiState, panel, strip};
use crate::ui::side_pane::SidePane;

use super::PrumoApp;

pub(crate) struct OrchController {
    pub teams: TeamRegistry,
    pub views: HashMap<String, OrchestrationView>,
    pub ui_state: HashMap<String, OrchUiState>,
    pub pending: Vec<UiCommand>,
}

impl Default for OrchController {
    fn default() -> Self {
        Self {
            teams: TeamRegistry::with_defaults(),
            views: HashMap::new(),
            ui_state: HashMap::new(),
            pending: Vec::new(),
        }
    }
}

impl OrchController {
    /// Cria ou retorna a visão de uma conversa para exibição no painel quando ainda não há
    /// execução ativa registrada.
    pub fn view_or_idle(
        &self,
        chat_id: &str,
        provider: Provider,
        cwd: PathBuf,
    ) -> OrchestrationView {
        if let Some(v) = self.views.get(chat_id) {
            return v.clone();
        }
        let team_name = self
            .teams
            .default_for(&cwd)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Desenvolvimento".into());
        OrchestrationView {
            run_id: chat_id.to_string(),
            team_name,
            root_provider: provider,
            cwd,
            status: RunStatus::Paused,
            tasks: Vec::new(),
            approvals: Vec::new(),
            storage_error: None,
            recovery_summary: None,
        }
    }
}

impl PrumoApp {
    /// Desenha a faixa de orquestração acima do compositor quando o modo está ativo e há execução
    /// vinculada à conversa.
    pub(crate) fn orchestration_strip(&mut self, ui: &mut egui::Ui, chat_id: &str) {
        if !self.config.orchestration_enabled {
            return;
        }
        let Some(view) = self.orch.views.get(chat_id).cloned() else {
            return;
        };
        let state = self.orch.ui_state.entry(chat_id.to_string()).or_default();
        strip(
            ui,
            &view,
            state,
            &mut self.orch.pending,
            self.config.language,
        );
        ui.add_space(6.0);
    }

    /// Desenha o painel lateral de Orquestração para a conversa em foco.
    pub(super) fn orchestration_panel(&mut self, ui: &mut egui::Ui) {
        let (provider, chat_id) = self
            .selected()
            .map(|(p, id)| (*p, id.clone()))
            .unwrap_or_else(|| (self.config.last_provider, "nova".to_string()));
        let cwd = self.current_working_directory().unwrap_or_default();
        let view = self.orch.view_or_idle(&chat_id, provider, cwd);
        let teams = self.orch.teams.teams.clone();
        let state = self.orch.ui_state.entry(chat_id).or_default();
        panel(
            ui,
            &view,
            &teams,
            state,
            &mut self.orch.pending,
            self.config.language,
        );
    }

    /// Aplica os comandos emitidos pela faixa ou pelo painel lateral de Orquestração.
    pub(super) fn apply_orchestration_commands(&mut self) {
        for cmd in std::mem::take(&mut self.orch.pending) {
            match cmd {
                UiCommand::OpenPanel { .. } => {
                    if self.config.orchestration_enabled {
                        self.side_pane = Some(SidePane::Orchestration);
                    }
                }
                UiCommand::PauseRun { run_id } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.status = RunStatus::Paused;
                    }
                }
                UiCommand::ResumeRun { run_id } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id)
                        && v.status == RunStatus::Paused
                    {
                        v.status = RunStatus::Active;
                    }
                }
                UiCommand::CancelRun { run_id } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.status = RunStatus::Canceled;
                        for task in &mut v.tasks {
                            if !task.state.is_final() {
                                task.state = TaskState::Canceled;
                                task.column = BoardColumn::Canceled;
                            }
                        }
                        v.approvals.clear();
                    }
                }
                UiCommand::CancelTask { run_id, task } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id)
                        && let Some(t) = v.tasks.iter_mut().find(|t| t.id == task)
                        && !t.state.is_final()
                    {
                        t.state = TaskState::Canceled;
                        t.column = BoardColumn::Canceled;
                    }
                }
                UiCommand::ApproveItem {
                    run_id,
                    approval_id,
                }
                | UiCommand::DenyItem {
                    run_id,
                    approval_id,
                } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.approvals.retain(|a| a.id != approval_id);
                        if v.approvals.is_empty() && v.status == RunStatus::NeedsIntervention {
                            v.status = RunStatus::Active;
                        }
                    }
                }
                UiCommand::SendRecoverySummary { run_id } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.recovery_summary = None;
                    }
                }
                UiCommand::OpenTaskChat { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::domain::{AttemptId, SessionKey, TaskId};
    use crate::orchestration::projection::TaskView;

    #[test]
    fn comandos_de_orquestracao_isolam_execucoes_por_run_id() {
        let mut ctrl = OrchController::default();
        let make_view = |id: &str| OrchestrationView {
            run_id: id.into(),
            team_name: "Desenvolvimento".into(),
            root_provider: Provider::Claude,
            cwd: PathBuf::from(r"D:\projetos\exemplo"),
            status: RunStatus::Active,
            tasks: vec![TaskView {
                id: TaskId(1),
                parent: SessionKey(0),
                depth: 1,
                role: "Implementação".into(),
                objective: "Tarefa".into(),
                target: Provider::Codex,
                model: None,
                attempt: AttemptId(1),
                state: TaskState::Running,
                column: BoardColumn::Running,
                depends_on: vec![],
                cwd: PathBuf::from(r"D:\projetos\exemplo"),
                result_summary: None,
            }],
            approvals: vec![],
            storage_error: None,
            recovery_summary: None,
        };
        ctrl.views.insert("run-1".into(), make_view("run-1"));
        ctrl.views.insert("run-2".into(), make_view("run-2"));
        assert_eq!(ctrl.views["run-1"].status, RunStatus::Active);
        assert_eq!(ctrl.views["run-2"].status, RunStatus::Active);

        // Pausar run-1 não afeta run-2.
        if let Some(v) = ctrl.views.get_mut("run-1") {
            v.status = RunStatus::Paused;
        }
        assert_eq!(ctrl.views["run-1"].status, RunStatus::Paused);
        assert_eq!(ctrl.views["run-2"].status, RunStatus::Active);
    }
}
