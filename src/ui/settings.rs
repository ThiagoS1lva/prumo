//! Modal de configurações: navegação à esquerda e uma página por assunto (docs/DESIGN.md,
//! seção 6.6). Tamanho fixo, proporcional à janela; cada mudança é salva na hora.

use std::path::PathBuf;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Rect, RichText, Sense, Stroke, Ui,
    UiBuilder, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::{EFFORTS, MODELS, MODES};
use crate::model::Provider;
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};

const REFRESH_OPTIONS: [u64; 4] = [5, 10, 15, 30];
const GITHUB_REFRESH_OPTIONS: [u64; 4] = [2, 5, 10, 15];
const IDLE_OPTIONS: [(u64, &str); 3] = [(15, "15 min"), (30, "30 min"), (60, "1 h")];
const NAV_WIDTH: f32 = 232.0;

/// Página do modal de configurações.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPage {
    #[default]
    Geral,
    Avisos,
    Cotas,
    Claude,
    Antigravity,
    Codex,
    Mcp,
    Github,
    Sobre,
}

/// Ícone da navegação: um Solar Icon ou o logo de um provider.
enum NavIcon {
    Solar(SolarIcon),
    Logo(Provider),
}

impl SettingsPage {
    /// Página de um provider (onde fica a conta dele).
    pub fn for_provider(provider: Provider) -> Self {
        match provider {
            Provider::Claude => SettingsPage::Claude,
            Provider::Antigravity => SettingsPage::Antigravity,
            Provider::Codex => SettingsPage::Codex,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SettingsPage::Geral => "Geral",
            SettingsPage::Avisos => "Avisos",
            SettingsPage::Cotas => "Cotas",
            SettingsPage::Claude => "Claude",
            SettingsPage::Antigravity => "Antigravity",
            SettingsPage::Codex => "Codex",
            SettingsPage::Mcp => "Servidores MCP",
            SettingsPage::Github => "GitHub",
            SettingsPage::Sobre => "Sobre o Prumo",
        }
    }

    fn icon(self) -> NavIcon {
        match self {
            SettingsPage::Geral => NavIcon::Solar(SolarIcon::Settings),
            SettingsPage::Avisos => NavIcon::Solar(SolarIcon::Bell),
            SettingsPage::Cotas => NavIcon::Solar(SolarIcon::Gauge),
            SettingsPage::Claude => NavIcon::Logo(Provider::Claude),
            SettingsPage::Antigravity => NavIcon::Logo(Provider::Antigravity),
            SettingsPage::Codex => NavIcon::Logo(Provider::Codex),
            SettingsPage::Mcp => NavIcon::Solar(SolarIcon::Plug),
            SettingsPage::Github => NavIcon::Solar(SolarIcon::Github),
            SettingsPage::Sobre => NavIcon::Solar(SolarIcon::Info),
        }
    }
}

/// Grupos da navegação, na ordem do DESIGN.md.
const NAV: [(&str, &[SettingsPage]); 4] = [
    (
        "App",
        &[
            SettingsPage::Geral,
            SettingsPage::Avisos,
            SettingsPage::Cotas,
        ],
    ),
    (
        "Agentes",
        &[
            SettingsPage::Claude,
            SettingsPage::Antigravity,
            SettingsPage::Codex,
            SettingsPage::Mcp,
        ],
    ),
    ("Integrações", &[SettingsPage::Github]),
    ("Outros", &[SettingsPage::Sobre]),
];

/// Tamanho do modal: `min(980, largura − 48)` × `min(680, altura − 48)`. Não depende da página.
pub fn settings_modal_size(screen: Vec2) -> Vec2 {
    Vec2::new(
        (screen.x - 48.0).clamp(320.0, 980.0),
        (screen.y - 48.0).clamp(280.0, 680.0),
    )
}

/// Título Display e frase de apoio de uma página.
pub fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(20.0, style::bold_family()))
                .color(style::TEXT_PRIMARY),
        );
        ui.add_space(2.0);
        ui.label(RichText::new(subtitle).size(12.5).color(style::TEXT_MUTED));
    });
}

/// Cartão de um grupo de linhas.
fn group(ui: &mut Ui, title: Option<&str>, content: impl FnOnce(&mut Ui)) {
    if let Some(title) = title {
        ui.add_space(6.0);
        ui.label(
            RichText::new(title)
                .font(FontId::new(11.5, style::bold_family()))
                .color(style::TEXT_MUTED),
        );
        ui.add_space(4.0);
    }
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
    ui.add_space(12.0);
}

/// Linha de configuração: título e descrição à esquerda, controle à direita.
fn row(ui: &mut Ui, title: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        let text_w = (ui.available_width() - 240.0).max(160.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.add_space(8.0);
            ui.label(RichText::new(title).size(13.5).color(style::TEXT_PRIMARY));
            if let Some(desc) = desc {
                ui.add(
                    egui::Label::new(RichText::new(desc).size(12.0).color(style::TEXT_MUTED))
                        .wrap(),
                );
            }
            ui.add_space(8.0);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

fn row_text(ui: &mut Ui, title: &str, desc: Option<&str>, value: &mut String) -> egui::Response {
    let mut response = None;
    row(ui, title, desc, |ui| {
        response = Some(ui.add(egui::TextEdit::singleline(value).desired_width(230.0)))
    });
    response.expect("row text field")
}

fn divider(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = ui.cursor().top();
    ui.painter()
        .hline(rect.x_range(), y, Stroke::new(1.0, style::BORDER));
}

/// Lista de escolha com a aparência de botão secundário (ComboBox do egui).
fn select<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    current: &T,
    options: &[(T, String)],
) -> Option<T> {
    let text = options
        .iter()
        .find(|(v, _)| v == current)
        .map_or_else(String::new, |(_, l)| l.clone());
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .width(180.0)
        .show_ui(ui, |ui| {
            for (value, label) in options {
                if ui.selectable_label(value == current, label).clicked() {
                    chosen = Some(value.clone());
                }
            }
        });
    chosen
}

impl PrumoApp {
    pub(crate) fn settings(&mut self, ctx: &egui::Context) {
        let size = settings_modal_size(ctx.content_rect().size());
        let page = self.settings_page;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("configuracoes"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                egui::Frame::new()
                    .fill(style::BG_PANEL)
                    .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(14)),
            )
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let nav = Rect::from_min_size(rect.min, Vec2::new(NAV_WIDTH, rect.height()));
                let content = Rect::from_min_max(pos2(nav.right(), rect.top()), rect.max);
                ui.painter().rect_filled(
                    nav,
                    CornerRadius {
                        nw: 14,
                        sw: 14,
                        ne: 0,
                        se: 0,
                    },
                    style::BG_BASE,
                );
                ui.painter()
                    .vline(nav.right(), nav.y_range(), Stroke::new(1.0, style::BORDER));

                ui.scope_builder(UiBuilder::new().max_rect(nav.shrink(12.0)), |ui| {
                    self.settings_nav(ui);
                });

                let close_rect = Rect::from_min_size(
                    pos2(content.right() - 40.0, content.top() + 12.0),
                    Vec2::splat(28.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(close_rect), |ui| {
                    if style::icon_button(ui, SolarIcon::Close, "Fechar (Esc)").clicked() {
                        close = true;
                    }
                });

                let body = Rect::from_min_max(
                    pos2(content.left() + 36.0, content.top() + 28.0),
                    pos2(content.right() - 36.0, content.bottom() - 20.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                    ui.set_clip_rect(body.expand(4.0));
                    if page == SettingsPage::Mcp {
                        self.mcp_page(ui, ctx);
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt(("pagina_config", page as u8))
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.settings_page_ui(ui, page));
                    }
                });
            });
        if close || response.should_close() {
            self.actions.push(Action::CloseSettings);
        }
    }

    fn settings_nav(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Configurações")
                    .font(FontId::new(14.0, style::bold_family()))
                    .color(style::TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                style::kbd(ui, "Ctrl ,");
            });
        });
        ui.add_space(10.0);
        let mcp_total = self.mcp.servers.len();
        for (title, pages) in NAV {
            ui.add_space(8.0);
            ui.label(
                RichText::new(title)
                    .font(FontId::new(11.5, style::bold_family()))
                    .color(style::TEXT_MUTED),
            );
            ui.add_space(2.0);
            for &page in pages {
                let count = (page == SettingsPage::Mcp && mcp_total > 0).then_some(mcp_total);
                if nav_item(ui, page, self.settings_page == page, count).clicked() {
                    self.settings_page = page;
                }
            }
        }
    }

    fn settings_page_ui(&mut self, ui: &mut Ui, page: SettingsPage) {
        ui.set_width(ui.available_width());
        match page {
            SettingsPage::Geral => self.page_general(ui),
            SettingsPage::Avisos => self.page_notifications(ui),
            SettingsPage::Cotas => self.page_usage(ui),
            SettingsPage::Claude => self.page_claude(ui),
            SettingsPage::Antigravity => self.page_agy(ui),
            SettingsPage::Codex => self.page_codex(ui),
            SettingsPage::Github => self.page_github(ui),
            SettingsPage::Sobre => self.page_about(ui),
            // A página de MCP tem rolagem própria (veja `settings`).
            SettingsPage::Mcp => {}
        }
    }

    fn page_general(&mut self, ui: &mut Ui) {
        page_title(
            ui,
            "Geral",
            "Como as conversas aparecem e quando os chats param.",
        );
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

    fn page_notifications(&mut self, ui: &mut Ui) {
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

    fn page_usage(&mut self, ui: &mut Ui) {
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

    fn page_claude(&mut self, ui: &mut Ui) {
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

    fn page_agy(&mut self, ui: &mut Ui) {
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

    fn page_codex(&mut self, ui: &mut Ui) {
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

    fn page_github(&mut self, ui: &mut Ui) {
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

    fn page_about(&mut self, ui: &mut Ui) {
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
        });
    }
}

/// Item da navegação: ícone, nome e contador opcional; ativo em `BG_SURFACE`.
fn nav_item(ui: &mut Ui, page: SettingsPage, active: bool, count: Option<usize>) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if active {
            style::BG_SURFACE
        } else if resp.hovered() {
            style::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(15.0));
        let color = if active || resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_SECONDARY
        };
        match page.icon() {
            NavIcon::Solar(icon) => widgets::paint_solar_icon(ui, icon, icon_rect, color),
            NavIcon::Logo(p) => widgets::paint_logo(ui, p, icon_rect.shrink(1.0)),
        }
        ui.painter().text(
            pos2(rect.left() + 32.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            page.label(),
            FontId::proportional(13.0),
            color,
        );
        if let Some(n) = count {
            ui.painter().text(
                pos2(rect.right() - 10.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                n.to_string(),
                FontId::monospace(11.0),
                style::TEXT_MUTED,
            );
        }
    }
    resp
}

impl PrumoApp {
    /// Confirmação ao fechar com conversas rodando ou terminais abertos.
    pub(crate) fn close_dialog(&mut self, ctx: &egui::Context) {
        let running = self.running_chats();
        let terminals = self.terminal_panel.open_count();
        let dialog = egui::Modal::new(egui::Id::unique("fechar")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Fechar o Prumo?");
            ui.add_space(8.0);
            match running {
                0 => {}
                1 => {
                    ui.label("1 conversa em andamento será interrompida.");
                }
                n => {
                    ui.label(format!("{n} conversas em andamento serão interrompidas."));
                }
            }
            match terminals {
                0 => {}
                1 => {
                    ui.label("1 terminal aberto será encerrado.");
                }
                n => {
                    ui.label(format!("{n} terminais abertos serão encerrados."));
                }
            }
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
        if dialog.should_close() {
            self.actions.push(Action::CancelClose);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanho_do_modal_segue_a_janela_e_nao_a_pagina() {
        assert_eq!(
            settings_modal_size(Vec2::new(1600.0, 1000.0)),
            Vec2::new(980.0, 680.0)
        );
        // Janela pequena (1100 × 720, a padrão): cabe com 24 px de folga em cada lado.
        assert_eq!(
            settings_modal_size(Vec2::new(1100.0, 720.0)),
            Vec2::new(980.0, 672.0)
        );
        assert_eq!(
            settings_modal_size(Vec2::new(900.0, 600.0)),
            Vec2::new(852.0, 552.0)
        );
    }

    #[test]
    fn toda_pagina_aparece_na_navegacao() {
        let all = [
            SettingsPage::Geral,
            SettingsPage::Avisos,
            SettingsPage::Cotas,
            SettingsPage::Claude,
            SettingsPage::Antigravity,
            SettingsPage::Codex,
            SettingsPage::Mcp,
            SettingsPage::Github,
            SettingsPage::Sobre,
        ];
        for page in all {
            assert_eq!(
                NAV.iter().filter(|(_, ps)| ps.contains(&page)).count(),
                1,
                "{page:?}"
            );
        }
    }
}
