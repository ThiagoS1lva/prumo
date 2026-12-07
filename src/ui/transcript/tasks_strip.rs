//! Faixa compacta de subagentes e tarefas em background, exibida acima do compositor quando há
//! tarefas registradas na conversa.

use eframe::egui::{self, CornerRadius, Margin, Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use crate::app::Action;
use crate::chat::tasks::{BackgroundTask, TaskKind, TaskStatus, TaskTracker};
use crate::i18n::Language;
use crate::ui::style;

pub(super) fn tasks_strip(
    ui: &mut egui::Ui,
    chat_id: &str,
    tasks: &TaskTracker,
    actions: &mut Vec<Action>,
    lang: Language,
) {
    if tasks.is_empty() {
        return;
    }
    let open_id = ui.make_persistent_id(("tasks_strip_open", chat_id));
    let prev_id = ui.make_persistent_id(("tasks_strip_prev_open", chat_id));
    let mut open = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(open_id).unwrap_or(true));
    let mut show_prev = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(prev_id).unwrap_or(false));

    let ordered = tasks.tree_order();
    let (active_rows, prev_rows): (Vec<_>, Vec<_>) =
        ordered.into_iter().partition(|(_, t)| t.status.is_active());

    egui::Frame::new()
        .fill(style::BG_PANEL)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let header = header_label(tasks, lang);
                let resp = ui
                    .add(
                        egui::Label::new(RichText::new(header).size(11.5).color(style::TEXT_MUTED))
                            .sense(Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    open = !open;
                }
            });

            if open {
                if !active_rows.is_empty() {
                    ui.add_space(6.0);
                    for (depth, task) in &active_rows {
                        task_row(ui, chat_id, *depth, task, actions, lang);
                    }
                }

                if !prev_rows.is_empty() {
                    ui.add_space(6.0);
                    let sep = ui.available_rect_before_wrap();
                    ui.painter()
                        .hline(sep.x_range(), sep.top(), Stroke::new(1.0, style::BORDER));
                    ui.add_space(6.0);
                    let prev_count = prev_rows.len();
                    let prev_resp = ui
                        .horizontal(|ui| {
                            let label = if tasks_only_subagents(tasks) {
                                lang.t("Subagentes anteriores", "Previous agents")
                            } else {
                                lang.t("Tarefas anteriores", "Previous tasks")
                            };
                            let r = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(label)
                                            .size(12.0)
                                            .color(style::TEXT_SECONDARY),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(if show_prev { "v" } else { ">" })
                                            .size(11.5)
                                            .color(style::TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(prev_count.to_string())
                                            .size(11.5)
                                            .color(style::TEXT_MUTED),
                                    );
                                },
                            );
                            r
                        })
                        .inner;
                    if prev_resp.clicked() {
                        show_prev = !show_prev;
                    }
                    if show_prev {
                        ui.add_space(4.0);
                        for (depth, task) in &prev_rows {
                            task_row(ui, chat_id, *depth, task, actions, lang);
                        }
                    }
                }
            }
        });
    ui.add_space(8.0);
    ui.ctx().data_mut(|d| {
        d.insert_temp(open_id, open);
        d.insert_temp(prev_id, show_prev);
    });
}

fn task_row(
    ui: &mut egui::Ui,
    chat_id: &str,
    depth: usize,
    task: &BackgroundTask,
    actions: &mut Vec<Action>,
    lang: Language,
) {
    ui.horizontal(|ui| {
        if depth > 0 {
            ui.add_space((depth.min(4) as f32) * 16.0);
        }
        paint_task_icon(ui, &task.kind, task.status);

        let desc = if task.description.trim().is_empty() {
            kind_label(&task.kind, lang)
        } else {
            task.description.as_str()
        };
        let title_color = if task.status.is_active() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_SECONDARY
        };
        ui.add(
            egui::Label::new(RichText::new(desc).size(12.5).strong().color(title_color)).truncate(),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if task.can_stop
                && task.status.is_active()
                && style::ghost_button_small(ui, lang.t("Parar", "Stop")).clicked()
            {
                actions.push(Action::StopTask(chat_id.to_string(), task.id.clone()));
            }
            let secs = task
                .duration_ms
                .map(|ms| ms / 1000)
                .unwrap_or_else(|| task.started_at.elapsed().as_secs());
            let dur = format_duration(secs);
            ui.label(RichText::new(dur).size(11.5).color(style::TEXT_MUTED));
        });
    });
}

/// Desenha o ícone distinto por tipo: quadro de subagente com ponto de status no canto inferior
/// direito (estilo Lineage), `>_` para shell em background ou ponto simples para hook.
fn paint_task_icon(ui: &mut egui::Ui, kind: &TaskKind, status: TaskStatus) {
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    let p = ui.painter();
    let dot_color = match status {
        TaskStatus::Running => style::PRUMO,
        TaskStatus::Retrying => style::AMBER,
        TaskStatus::Done => style::GREEN,
        TaskStatus::Failed => style::RED,
        TaskStatus::Stopped => style::TEXT_MUTED,
    };
    match kind {
        TaskKind::Subagent { .. } => {
            let box_rect = Rect::from_center_size(rect.center(), vec2(12.0, 13.0));
            p.rect_filled(box_rect, CornerRadius::same(2), style::TEXT_PRIMARY);
            p.rect_filled(box_rect.shrink(2.5), CornerRadius::same(1), style::BG_PANEL);
            let dot_pos = box_rect.right_bottom() + vec2(0.5, 0.5);
            p.circle_filled(dot_pos, 4.0, style::BG_PANEL);
            p.circle_filled(dot_pos, 2.8, dot_color);
        }
        TaskKind::Shell => {
            let box_rect = Rect::from_center_size(rect.center(), vec2(13.0, 11.0));
            p.rect_stroke(
                box_rect,
                CornerRadius::same(2),
                Stroke::new(1.2, style::TEXT_SECONDARY),
                StrokeKind::Inside,
            );
            p.circle_filled(box_rect.right_bottom(), 2.8, dot_color);
        }
        TaskKind::Hook => {
            p.circle_filled(rect.center(), 3.4, dot_color);
        }
    }
}

fn format_duration(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

fn tasks_only_subagents(tasks: &TaskTracker) -> bool {
    tasks
        .tasks()
        .iter()
        .all(|t| matches!(t.kind, TaskKind::Subagent { .. }))
}

fn kind_label(kind: &TaskKind, lang: Language) -> &'static str {
    match kind {
        TaskKind::Subagent { .. } => lang.t("Subagente", "Subagent"),
        TaskKind::Shell => lang.t("Comando em background", "Background shell"),
        TaskKind::Hook => "Hook",
    }
}

fn header_label(tasks: &TaskTracker, lang: Language) -> String {
    let active = tasks.active_count();
    let only_sub = tasks_only_subagents(tasks);
    match (lang, only_sub, active) {
        (Language::PtBr, true, 0) => "Subagentes".into(),
        (Language::PtBr, true, n) => format!("Subagentes · {n} rodando"),
        (Language::PtBr, false, 0) => "Tarefas em background".into(),
        (Language::PtBr, false, n) => format!("Tarefas em background · {n} rodando"),
        (Language::En, true, 0) => "Subagents".into(),
        (Language::En, true, n) => format!("Subagents · {n} running"),
        (Language::En, false, 0) => "Background tasks".into(),
        (Language::En, false, n) => format!("Background tasks · {n} running"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faixa_de_subagentes_separa_ativos_e_anteriores() {
        let mut tracker = TaskTracker::default();
        let mut running = BackgroundTask::new(
            "t-1".into(),
            TaskKind::Subagent {
                agent_type: Some("research".into()),
            },
            "Explorar código".into(),
        );
        running.can_stop = true;
        let mut done = BackgroundTask::new(
            "t-2".into(),
            TaskKind::Subagent { agent_type: None },
            "Checar testes".into(),
        );
        done.status = TaskStatus::Done;
        tracker.upsert(running);
        tracker.upsert(done);

        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                tasks_strip(ui, "c1", &tracker, &mut actions, Language::PtBr);
            });
        });
        out.textures_delta.clear();
        assert!(actions.is_empty());
        assert_eq!(
            header_label(&tracker, Language::PtBr),
            "Subagentes · 1 rodando"
        );
        assert_eq!(
            header_label(&tracker, Language::En),
            "Subagents · 1 running"
        );
    }
}
