//! Coluna compacta da sidebar (56 px): um bloco por projeto com o estado das conversas, um
//! popover com as conversas do projeto e o indicador de cota no pé.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align2, CornerRadius, FontId, Sense, pos2, vec2};

use crate::app::worktrees::groups::{self, Kind};
use crate::app::{Action, PrumoApp};
use crate::i18n;
use crate::model::Provider;
use crate::projects::{self, ProjectView};
use crate::ui::sidebar_quota;
use crate::ui::style;
use crate::ui::widgets::{self, RowStatus};

use super::{Entry, THREADS_PER_PROJECT, project_menu, section, thread_entry};

/// Lado do bloco de projeto e do monograma dentro dele.
const BLOCK: f32 = 36.0;
const MONOGRAM: f32 = 24.0;
/// Conversas por grupo no popover quando o projeto tem worktrees.
const THREADS_PER_GROUP: usize = 4;

/// Prioridade do estado: `Approval` > `Question` > `Running` > `Unseen` > `None`.
fn rank(status: RowStatus) -> u8 {
    match status {
        RowStatus::Approval => 4,
        RowStatus::Question => 3,
        RowStatus::Running => 2,
        RowStatus::Unseen => 1,
        RowStatus::None => 0,
    }
}

/// Estado agregado das conversas de um projeto (o mais urgente vence).
pub(crate) fn aggregate_status(statuses: impl IntoIterator<Item = RowStatus>) -> RowStatus {
    statuses
        .into_iter()
        .max_by_key(|s| rank(*s))
        .unwrap_or(RowStatus::None)
}

/// Resumo de um projeto para o bloco compacto.
struct ProjectStatus {
    status: RowStatus,
    /// Provider da primeira conversa que tem o estado agregado (cor do ponto).
    provider: Option<Provider>,
    running: usize,
    waiting: usize,
}

fn project_status(view: &ProjectView, statuses: &HashMap<String, RowStatus>) -> ProjectStatus {
    let of = |id: &str| statuses.get(id).copied().unwrap_or_default();
    let status = aggregate_status(view.threads.iter().map(|t| of(&t.id)));
    ProjectStatus {
        status,
        provider: view
            .threads
            .iter()
            .find(|t| of(&t.id) == status)
            .map(|t| t.provider),
        running: view
            .threads
            .iter()
            .filter(|t| of(&t.id) == RowStatus::Running)
            .count(),
        waiting: view
            .threads
            .iter()
            .filter(|t| matches!(of(&t.id), RowStatus::Approval | RowStatus::Question))
            .count(),
    }
}

impl PrumoApp {
    /// Estado do chat de cada conversa aberta (aprovação, pergunta, rodando, não vista).
    pub(crate) fn chat_statuses(&self) -> HashMap<String, RowStatus> {
        self.chats
            .iter()
            .map(|(id, c)| {
                let s = if let Some(first) = c.approvals.first() {
                    if first.kind.is_permission() {
                        RowStatus::Approval
                    } else {
                        RowStatus::Question
                    }
                } else if c.running {
                    RowStatus::Running
                } else if c.unseen {
                    RowStatus::Unseen
                } else {
                    RowStatus::None
                };
                (id.clone(), s)
            })
            .collect()
    }

    /// Sidebar na forma compacta: expandir, um bloco por projeto e a cota no pé.
    pub(crate) fn sidebar_compact(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        self.compact_footer(ui);

        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            let resp = ui
                .interact(rect, egui::Id::unique("sidebar_expand"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(lang.t(
                    "Expandir sidebar (Ctrl+Shift+B)",
                    "Expand sidebar (Ctrl+Shift+B)",
                ));
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
            }
            widgets::paint_solar_icon(
                ui,
                widgets::SolarIcon::Sidebar,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(15.0)),
                style::TEXT_SECONDARY,
            );
            if resp.clicked() {
                self.show_sidebar_form(false);
            }
        });
        ui.add_space(8.0);

        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| self.compact_projects(ui));
                });
        });
    }

    fn compact_projects(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let statuses = self.chat_statuses();
        let selected = self.selected().cloned();
        let pinned: HashSet<String> = self.config.pinned.iter().cloned().collect();
        let archived: HashSet<String> = self.config.archived.iter().cloned().collect();
        let manual_order = self.config.manual_project_order;
        let now = chrono::Utc::now();
        let deleted: HashSet<String> = self.config.deleted.iter().cloned().collect();
        let hidden_roots: HashSet<String> = deleted.union(&archived).cloned().collect();
        let existing_roots = super::orchestration_group::existing_root_ids(
            &self.threads,
            &self.chats,
            &hidden_roots,
        );
        ui.spacing_mut().item_spacing.y = 4.0;

        for view in &self.views {
            let summary = project_status(view, &statuses);
            let contains_selected = selected.as_ref().is_some_and(|(p, id)| {
                view.threads.iter().any(|t| t.provider == *p && t.id == *id)
            });
            let popup_id = egui::Id::unique(("compact_project_popup", view.config_index));
            let (rect, _) = ui.allocate_exact_size(vec2(BLOCK, BLOCK), Sense::hover());
            let resp = ui
                .interact(
                    rect,
                    egui::Id::unique(("compact_project", view.config_index)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let popup_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
            paint_block(ui, rect, view, &summary, &resp, contains_selected);

            if !popup_open {
                let mut tip = view.name.clone();
                if let Some(text) =
                    i18n::sidebar::compact_summary(lang, summary.running, summary.waiting)
                {
                    tip.push('\n');
                    tip.push_str(&text);
                }
                resp.clone().on_hover_text(tip);
            }

            let listing = projects::arrange(&view.threads, &pinned, &archived, "");
            let has_git = self
                .git
                .get(&view.path)
                .and_then(|entry| entry.status())
                .is_some();
            let pr = has_git
                .then(|| {
                    self.github
                        .get(&view.path)?
                        .result
                        .as_ref()?
                        .as_ref()
                        .ok()?
                        .pr
                        .as_ref()
                })
                .flatten();
            let merged = self.worktrees.merged_count(&view.path, &self.git);
            egui::Popup::menu(&resp)
                .id(popup_id)
                .align(egui::RectAlign::RIGHT_START)
                .width(300.0)
                .show(|ui| {
                    ui.horizontal(|ui| {
                        let (m, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        widgets::paint_monogram(ui.painter(), m, &view.name);
                        ui.label(
                            egui::RichText::new(&view.name)
                                .font(FontId::new(13.5, style::bold_family()))
                                .color(style::TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button("…", |ui| {
                                project_menu(
                                    ui,
                                    &mut self.actions,
                                    self.opencode_executable.is_some(),
                                    &view.path,
                                    view.config_index,
                                    has_git,
                                    pr,
                                    merged,
                                    manual_order,
                                    lang,
                                );
                            })
                            .response
                            .on_hover_text(lang.t("Menu do projeto", "Project menu"));
                            if view.path.is_dir()
                                && style::icon_button_small(
                                    ui,
                                    widgets::SolarIcon::Add,
                                    lang.t(
                                        "Nova conversa neste projeto (Ctrl+N)",
                                        "New conversation in this project (Ctrl+N)",
                                    ),
                                )
                                .clicked()
                            {
                                self.actions.push(Action::NewChat(
                                    self.config.last_provider,
                                    view.path.clone(),
                                ));
                                ui.close();
                            }
                        });
                    });
                    let threads: Vec<_> = listing
                        .pinned
                        .iter()
                        .chain(&listing.normal)
                        // Subagentes ficam agrupados sob o pai na sidebar aberta; aqui somem.
                        .filter(|t| {
                            !super::orchestration_group::is_hidden_subagent(
                                &self.orch.links,
                                t,
                                false,
                                &existing_roots,
                            )
                        })
                        .copied()
                        .collect();
                    if threads.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                lang.t("Nenhuma conversa ainda", "No conversations yet"),
                            )
                            .weak()
                            .small(),
                        );
                    }
                    let sections = groups::sections(threads, &self.worktrees.places);
                    let titled = sections.iter().any(|s| s.kind != Kind::Main);
                    let sources = section::Sources {
                        git: &self.git,
                        prs: &self.worktrees.prs,
                        github: &self.github,
                    };
                    let limit = if titled {
                        THREADS_PER_GROUP
                    } else {
                        THREADS_PER_PROJECT
                    };
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            for section in &sections {
                                if titled {
                                    let count = section.threads.len();
                                    section::header(
                                        ui,
                                        &section.kind,
                                        &view.path,
                                        count,
                                        None,
                                        &section::Info::new(
                                            &section.kind,
                                            &view.path,
                                            sources,
                                            lang,
                                        ),
                                        lang,
                                    );
                                    // Clicar fecha o popover: as removidas só abrem na sidebar aberta.
                                    if section.kind == Kind::Removed {
                                        continue;
                                    }
                                }
                                for thread in section.threads.iter().take(limit) {
                                    thread_entry(
                                        ui,
                                        thread,
                                        Entry::Normal,
                                        &selected,
                                        &self.multi_selected,
                                        None,
                                        &[],
                                        &statuses,
                                        now,
                                        lang,
                                        &mut self.actions,
                                    );
                                }
                            }
                        });
                });

            resp.context_menu(|ui| {
                project_menu(
                    ui,
                    &mut self.actions,
                    self.opencode_executable.is_some(),
                    &view.path,
                    view.config_index,
                    has_git,
                    pr,
                    merged,
                    manual_order,
                    lang,
                );
            });
        }
    }

    /// Pé fixo da coluna: ícone de cota e o percentual da janela mais cheia do agente ativo.
    fn compact_footer(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let active =
            style::active_provider(self.selected().map(|(p, _)| *p), self.config.last_provider);
        let percent = match self.usage.get(&active).and_then(|s| s.result.as_ref()) {
            Some(Ok(usage)) => {
                sidebar_quota::fullest_window(usage).map(|w| format!("{:.0}%", w.used_percent))
            }
            _ => None,
        }
        .unwrap_or_else(|| "--".to_string());
        egui::Panel::bottom("pe_sidebar_compacta")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 6,
                bottom: 0,
            }))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(BLOCK, 40.0), Sense::hover());
                    let resp = ui
                        .interact(rect, egui::Id::unique("compact_quota"), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(lang.t("Cotas", "Quotas"));
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(8), style::BG_HOVER);
                    }
                    widgets::paint_solar_icon(
                        ui,
                        widgets::SolarIcon::Gauge,
                        egui::Rect::from_center_size(
                            pos2(rect.center().x, rect.top() + 14.0),
                            egui::Vec2::splat(16.0),
                        ),
                        style::TEXT_SECONDARY,
                    );
                    ui.painter().text(
                        pos2(rect.center().x, rect.bottom() - 9.0),
                        Align2::CENTER_CENTER,
                        percent,
                        FontId::monospace(10.0),
                        style::TEXT_SECONDARY,
                    );
                    if resp.clicked() {
                        self.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
                    }
                });
            });
    }
}

/// Bloco de um projeto: fundo, traço de seleção, monograma e ponto de estado.
fn paint_block(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &ProjectView,
    summary: &ProjectStatus,
    resp: &egui::Response,
    selected: bool,
) {
    let painter = ui.painter();
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    if selected {
        painter.rect_filled(rect, CornerRadius::same(8), style::BG_SURFACE);
        let bar = egui::Rect::from_min_max(
            pos2(rect.left(), rect.top() + 6.0),
            pos2(rect.left() + 2.0, rect.bottom() - 6.0),
        );
        painter.rect_filled(bar, CornerRadius::same(1), style::PRUMO);
    } else if hover_t > 0.01 {
        let fill = style::lerp_color(egui::Color32::TRANSPARENT, style::BG_HOVER, hover_t);
        painter.rect_filled(rect, CornerRadius::same(8), fill);
    }
    widgets::paint_monogram(
        painter,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(MONOGRAM)),
        &view.name,
    );

    let accent = summary.provider.map(style::accent_of);
    let dot = match summary.status {
        RowStatus::Approval | RowStatus::Question => Some(style::AMBER),
        RowStatus::Unseen => accent,
        RowStatus::Running => accent,
        RowStatus::None => None,
    };
    let Some(color) = dot else { return };
    let center = pos2(rect.right() - 6.0, rect.top() + 6.0);
    painter.circle_filled(center, 5.0, style::BG_PANEL);
    if summary.status == RowStatus::Running {
        // Ponto pulsante (mesma conta de `thread_row`); só pede quadros enquanto roda.
        let t = ui.input(|i| i.time) as f32;
        let pulse = 0.5 + 0.5 * (t * std::f32::consts::TAU).sin();
        painter.circle_filled(
            center,
            3.0 + 1.5 * pulse,
            color.gamma_multiply(0.55 * (1.0 - pulse)),
        );
        painter.circle_filled(
            center,
            2.5 + 1.0 * pulse,
            color.gamma_multiply(0.7 + 0.3 * pulse),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    } else {
        painter.circle_filled(center, 3.5, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RowStatus::*;

    #[test]
    fn estado_agregado_segue_a_prioridade() {
        assert_eq!(aggregate_status([]), None);
        assert_eq!(aggregate_status([Unseen, Running]), Running);
        assert_eq!(aggregate_status([Running, Question]), Question);
        assert_eq!(aggregate_status([Question, Approval, Running]), Approval);
    }
}
