//! Painel principal: detalhes da thread selecionada e "Continuar no terminal".

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::projects::project_name;
use crate::time_fmt;
use crate::ui::{style, widgets};

impl PrumoApp {
    pub(crate) fn detail(&mut self, ui: &mut egui::Ui) {
        if let Some(status) = self.status.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(style::RED, status);
                if widgets::solar_icon_button(
                    ui,
                    widgets::SolarIcon::Close,
                    14.0,
                    egui::vec2(20.0, 20.0),
                    style::TEXT_SECONDARY,
                    style::TEXT_PRIMARY,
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
                ui.label(RichText::new("Selecione uma conversa na barra lateral.").weak());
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
                row(ui, "Projeto", project);
                row(ui, "Provider", thread.provider.label().to_string());
                if let Some(model) = &thread.model {
                    row(ui, "Modelo", model.clone());
                }
                row(ui, "Pasta", thread.cwd.display().to_string());
                if let Some(created) = thread.created_at {
                    row(ui, "Criada em", time_fmt::full_local(created));
                }
                row(
                    ui,
                    "Última atividade",
                    time_fmt::full_local(thread.last_activity),
                );
                if let Some(cost) = thread.cost_usd {
                    row(ui, "Gasto estimado", widgets::usd(cost));
                }
                row(ui, "ID", thread.id.clone());
            });

        ui.add_space(16.0);
        let key = thread.key();
        let pinned = self.config.pinned.contains(&key);
        let archived = self.config.archived.contains(&key);
        ui.horizontal(|ui| {
            if ui
                .button(RichText::new("Continuar no terminal").strong())
                .on_hover_text(format!(
                    "{} --resume {}",
                    thread.provider.binary(),
                    thread.id
                ))
                .clicked()
            {
                self.actions.push(Action::Resume(thread.clone()));
            }
            if ui
                .button(if pinned { "Desafixar" } else { "Fixar no topo" })
                .clicked()
            {
                self.actions.push(Action::TogglePin(key.clone()));
            }
            if ui
                .button(if archived { "Desarquivar" } else { "Arquivar" })
                .clicked()
            {
                self.actions.push(Action::ToggleArchive(key.clone()));
            }
        });
    }
}
