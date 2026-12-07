//! Página "Sobre o Prumo" do modal de configurações.

use eframe::egui::{self, FontId, RichText, Ui};

use crate::app::{Action, PrumoApp};
use crate::i18n::Language;
use crate::ui::style;

use super::{divider, group, page_title, row};

impl PrumoApp {
    pub(super) fn page_about(&mut self, ui: &mut Ui) {
        use crate::updater::State;

        let lang = self.config.language;
        page_title(
            ui,
            lang.t("Sobre o Prumo", "About Prumo"),
            lang.t(
                "Conversas do Claude, Antigravity e Codex organizadas por projeto.",
                "Claude, Antigravity, and Codex conversations organized by project.",
            ),
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            row(ui, lang.t("Versão", "Version"), None, |ui| {
                ui.label(
                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .font(FontId::monospace(12.5))
                        .color(style::TEXT_SECONDARY),
                );
            });
            divider(ui);

            let status = match &self.app_update {
                State::Checking => lang
                    .t("Procurando atualizações…", "Checking for updates…")
                    .into(),
                State::UpToDate => lang
                    .t(
                        "Você está na versão mais recente.",
                        "You are on the latest version.",
                    )
                    .into(),
                State::Available { info, error } => {
                    let v = &info.TargetFullRelease.Version;
                    match (lang, error.is_some()) {
                        (Language::PtBr, true) => format!("Não foi possível baixar a versão v{v}."),
                        (Language::En, true) => format!("Could not download version v{v}."),
                        (Language::PtBr, false) => format!("Versão v{v} disponível."),
                        (Language::En, false) => format!("Version v{v} available."),
                    }
                }
                State::Downloading(v) => match lang {
                    Language::PtBr => format!("Baixando a versão v{v}…"),
                    Language::En => format!("Downloading version v{v}…"),
                },
                State::Ready(pkg) => match lang {
                    Language::PtBr => format!("Versão v{} pronta para aplicar.", pkg.Version),
                    Language::En => format!("Version v{} ready to install.", pkg.Version),
                },
                State::CheckFailed(_) => lang
                    .t(
                        "Não foi possível procurar atualizações.",
                        "Could not check for updates.",
                    )
                    .into(),
                State::Unavailable => lang
                    .t(
                        "O atualizador está indisponível nesta cópia.",
                        "The updater is unavailable in this build.",
                    )
                    .into(),
            };

            let mut control = |ui: &mut Ui| match &self.app_update {
                State::Checking | State::Downloading(_) => {
                    ui.add(egui::Spinner::new().size(14.0));
                }
                State::UpToDate | State::CheckFailed(_) => {
                    let button = style::secondary_button(
                        ui,
                        lang.t("Procurar atualizações", "Check for updates"),
                    );
                    let button = match &self.app_update {
                        State::CheckFailed(error) => button.on_hover_text(error),
                        _ => button,
                    };
                    if button.clicked() {
                        self.actions.push(Action::CheckAppUpdate);
                    }
                }
                State::Available { error, .. } => {
                    let button = style::primary_button(
                        ui,
                        lang.t("Baixar atualização", "Download update"),
                        true,
                    );
                    let button = if let Some(error) = error {
                        button.on_hover_text(error)
                    } else {
                        button
                    };
                    if button.clicked() {
                        self.actions.push(Action::DownloadAppUpdate);
                    }
                }
                State::Ready(_) => {
                    if style::primary_button(
                        ui,
                        lang.t("Reiniciar para atualizar", "Restart to update"),
                        true,
                    )
                    .clicked()
                    {
                        self.actions.push(Action::ApplyUpdate);
                    }
                }
                State::Unavailable => {
                    if style::secondary_button(
                        ui,
                        lang.t("Ver versões no GitHub", "View releases on GitHub"),
                    )
                    .clicked()
                    {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::updater::RELEASES_URL));
                    }
                }
            };
            let updates_label = lang.t("Atualizações", "Updates");
            if ui.available_width() >= 350.0 {
                row(ui, updates_label, Some(&status), control);
            } else {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(updates_label)
                        .size(13.5)
                        .color(style::TEXT_PRIMARY),
                );
                ui.label(RichText::new(status).size(12.0).color(style::TEXT_MUTED));
                ui.add_space(4.0);
                control(ui);
                ui.add_space(8.0);
            }
            for (title, button, path) in [
                (
                    lang.t("Pasta de configuração", "Config folder"),
                    lang.t("Abrir pasta de configuração", "Open config folder"),
                    crate::config::config_dir(),
                ),
                (
                    lang.t("Pasta de dados locais", "Local data folder"),
                    lang.t("Abrir pasta de dados locais", "Open local data folder"),
                    crate::config::data_dir(),
                ),
            ] {
                divider(ui);
                let desc = path.as_ref().map(|p| p.to_string_lossy());
                let mut control = |ui: &mut Ui| {
                    ui.add_enabled_ui(path.is_some(), |ui| {
                        if style::secondary_button(ui, button).clicked()
                            && let Some(path) = &path
                        {
                            self.actions.push(Action::OpenOrCreateFolder(path.clone()));
                        }
                    });
                };
                let desc = desc
                    .as_deref()
                    .unwrap_or(lang.t("Pasta indisponível", "Folder unavailable"));
                if ui.available_width() >= 400.0 {
                    row(ui, title, Some(desc), control);
                } else {
                    ui.add_space(8.0);
                    ui.label(RichText::new(desc).size(12.0).color(style::TEXT_MUTED));
                    control(ui);
                    ui.add_space(8.0);
                }
            }
        });
    }
}
