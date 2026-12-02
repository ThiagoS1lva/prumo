//! Modal de configurações (engrenagem na sidebar). Cada mudança é salva na hora.

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};

const REFRESH_OPTIONS: [u64; 4] = [5, 10, 15, 30];

impl PrumoApp {
    pub(crate) fn settings(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::unique("configuracoes")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Configurações");
            ui.add_space(12.0);

            section(ui, "Conversas");
            let mut thinking = self.config.show_thinking;
            if ui
                .checkbox(&mut thinking, "Mostrar o raciocínio (thinking)")
                .clicked()
            {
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

            section(ui, "Avisos do Windows");
            let mut notifications = self.config.notifications;
            if ui
                .checkbox(&mut notifications, "Avisar ritmo acima e cota no fim")
                .clicked()
            {
                self.actions.push(Action::ToggleNotifications);
            }
            if ui.button("Testar aviso").clicked() {
                self.actions.push(Action::TestNotification);
            }

            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.button("Fechar").clicked()
            })
            .inner
        });
        if response.inner || response.should_close() {
            self.actions.push(Action::CloseSettings);
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).weak().small());
    ui.add_space(2.0);
}
