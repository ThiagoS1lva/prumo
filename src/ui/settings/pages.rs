//! Páginas individuais do modal de configurações.

use std::path::PathBuf;

use eframe::egui::{self, FontId, RichText, Ui};

use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::{EFFORTS, MODELS, MODES};
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::ui::style;

use super::{divider, group, page_title, row, row_text, select};

const REFRESH_OPTIONS: [u64; 4] = [5, 10, 15, 30];
const GITHUB_REFRESH_OPTIONS: [u64; 4] = [2, 5, 10, 15];
const IDLE_OPTIONS: [(u64, &str); 3] = [(15, "15 min"), (30, "30 min"), (60, "1 h")];

impl PrumoApp {
    pub(super) fn page_general(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            "Geral",
            "Como as conversas aparecem e quando os chats param.",
        );
        ui.add_space(16.0);
        group(ui, Some(i18n::settings::language_group(lang)), |ui| {
            let current = self.config.language;
            let options: Vec<(Language, String)> = Language::ALL
                .into_iter()
                .map(|l| (l, l.label().to_string()))
                .collect();
            row(
                ui,
                i18n::settings::language_label(lang),
                Some(i18n::settings::language_desc(lang)),
                |ui| {
                    if let Some(selected) = select(ui, "idioma", &current, &options) {
                        self.actions.push(Action::SetLanguage(selected));
                    }
                },
            );
        });
        ui.add_space(16.0);
        group(ui, Some("Conversas"), |ui| {
            let mut thinking = self.config.show_thinking;
            row(
                ui,
                "Mostrar o raciocínio",
                Some("Os blocos de thinking aparecem na transcrição."),
                |ui| {
                    if style::toggle(ui, &mut thinking).changed() {
                        self.actions.push(Action::ToggleShowThinking);
                    }
                },
            );
            divider(ui);
            let current = self.config.idle_minutes;
            let mut options: Vec<(u64, String)> = IDLE_OPTIONS
                .iter()
                .map(|(m, l)| (*m, l.to_string()))
                .collect();
            if !options.iter().any(|(m, _)| *m == current) {
                options.push((current, format!("{current} min")));
            }
            row(
                ui,
                "Encerrar chat parado após",
                Some("O processo de um chat parado é encerrado; com o agente trabalhando, nunca."),
                |ui| {
                    if let Some(m) = select(ui, "inatividade", &current, &options) {
                        self.actions.push(Action::SetIdleMinutes(m));
                    }
                },
            );
        });
    }

    pub(super) fn page_notifications(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Avisos",
            "Notificações do Windows sobre cotas e GitHub.",
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            let mut notifications = self.config.notifications;
            row(
                ui,
                "Avisos do Windows",
                Some("Ritmo acima do esperado, cota no fim, CI que falhou e PR revisado."),
                |ui| {
                    if style::toggle(ui, &mut notifications).changed() {
                        self.actions.push(Action::ToggleNotifications);
                    }
                },
            );
            divider(ui);
            row(
                ui,
                "Testar aviso",
                Some("Mostra um aviso de exemplo agora."),
                |ui| {
                    if style::secondary_button(ui, "Testar").clicked() {
                        self.actions.push(Action::TestNotification);
                    }
                },
            );
        });
    }

    pub(super) fn page_usage(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Cotas",
            "Os dados vêm só do /usage dos apps oficiais do Claude e do Antigravity.",
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            let current = self.config.refresh_minutes;
            let options: Vec<(u64, String)> = REFRESH_OPTIONS
                .iter()
                .map(|m| (*m, format!("{m} min")))
                .collect();
            row(
                ui,
                "Atualizar a cada",
                Some("Cada leitura roda o /usage, sem gastar tokens."),
                |ui| {
                    if let Some(m) = select(ui, "intervalo_cotas", &current, &options) {
                        self.actions.push(Action::SetRefreshMinutes(m));
                    }
                },
            );
        });
    }

    pub(super) fn page_claude(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Claude",
            "Conta e padrões das conversas novas. O login usa o `claude auth login` oficial; o Prumo não lê o token.",
        );
        ui.add_space(16.0);
        self.claude_account_group(ui);
        group(ui, Some("Conversas novas"), |ui| {
            let model = self.config.model.clone();
            let models: Vec<(Option<String>, String)> = MODELS
                .iter()
                .map(|(v, l)| (v.map(str::to_string), l.to_string()))
                .collect();
            row(ui, "Modelo", None, |ui| {
                if let Some(v) = select(ui, "modelo_padrao", &model, &models) {
                    self.actions.push(Action::SetDefaultModel(v));
                }
            });
            divider(ui);
            let effort = self.config.effort.clone();
            let efforts: Vec<(Option<String>, String)> = EFFORTS
                .iter()
                .map(|(v, l)| (v.map(str::to_string), l.to_string()))
                .collect();
            row(ui, "Esforço", None, |ui| {
                if let Some(v) = select(ui, "esforco_padrao", &effort, &efforts) {
                    self.actions.push(Action::SetDefaultEffort(v));
                }
            });
            divider(ui);
            let mode = self.config.permission_mode.clone();
            let modes: Vec<(String, String)> = MODES
                .iter()
                .map(|(v, l)| (v.to_string(), l.to_string()))
                .collect();
            row(
                ui,
                "Permissões",
                Some("O que o Claude pode fazer sem pedir."),
                |ui| {
                    if let Some(v) = select(ui, "modo_padrao", &mode, &modes) {
                        self.actions.push(Action::SetDefaultMode(v));
                    }
                },
            );
        });
    }

    /// Conta do Claude: quem está conectado e os botões Entrar/Sair (`claude auth`). Se as cotas
    /// acusaram falta de login, oferece Entrar mesmo com o status dizendo conectado: o status lê
    /// o login guardado e não sabe se a renovação da sessão falhou.
    fn claude_account_group(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.account.ensure_loaded(&ctx);
        let usage_needs_login = self
            .usage
            .get(&Provider::Claude)
            .and_then(|s| s.result.as_ref())
            .is_some_and(|r| r.as_ref().is_err_and(|e| e.needs_login));
        let busy = self.account.busy.is_some();
        let mut login = false;
        let mut logout = false;
        group(ui, Some("Conta"), |ui| {
            match &self.account.status {
                None => row(ui, "Verificando a conta...", None, |ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                }),
                Some(Ok(s)) if s.logged_in => {
                    let mut parts: Vec<String> = Vec::new();
                    if let Some(email) = &s.email {
                        parts.push(email.clone());
                    }
                    if let Some(plan) = s.plan_label() {
                        parts.push(format!("Plano {plan}"));
                    }
                    if usage_needs_login {
                        parts.push("as cotas indicam que a sessão expirou; entre de novo".into());
                    }
                    let desc = parts.join(" · ");
                    let title = if usage_needs_login {
                        "Sessão expirada"
                    } else {
                        "Conectado"
                    };
                    row(ui, title, Some(&desc), |ui| {
                        if usage_needs_login {
                            login = style::primary_button(ui, "Entrar de novo", !busy).clicked();
                        }
                        logout = ui
                            .add_enabled_ui(!busy, |ui| style::secondary_button(ui, "Sair"))
                            .inner
                            .clicked();
                    });
                }
                Some(Ok(_)) => row(
                    ui,
                    "Desconectado",
                    Some("Entre para usar o chat e ver as cotas do Claude."),
                    |ui| login = style::primary_button(ui, "Entrar", !busy).clicked(),
                ),
                Some(Err(e)) => {
                    let desc = e.message.clone();
                    row(ui, "Não deu para ler a conta", Some(&desc), |ui| {
                        login = style::primary_button(ui, "Entrar", !busy).clicked();
                    });
                }
            }
            if let Some(text) = self.account.busy {
                divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(text).size(12.0).color(style::TEXT_SECONDARY));
                });
            } else if let Some((text, is_err)) = &self.account.feedback {
                divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    let color = if *is_err { style::RED } else { style::GREEN };
                    ui.label(RichText::new(text).size(12.0).color(color));
                });
            }
        });
        if login {
            self.account.login(&ctx);
        }
        if logout {
            self.account.logout(&ctx);
        }
    }

    pub(super) fn page_agy(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Antigravity",
            "Conta e padrões das conversas novas do Antigravity.",
        );
        ui.add_space(16.0);
        let usage_needs_login = self
            .usage
            .get(&Provider::Antigravity)
            .and_then(|s| s.result.as_ref())
            .is_some_and(|r| r.as_ref().is_err_and(|e| e.needs_login));
        group(ui, Some("Conta"), |ui| {
            let title = if usage_needs_login {
                "Sem login"
            } else {
                "Login pelo Antigravity"
            };
            row(
                ui,
                title,
                Some(
                    "O `agy` usa a conta do app Antigravity. Para entrar ou trocar de conta, abra o Antigravity e faça login por lá.",
                ),
                |_| {},
            );
        });
        group(ui, Some("Conversas novas"), |ui| {
            let model = self.config.agy_model.clone();
            let mut models: Vec<(Option<String>, String)> =
                vec![(None, "Padrão do Antigravity".to_string())];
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
            row(ui, "Modelo", None, |ui| {
                if let Some(v) = select(ui, "agy_modelo_padrao", &model, &models) {
                    self.actions.push(Action::SetAgyDefaultModel(v));
                }
            });
            divider(ui);
            let effort = self.config.agy_effort.clone();
            let mut efforts: Vec<(Option<String>, String)> = vec![(None, "Padrão".to_string())];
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
            row(ui, "Esforço", None, |ui| {
                if let Some(v) = select(ui, "agy_esforco_padrao", &effort, &efforts) {
                    self.actions.push(Action::SetAgyDefaultEffort(v));
                }
            });
            divider(ui);
            let mode = self.config.agy_permission_mode.clone();
            let modes: Vec<(String, String)> = MODES
                .iter()
                .map(|(v, l)| (v.to_string(), l.to_string()))
                .collect();
            row(
                ui,
                "Permissões",
                Some("O que o Antigravity pode fazer sem pedir."),
                |ui| {
                    if let Some(v) = select(ui, "agy_modo_padrao", &mode, &modes) {
                        self.actions.push(Action::SetAgyDefaultMode(v));
                    }
                },
            );
        });
    }

    pub(super) fn page_codex(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Codex",
            "Conta e padrão das conversas novas. O Prumo consulta o app-server e usa o CLI oficial para entrar ou sair; credenciais não são lidas.",
        );
        ui.add_space(16.0);
        let ctx = ui.ctx().clone();
        let binary = self.config.codex_binary.clone();
        self.codex_account.ensure_loaded(&ctx, binary.as_deref());
        let usage_needs_login = self
            .usage
            .get(&Provider::Codex)
            .and_then(|state| state.result.as_ref())
            .is_some_and(|result| result.as_ref().is_err_and(|error| error.needs_login));
        let busy = self.codex_account.busy.is_some();
        let mut login = false;
        let mut logout = false;
        group(ui, Some("Conta"), |ui| {
            match &self.codex_account.status {
                None => row(ui, "Verificando a conta...", None, |ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                }),
                Some(Ok(status)) if status.logged_in => {
                    let mut parts = Vec::new();
                    if let Some(email) = &status.email {
                        parts.push(email.clone());
                    }
                    if let Some(plan) = &status.plan_type {
                        parts.push(format!("Plano {plan}"));
                    }
                    if let Some(workspace) = &status.workspace_name {
                        parts.push(workspace.clone());
                    }
                    if usage_needs_login {
                        parts.push("a sessão das cotas precisa entrar de novo".into());
                    }
                    let title = if usage_needs_login {
                        "Sessão expirada"
                    } else {
                        "Conectado"
                    };
                    row(ui, title, Some(&parts.join(" · ")), |ui| {
                        if usage_needs_login {
                            login = style::primary_button(ui, "Entrar de novo", !busy).clicked();
                        }
                        logout = ui
                            .add_enabled_ui(!busy, |ui| style::secondary_button(ui, "Sair"))
                            .inner
                            .clicked();
                    });
                }
                Some(Ok(_)) => row(
                    ui,
                    "Desconectado",
                    Some("Entre para usar o chat e consultar as cotas do Codex."),
                    |ui| login = style::primary_button(ui, "Entrar", !busy).clicked(),
                ),
                Some(Err(error)) => {
                    let message = error.message.clone();
                    row(ui, "Não deu para ler a conta", Some(&message), |ui| {
                        login = style::primary_button(ui, "Entrar", !busy).clicked()
                    });
                }
            }
            if let Some(message) = self.codex_account.busy {
                divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(
                        RichText::new(message)
                            .size(12.0)
                            .color(style::TEXT_SECONDARY),
                    );
                });
            } else if let Some((message, failed)) = &self.codex_account.feedback {
                divider(ui);
                ui.label(RichText::new(message).size(12.0).color(if *failed {
                    style::RED
                } else {
                    style::GREEN
                }));
            }
        });
        if login {
            self.codex_account.login(&ctx, binary.clone());
        }
        if logout {
            self.codex_account.logout(&ctx, binary);
        }
        group(ui, Some("Executável"), |ui| {
            if self.codex_account.binary_draft.is_empty()
                && let Some(path) = &self.config.codex_binary
            {
                self.codex_account.binary_draft = path.display().to_string();
            }
            let response = row_text(
                ui,
                "Caminho do codex",
                Some("Deixe vazio para localizar a instalação automaticamente."),
                &mut self.codex_account.binary_draft,
            );
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                let value = self.codex_account.binary_draft.trim();
                self.actions.push(Action::SetCodexBinary(
                    (!value.is_empty()).then(|| PathBuf::from(value)),
                ));
            }
        });
        group(ui, Some("Conversas novas"), |ui| {
            let model = self.config.codex_model.clone();
            row(ui, "Modelo", None, |ui| {
                let options = vec![(None, "Padrão do Codex".to_string())];
                if let Some(value) = select(ui, "codex_model_default", &model, &options) {
                    self.actions.push(Action::SetCodexDefaultModel(value));
                }
            });
            divider(ui);
            let effort = self.config.codex_effort.clone();
            let efforts: Vec<(Option<String>, String)> =
                ["low", "medium", "high", "xhigh", "max", "ultra"]
                    .into_iter()
                    .map(|v| (Some(v.into()), v.into()))
                    .collect();
            row(ui, "Esforço", None, |ui| {
                if let Some(value) = select(ui, "codex_effort_default", &effort, &efforts) {
                    self.actions.push(Action::SetCodexDefaultEffort(value));
                }
            });
            divider(ui);
            let mode = self.config.codex_permission_mode.clone();
            let modes: Vec<(String, String)> = MODES
                .iter()
                .map(|(value, label)| (value.to_string(), label.to_string()))
                .collect();
            row(
                ui,
                "Permissões",
                Some("Modo padrão dos chats Codex."),
                |ui| {
                    if let Some(value) = select(ui, "codex_mode_default", &mode, &modes) {
                        self.actions.push(Action::SetCodexDefaultMode(value));
                    }
                },
            );
        });
    }

    pub(super) fn page_github(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "GitHub",
            "PR, CI e issues do projeto pelo `gh`. O Git local (branch e alterações) continua sempre ligado.",
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            let mut enabled = self.config.github_enabled;
            row(
                ui,
                "Integrar com o GitHub",
                Some("Usa o `gh` já autenticado nesta máquina."),
                |ui| {
                    if style::toggle(ui, &mut enabled).changed() {
                        self.actions.push(Action::ToggleGithubEnabled);
                    }
                },
            );
            if self.config.github_enabled {
                divider(ui);
                let current = self.config.github_refresh_minutes;
                let options: Vec<(u64, String)> = GITHUB_REFRESH_OPTIONS
                    .iter()
                    .map(|m| (*m, format!("{m} min")))
                    .collect();
                row(ui, "Atualizar a cada", None, |ui| {
                    if let Some(m) = select(ui, "intervalo_github", &current, &options) {
                        self.actions.push(Action::SetGithubRefreshMinutes(m));
                    }
                });
            }
        });
    }

    pub(super) fn page_about(&mut self, ui: &mut Ui) {
        use crate::updater::State;

        page_title(
            ui,
            "Sobre o Prumo",
            "Conversas do Claude, Antigravity e Codex organizadas por projeto.",
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            row(ui, "Versão", None, |ui| {
                ui.label(
                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .font(FontId::monospace(12.5))
                        .color(style::TEXT_SECONDARY),
                );
            });
            divider(ui);

            let status = match &self.app_update {
                State::Checking => "Procurando atualizações…".into(),
                State::UpToDate => "Você está na versão mais recente.".into(),
                State::Available { info, error } => {
                    let version = &info.TargetFullRelease.Version;
                    if error.is_some() {
                        format!("Não foi possível baixar a versão v{version}.")
                    } else {
                        format!("Versão v{version} disponível.")
                    }
                }
                State::Downloading(version) => format!("Baixando a versão v{version}…"),
                State::Ready(package) => {
                    format!("Versão v{} pronta para aplicar.", package.Version)
                }
                State::CheckFailed(_) => "Não foi possível procurar atualizações.".into(),
                State::Unavailable => "O atualizador está indisponível nesta cópia.".into(),
            };

            let mut control = |ui: &mut Ui| match &self.app_update {
                State::Checking | State::Downloading(_) => {
                    ui.add(egui::Spinner::new().size(14.0));
                }
                State::UpToDate | State::CheckFailed(_) => {
                    let button = style::secondary_button(ui, "Procurar atualizações");
                    let button = match &self.app_update {
                        State::CheckFailed(error) => button.on_hover_text(error),
                        _ => button,
                    };
                    if button.clicked() {
                        self.actions.push(Action::CheckAppUpdate);
                    }
                }
                State::Available { error, .. } => {
                    let button = style::primary_button(ui, "Baixar atualização", true);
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
                    if style::primary_button(ui, "Reiniciar para atualizar", true).clicked() {
                        self.actions.push(Action::ApplyUpdate);
                    }
                }
                State::Unavailable => {
                    if style::secondary_button(ui, "Ver versões no GitHub").clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::updater::RELEASES_URL));
                    }
                }
            };
            if ui.available_width() >= 350.0 {
                row(ui, "Atualizações", Some(&status), control);
            } else {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Atualizações")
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
                    "Pasta de configuração",
                    "Abrir pasta de configuração",
                    crate::config::config_dir(),
                ),
                (
                    "Pasta de dados locais",
                    "Abrir pasta de dados locais",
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
                let desc = desc.as_deref().unwrap_or("Pasta indisponível");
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
