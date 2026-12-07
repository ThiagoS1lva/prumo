//! Painel principal: detalhes da thread selecionada.

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::projects::project_name;
use crate::time_fmt;
use crate::ui::{style, widgets};

impl PrumoApp {
    pub(crate) fn detail(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        if let Some(status) = self.status.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(style::RED, status);
                if style::icon_button_small(
                    ui,
                    widgets::SolarIcon::Close,
                    crate::i18n::common::dismiss(lang),
                )
                .clicked()
                {
                    self.status = None;
                }
            });
            ui.add_space(8.0);
        }

        let Some(thread) = self.selected_thread().cloned() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(lang.t(
                        "Selecione uma conversa na barra lateral.",
                        "Select a conversation from the sidebar.",
                    ))
                    .weak(),
                );
            });
            return;
        };

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(widgets::logo(thread.provider))
                    .fit_to_exact_size(egui::Vec2::splat(22.0)),
            );
            ui.add(egui::Label::new(RichText::new(&thread.title).heading()).wrap());
        });
        ui.add_space(12.0);

        let project = self
            .views
            .iter()
            .find(|v| v.threads.iter().any(|t| t.id == thread.id))
            .map(|v| v.name.clone())
            .unwrap_or_else(|| project_name(&thread.cwd));

        egui::Grid::new("detalhes")
            .num_columns(2)
            .spacing([24.0, 8.0])
            .show(ui, |ui| {
                let row = |ui: &mut egui::Ui, label: &str, value: String| {
                    ui.label(RichText::new(label).weak());
                    ui.label(value);
                    ui.end_row();
                };
                row(ui, lang.t("Projeto", "Project"), project);
                row(ui, "Provider", thread.provider.label().to_string());
                if let Some(model) = &thread.model {
                    row(ui, crate::i18n::common::model(lang), model.clone());
                }
                row(
                    ui,
                    lang.t("Pasta", "Folder"),
                    thread.cwd.display().to_string(),
                );
                if let Some(created) = thread.created_at {
                    row(
                        ui,
                        lang.t("Criada em", "Created"),
                        time_fmt::full_local_for(lang, created),
                    );
                }
                row(
                    ui,
                    lang.t("Última atividade", "Last activity"),
                    time_fmt::full_local_for(lang, thread.last_activity),
                );
                if let Some(cost) = thread.cost_usd {
                    row(
                        ui,
                        lang.t("Gasto estimado", "Estimated cost"),
                        widgets::usd(cost),
                    );
                }
                row(ui, "ID", thread.id.clone());
            });

        ui.add_space(16.0);
        let key = thread.key();
        let pinned = self.config.pinned.contains(&key);
        let archived = self.config.archived.contains(&key);
        ui.horizontal(|ui| {
            if style::ghost_button(
                ui,
                RichText::new(if pinned {
                    lang.t("Desafixar", "Unpin")
                } else {
                    lang.t("Fixar no topo", "Pin to top")
                })
                .color(style::TEXT_SECONDARY),
            )
            .clicked()
            {
                self.actions.push(Action::TogglePin(key.clone()));
            }
            if style::ghost_button(
                ui,
                RichText::new(if archived {
                    lang.t("Desarquivar", "Unarchive")
                } else {
                    lang.t("Arquivar", "Archive")
                })
                .color(style::TEXT_SECONDARY),
            )
            .clicked()
            {
                self.actions.push(Action::ToggleArchive(key.clone()));
            }
        });
    }
}
