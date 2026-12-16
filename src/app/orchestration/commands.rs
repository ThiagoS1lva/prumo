//! Despacho dos `UiCommand` emitidos pela faixa e pelo painel lateral de Orquestração.

use crate::orchestration::domain::TaskState;
use crate::orchestration::projection::{BoardColumn, RunStatus, UiCommand};
use crate::ui::side_pane::SidePane;

use crate::app::PrumoApp;

impl PrumoApp {
    fn send_run_summary(&mut self, id: &str, ctx: &eframe::egui::Context) -> anyhow::Result<()> {
        let Some(run) = self.orch.live.get_mut(id) else {
            return Ok(());
        };
        if !run.driver.has_external_root() {
            return run.driver.send_recovery_summary();
        }
        let text = run.driver.recovery_message()?;
        let started = self
            .try_root_turn(id, &text, ctx)
            .map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            started,
            "{}",
            self.config.language.t(
                "Conversa ocupada. Tente enviar o resumo novamente quando o turno terminar.",
                "Chat busy. Try sending the summary again when the turn ends."
            )
        );
        if let Some(run) = self.orch.live.get_mut(id) {
            run.driver.notify_external_root_turn_started(Some(&text));
            run.driver.mark_recovery_sent();
        }
        Ok(())
    }

    /// Aplica os comandos emitidos pela faixa ou pelo painel lateral de Orquestração.
    pub(in crate::app) fn apply_orchestration_commands(&mut self, ctx: &eframe::egui::Context) {
        self.poll_delivery_jobs();
        self.poll_source_fetch(ctx);
        self.resume_deferred_orchestration(ctx);
        for cmd in std::mem::take(&mut self.orch.pending) {
            match cmd {
                UiCommand::OpenPanel { .. } => {
                    if self.config.orchestration_enabled {
                        self.side_pane = Some(SidePane::Orchestration);
                    }
                }
                UiCommand::PauseRun { run_id } => {
                    // Pausa em execução: fecha só as filhas e mantém o diário aberto.
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        match run.driver.pause() {
                            Ok(()) => {
                                let approvals = run.driver.pending_approvals(&run_id);
                                let view = run.driver.view(
                                    &run_id,
                                    &run.team.team_name,
                                    run.root_provider,
                                    approvals,
                                );
                                self.orch.views.insert(run_id.clone(), view);
                            }
                            Err(e) => {
                                self.orch
                                    .errors
                                    .insert(run_id.to_string(), format!("{e:#}"));
                            }
                        }
                    }
                }
                UiCommand::ResumeRun { run_id } => {
                    // Com tarefas ou entrega incertas, as escolhas do painel de reconciliação
                    // decidem; sem elas a retomada é direta.
                    let paused = self
                        .orch
                        .live
                        .get(&run_id)
                        .is_some_and(|r| r.driver.orchestrator().paused());
                    if paused {
                        self.confirm_recovery_resume(&run_id);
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
                    let result = self.send_run_summary(&run_id, ctx);
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        match result {
                            Ok(()) => {
                                run.notice = None;
                                if let Some(view) = self.orch.views.get_mut(&run_id) {
                                    view.recovery_summary = None;
                                }
                            }
                            Err(e) => run.notice = Some(format!("{e:#}")),
                        }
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
