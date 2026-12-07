//! Faixa compacta colapsável de subagentes e ferramentas em background, exibida acima do
//! compositor quando há tarefas registradas na conversa.

use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke};

use crate::app::Action;
use crate::chat::tasks::{BackgroundTask, TaskKind, TaskStatus, TaskTracker};
use crate::i18n::Language;
use crate::ui::{style, widgets};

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
    let state_id = ui.make_persistent_id(("tasks_strip_open", chat_id));
    let mut open = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(state_id).unwrap_or(false));

    egui::Frame::new()
        .fill(style::BG_PANEL)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::collapse_arrow(ui, !open);
                if tasks.has_active() {
                    ui.add(egui::Spinner::new().size(11.0));
                }
                let summary = strip_summary(tasks, lang);
                let label_resp = ui.add(
                    egui::Label::new(
                        RichText::new(summary)
                            .size(12.0)
                            .color(style::TEXT_SECONDARY),
                    )
                    .sense(Sense::click()),
                );
                if label_resp.clicked() {
                    open = !open;
                }
            });

            if open {
                ui.add_space(4.0);
                for (depth, task) in tasks.tree_order() {
                    task_row(ui, chat_id, depth, task, actions, lang);
                }
            }
        });
    ui.add_space(6.0);
    ui.ctx().data_mut(|d| d.insert_temp(state_id, open));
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
            ui.add_space((depth.min(4) as f32) * 14.0);
        }
        let (dot_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(10.0), Sense::hover());
        let color = match task.status {
            TaskStatus::Running => style::PRUMO,
            TaskStatus::Retrying => style::AMBER,
            TaskStatus::Done => style::GREEN,
            TaskStatus::Failed => style::RED,
            TaskStatus::Stopped => style::TEXT_MUTED,
        };
        ui.painter().circle_filled(dot_rect.center(), 3.2, color);

        let desc = if task.description.trim().is_empty() {
            kind_label(&task.kind, lang)
        } else {
            task.description.as_str()
        };
        ui.label(RichText::new(desc).size(12.0).color(style::TEXT_PRIMARY));

        if let Some(tool) = &task.last_tool {
            ui.label(
                RichText::new(format!("· {tool}"))
                    .size(11.5)
                    .color(style::TEXT_MUTED),
            );
        }

        if task.status == TaskStatus::Retrying {
            ui.label(
                RichText::new(lang.t("(aguardando cota)", "(rate limit retry)"))
                    .size(11.0)
                    .color(style::AMBER),
            );
        }

        let secs = task
            .duration_ms
            .map(|ms| ms / 1000)
            .unwrap_or_else(|| task.started_at.elapsed().as_secs());
        if secs > 0 {
            let dur = if secs >= 60 {
                format!("{}m{}s", secs / 60, secs % 60)
            } else {
                format!("{secs}s")
            };
            ui.label(RichText::new(dur).size(11.0).color(style::TEXT_MUTED));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if task.can_stop
                && task.status.is_active()
                && style::ghost_button_small(ui, lang.t("Parar", "Stop")).clicked()
            {
                actions.push(Action::StopTask(chat_id.to_string(), task.id.clone()));
            }
        });
    });
}

fn kind_label(kind: &TaskKind, lang: Language) -> &'static str {
    match kind {
        TaskKind::Subagent { .. } => lang.t("Subagente", "Subagent"),
        TaskKind::Shell => lang.t("Comando em background", "Background shell"),
        TaskKind::Hook => "Hook",
    }
}

fn strip_summary(tasks: &TaskTracker, lang: Language) -> String {
    let total = tasks.tasks().len();
    let active = tasks.active_count();
    match (lang, active) {
        (Language::PtBr, 0) if total == 1 => "1 tarefa em background concluída".into(),
        (Language::PtBr, 0) => format!("{total} tarefas em background concluídas"),
        (Language::PtBr, 1) => format!("1 tarefa em andamento ({total} no total)"),
        (Language::PtBr, n) => format!("{n} tarefas em andamento ({total} no total)"),
        (Language::En, 0) if total == 1 => "1 background task finished".into(),
        (Language::En, 0) => format!("{total} background tasks finished"),
        (Language::En, 1) => format!("1 background task running ({total} total)"),
        (Language::En, n) => format!("{n} background tasks running ({total} total)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faixa_de_tarefas_desenha_e_dispara_parar() {
        let mut tracker = TaskTracker::default();
        let mut task = BackgroundTask::new(
            "t-1".into(),
            TaskKind::Subagent {
                agent_type: Some("research".into()),
            },
            "Explorar código".into(),
        );
        task.can_stop = true;
        tracker.upsert(task);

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
            strip_summary(&tracker, Language::PtBr),
            "1 tarefa em andamento (1 no total)"
        );
        assert_eq!(
            strip_summary(&tracker, Language::En),
            "1 background task running (1 total)"
        );
    }
}
