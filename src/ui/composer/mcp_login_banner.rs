//! Faixa acima do compositor quando um servidor MCP da conversa pede login.

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

use crate::app::mcp_login::LoginState;
use crate::app::{Action, PrumoApp};
use crate::i18n::mcp as i18n;
use crate::ui::style;

impl PrumoApp {
    /// Um servidor por vez: o próximo aparece depois deste ser autenticado ou ignorado.
    pub(super) fn mcp_login_banner(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some((cwd, name)) = self.chats.get(id).and_then(|c| {
            let name = c
                .mcp_needs_auth
                .iter()
                .find(|n| !self.config.mcp_login_ignored.contains(n))?;
            Some((c.cwd.clone(), name.clone()))
        }) else {
            return;
        };
        let lang = self.config.language;
        let state = self.mcp_logins.state(&cwd, &name);
        let text = match &state {
            LoginState::Idle => i18n::chat_needs_login(lang, &name),
            LoginState::Running => i18n::waiting_claude_auth(lang, &name),
            LoginState::Failed(reason) => i18n::chat_login_failed(lang, &name, reason),
        };
        let actions = &mut self.actions;
        egui::Frame::new()
            .fill(style::status_bg(style::AMBER))
            .stroke(Stroke::new(1.0, style::status_line(style::AMBER)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(text).color(style::AMBER)).wrap());
                if state == LoginState::Running {
                    return;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if state == LoginState::Idle {
                            lang.t("Autenticar", "Authenticate")
                        } else {
                            lang.t("Tentar de novo", "Try again")
                        };
                        if style::secondary_button(ui, label)
                            .on_hover_text(lang.t(
                                "Roda `claude mcp login` e abre o navegador",
                                "Runs `claude mcp login` and opens the browser",
                            ))
                            .clicked()
                        {
                            actions.push(Action::LoginChatMcp(id.into(), name.clone()));
                        }
                        if style::ghost_button(
                            ui,
                            RichText::new(lang.t("Ignorar", "Ignore")).color(style::TEXT_SECONDARY),
                        )
                        .on_hover_text(lang.t(
                            "Não avisar mais deste servidor (dá para autenticar em Servidores MCP)",
                            "Stop warning about this server (you can sign in from MCP Servers)",
                        ))
                        .clicked()
                        {
                            actions.push(Action::IgnoreMcpLogin(name.clone()));
                        }
                    });
                });
            });
        ui.add_space(8.0);
    }
}
