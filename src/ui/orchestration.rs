//! Interface do Modo Orquestração: faixa compacta acima do compositor e painel lateral com
//! árvore, quadro por estado, detalhe de tarefa, aprovações, equipes, memória e entrega.
//!
//! Todos os comandos emitidos carregam o `run_id` da execução exibida naquele painel, garantindo
//! isolamento em múltiplos painéis.

use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke};

use crate::i18n::{Language, orchestration as t};
use crate::orchestration::domain::TaskId;
use crate::orchestration::projection::{
    BoardColumn, OrchestrationView, RunStatus, TaskView, UiCommand,
};
use crate::orchestration::teams::TeamTemplate;
use crate::ui::style;

/// Abas do painel lateral de Orquestração.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrchTab {
    #[default]
    Tree,
    Board,
    Approvals,
    Teams,
    Memory,
    Delivery,
}

/// Estado visual efêmero por painel (sem misturar dois painéis abertos).
#[derive(Debug, Clone, Default)]
pub struct OrchUiState {
    pub strip_expanded: bool,
    pub tab: OrchTab,
    pub selected_task: Option<TaskId>,
}

/// Faixa compacta acima do compositor resumindo a execução daquela conversa.
pub fn strip(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    state: &mut OrchUiState,
    commands: &mut Vec<UiCommand>,
    lang: Language,
) {
    let status_color = status_color(view.status);
    let max_outer_w = ui.available_width();
    egui::Frame::new()
        .fill(style::BG_PANEL)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let inner_w = (max_outer_w - 24.0).max(160.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{} · {}", t::title(lang), view.team_name))
                        .size(12.0)
                        .strong()
                        .color(style::PRUMO),
                );
                ui.label(
                    RichText::new(status_label(view.status, lang))
                        .size(11.5)
                        .color(status_color),
                );
                ui.label(
                    RichText::new(t::working_summary(
                        lang,
                        view.running_count(),
                        view.waiting_count(),
                    ))
                    .size(11.5)
                    .color(style::TEXT_SECONDARY),
                );
                if ui
                    .button(RichText::new(t::open_panel(lang)).size(11.5))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    commands.push(UiCommand::OpenPanel {
                        run_id: view.run_id.clone(),
                    });
                }
                let toggle_label = if state.strip_expanded { "v" } else { ">" };
                if ui
                    .add(
                        egui::Label::new(
                            RichText::new(toggle_label)
                                .size(11.5)
                                .color(style::TEXT_MUTED),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    state.strip_expanded = !state.strip_expanded;
                }
            });

            if let Some(blocker) = view.next_blocker() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(t::next_blocker_label(lang))
                            .size(11.5)
                            .color(style::AMBER),
                    );
                    ui.label(RichText::new(blocker).size(11.5).color(style::TEXT_PRIMARY));
                });
            }

            if state.strip_expanded && !view.tasks.is_empty() {
                ui.add_space(6.0);
                for task in &view.tasks {
                    ui.horizontal(|ui| {
                        ui.add_space(f32::from(task.depth.saturating_sub(1)) * 12.0);
                        ui.label(
                            RichText::new(format!("{} · {}", task.id, task.role))
                                .size(12.0)
                                .color(style::TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(task.target.label())
                                .size(11.5)
                                .color(style::accent_of(task.target)),
                        );
                        ui.label(
                            RichText::new(column_label(task.column, lang))
                                .size(11.5)
                                .color(column_color(task.column)),
                        );
                    });
                }
            }
        });
}

/// Painel lateral de Orquestração com rolagem vertical e vistas selecionáveis (atalho para testes).
#[cfg(test)]
pub fn panel(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    teams: &[TeamTemplate],
    state: &mut OrchUiState,
    commands: &mut Vec<UiCommand>,
    lang: Language,
) {
    panel_with_body(ui, view, teams, state, commands, lang, |_, _| {});
}

/// Painel lateral de Orquestração que injeta o conteúdo interativo das abas (`Equipes`,
/// `Memória`, `Entrega`, conversa da tarefa) **dentro** da mesma `ScrollArea` vertical.
pub fn panel_with_body(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    teams: &[TeamTemplate],
    state: &mut OrchUiState,
    commands: &mut Vec<UiCommand>,
    lang: Language,
    extra: impl FnOnce(&mut egui::Ui, OrchTab),
) {
    // Cabeçalho em duas linhas para evitar colisão entre status e botões em painéis estreitos.
    ui.label(
        RichText::new(format!("{} · {}", t::title(lang), view.team_name))
            .size(14.0)
            .strong()
            .color(style::TEXT_PRIMARY),
    );
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(status_label(view.status, lang))
                .size(11.5)
                .color(status_color(view.status)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Cancelar só vale para execução em andamento (nem ociosa, nem terminada).
            if matches!(
                view.status,
                RunStatus::Active | RunStatus::Paused | RunStatus::NeedsIntervention
            ) && ui
                .button(RichText::new(t::cancel(lang)).color(style::RED).size(11.5))
                .clicked()
            {
                commands.push(UiCommand::CancelRun {
                    run_id: view.run_id.clone(),
                });
            }
            if view.status == RunStatus::Paused {
                if ui
                    .button(RichText::new(t::resume(lang)).size(11.5))
                    .clicked()
                {
                    commands.push(UiCommand::ResumeRun {
                        run_id: view.run_id.clone(),
                    });
                }
            } else if view.status == RunStatus::Active
                && ui
                    .button(RichText::new(t::pause(lang)).size(11.5))
                    .clicked()
            {
                commands.push(UiCommand::PauseRun {
                    run_id: view.run_id.clone(),
                });
            }
        });
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let tabs = [
            (OrchTab::Tree, t::tab_tree(lang).to_string()),
            (OrchTab::Board, t::tab_board(lang).to_string()),
            (
                OrchTab::Approvals,
                if view.approvals.is_empty() {
                    t::tab_approvals(lang).to_string()
                } else {
                    format!("{} ({})", t::tab_approvals(lang), view.approvals.len())
                },
            ),
            (OrchTab::Teams, t::tab_teams(lang).to_string()),
            (OrchTab::Memory, t::tab_memory(lang).to_string()),
            (OrchTab::Delivery, t::tab_delivery(lang).to_string()),
        ];
        for (tab, label) in tabs {
            let active = state.tab == tab;
            let text = RichText::new(label).size(12.0).color(if active {
                style::PRUMO
            } else {
                style::TEXT_SECONDARY
            });
            if ui.selectable_label(active, text).clicked() {
                state.tab = tab;
            }
        }
    });

    ui.separator();

    let active_tab = state.tab;
    egui::ScrollArea::vertical()
        .id_salt(("orch_panel_scroll", &view.run_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(err) = &view.storage_error {
                ui.label(RichText::new(err).size(12.0).color(style::RED));
                ui.add_space(6.0);
            }
            if let Some(summary) = &view.recovery_summary
                && !summary.is_empty()
            {
                ui.group(|ui| {
                    ui.label(
                        RichText::new(summary)
                            .size(11.5)
                            .color(style::TEXT_SECONDARY),
                    );
                    if ui.button(t::send_recovery_summary(lang)).clicked() {
                        commands.push(UiCommand::SendRecoverySummary {
                            run_id: view.run_id.clone(),
                        });
                    }
                });
                ui.add_space(6.0);
            }

            match active_tab {
                OrchTab::Tree => show_tree(ui, view, state, commands, lang),
                OrchTab::Board => show_board(ui, view, state, lang),
                OrchTab::Approvals => show_approvals(ui, view, commands, lang),
                OrchTab::Teams => {
                    let _ = teams;
                }
                OrchTab::Memory => {}
                OrchTab::Delivery => {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            view.cwd.display(),
                            status_label(view.status, lang)
                        ))
                        .size(12.0)
                        .color(style::TEXT_SECONDARY),
                    );
                }
            }

            extra(ui, active_tab);
        });
}

fn show_tree(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    state: &mut OrchUiState,
    commands: &mut Vec<UiCommand>,
    lang: Language,
) {
    if view.tasks.is_empty() {
        ui.label(
            RichText::new(t::no_tasks(lang))
                .size(12.0)
                .color(style::TEXT_MUTED),
        );
        return;
    }
    let (prereqs, dependents) = state
        .selected_task
        .map(|id| view.related(id))
        .unwrap_or_default();

    for task in &view.tasks {
        let selected = state.selected_task == Some(task.id);
        let is_prereq = prereqs.contains(&task.id);
        let is_dep = dependents.contains(&task.id);
        let border = if selected {
            style::PRUMO
        } else if is_prereq || is_dep {
            style::AMBER
        } else {
            style::BORDER
        };
        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(f32::from(task.depth.saturating_sub(1)) * 10.0);
                    if ui
                        .selectable_label(
                            selected,
                            RichText::new(format!("{} · {}", task.id, task.role))
                                .size(12.5)
                                .strong(),
                        )
                        .clicked()
                    {
                        state.selected_task = Some(task.id);
                    }
                    ui.label(
                        RichText::new(task.target.label())
                            .size(11.5)
                            .color(style::accent_of(task.target)),
                    );
                    ui.label(
                        RichText::new(column_label(task.column, lang))
                            .size(11.5)
                            .color(column_color(task.column)),
                    );
                    if is_prereq {
                        ui.label(
                            RichText::new(t::prereq_badge(lang))
                                .size(11.0)
                                .color(style::AMBER),
                        );
                    } else if is_dep {
                        ui.label(
                            RichText::new(t::dependent_badge(lang))
                                .size(11.0)
                                .color(style::AMBER),
                        );
                    }
                });
                if !task.objective.is_empty() {
                    ui.label(
                        RichText::new(&task.objective)
                            .size(12.0)
                            .color(style::TEXT_SECONDARY),
                    );
                }
                if selected {
                    show_task_detail(ui, view, task, commands, lang);
                }
            });
        ui.add_space(6.0);
    }
}

fn show_task_detail(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    task: &TaskView,
    commands: &mut Vec<UiCommand>,
    lang: Language,
) {
    ui.add_space(4.0);
    ui.separator();
    if let Some(model) = &task.model {
        ui.label(
            RichText::new(format!("{} · {}", task.attempt, model))
                .size(11.5)
                .color(style::TEXT_MUTED),
        );
    }
    ui.label(
        RichText::new(task.cwd.display().to_string())
            .size(11.0)
            .color(style::TEXT_MUTED),
    );
    if let Some(summary) = &task.result_summary {
        ui.label(RichText::new(summary).size(11.5).color(style::TEXT_PRIMARY));
    }
    ui.horizontal(|ui| {
        if ui.button(t::open_chat(lang)).clicked() {
            commands.push(UiCommand::OpenTaskChat {
                run_id: view.run_id.clone(),
                task: task.id,
            });
        }
        if !task.state.is_final()
            && ui
                .button(RichText::new(t::cancel(lang)).color(style::RED))
                .clicked()
        {
            commands.push(UiCommand::CancelTask {
                run_id: view.run_id.clone(),
                task: task.id,
            });
        }
    });
}

fn show_board(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    state: &mut OrchUiState,
    lang: Language,
) {
    let columns = [
        BoardColumn::Blocked,
        BoardColumn::Running,
        BoardColumn::Waiting,
        BoardColumn::Done,
        BoardColumn::Failed,
        BoardColumn::Canceled,
    ];
    if view.tasks.is_empty() {
        ui.label(
            RichText::new(t::board_empty(lang))
                .size(12.0)
                .color(style::TEXT_MUTED),
        );
        return;
    }
    for col in columns {
        let items: Vec<&TaskView> = view.tasks.iter().filter(|t| t.column == col).collect();
        if items.is_empty() {
            continue;
        }
        ui.label(
            RichText::new(format!("{} ({})", column_label(col, lang), items.len()))
                .size(12.0)
                .strong()
                .color(column_color(col)),
        );
        for task in items {
            if ui
                .selectable_label(
                    state.selected_task == Some(task.id),
                    format!("{} · {} ({})", task.id, task.role, task.target.label()),
                )
                .clicked()
            {
                state.selected_task = Some(task.id);
                state.tab = OrchTab::Tree;
            }
        }
        ui.add_space(6.0);
    }
}

fn show_approvals(
    ui: &mut egui::Ui,
    view: &OrchestrationView,
    commands: &mut Vec<UiCommand>,
    lang: Language,
) {
    if view.approvals.is_empty() {
        ui.label(
            RichText::new(t::no_approvals(lang))
                .size(12.0)
                .color(style::TEXT_MUTED),
        );
        return;
    }
    for item in &view.approvals {
        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, style::AMBER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!("{} · {}", item.provider.label(), item.action))
                        .size(12.5)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!("{} · {}", item.scope, item.target_path.display()))
                        .size(11.5)
                        .color(style::TEXT_SECONDARY),
                );
                if let (Some(task), Some(attempt)) = (item.task, item.attempt) {
                    ui.label(
                        RichText::new(t::task_attempt(
                            lang,
                            &task.to_string(),
                            &attempt.to_string(),
                        ))
                        .size(11.0)
                        .color(style::TEXT_MUTED),
                    );
                }
                if item.is_question {
                    // Pergunta tem opções: responde-se na conversa da tarefa, não com Permitir.
                    if let Some(task) = item.task
                        && ui.button(t::answer_in_chat(lang)).clicked()
                    {
                        commands.push(UiCommand::OpenTaskChat {
                            run_id: item.run_id.clone(),
                            task,
                        });
                    }
                    return;
                }
                ui.horizontal(|ui| {
                    if ui.button(t::approve(lang)).clicked() {
                        commands.push(UiCommand::ApproveItem {
                            run_id: item.run_id.clone(),
                            approval_id: item.id.clone(),
                        });
                    }
                    if ui
                        .button(RichText::new(t::deny(lang)).color(style::RED))
                        .clicked()
                    {
                        commands.push(UiCommand::DenyItem {
                            run_id: item.run_id.clone(),
                            approval_id: item.id.clone(),
                        });
                    }
                });
            });
        ui.add_space(6.0);
    }
}

fn status_color(status: RunStatus) -> egui::Color32 {
    match status {
        RunStatus::Idle => style::TEXT_MUTED,
        RunStatus::Active => style::GREEN,
        RunStatus::Paused => style::TEXT_MUTED,
        RunStatus::NeedsIntervention => style::AMBER,
        RunStatus::Completed => style::GREEN,
        RunStatus::Canceled => style::RED,
    }
}

fn status_label(status: RunStatus, lang: Language) -> &'static str {
    match status {
        RunStatus::Idle => t::status_idle(lang),
        RunStatus::Active => t::status_active(lang),
        RunStatus::Paused => t::status_paused(lang),
        RunStatus::NeedsIntervention => t::status_intervention(lang),
        RunStatus::Completed => t::status_completed(lang),
        RunStatus::Canceled => t::status_canceled(lang),
    }
}

fn column_color(col: BoardColumn) -> egui::Color32 {
    match col {
        BoardColumn::Blocked | BoardColumn::Waiting => style::AMBER,
        BoardColumn::Running => style::PRUMO,
        BoardColumn::Done => style::GREEN,
        BoardColumn::Failed | BoardColumn::Canceled => style::RED,
    }
}

fn column_label(col: BoardColumn, lang: Language) -> &'static str {
    match col {
        BoardColumn::Blocked => t::col_blocked(lang),
        BoardColumn::Running => t::col_running(lang),
        BoardColumn::Waiting => t::col_waiting(lang),
        BoardColumn::Done => t::col_done(lang),
        BoardColumn::Failed => t::col_failed(lang),
        BoardColumn::Canceled => t::col_canceled(lang),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;
    use crate::orchestration::domain::{AttemptId, SessionKey, TaskState};
    use crate::orchestration::projection::ApprovalView;
    use std::path::PathBuf;

    fn sample_view(run_id: &str) -> OrchestrationView {
        OrchestrationView {
            run_id: run_id.into(),
            team_name: "Desenvolvimento".into(),
            root_provider: Provider::Claude,
            cwd: PathBuf::from(r"D:\projetos\exemplo"),
            status: RunStatus::Active,
            tasks: vec![TaskView {
                id: TaskId(1),
                parent: SessionKey(0),
                depth: 1,
                role: "Implementação".into(),
                objective: "Emitir notificações".into(),
                target: Provider::Codex,
                model: Some("gpt-5".into()),
                attempt: AttemptId(2),
                state: TaskState::Running,
                column: BoardColumn::Running,
                depends_on: vec![],
                cwd: PathBuf::from(r"D:\projetos\exemplo"),
                result_summary: None,
            }],
            approvals: vec![ApprovalView {
                id: "ap-1".into(),
                run_id: run_id.into(),
                task: Some(TaskId(1)),
                attempt: Some(AttemptId(2)),
                provider: Provider::Codex,
                account: None,
                action: "Rodar cargo test".into(),
                target_path: PathBuf::from(r"D:\projetos\exemplo"),
                scope: "workspace".into(),
                is_question: false,
            }],
            storage_error: None,
            recovery_summary: None,
        }
    }

    #[test]
    fn dois_paineis_nos_dois_idiomas_desenham_sem_panico_e_isolam_comandos() {
        for lang in Language::ALL {
            let ctx = egui::Context::default();
            let view_a = sample_view("run-A");
            let view_b = sample_view("run-B");
            let teams = vec![TeamTemplate::development()];
            let mut state_a = OrchUiState {
                strip_expanded: true,
                tab: OrchTab::Tree,
                selected_task: Some(TaskId(1)),
            };
            let mut state_b = OrchUiState {
                strip_expanded: false,
                tab: OrchTab::Approvals,
                selected_task: None,
            };
            let mut cmds_a = Vec::new();
            let mut cmds_b = Vec::new();

            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(720.0, 500.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                ui.columns(2, |cols| {
                    strip(&mut cols[0], &view_a, &mut state_a, &mut cmds_a, lang);
                    panel(
                        &mut cols[0],
                        &view_a,
                        &teams,
                        &mut state_a,
                        &mut cmds_a,
                        lang,
                    );
                    strip(&mut cols[1], &view_b, &mut state_b, &mut cmds_b, lang);
                    panel(
                        &mut cols[1],
                        &view_b,
                        &teams,
                        &mut state_b,
                        &mut cmds_b,
                        lang,
                    );
                });
            });
            out.textures_delta.clear();

            // Simula alternância de abas em janela estreita (320 px).
            raw.screen_rect = Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(320.0, 480.0),
            ));
            for tab in [
                OrchTab::Tree,
                OrchTab::Board,
                OrchTab::Approvals,
                OrchTab::Teams,
                OrchTab::Memory,
                OrchTab::Delivery,
            ] {
                state_a.tab = tab;
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    panel(ui, &view_a, &teams, &mut state_a, &mut cmds_a, lang);
                });
                out.textures_delta.clear();
            }
            assert!(cmds_a.iter().all(|c| matches!(c,
                UiCommand::OpenPanel { run_id }
                | UiCommand::PauseRun { run_id }
                | UiCommand::ResumeRun { run_id }
                | UiCommand::CancelRun { run_id }
                | UiCommand::CancelTask { run_id, .. }
                | UiCommand::ApproveItem { run_id, .. }
                | UiCommand::DenyItem { run_id, .. }
                | UiCommand::OpenTaskChat { run_id, .. }
                | UiCommand::SendRecoverySummary { run_id }
                if run_id == "run-A"
            )));
            assert!(cmds_b.is_empty());
        }
    }

    #[test]
    fn panel_with_body_renderiza_aba_equipes_dentro_da_area_visivel() {
        let ctx = egui::Context::default();
        let view = sample_view("run-teams");
        let teams = crate::orchestration::teams::TeamRegistry::with_defaults().teams;
        let mut state = OrchUiState {
            tab: OrchTab::Teams,
            ..Default::default()
        };
        let mut cmds = Vec::new();
        let mut body_top_y = f32::INFINITY;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(340.0, 640.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            panel_with_body(
                ui,
                &view,
                &teams,
                &mut state,
                &mut cmds,
                Language::PtBr,
                |ui, tab| {
                    assert_eq!(tab, OrchTab::Teams);
                    body_top_y = ui.cursor().min.y;
                    let _ = ui.button("+ Nova equipe");
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            body_top_y < 180.0,
            "conteúdo da aba Equipes ficou empurrado para fora da área visível (y={body_top_y})"
        );
    }

    #[test]
    fn faixa_com_nome_longo_nao_estoura_largura_disponivel() {
        let ctx = egui::Context::default();
        let mut view = sample_view("run-wide");
        view.team_name = "Equipe Muito Longa de Engenharia e Revisao Independente 99".into();
        let mut state = OrchUiState::default();
        let mut cmds = Vec::new();
        let mut used_w = 0.0f32;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(420.0, 300.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_max_width(420.0);
            let resp = ui.vertical(|ui| {
                strip(ui, &view, &mut state, &mut cmds, Language::PtBr);
            });
            used_w = resp.response.rect.width();
        });
        out.textures_delta.clear();
        assert!(
            used_w <= 422.0,
            "faixa de orquestração estourou a largura disponível ({used_w} > 420)"
        );
    }
}
