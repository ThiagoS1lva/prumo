//! Página Configurações → Antigravity: gestão de contas (padrão + extras isoladas) e padrões
//! das conversas novas.

use eframe::egui::{self, RichText, Ui};

use super::{divider, group, page_title, row, select};
use crate::app::{Action, PrumoApp};
use crate::chat::MODES;
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::i18n;
use crate::model::Provider;
use crate::ui::style;

impl PrumoApp {
    pub(super) fn page_agy(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            "Antigravity",
            lang.t(
                "Contas e padrões das conversas novas do Antigravity.",
                "Accounts and defaults for new Antigravity conversations.",
            ),
        );
        ui.add_space(16.0);

        let busy = self.agy_account.busy.is_some();
        group(ui, Some(i18n::settings::account_group(lang)), |ui| {
            // Conta padrão (Windows Credential Manager).
            let default_needs_login = self
                .usage
                .get(&Provider::Antigravity)
                .and_then(|s| s.result.as_ref())
                .is_some_and(|r| r.as_ref().is_err_and(|e| e.needs_login));
            let default_status = if default_needs_login {
                lang.t("Sem login", "Not signed in")
            } else {
                lang.t(
                    "Conta padrão do Windows (app Antigravity / Credential Manager).",
                    "Default Windows account (Antigravity app / Credential Manager).",
                )
            };
            row(
                ui,
                lang.t("Padrão", "Default"),
                Some(default_status),
                |ui| {
                    let btn_label = if default_needs_login {
                        lang.t("Entrar", "Sign in")
                    } else {
                        lang.t("Reautenticar", "Re-sign in")
                    };
                    if ui
                        .add_enabled_ui(!busy, |ui| style::secondary_button(ui, btn_label))
                        .inner
                        .clicked()
                    {
                        self.actions.push(Action::AgyAccountLogin(None));
                    }
                },
            );

            // Contas extras isoladas.
            let accounts = self.config.agy_accounts.clone();
            for acc in &accounts {
                divider(ui);
                let state = self.agy_account_usage.get(&acc.id);
                let subtitle = match state.and_then(|s| s.result.as_ref()) {
                    Some(Ok(_)) => lang.t("Conectada (isolada)", "Signed in (isolated)"),
                    Some(Err(e)) if e.needs_login => lang.t(
                        "Sem login — clique em Entrar",
                        "Not signed in — click Sign in",
                    ),
                    Some(Err(e)) => e.message.as_str(),
                    None if state.is_some_and(|s| s.loading) => {
                        lang.t("Verificando cota…", "Checking quota…")
                    }
                    None => lang.t(
                        "Conta isolada — clique em Entrar para autenticar",
                        "Isolated account — click Sign in to authenticate",
                    ),
                };
                let confirming =
                    self.agy_account.confirm_remove.as_deref() == Some(acc.id.as_str());
                row(ui, &acc.label, Some(subtitle), |ui| {
                    if confirming {
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                style::danger_button(
                                    ui,
                                    lang.t("Confirmar exclusão", "Confirm delete"),
                                )
                            })
                            .inner
                            .clicked()
                        {
                            self.agy_account.confirm_remove = None;
                            self.actions.push(Action::RemoveAgyAccount(acc.id.clone()));
                        }
                        if style::secondary_button(ui, lang.t("Cancelar", "Cancel")).clicked() {
                            self.agy_account.confirm_remove = None;
                        }
                    } else {
                        let needs_login = state
                            .and_then(|s| s.result.as_ref())
                            .is_none_or(|r| r.as_ref().is_err_and(|e| e.needs_login));
                        let sign_label = if needs_login {
                            lang.t("Entrar", "Sign in")
                        } else {
                            lang.t("Reautenticar", "Re-sign in")
                        };
                        if ui
                            .add_enabled_ui(!busy, |ui| style::secondary_button(ui, sign_label))
                            .inner
                            .clicked()
                        {
                            self.actions
                                .push(Action::AgyAccountLogin(Some(acc.id.clone())));
                        }
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, lang.t("Remover", "Remove"))
                            })
                            .inner
                            .clicked()
                        {
                            self.agy_account.confirm_remove = Some(acc.id.clone());
                        }
                    }
                });
                if confirming {
                    ui.label(
                        RichText::new(lang.t(
                            "Isso remove a conta e apaga a pasta isolada dela em disco (sem afetar a conta padrão).",
                            "This removes the account and deletes its isolated folder on disk (the default account is untouched).",
                        ))
                        .size(11.5)
                        .color(style::RED),
                    );
                }
            }

            // Adicionar nova conta extra.
            divider(ui);
            row(
                ui,
                lang.t("Adicionar conta", "Add account"),
                Some(lang.t(
                    "Cria um perfil isolado para autenticar outra conta Google no Antigravity.",
                    "Creates an isolated profile to sign in with another Google account.",
                )),
                |ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.agy_account.new_label)
                            .hint_text(lang.t("Ex.: Trabalho", "e.g. Work"))
                            .desired_width(140.0),
                    );
                    let submit = (resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        || ui
                            .add_enabled_ui(
                                !busy && !self.agy_account.new_label.trim().is_empty(),
                                |ui| style::secondary_button(ui, lang.t("+ Adicionar", "+ Add")),
                            )
                            .inner
                            .clicked();
                    if submit {
                        let label = self.agy_account.new_label.trim().to_string();
                        if !label.is_empty() {
                            self.agy_account.new_label.clear();
                            self.actions.push(Action::AddAgyAccount(label));
                        }
                    }
                },
            );

            // Seletor de conta padrão (só quando há ≥1 conta extra).
            if !accounts.is_empty() {
                divider(ui);
                let current = self.config.agy_default_account.clone();
                let mut opts: Vec<(Option<String>, String)> =
                    vec![(None, lang.t("Padrão", "Default").to_string())];
                opts.extend(
                    accounts
                        .iter()
                        .map(|a| (Some(a.id.clone()), a.label.clone())),
                );
                row(
                    ui,
                    lang.t("Conta padrão", "Default account"),
                    Some(lang.t(
                        "Usada em conversas novas do Antigravity (pode ser alterada por projeto).",
                        "Used for new Antigravity conversations (can be overridden per project).",
                    )),
                    |ui| {
                        if let Some(v) = select(ui, "agy_conta_padrao", &current, &opts) {
                            self.actions.push(Action::SetAgyDefaultAccount(v));
                        }
                    },
                );
            }

            // Feedback / status de login em andamento.
            if let Some((_, msg)) = &self.agy_account.busy {
                divider(ui);
                ui.label(RichText::new(*msg).size(12.0).color(style::TEXT_MUTED));
            } else if let Some((msg, is_err)) = &self.agy_account.feedback {
                divider(ui);
                let color = if *is_err { style::RED } else { style::GREEN };
                ui.label(RichText::new(msg).size(12.0).color(color));
            }
        });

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
