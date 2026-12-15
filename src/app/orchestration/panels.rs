//! Faixa acima do compositor e painel lateral de Orquestração no `PrumoApp`.

use eframe::egui;

use crate::model::Provider;
use crate::orchestration::domain::AgentInfo;
use crate::orchestration::memory::MemoryStore;
use crate::ui::orchestration::{OrchTab, panel, strip};
use crate::ui::orchestration_teams::{apply_team_actions, teams_editor};

use crate::app::PrumoApp;

impl PrumoApp {
    /// Desenha a faixa de orquestração (ou o ativador pré-execução) acima do compositor quando o
    /// modo está ligado.
    pub(crate) fn orchestration_strip(&mut self, ui: &mut egui::Ui, chat_id: &str) {
        if !self.config.orchestration_enabled {
            return;
        }
        let lang = self.config.language;
        if let Some(view) = self.orch.views.get(chat_id).cloned() {
            let state = self.orch.ui_state.entry(chat_id.to_string()).or_default();
            strip(ui, &view, state, &mut self.orch.pending, lang);
            if let Some(note) = self
                .orch
                .live
                .get(chat_id)
                .and_then(|r| r.notice.as_deref())
            {
                ui.label(
                    egui::RichText::new(note)
                        .size(11.0)
                        .color(crate::ui::style::TEXT_MUTED),
                );
            }
            ui.add_space(6.0);
            return;
        }

        // Conversa comum com o modo habilitado: oferece chip para armar e revisar o escopo antes
        // de iniciar uma execução real.
        let armed_team = self.orch.armed.get(chat_id).cloned();
        let mut launch: Option<(String, String)> = None;
        egui::Frame::new()
            .fill(crate::ui::style::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, crate::ui::style::BORDER))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let is_armed = armed_team.is_some();
                    let label = if is_armed {
                        lang.t("Orquestração armada", "Orchestration armed")
                    } else {
                        lang.t("Orquestrar com equipe", "Orchestrate with team")
                    };
                    if ui
                        .selectable_label(
                            is_armed,
                            egui::RichText::new(label).size(12.0).color(if is_armed {
                                crate::ui::style::PRUMO
                            } else {
                                crate::ui::style::TEXT_SECONDARY
                            }),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        if is_armed {
                            self.orch.armed.remove(chat_id);
                        } else {
                            let default_id = self
                                .orch
                                .teams
                                .active_teams()
                                .first()
                                .map(|t| t.id.clone())
                                .unwrap_or_else(|| "desenvolvimento".into());
                            self.orch.armed.insert(chat_id.to_string(), default_id);
                        }
                    }

                    if let Some(team_id) = self.orch.armed.get(chat_id).cloned() {
                        let active_teams: Vec<(String, String)> = self
                            .orch
                            .teams
                            .active_teams()
                            .into_iter()
                            .map(|t| (t.id.clone(), t.name.clone()))
                            .collect();
                        for (tid, tname) in active_teams {
                            if ui
                                .selectable_label(
                                    tid == team_id,
                                    egui::RichText::new(tname).size(11.5),
                                )
                                .clicked()
                            {
                                self.orch.armed.insert(chat_id.to_string(), tid);
                            }
                        }
                    }
                });

                if let Some(team_id) = self.orch.armed.get(chat_id).cloned() {
                    let cwd = self
                        .active_cwd(chat_id)
                        .or_else(|| self.current_working_directory())
                        .unwrap_or_default();
                    let limits = self
                        .orch
                        .teams
                        .get(&team_id)
                        .map(|t| t.limits.clone())
                        .unwrap_or_default();
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · max {} tarefas · nível ≤ {}",
                            cwd.display(),
                            limits.max_tasks,
                            limits.max_depth
                        ))
                        .size(11.0)
                        .color(crate::ui::style::TEXT_MUTED),
                    );
                    let draft = self
                        .orch
                        .draft_objective
                        .entry(chat_id.to_string())
                        .or_default();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        use super::LaunchSourceKind;
                        for (kind, label) in [
                            (LaunchSourceKind::Objective, lang.t("Objetivo", "Objective")),
                            (LaunchSourceKind::Issue, "Issue #"),
                            (LaunchSourceKind::PullRequest, "PR #"),
                        ] {
                            if ui.selectable_label(draft.kind == kind, label).clicked() {
                                draft.kind = kind;
                            }
                        }
                        if draft.kind != LaunchSourceKind::Objective {
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.number)
                                    .desired_width(60.0)
                                    .hint_text("123"),
                            );
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.text)
                                .desired_width((ui.available_width() - 140.0).max(120.0))
                                .hint_text(lang.t(
                                    "Objetivo, resumo da issue ou PR para a equipe...",
                                    "Objective, issue or PR summary for the team...",
                                )),
                        );
                        if ui
                            .button(
                                egui::RichText::new(lang.t("Iniciar", "Start"))
                                    .color(crate::ui::style::PRUMO)
                                    .strong(),
                            )
                            .clicked()
                        {
                            launch = Some((team_id, draft.text.clone()));
                        }
                    });
                    if let Some(err) = &self.orch.last_error {
                        ui.label(
                            egui::RichText::new(err)
                                .size(11.0)
                                .color(crate::ui::style::RED),
                        );
                    }
                }
            });
        ui.add_space(6.0);
        if let Some((team_id, objective)) = launch {
            let ctx = ui.ctx().clone();
            self.start_orchestration_run(chat_id, &team_id, &objective, &ctx);
        }
    }

    /// Desenha o painel lateral de Orquestração para a conversa em foco.
    pub(in crate::app) fn orchestration_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let (provider, chat_id) = self
            .selected()
            .map(|(p, id)| (*p, id.clone()))
            .unwrap_or_else(|| (self.config.last_provider, "nova".to_string()));
        let cwd = self.current_working_directory().unwrap_or_default();
        let view = self.orch.view_or_idle(&chat_id, provider, cwd.clone());
        let teams = self.orch.teams.teams.clone();
        let tab = {
            let state = self.orch.ui_state.entry(chat_id.clone()).or_default();
            panel(ui, &view, &teams, state, &mut self.orch.pending, lang);
            state.tab
        };

        // Complementos interativos ligados ao TeamRegistry, MemoryStore e MetricsLedger reais.
        match tab {
            OrchTab::Teams => {
                let default_id = self.orch.teams.default_for(&cwd).map(|t| t.id.clone());
                let mut actions = Vec::new();
                teams_editor(
                    ui,
                    &teams,
                    default_id.as_deref(),
                    &mut self.orch.team_editor,
                    &mut actions,
                    lang,
                );
                if !actions.is_empty() {
                    let available: Vec<AgentInfo> =
                        Provider::chat_providers(self.opencode_executable.is_some())
                            .iter()
                            .map(|&p| AgentInfo {
                                provider: p,
                                model: self.model_for_provider(p),
                            })
                            .collect();
                    apply_team_actions(
                        &mut self.orch.teams,
                        self.orch.teams_path.as_deref(),
                        &mut self.orch.team_editor,
                        actions,
                        provider,
                        &available,
                        &cwd,
                    );
                }
            }
            OrchTab::Memory => {
                if let Some(store) = &self.orch.memory {
                    let project_id = MemoryStore::project_identity(&cwd);
                    if let Ok(entries) = store.list_project(&project_id) {
                        for entry in entries {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} ({:?}): {}",
                                        entry.id, entry.status, entry.rationale
                                    ))
                                    .size(11.5),
                                );
                                if entry.status
                                    == crate::orchestration::memory::MemoryStatus::Proposed
                                    && ui.small_button(lang.t("Aprovar", "Approve")).clicked()
                                {
                                    let _ = store.approve(&entry.id);
                                }
                                if entry.status
                                    == crate::orchestration::memory::MemoryStatus::Approved
                                    && ui.small_button(lang.t("Revogar", "Revoke")).clicked()
                                {
                                    let _ = store.revoke(&entry.id);
                                }
                            });
                        }
                    }
                }
            }
            OrchTab::Delivery => {
                // Reconciliação explícita de tarefas/entregas incertas em execução reaberta.
                let recovery_info = self.orch.live.get(&chat_id).and_then(|run| {
                    if !run.driver.orchestrator().paused() {
                        return None;
                    }
                    let uncertain = run.driver.orchestrator().uncertain_tasks();
                    let has_delivery = run.driver.orchestrator().uncertain_delivery().is_some();
                    if uncertain.is_empty() && !has_delivery {
                        return None;
                    }
                    Some((uncertain, has_delivery))
                });
                if let Some((uncertain, has_delivery)) = recovery_info {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.t(
                            "Reconciliação antes de retomar (escolha o que repetir):",
                            "Reconciliation before resuming (choose what to retry):",
                        ))
                        .size(11.5)
                        .strong()
                        .color(crate::ui::style::AMBER),
                    );
                    let choices = self
                        .orch
                        .recovery_choices
                        .entry(chat_id.clone())
                        .or_default();
                    for tid in uncertain {
                        let mut retry = choices.retry_tasks.contains(&tid);
                        if ui
                            .checkbox(
                                &mut retry,
                                format!(
                                    "{} {tid}",
                                    lang.t("Repetir tarefa incerta", "Retry uncertain task")
                                ),
                            )
                            .changed()
                        {
                            if retry {
                                choices.retry_tasks.insert(tid);
                            } else {
                                choices.retry_tasks.remove(&tid);
                            }
                        }
                    }
                    if has_delivery {
                        ui.checkbox(
                            &mut choices.redeliver,
                            lang.t(
                                "Reenviar entrega incerta à raiz (desmarcado = dispensar)",
                                "Redeliver uncertain delivery to root (unchecked = dismiss)",
                            ),
                        );
                    }
                    if ui
                        .button(lang.t("Confirmar retomada", "Confirm resume"))
                        .clicked()
                    {
                        self.confirm_recovery_resume(&chat_id);
                    }
                }

                // Lista de execuções `.sqlite` salvas em disco para reabertura após reiniciar o Prumo.
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(
                            lang.t("Execuções salvas (.sqlite)", "Saved runs (.sqlite)"),
                        )
                        .size(11.5)
                        .strong(),
                    );
                    if ui.small_button(lang.t("Atualizar", "Refresh")).clicked() {
                        self.orch.saved_runs = crate::orchestration::store::list_saved_runs();
                    }
                });
                let mut reopen_path = None;
                for info in self.orch.saved_runs.iter().take(6) {
                    ui.horizontal(|ui| {
                        let short_id = if info.id.len() > 12 {
                            &info.id[..12]
                        } else {
                            &info.id
                        };
                        ui.label(
                            egui::RichText::new(short_id)
                                .size(11.0)
                                .color(crate::ui::style::TEXT_MUTED),
                        );
                        if ui.small_button(lang.t("Reabrir", "Reopen")).clicked() {
                            reopen_path = Some(info.path.clone());
                        }
                    });
                }
                if let Some(path) = reopen_path {
                    let ctx = ui.ctx().clone();
                    self.reopen_saved_run(&chat_id, &path, &ctx);
                }

                let totals = self.orch.metrics.totals_for_run(&chat_id);
                if totals.attempts > 0 {
                    let cost = totals
                        .equivalent_cost_usd
                        .map(|c| format!("US$ {c:.4}"))
                        .unwrap_or_else(|| lang.t("ausente", "missing").into());
                    ui.label(
                        egui::RichText::new(format!(
                            "{}: {} · tokens: {} · {}: {cost}",
                            lang.t("Tentativas", "Attempts"),
                            totals.attempts,
                            totals.known_tokens,
                            lang.t("custo equiv.", "equiv. cost"),
                        ))
                        .size(11.5)
                        .color(crate::ui::style::TEXT_MUTED),
                    );
                }
                if let Some(run) = self.orch.live.get(&chat_id)
                    && !run.driver.routing_log().is_empty()
                {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.t("Decisões de roteamento", "Routing decisions"))
                            .size(11.5)
                            .strong(),
                    );
                    for entry in run.driver.routing_log().iter().rev().take(6) {
                        ui.label(
                            egui::RichText::new(entry)
                                .size(11.0)
                                .color(crate::ui::style::TEXT_MUTED),
                        );
                    }
                }
                self.delivery_workspace_section(ui, &chat_id, lang);
            }
            _ => {}
        }

        // Conversa da tarefa aberta ao lado (OpenTaskChat) com transcrição viva e envio de orientação.
        if let Some((ref run_id, task_id)) = self.orch.inspecting_task.clone()
            && run_id == &chat_id
        {
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {task_id}",
                        lang.t("Conversa da tarefa", "Task conversation")
                    ))
                    .size(12.0)
                    .strong()
                    .color(crate::ui::style::PRUMO),
                );
                if ui.small_button(lang.t("Fechar", "Close")).clicked() {
                    self.orch.inspecting_task = None;
                }
            });
            if let Some(run) = self.orch.live.get(run_id)
                && let Some((prov, task_cwd, lines, running)) = run.driver.task_transcript(task_id)
            {
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} · {}",
                        prov.label(),
                        task_cwd.display(),
                        if running {
                            lang.t("em andamento", "running")
                        } else {
                            lang.t("livre", "idle")
                        }
                    ))
                    .size(11.0)
                    .color(crate::ui::style::TEXT_MUTED),
                );
                egui::ScrollArea::vertical()
                    .id_salt(("orch_task_chat", run_id, task_id.0))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(
                                egui::RichText::new(lang.t(
                                    "Sem mensagens nesta sessão ainda.",
                                    "No messages in this session yet.",
                                ))
                                .size(11.0)
                                .color(crate::ui::style::TEXT_MUTED),
                            );
                        } else {
                            for line in lines {
                                ui.label(egui::RichText::new(line).size(11.5));
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.orch.guidance_draft)
                            .desired_width((ui.available_width() - 120.0).max(100.0))
                            .hint_text(lang.t("Enviar orientação...", "Send guidance...")),
                    );
                    if ui.small_button(lang.t("Enviar", "Send")).clicked() {
                        let text = std::mem::take(&mut self.orch.guidance_draft);
                        if let Some(run_mut) = self.orch.live.get_mut(run_id) {
                            run_mut.driver.send_task_guidance(task_id, &text);
                        }
                    }
                });
            } else {
                ui.label(
                    egui::RichText::new(lang.t(
                        "Sessão da tarefa encerrada ou sem transcrição ativa.",
                        "Task session closed or without active transcript.",
                    ))
                    .size(11.0)
                    .color(crate::ui::style::TEXT_MUTED),
                );
            }
        }
    }
}
