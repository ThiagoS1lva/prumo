//! Páginas individuais do modal de configurações.

use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};

use crate::app::{Action, PrumoApp};
use crate::chat::{CLAUDE_MODES, EFFORTS, MODES};
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::sources::cli_models;
use crate::ui::style;

use super::models_row::with_current;
use super::{divider, group, page_title, row, row_text, select};

const REFRESH_OPTIONS: [u64; 4] = [5, 10, 15, 30];
const GITHUB_REFRESH_OPTIONS: [u64; 4] = [2, 5, 10, 15];
const IDLE_OPTIONS: [(u64, &str); 3] = [(15, "15 min"), (30, "30 min"), (60, "1 h")];

impl PrumoApp {
    pub(super) fn page_general(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            lang.t("Geral", "General"),
            lang.t(
                "Como as conversas aparecem e quando os chats param.",
                "How conversations appear and when idle chats stop.",
            ),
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
        group(ui, Some(lang.t("Conversas", "Conversations")), |ui| {
            let mut thinking = self.config.show_thinking;
            row(
                ui,
                lang.t("Mostrar o raciocínio", "Show reasoning"),
                Some(lang.t(
                    "Os blocos de thinking aparecem na transcrição.",
                    "Thinking blocks appear in the transcript.",
                )),
                |ui| {
                    if style::toggle(ui, &mut thinking).changed() {
                        self.actions.push(Action::ToggleShowThinking);
                    }
                },
            );
            divider(ui);
            let noise_options: Vec<(crate::config::ToolNoise, String)> =
                crate::config::ToolNoise::ALL
                    .into_iter()
                    .map(|n| {
                        let label = match n {
                            crate::config::ToolNoise::ShowAll => {
                                lang.t("Mostrar todas", "Show all")
                            }
                            crate::config::ToolNoise::HideSuccessful => {
                                lang.t("Ocultar bem-sucedidas", "Hide successful")
                            }
                            crate::config::ToolNoise::HideAll => {
                                lang.t("Ocultar todas", "Hide all")
                            }
                            crate::config::ToolNoise::Zen => lang.t(
                                "Zen (só prompt e resposta final)",
                                "Zen (final answer only)",
                            ),
                        };
                        (n, label.to_string())
                    })
                    .collect();
            let current_noise = self.config.tool_noise;
            row(
                ui,
                lang.t("Ferramentas na conversa", "Tool calls in chat"),
                Some(lang.t(
                    "Controla quantas chamadas de ferramentas aparecem na transcrição.",
                    "Controls how many tool calls appear in the transcript.",
                )),
                |ui| {
                    if let Some(v) = select(ui, "ruido_ferramentas", &current_noise, &noise_options)
                    {
                        self.actions.push(Action::SetToolNoise(v));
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
                lang.t("Encerrar chat parado após", "Stop idle chat after"),
                Some(lang.t(
                    "O processo de um chat parado é encerrado; com o agente trabalhando, nunca.",
                    "An idle chat process is stopped; never while the agent is working.",
                )),
                |ui| {
                    if let Some(m) = select(ui, "inatividade", &current, &options) {
                        self.actions.push(Action::SetIdleMinutes(m));
                    }
                },
            );
            divider(ui);
            let mut orch_on = self.config.orchestration_enabled;
            row(
                ui,
                lang.t("Modo Orquestração", "Orchestration mode"),
                Some(lang.t(
                    "Ativa o painel e a faixa de orquestração multiagente (experimental).",
                    "Enables the multi-agent orchestration panel and strip (experimental).",
                )),
                |ui| {
                    style::toggle(ui, &mut orch_on);
                },
            );
            let mut options = self.config.worktree_pool;
            if orch_on {
                divider(ui);
                row(
                    ui,
                    lang.t("Worktrees de escrita", "Writer worktrees"),
                    Some(lang.t(
                        "Limite por nova execução. Os leitores se alternam em uma worktree separada.",
                        "Limit for each new run. Readers take turns in a separate worktree.",
                    )),
                    |ui| {
                        ui.add(egui::DragValue::new(&mut options.writers).range(1..=16));
                    },
                );
                row(
                    ui,
                    lang.t("Limpeza automática", "Automatic cleanup"),
                    Some(lang.t(
                        "Libera worktrees limpas após 30 s sem uso e remove candidatas substituídas sem edições extras.",
                        "Release clean worktrees after 30 idle seconds and remove superseded candidates without extra edits.",
                    )),
                    |ui| {
                        style::toggle(ui, &mut options.cleanup);
                    },
                );
                if options.cleanup {
                    row(
                        ui,
                        lang.t("Candidatas anteriores", "Previous candidates"),
                        Some(lang.t(
                            "Quantas manter além da candidata atual.",
                            "How many to keep besides the current candidate.",
                        )),
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut options.retain_candidates).range(0..=20),
                            );
                        },
                    );
                }
                row(
                    ui,
                    lang.t("Preservar falhas", "Keep failed attempts"),
                    Some(lang.t(
                        "Guarda também tentativas sem alterações. Mudanças são sempre preservadas.",
                        "Keep attempts even without edits. Changes are always preserved.",
                    )),
                    |ui| {
                        style::toggle(ui, &mut options.keep_failed);
                    },
                );
            }
            if options != self.config.worktree_pool || orch_on != self.config.orchestration_enabled
            {
                self.actions
                    .push(Action::SetOrchestration(orch_on, options));
            }
        });
        ui.add_space(16.0);
        self.deleted_conversations_group(ui);
    }

    pub(super) fn page_notifications(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            lang.t("Avisos", "Notifications"),
            lang.t(
                "Notificações do Windows sobre cotas e GitHub.",
                "Windows notifications for quotas and GitHub.",
            ),
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            let mut notifications = self.config.notifications;
            row(
                ui,
                lang.t("Avisos do Windows", "Windows notifications"),
                Some(lang.t(
                    "Ritmo acima do esperado, cota no fim, CI que falhou e PR revisado.",
                    "High usage pace, low quota, failed CI, and reviewed PR.",
                )),
                |ui| {
                    if style::toggle(ui, &mut notifications).changed() {
                        self.actions.push(Action::ToggleNotifications);
                    }
                },
            );
            divider(ui);
            row(
                ui,
                lang.t("Testar aviso", "Test notification"),
                Some(lang.t(
                    "Mostra um aviso de exemplo agora.",
                    "Shows a sample notification now.",
                )),
                |ui| {
                    if style::secondary_button(ui, lang.t("Testar", "Test")).clicked() {
                        self.actions.push(Action::TestNotification);
                    }
                },
            );
        });
    }

    pub(super) fn page_usage(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            lang.t("Cotas", "Quotas"),
            lang.t(
                "Os dados vêm só do /usage dos apps oficiais do Claude e do Antigravity.",
                "Data comes only from /usage in the official Claude and Antigravity apps.",
            ),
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
                i18n::settings::refresh_every(lang),
                Some(lang.t(
                    "Cada leitura roda o /usage, sem gastar tokens.",
                    "Each check runs /usage without spending tokens.",
                )),
                |ui| {
                    if let Some(m) = select(ui, "intervalo_cotas", &current, &options) {
                        self.actions.push(Action::SetRefreshMinutes(m));
                    }
                },
            );
        });
    }

    pub(super) fn page_claude(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            "Claude",
            lang.t(
                "Conta e padrões das conversas novas. O login usa o `claude auth login` oficial; o Prumo não lê o token.",
                "Account and defaults for new conversations. Sign-in uses the official `claude auth login`; Prumo does not read the token.",
            ),
        );
        ui.add_space(16.0);
        self.claude_account_group(ui);
        group(
            ui,
            Some(i18n::settings::new_conversations_group(lang)),
            |ui| {
                self.models_refresh_row(ui, Provider::Claude, cli_models::status(Provider::Claude));
                let model = self.config.model.clone();
                let models =
                    with_current(crate::ui::model_picker::claude_default_models(lang), &model);
                row(ui, i18n::common::model(lang), None, |ui| {
                    if let Some(v) = select(ui, "modelo_padrao", &model, &models) {
                        self.actions.push(Action::SetDefaultModel(v));
                    }
                });
                divider(ui);
                let effort = self.config.effort.clone();
                let efforts: Vec<(Option<String>, String)> = EFFORTS
                    .iter()
                    .map(|(v, l)| {
                        let label = if v.is_none() {
                            i18n::common::default_label(lang)
                        } else {
                            *l
                        };
                        (v.map(str::to_string), label.to_string())
                    })
                    .collect();
                row(ui, i18n::common::effort(lang), None, |ui| {
                    if let Some(v) = select(ui, "esforco_padrao", &effort, &efforts) {
                        self.actions.push(Action::SetDefaultEffort(v));
                    }
                });
                divider(ui);
                let mode = self.config.permission_mode.clone();
                let modes: Vec<(String, String)> = CLAUDE_MODES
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
                        "O que o Claude pode fazer sem pedir.",
                        "What Claude can do without asking.",
                    )),
                    |ui| {
                        if let Some(v) = select(ui, "modo_padrao", &mode, &modes) {
                            self.actions.push(Action::SetDefaultMode(v));
                        }
                    },
                );
                divider(ui);
                let current_warn = self.config.cache_warn_tokens;
                let mut warn_options: Vec<(u64, String)> = vec![
                    (0, lang.t("Desligado", "Off").into()),
                    (25_000, lang.t("25 mil tokens", "25k tokens").into()),
                    (50_000, lang.t("50 mil tokens", "50k tokens").into()),
                    (100_000, lang.t("100 mil tokens", "100k tokens").into()),
                    (150_000, lang.t("150 mil tokens", "150k tokens").into()),
                ];
                if !warn_options.iter().any(|(v, _)| *v == current_warn) {
                    let label = format!(
                        "{} tokens",
                        crate::ui::usage_panel::compact_tokens(current_warn)
                    );
                    warn_options.push((current_warn, label));
                    warn_options.sort_by_key(|(v, _)| *v);
                }
                row(
                    ui,
                    lang.t("Aviso de cache expirado", "Expired cache warning"),
                    Some(lang.t(
                        "Avisa antes de enviar quando o cache expirou e o contexto passa deste tamanho.",
                        "Warns before sending when the prompt cache expired and context exceeds this size.",
                    )),
                    |ui| {
                        if let Some(v) = select(ui, "cache_warn_tokens", &current_warn, &warn_options)
                        {
                            self.actions.push(Action::SetCacheWarnTokens(v));
                        }
                    },
                );
                divider(ui);
                let mut node_direct = self.config.mcp_node_direct;
                row(
                    ui,
                    lang.t("MCPs com menos processos", "MCPs with fewer processes"),
                    Some(lang.t(
                        "Nas conversas, roda `node` direto nos MCPs `npx` já instalados com `npm i -g`, em vez de `npx` (um node.exe a menos por MCP). Usa a versão global instalada; a configuração do MCP não muda.",
                        "In conversations, runs `node` directly for `npx` MCPs already installed with `npm i -g`, instead of `npx` (one less node.exe per MCP). Uses the installed global version; the MCP config is not changed.",
                    )),
                    |ui| {
                        if style::toggle(ui, &mut node_direct).changed() {
                            self.actions.push(Action::ToggleMcpNodeDirect);
                        }
                    },
                );
                divider(ui);
                let mut shared = self.config.mcp_shared;
                row(
                    ui,
                    lang.t("Compartilhar MCPs entre conversas", "Share MCPs across conversations"),
                    Some(lang.t(
                        "Claude e Codex: cada MCP local sobe uma vez por projeto e todas as conversas usam essa instância, em vez de uma cópia por conversa. MCPs com estado (navegador, terminal) podem ficar com instância própria na página MCP. Vale para conversas abertas depois.",
                        "Claude and Codex: each local MCP starts once per project and every conversation uses that instance, instead of one copy per conversation. Stateful MCPs (browser, terminal) can keep their own instance on the MCP page. Applies to conversations opened afterwards.",
                    )),
                    |ui| {
                        if style::toggle(ui, &mut shared).changed() {
                            self.actions.push(Action::ToggleMcpShared);
                        }
                    },
                );
            },
        );
    }

    /// Conta do Claude: quem está conectado e os botões Entrar/Sair (`claude auth`). Se as cotas
    /// acusaram falta de login, oferece Entrar mesmo com o status dizendo conectado: o status lê
    /// o login guardado e não sabe se a renovação da sessão falhou.
    fn claude_account_group(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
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
        group(ui, Some(i18n::settings::account_group(lang)), |ui| {
            match &self.account.status {
                None => row(ui, i18n::settings::checking_account(lang), None, |ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                }),
                Some(Ok(s)) if s.logged_in => {
                    let mut parts: Vec<String> = Vec::new();
                    if let Some(email) = &s.email {
                        parts.push(email.clone());
                    }
                    if let Some(plan) = s.plan_label() {
                        parts.push(i18n::settings::plan_label(lang, &plan));
                    }
                    if usage_needs_login {
                        parts.push(
                            lang.t(
                                "as cotas indicam que a sessão expirou; entre de novo",
                                "quotas indicate the session expired; sign in again",
                            )
                            .into(),
                        );
                    }
                    let desc = parts.join(" · ");
                    let title = if usage_needs_login {
                        i18n::settings::session_expired(lang)
                    } else {
                        i18n::settings::connected(lang)
                    };
                    row(ui, title, Some(&desc), |ui| {
                        if usage_needs_login {
                            login = style::primary_button(
                                ui,
                                i18n::settings::sign_in_again(lang),
                                !busy,
                            )
                            .clicked();
                        }
                        logout = ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, i18n::settings::sign_out(lang))
                            })
                            .inner
                            .clicked();
                    });
                }
                Some(Ok(_)) => row(
                    ui,
                    i18n::settings::disconnected(lang),
                    Some(lang.t(
                        "Entre para usar o chat e ver as cotas do Claude.",
                        "Sign in to use chat and view Claude quotas.",
                    )),
                    |ui| {
                        login = style::primary_button(ui, i18n::settings::sign_in(lang), !busy)
                            .clicked()
                    },
                ),
                Some(Err(e)) => {
                    let desc = e.message.clone();
                    row(
                        ui,
                        i18n::settings::account_read_error(lang),
                        Some(&desc),
                        |ui| {
                            login = style::primary_button(ui, i18n::settings::sign_in(lang), !busy)
                                .clicked();
                        },
                    );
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
            self.account.login(&ctx, lang);
        }
        if logout {
            self.account.logout(&ctx, lang);
        }
    }

    pub(super) fn page_codex(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            "Codex",
            lang.t(
                "Conta e padrão das conversas novas. O Prumo consulta o app-server e usa o CLI oficial para entrar ou sair; credenciais não são lidas.",
                "Account and defaults for new conversations. Prumo queries app-server and uses the official CLI to sign in or out; credentials are not read.",
            ),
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
        group(ui, Some(i18n::settings::account_group(lang)), |ui| {
            match &self.codex_account.status {
                None => row(ui, i18n::settings::checking_account(lang), None, |ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                }),
                Some(Ok(status)) if status.logged_in => {
                    let mut parts = Vec::new();
                    if let Some(email) = &status.email {
                        parts.push(email.clone());
                    }
                    if let Some(plan) = &status.plan_type {
                        parts.push(i18n::settings::plan_label(lang, plan));
                    }
                    if let Some(workspace) = &status.workspace_name {
                        parts.push(workspace.clone());
                    }
                    if usage_needs_login {
                        parts.push(
                            lang.t(
                                "a sessão das cotas precisa entrar de novo",
                                "quota session needs to sign in again",
                            )
                            .into(),
                        );
                    }
                    let title = if usage_needs_login {
                        i18n::settings::session_expired(lang)
                    } else {
                        i18n::settings::connected(lang)
                    };
                    row(ui, title, Some(&parts.join(" · ")), |ui| {
                        if usage_needs_login {
                            login = style::primary_button(
                                ui,
                                i18n::settings::sign_in_again(lang),
                                !busy,
                            )
                            .clicked();
                        }
                        logout = ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, i18n::settings::sign_out(lang))
                            })
                            .inner
                            .clicked();
                    });
                }
                Some(Ok(_)) => row(
                    ui,
                    i18n::settings::disconnected(lang),
                    Some(lang.t(
                        "Entre para usar o chat e consultar as cotas do Codex.",
                        "Sign in to use chat and view Codex quotas.",
                    )),
                    |ui| {
                        login = style::primary_button(ui, i18n::settings::sign_in(lang), !busy)
                            .clicked()
                    },
                ),
                Some(Err(error)) => {
                    let message = error.message.clone();
                    row(
                        ui,
                        i18n::settings::account_read_error(lang),
                        Some(&message),
                        |ui| {
                            login = style::primary_button(ui, i18n::settings::sign_in(lang), !busy)
                                .clicked()
                        },
                    );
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
            self.codex_account.login(&ctx, binary.clone(), lang);
        }
        if logout {
            self.codex_account.logout(&ctx, binary, lang);
        }
        group(ui, Some(lang.t("Executável", "Executable")), |ui| {
            if self.codex_account.binary_draft.is_empty()
                && let Some(path) = &self.config.codex_binary
            {
                self.codex_account.binary_draft = path.display().to_string();
            }
            let response = row_text(
                ui,
                lang.t("Caminho do codex", "Codex path"),
                Some(lang.t(
                    "Deixe vazio para localizar a instalação automaticamente.",
                    "Leave empty to locate the installation automatically.",
                )),
                &mut self.codex_account.binary_draft,
            );
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                let value = self.codex_account.binary_draft.trim();
                self.actions.push(Action::SetCodexBinary(
                    (!value.is_empty()).then(|| PathBuf::from(value)),
                ));
            }
        });
        group(
            ui,
            Some(i18n::settings::new_conversations_group(lang)),
            |ui| {
                self.models_refresh_row(ui, Provider::Codex, cli_models::status(Provider::Codex));
                let model = self.config.codex_model.clone();
                let mut options = with_current(
                    crate::chat::codex::model_options(&self.codex_models),
                    &model,
                );
                options[0].1 = i18n::common::codex_default_model(lang).to_string();
                row(ui, i18n::common::model(lang), None, |ui| {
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
                row(ui, i18n::common::effort(lang), None, |ui| {
                    if let Some(value) = select(ui, "codex_effort_default", &effort, &efforts) {
                        self.actions.push(Action::SetCodexDefaultEffort(value));
                    }
                });
                divider(ui);
                let mode = self.config.codex_permission_mode.clone();
                let modes: Vec<(String, String)> = MODES
                    .iter()
                    .map(|(value, _)| {
                        (
                            value.to_string(),
                            i18n::common::permission_mode_label(lang, value).to_string(),
                        )
                    })
                    .collect();
                row(
                    ui,
                    i18n::common::permissions(lang),
                    Some(lang.t(
                        "Modo padrão dos chats Codex.",
                        "Default mode for Codex chats.",
                    )),
                    |ui| {
                        if let Some(value) = select(ui, "codex_mode_default", &mode, &modes) {
                            self.actions.push(Action::SetCodexDefaultMode(value));
                        }
                    },
                );
            },
        );
    }

    pub(super) fn page_github(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(
            ui,
            "GitHub",
            lang.t(
                "PR, CI e issues do projeto pelo `gh`. O Git local (branch e alterações) continua sempre ligado.",
                "Project PRs, CI, and issues via `gh`. Local Git (branch and changes) is always enabled.",
            ),
        );
        ui.add_space(16.0);
        group(ui, None, |ui| {
            let mut enabled = self.config.github_enabled;
            row(
                ui,
                lang.t("Integrar com o GitHub", "Integrate with GitHub"),
                Some(lang.t(
                    "Usa o `gh` já autenticado nesta máquina.",
                    "Uses `gh` already authenticated on this machine.",
                )),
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
                row(ui, i18n::settings::refresh_every(lang), None, |ui| {
                    if let Some(m) = select(ui, "intervalo_github", &current, &options) {
                        self.actions.push(Action::SetGithubRefreshMinutes(m));
                    }
                });
            }
        });
    }
}
