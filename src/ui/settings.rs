//! Modal de configurações (engrenagem na sidebar). Cada mudança é salva na hora.

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::{self, EFFORTS, MODELS, MODES};
use crate::ui::style;

const REFRESH_OPTIONS: [u64; 4] = [5, 10, 15, 30];
const GITHUB_REFRESH_OPTIONS: [u64; 4] = [2, 5, 10, 15];
const IDLE_OPTIONS: [(u64, &str); 3] = [(15, "15 min"), (30, "30 min"), (60, "1 h")];

impl PrumoApp {
    pub(crate) fn settings(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::unique("configuracoes")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Configurações");
            ui.add_space(12.0);

            style::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(ui, "Claude (conversas novas)");
                egui::Grid::new("chat_padroes")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Modelo");
                        let current = self.config.model.clone();
                        egui::ComboBox::from_id_salt("modelo_padrao")
                            .selected_text(chat::model_label(current.as_deref()))
                            .show_ui(ui, |ui| {
                                for (value, label) in MODELS {
                                    let value = value.map(str::to_string);
                                    if ui.selectable_label(current == value, label).clicked() {
                                        self.actions.push(Action::SetDefaultModel(value));
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Esforço");
                        let current = self.config.effort.clone();
                        egui::ComboBox::from_id_salt("esforco_padrao")
                            .selected_text(chat::effort_label(current.as_deref()))
                            .show_ui(ui, |ui| {
                                for (value, label) in EFFORTS {
                                    let value = value.map(str::to_string);
                                    if ui.selectable_label(current == value, label).clicked() {
                                        self.actions.push(Action::SetDefaultEffort(value));
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Permissões");
                        let current = self.config.permission_mode.clone();
                        egui::ComboBox::from_id_salt("modo_padrao")
                            .selected_text(chat::mode_label(&current))
                            .show_ui(ui, |ui| {
                                for (value, label) in MODES {
                                    if ui.selectable_label(current == value, label).clicked() {
                                        self.actions.push(Action::SetDefaultMode(value.into()));
                                    }
                                }
                            });
                        ui.end_row();
                    });
            });
            ui.add_space(8.0);

            style::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(ui, "Antigravity (conversas novas)");
                egui::Grid::new("agy_padroes")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Modelo");
                        let current = self.config.agy_model.clone();
                        let agy_model_label = current
                            .as_deref()
                            .and_then(|id| {
                                DEFAULT_AGY_MODELS
                                    .iter()
                                    .find(|(v, _)| *v == id)
                                    .map(|(_, l)| *l)
                            })
                            .or(current.as_deref())
                            .unwrap_or("Padrão do Antigravity");
                        egui::ComboBox::from_id_salt("agy_modelo_padrao")
                            .selected_text(agy_model_label)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(current.is_none(), "Padrão do Antigravity")
                                    .clicked()
                                {
                                    self.actions.push(Action::SetAgyDefaultModel(None));
                                }
                                for (value, label) in DEFAULT_AGY_MODELS {
                                    let val = Some(value.to_string());
                                    if ui.selectable_label(current == val, label).clicked() {
                                        self.actions.push(Action::SetAgyDefaultModel(val));
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Esforço");
                        let current = self.config.agy_effort.clone();
                        let agy_effort_label = current
                            .as_deref()
                            .and_then(|id| {
                                DEFAULT_AGY_EFFORTS
                                    .iter()
                                    .find(|(v, _)| *v == id)
                                    .map(|(_, l)| *l)
                            })
                            .or(current.as_deref())
                            .unwrap_or("Padrão");
                        egui::ComboBox::from_id_salt("agy_esforco_padrao")
                            .selected_text(agy_effort_label)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(current.is_none(), "Padrão").clicked() {
                                    self.actions.push(Action::SetAgyDefaultEffort(None));
                                }
                                for (value, label) in DEFAULT_AGY_EFFORTS {
                                    let val = Some(value.to_string());
                                    if ui.selectable_label(current == val, label).clicked() {
                                        self.actions.push(Action::SetAgyDefaultEffort(val));
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Permissões");
                        let current = self.config.agy_permission_mode.clone();
                        egui::ComboBox::from_id_salt("agy_modo_padrao")
                            .selected_text(chat::mode_label(&current))
                            .show_ui(ui, |ui| {
                                for (value, label) in MODES {
                                    if ui.selectable_label(current == value, label).clicked() {
                                        self.actions.push(Action::SetAgyDefaultMode(value.into()));
                                    }
                                }
                            });
                        ui.end_row();
                    });
            });
            ui.add_space(10.0);

            egui::Grid::new("chat_inatividade")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Encerrar parado após");
                    let current = self.config.idle_minutes;
                    let label = IDLE_OPTIONS
                        .iter()
                        .find(|(m, _)| *m == current)
                        .map_or_else(|| format!("{current} min"), |(_, l)| l.to_string());
                    egui::ComboBox::from_id_salt("inatividade")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            for (m, label) in IDLE_OPTIONS {
                                if ui.selectable_label(current == m, label).clicked() {
                                    self.actions.push(Action::SetIdleMinutes(m));
                                }
                            }
                        });
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "O processo de um chat parado é encerrado; com o agente trabalhando, nunca.",
                )
                .weak()
                .small(),
            );
            ui.add_space(12.0);

            section(ui, "Conversas");
            let mut thinking = self.config.show_thinking;
            if style::toggle_row(ui, &mut thinking, "Mostrar o raciocínio (thinking)").changed() {
                self.actions.push(Action::ToggleShowThinking);
            }
            ui.add_space(12.0);

            section(ui, "Cotas");
            ui.horizontal(|ui| {
                ui.label("Atualizar a cada");
                let current = self.config.refresh_minutes;
                egui::ComboBox::from_id_salt("intervalo_cotas")
                    .selected_text(format!("{current} min"))
                    .show_ui(ui, |ui| {
                        for m in REFRESH_OPTIONS {
                            if ui
                                .selectable_label(current == m, format!("{m} min"))
                                .clicked()
                            {
                                self.actions.push(Action::SetRefreshMinutes(m));
                            }
                        }
                    });
            });
            ui.add_space(12.0);

            section(ui, "GitHub");
            let mut gh_enabled = self.config.github_enabled;
            if style::toggle_row(
                ui,
                &mut gh_enabled,
                "Integrar com o GitHub (PR e CI via `gh`)",
            )
            .changed()
            {
                self.actions.push(Action::ToggleGithubEnabled);
            }
            if self.config.github_enabled {
                ui.horizontal(|ui| {
                    ui.label("Atualizar a cada");
                    let current = self.config.github_refresh_minutes;
                    egui::ComboBox::from_id_salt("intervalo_github")
                        .selected_text(format!("{current} min"))
                        .show_ui(ui, |ui| {
                            for m in GITHUB_REFRESH_OPTIONS {
                                if ui
                                    .selectable_label(current == m, format!("{m} min"))
                                    .clicked()
                                {
                                    self.actions.push(Action::SetGithubRefreshMinutes(m));
                                }
                            }
                        });
                });
            }
            ui.label(
                RichText::new("O Git local (branch e alterações) continua sempre ligado.")
                    .weak()
                    .small(),
            );
            ui.add_space(12.0);

            section(ui, "Avisos do Windows");
            let mut notifications = self.config.notifications;
            if style::toggle_row(
                ui,
                &mut notifications,
                "Avisar ritmo, cota no fim, CI falhou e PR revisado",
            )
            .changed()
            {
                self.actions.push(Action::ToggleNotifications);
            }
            if style::secondary_button(ui, "Testar aviso").clicked() {
                self.actions.push(Action::TestNotification);
            }

            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                style::primary_button(ui, "Fechar", true).clicked()
            })
            .inner
        });
        if response.inner || response.should_close() {
            self.actions.push(Action::CloseSettings);
        }
    }
}

impl PrumoApp {
    /// Confirmação ao fechar com conversas rodando.
    pub(crate) fn close_dialog(&mut self, ctx: &egui::Context) {
        let running = self.running_chats();
        egui::Modal::new(egui::Id::unique("fechar")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Fechar o Prumo?");
            ui.add_space(8.0);
            let text = if running == 1 {
                "1 conversa está rodando. Fechar mesmo assim interrompe ela.".to_string()
            } else {
                format!("{running} conversas estão rodando. Fechar mesmo assim interrompe todas.")
            };
            ui.label(text);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::danger_button(ui, "Fechar").clicked() {
                    self.actions.push(Action::ConfirmClose);
                }
                if style::ghost_button(ui, RichText::new("Cancelar").color(style::TEXT_SECONDARY))
                    .clicked()
                {
                    self.actions.push(Action::CancelClose);
                }
            });
        });
    }

    /// Confirmação ao excluir uma ou mais conversas da lista do Prumo.
    pub(crate) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let count = self.confirm_delete.as_ref().map_or(0, Vec::len);
        if count == 0 {
            return;
        }
        let resp = egui::Modal::new(egui::Id::unique("excluir_conversas")).show(ctx, |ui| {
            ui.set_width(360.0);
            let title = if count == 1 {
                "Excluir 1 conversa?".to_string()
            } else {
                format!("Excluir {count} conversas?")
            };
            ui.heading(title);
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Elas serão removidas da lista do Prumo. Os arquivos originais do Claude/Antigravity não são alterados.",
                )
                .color(style::TEXT_SECONDARY),
            );
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::danger_button(ui, "Excluir").clicked() {
                    self.actions.push(Action::ConfirmDeleteThreads);
                }
                if style::ghost_button(ui, RichText::new("Cancelar").color(style::TEXT_SECONDARY)).clicked() {
                    self.actions.push(Action::CancelDeleteThreads);
                }
            });
        });
        if resp.should_close() {
            self.actions.push(Action::CancelDeleteThreads);
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).weak().small());
    ui.add_space(2.0);
}
