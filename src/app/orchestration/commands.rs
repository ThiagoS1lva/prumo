//! Despacho dos `UiCommand` emitidos pela faixa e pelo painel lateral de Orquestração.

use eframe::egui;

use crate::orchestration::domain::TaskState;
use crate::orchestration::driver::Driver;
use crate::orchestration::projection::{BoardColumn, RunStatus, UiCommand};
use crate::ui::side_pane::SidePane;

use super::AppSessionFactory;
use crate::app::PrumoApp;

impl PrumoApp {
    /// Aplica os comandos emitidos pela faixa ou pelo painel lateral de Orquestração.
    pub(in crate::app) fn apply_orchestration_commands(&mut self, ctx: &egui::Context) {
        for cmd in std::mem::take(&mut self.orch.pending) {
            match cmd {
                UiCommand::OpenPanel { .. } => {
                    if self.config.orchestration_enabled {
                        self.side_pane = Some(SidePane::Orchestration);
                    }
                }
                UiCommand::PauseRun { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id)
                        && run.persisted
                        && let Err(e) = run.driver.pause_and_save()
                    {
                        self.orch.last_error = Some(format!("{e:#}"));
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.status = RunStatus::Paused;
                    }
                }
                UiCommand::ResumeRun { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id)
                        && let Some(path) = run.db_path.clone()
                        && run.driver.orchestrator().paused()
                    {
                        let factory = AppSessionFactory::new(
                            self.config.clone(),
                            self.opencode_executable.clone(),
                        );
                        if let Ok(mut reopened) = Driver::reopen(factory, &path, ctx.clone()) {
                            let uncertain = reopened.orchestrator().uncertain_tasks();
                            let decision = reopened.orchestrator().uncertain_delivery().map(|_| {
                                crate::orchestration::recovery::DeliveryDecision::Redeliver
                            });
                            if reopened.resume(&uncertain, decision).is_ok() {
                                run.driver = reopened;
                            }
                        }
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id)
                        && v.status == RunStatus::Paused
                    {
                        v.status = RunStatus::Active;
                    }
                }
                UiCommand::CancelRun { run_id } => {
                    if let Some(mut run) = self.orch.live.remove(&run_id) {
                        run.driver.shutdown();
                    }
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
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        let _ = run.driver.cancel_task(task);
                    }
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
                } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        run.driver.answer_approval(&approval_id, true);
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.approvals.retain(|a| a.id != approval_id);
                        if v.approvals.is_empty() && v.status == RunStatus::NeedsIntervention {
                            v.status = RunStatus::Active;
                        }
                    }
                }
                UiCommand::DenyItem {
                    run_id,
                    approval_id,
                } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        run.driver.answer_approval(&approval_id, false);
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.approvals.retain(|a| a.id != approval_id);
                        if v.approvals.is_empty() && v.status == RunStatus::NeedsIntervention {
                            v.status = RunStatus::Active;
                        }
                    }
                }
                UiCommand::SendRecoverySummary { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        let _ = run.driver.send_recovery_summary();
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.recovery_summary = None;
                    }
                }
                UiCommand::OpenTaskChat { run_id, task } => {
                    self.orch.inspecting_task = Some((run_id, task));
                    if self.config.orchestration_enabled {
                        self.side_pane = Some(SidePane::Orchestration);
                    }
                }
            }
        }
    }
}
