//! Despacho dos `UiCommand` emitidos pela faixa e pelo painel lateral de Orquestração.

use eframe::egui;

use crate::orchestration::domain::TaskState;
use crate::orchestration::projection::{BoardColumn, RunStatus, UiCommand};
use crate::ui::side_pane::SidePane;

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
                    let needs_reopen = self.orch.live.get(&run_id).and_then(|r| {
                        if r.driver.orchestrator().paused() {
                            r.db_path.clone()
                        } else {
                            None
                        }
                    });
                    if let Some(path) = needs_reopen {
                        // Se já estava pausado sem pendências incertas, retoma; caso contrário
                        // abre a reconciliação explícita antes de despachar qualquer tarefa.
                        let has_uncertain = self
                            .orch
                            .live
                            .get(&run_id)
                            .map(|r| {
                                !r.driver.orchestrator().uncertain_tasks().is_empty()
                                    || r.driver.orchestrator().uncertain_delivery().is_some()
                            })
                            .unwrap_or(false);
                        if has_uncertain {
                            self.confirm_recovery_resume(&run_id);
                        } else {
                            self.reopen_saved_run(&run_id, &path, ctx);
                            let still_uncertain = self
                                .orch
                                .live
                                .get(&run_id)
                                .map(|r| {
                                    !r.driver.orchestrator().uncertain_tasks().is_empty()
                                        || r.driver.orchestrator().uncertain_delivery().is_some()
                                })
                                .unwrap_or(false);
                            if !still_uncertain {
                                self.confirm_recovery_resume(&run_id);
                            }
                        }
                    } else if let Some(v) = self.orch.views.get_mut(&run_id)
                        && v.status == RunStatus::Paused
                    {
                        v.status = RunStatus::Active;
                    }
                }
                UiCommand::CancelRun { run_id } => {
                    if let Some(chat) = self.chats.get_mut(&run_id) {
                        chat.private_mcp.clear();
                    }
                    if let Some(mut run) = self.orch.live.remove(&run_id) {
                        run.driver.revoke_root_bridge();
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
