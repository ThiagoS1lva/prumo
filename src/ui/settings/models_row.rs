//! Linha "Modelos disponíveis" do grupo "Conversas novas" de cada provider: quantos modelos o CLI
//! listou e quando, com o botão "Atualizar" (`PrumoApp::refresh_models`).

use eframe::egui::Ui;

use super::{divider, row};
use crate::app::PrumoApp;
use crate::chat::backend::SelectOption;
use crate::i18n;
use crate::model::Provider;
use crate::sources::cli_models::Status;
use crate::ui::style;

/// Opções do seletor de modelo padrão. O modelo salvo continua na lista mesmo que o CLI tenha
/// deixado de listá-lo, para o seletor não mostrar outro no lugar.
pub(super) fn with_current(
    options: Vec<SelectOption>,
    current: &Option<String>,
) -> Vec<(Option<String>, String)> {
    let mut out: Vec<(Option<String>, String)> =
        options.into_iter().map(|o| (o.value, o.label)).collect();
    if let Some(id) = current
        && !out.iter().any(|(v, _)| v.as_ref() == Some(id))
    {
        out.push((Some(id.clone()), id.clone()));
    }
    out
}

impl PrumoApp {
    /// Desenha a linha e um divisor depois dela. No OpenCode, quem chama monta o `Status` com o
    /// catálogo da pasta; nos outros, vem de `cli_models::status`.
    pub(super) fn models_refresh_row(&mut self, ui: &mut Ui, provider: Provider, status: Status) {
        let lang = self.config.language;
        let builtin = matches!(provider, Provider::Claude | Provider::Antigravity);
        let desc = i18n::settings::models_status(lang, &status, builtin);
        let mut clicked = false;
        row(
            ui,
            i18n::settings::available_models(lang),
            Some(&desc),
            |ui| {
                clicked = ui
                    .add_enabled_ui(!status.loading, |ui| {
                        style::secondary_button(ui, i18n::common::refresh(lang))
                    })
                    .inner
                    .clicked();
            },
        );
        divider(ui);
        if clicked {
            self.refresh_models(provider);
            ui.ctx().request_repaint();
        }
    }
}
