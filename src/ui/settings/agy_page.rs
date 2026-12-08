//! Página "Antigravity" do modal de configurações: login via `agy acp --login` e padrões de chat.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Action, PrumoApp};
use crate::chat::MODES;
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::i18n;
use crate::model::Provider;
use crate::ui::style;

use super::{divider, group, page_title, row, select};

impl PrumoApp {
    pub(super) fn page_agy(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let ctx = ui.ctx().clone();
        page_title(
            ui,
            "Antigravity",
            lang.t(
                "Conta e padrões das conversas novas. O login usa `agy acp --login` oficial; o Prumo não lê o token.",
                "Account and defaults for new conversations. Sign-in uses official `agy acp --login`; Prumo does not read the token.",
            ),
        );
        ui.add_space(16.0);
        let usage_res = self
            .usage
            .get(&Provider::Antigravity)
            .and_then(|s| s.result.as_ref());
        let usage_ok = usage_res.is_some_and(Result::is_ok);
        let usage_needs_login = usage_res.is_some_and(|r| r.as_ref().is_err_and(|e| e.needs_login));
        let busy = self.agy_account.busy.is_some();
        let mut login = false;
        group(ui, Some(i18n::settings::account_group(lang)), |ui| {
            let title = if usage_needs_login {
                i18n::settings::disconnected(lang)
            } else if usage_ok {
                i18n::settings::connected(lang)
            } else {
                lang.t("Conta do Antigravity", "Antigravity account")
            };
            let desc = if usage_needs_login {
                lang.t(
                    "Entre com sua conta Google pelo `agy acp --login` para usar o chat e ver as cotas.",
                    "Sign in with Google via `agy acp --login` to use chat and view quotas.",
                )
            } else {
                lang.t(
                    "O login abre o terminal e o navegador via `agy acp --login` (também funciona entrando pelo app Antigravity).",
                    "Sign-in opens the terminal and browser via `agy acp --login` (signing in via the Antigravity app also works).",
                )
            };
            row(ui, title, Some(desc), |ui| {
                if usage_ok {
                    login = ui
                        .add_enabled_ui(!busy, |ui| {
                            style::secondary_button(ui, lang.t("Trocar conta", "Switch account"))
                        })
                        .inner
                        .clicked();
                } else {
                    login =
                        style::primary_button(ui, i18n::settings::sign_in(lang), !busy).clicked();
                }
            });
            if let Some(text) = self.agy_account.busy {
                divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(text).size(12.0).color(style::TEXT_SECONDARY));
                });
            } else if let Some((text, is_err)) = &self.agy_account.feedback {
                divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    let color = if *is_err { style::RED } else { style::GREEN };
                    ui.label(RichText::new(text).size(12.0).color(color));
                });
            }
        });
        if login {
            self.agy_account.login(&ctx, lang);
        }
        group(
            ui,
            Some(i18n::settings::new_conversations_group(lang)),
            |ui| {
                let model = self.config.agy_model.clone();
                let mut models: Vec<(Option<String>, String)> =
                    vec![(None, i18n::common::agy_default_model(lang).to_string())];
                models.extend(
                    DEFAULT_AGY_MODELS
                        .iter()
                        .map(|(v, l)| (Some(v.to_string()), l.to_string())),
                );
                if let Some(id) = &model
                    && !models.iter().any(|(v, _)| v.as_ref() == Some(id))
                {
                    models.push((Some(id.clone()), id.clone()));
                }
                row(ui, i18n::common::model(lang), None, |ui| {
                    if let Some(v) = select(ui, "agy_modelo_padrao", &model, &models) {
                        self.actions.push(Action::SetAgyDefaultModel(v));
                    }
                });
                divider(ui);
                let effort = self.config.agy_effort.clone();
                let mut efforts: Vec<(Option<String>, String)> =
                    vec![(None, i18n::common::default_label(lang).to_string())];
                efforts.extend(
                    DEFAULT_AGY_EFFORTS
                        .iter()
                        .map(|(v, l)| (Some(v.to_string()), l.to_string())),
                );
                if let Some(id) = &effort
                    && !efforts.iter().any(|(v, _)| v.as_ref() == Some(id))
                {
                    efforts.push((Some(id.clone()), id.clone()));
                }
                row(ui, i18n::common::effort(lang), None, |ui| {
                    if let Some(v) = select(ui, "agy_esforco_padrao", &effort, &efforts) {
                        self.actions.push(Action::SetAgyDefaultEffort(v));
                    }
                });
                divider(ui);
                let mode = self.config.agy_permission_mode.clone();
                let modes: Vec<(String, String)> = MODES
                    .iter()
                    .map(|(v, _)| {
                        (
                            v.to_string(),
                            i18n::common::permission_mode_label(lang, v).to_string(),
                        )
                    })
                    .collect();
                row(
                    ui,
                    i18n::common::permissions(lang),
                    Some(lang.t(
                        "O que o Antigravity pode fazer sem pedir.",
                        "What Antigravity can do without asking.",
                    )),
                    |ui| {
                        if let Some(v) = select(ui, "agy_modo_padrao", &mode, &modes) {
                            self.actions.push(Action::SetAgyDefaultMode(v));
                        }
                    },
                );
            },
        );
    }
}
