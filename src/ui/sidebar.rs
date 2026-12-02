//! Sidebar: projetos com suas threads, sugestões de pastas e o painel de cotas no rodapé.

use chrono::Utc;
use eframe::egui::{self, RichText, Sense};

use crate::app::{Action, PrumoApp};
use crate::projects::project_name;
use crate::ui::widgets;

const THREADS_PER_PROJECT: usize = 10;
const MAX_SUGGESTIONS: usize = 6;

impl PrumoApp {
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Prumo")
                .on_hover_text(concat!("Prumo v", env!("CARGO_PKG_VERSION")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+").on_hover_text("Adicionar projeto").clicked() {
                    self.actions.push(Action::PickProjectFolder);
                }
            });
        });
        if let Some((version, _)) = &self.update_ready {
            let text = format!("Versão {version} pronta · Reiniciar para atualizar");
            if ui.button(text).clicked() {
                self.actions.push(Action::ApplyUpdate);
            }
        }
        ui.add_space(4.0);

        egui::Panel::bottom("cotas")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
            .show(ui, |ui| self.usage_panel(ui));

        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.project_list(ui);
                    self.suggestion_list(ui);
                });
        });
    }

    fn project_list(&mut self, ui: &mut egui::Ui) {
        let now = Utc::now();
        if self.config.projects.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("Adicione uma pasta de projeto (+) ou escolha uma das sugestões.")
                    .weak(),
            );
            return;
        }
        if !self.threads_loaded {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Lendo conversas…").weak());
            });
        }
        if let Some(err) = &self.antigravity_error {
            let resp = ui.colored_label(crate::ui::style::RED, &err.message);
            if let Some(raw) = &err.raw {
                resp.on_hover_text(raw);
            }
        }

        for view in &self.views {
            // Cabeçalho do projeto: monograma + nome. Clique recolhe; botão direito abre o menu.
            let header = ui
                .horizontal(|ui| {
                    widgets::monogram(ui, &view.name, 20.0);
                    ui.add(egui::Label::new(RichText::new(&view.name).strong()).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::collapse_arrow(ui, view.collapsed);
                        if view.collapsed && !view.threads.is_empty() {
                            ui.label(RichText::new(view.threads.len().to_string()).weak());
                        }
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_text(view.path.display().to_string());
            if header.clicked() {
                self.actions.push(Action::ToggleCollapse(view.config_index));
            }
            header.context_menu(|ui| {
                if ui.button("Abrir pasta").clicked() {
                    self.actions.push(Action::OpenFolder(view.path.clone()));
                    ui.close();
                }
                if ui.button("Remover projeto").clicked() {
                    self.actions.push(Action::RemoveProject(view.config_index));
                    ui.close();
                }
            });

            if !view.collapsed {
                if view.threads.is_empty() {
                    ui.label(RichText::new("    Nenhuma conversa ainda").weak().small());
                }
                let expanded = self.show_more.contains(&view.path);
                let limit = if expanded {
                    usize::MAX
                } else {
                    THREADS_PER_PROJECT
                };
                for thread in view.threads.iter().take(limit) {
                    let selected = self
                        .selected
                        .as_ref()
                        .is_some_and(|(p, id)| *p == thread.provider && *id == thread.id);
                    if widgets::thread_row(ui, thread, selected, now).clicked() {
                        self.actions
                            .push(Action::Select(thread.provider, thread.id.clone()));
                    }
                }
                if view.threads.len() > THREADS_PER_PROJECT {
                    let text = if expanded {
                        "Mostrar menos".to_string()
                    } else {
                        format!(
                            "Mostrar mais ({})",
                            view.threads.len() - THREADS_PER_PROJECT
                        )
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        if ui.link(RichText::new(text).small()).clicked() {
                            self.actions.push(Action::ToggleShowMore(view.path.clone()));
                        }
                    });
                }
            }
            ui.add_space(6.0);
        }
    }

    fn suggestion_list(&mut self, ui: &mut egui::Ui) {
        if self.suggestions.is_empty() {
            return;
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("Sugestões").weak())
            .id_salt("sugestoes")
            .default_open(self.config.projects.is_empty())
            .show(ui, |ui| {
                for s in self.suggestions.iter().take(MAX_SUGGESTIONS) {
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("+")
                            .on_hover_text("Adicionar como projeto")
                            .clicked()
                        {
                            self.actions.push(Action::AddProject(s.path.clone()));
                        }
                        let conversas = if s.thread_count == 1 {
                            "1 conversa".to_string()
                        } else {
                            format!("{} conversas", s.thread_count)
                        };
                        ui.add(
                            egui::Label::new(format!("{} · {conversas}", project_name(&s.path)))
                                .truncate(),
                        )
                        .on_hover_text(s.path.display().to_string());
                    });
                }
            });
    }
}
