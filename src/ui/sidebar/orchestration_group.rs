//! Agrupamento de conversas de subagentes na sidebar abaixo da conversa coordenadora.
//!
//! Threads vinculadas em `LinkIndex` ficam ocultas da lista principal (exceto durante busca ou
//! quando a conversa pai não existe mais) e aparecem num dropdown recolhível logo abaixo da
//! conversa do orquestrador, inclusive para providers mistos e sessões em worktrees.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke};

use crate::app::Action;
use crate::chat::session::ChatSession;
use crate::i18n::Language;
use crate::model::{Provider, Thread};
use crate::orchestration::domain::TaskId;
use crate::orchestration::links::{ChildLink, LinkIndex};
use crate::orchestration::projection::UiCommand;
use crate::ui::style;

/// Conjunto de IDs de conversas existentes (carregadas do histórico ou abertas ao vivo).
pub(super) fn existing_root_ids<'a>(
    threads: &'a [Thread],
    chats: &'a HashMap<String, ChatSession>,
) -> HashSet<&'a str> {
    threads
        .iter()
        .map(|t| t.id.as_str())
        .chain(chats.keys().map(String::as_str))
        .collect()
}

/// Índice global de threads por `(provider, id)` para resolver subagentes mesmo em worktrees ou
/// providers diferentes do projeto pai.
pub(super) fn threads_by_key(threads: &[Thread]) -> HashMap<(Provider, &str), &Thread> {
    threads
        .iter()
        .map(|t| ((t.provider, t.id.as_str()), t))
        .collect()
}

/// Indica se uma conversa deve ser ocultada da lista principal porque está agrupada sob o pai.
pub(super) fn is_hidden_subagent(
    links: &LinkIndex,
    thread: &Thread,
    searching: bool,
    existing_roots: &HashSet<&str>,
) -> bool {
    !searching && links.is_grouped_child(thread.provider, &thread.id, existing_roots)
}

/// Desenha o dropdown recolhível de subagentes logo abaixo de uma conversa coordenadora.
#[allow(clippy::too_many_arguments)]
pub(super) fn subagent_dropdown(
    ui: &mut egui::Ui,
    parent_id: &str,
    links: &LinkIndex,
    expanded_groups: &mut HashSet<String>,
    by_key: &HashMap<(Provider, &str), &Thread>,
    selected: &Option<(Provider, String)>,
    now: DateTime<Utc>,
    lang: Language,
    actions: &mut Vec<Action>,
    orch_commands: &mut Vec<UiCommand>,
) {
    let children = links.children_of(parent_id);
    if children.is_empty() {
        return;
    }

    let child_selected = selected
        .as_ref()
        .is_some_and(|(p, id)| children.iter().any(|c| c.provider == *p && c.id == *id));
    let is_open = child_selected || expanded_groups.contains(parent_id);

    let count = children.len();
    let label = match (lang, count) {
        (Language::PtBr, 1) => "1 subagente".to_string(),
        (Language::PtBr, n) => format!("{n} subagentes"),
        (Language::En, 1) => "1 subagent".to_string(),
        (Language::En, n) => format!("{n} subagents"),
    };
    let chevron = if is_open { "▾" } else { "▸" };

    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let toggle = ui
            .add(
                egui::Label::new(
                    RichText::new(format!("{chevron} {label}"))
                        .size(11.0)
                        .color(if is_open {
                            style::PRUMO
                        } else {
                            style::TEXT_MUTED
                        }),
                )
                .sense(Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if toggle.clicked() {
            if expanded_groups.contains(parent_id) {
                expanded_groups.remove(parent_id);
            } else {
                expanded_groups.insert(parent_id.to_string());
            }
        }
    });

    if !is_open {
        return;
    }

    for child in children {
        draw_child_row(
            ui,
            parent_id,
            child,
            by_key.get(&(child.provider, child.id.as_str())).copied(),
            selected,
            now,
            lang,
            actions,
            orch_commands,
        );
    }
    ui.add_space(2.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_child_row(
    ui: &mut egui::Ui,
    parent_id: &str,
    child: &ChildLink,
    thread: Option<&Thread>,
    selected: &Option<(Provider, String)>,
    now: DateTime<Utc>,
    lang: Language,
    actions: &mut Vec<Action>,
    orch_commands: &mut Vec<UiCommand>,
) {
    let is_selected = selected
        .as_ref()
        .is_some_and(|(p, id)| *p == child.provider && *id == child.id);
    let accent = style::accent_of(child.provider);

    let bg = if is_selected {
        style::BG_SURFACE
    } else {
        egui::Color32::TRANSPARENT
    };

    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let frame_resp = egui::Frame::new()
            .fill(bg)
            .stroke(if is_selected {
                Stroke::new(1.0, style::BORDER_STRONG)
            } else {
                Stroke::NONE
            })
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                let row_w = ui.available_width().max(80.0);
                ui.set_width(row_w);
                ui.set_max_width(row_w);
                ui.horizontal(|ui| {
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.0, accent);

                    let prefix = if child.task_label.is_empty() {
                        child.role.clone()
                    } else {
                        format!("{} · {}", child.task_label, child.role)
                    };
                    let title = match thread {
                        Some(t) if !t.title.trim().is_empty() => {
                            format!("{prefix} — {}", t.title.trim())
                        }
                        Some(_) => prefix,
                        None => format!("{prefix} ({})", lang.t("ao vivo", "live")),
                    };
                    let time_txt = thread
                        .map(|t| crate::time_fmt::compact_since_for(lang, t.last_activity, now))
                        .unwrap_or_default();
                    let label_w = (row_w - if time_txt.is_empty() { 22.0 } else { 54.0 }).max(40.0);
                    ui.scope(|ui| {
                        ui.set_max_width(label_w);
                        ui.add(
                            egui::Label::new(RichText::new(&title).size(11.5).color(
                                if is_selected {
                                    style::TEXT_PRIMARY
                                } else {
                                    style::TEXT_SECONDARY
                                },
                            ))
                            .truncate(),
                        );
                    });
                    if !time_txt.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(time_txt).size(10.5).color(style::TEXT_MUTED));
                        });
                    }
                });
            });

        // Traço vertical sutil ligando os subagentes sob o pai.
        let rect = frame_resp.response.rect;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() - 6.0, rect.top()),
                egui::pos2(rect.left() - 6.0, rect.bottom()),
            ],
            Stroke::new(1.0, style::BORDER),
        );

        let resp = frame_resp
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{} · {}", child.provider.label(), child.role));
        if resp.clicked() {
            if thread.is_some() {
                actions.push(Action::Select(child.provider, child.id.clone()));
            } else if let Some(task_num) = child
                .task_label
                .strip_prefix('T')
                .and_then(|s| s.parse::<u64>().ok())
            {
                orch_commands.push(UiCommand::OpenTaskChat {
                    run_id: parent_id.to_string(),
                    task: TaskId(task_num),
                });
            }
        }
        if thread.is_some() {
            resp.context_menu(|ui| {
                if ui.button(lang.t("Abrir ao lado", "Open beside")).clicked() {
                    actions.push(Action::OpenInPane(child.provider, child.id.clone()));
                    ui.close();
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_de_subagentes_renderiza_fechado_e_aberto_sem_panico() {
        let mut links = LinkIndex::default();
        links.record_child(
            "root-1",
            ChildLink {
                provider: Provider::Codex,
                id: "child-1".into(),
                role: "Implementação".into(),
                task_label: "T1".into(),
            },
        );
        let mut expanded = HashSet::new();
        let by_key = HashMap::new();
        let mut actions = Vec::new();
        let mut orch_cmds = Vec::new();

        for open in [false, true] {
            if open {
                expanded.insert("root-1".into());
            }
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(260.0, 300.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                subagent_dropdown(
                    ui,
                    "root-1",
                    &links,
                    &mut expanded,
                    &by_key,
                    &None,
                    Utc::now(),
                    Language::PtBr,
                    &mut actions,
                    &mut orch_cmds,
                );
            });
            out.textures_delta.clear();
        }
    }
}
