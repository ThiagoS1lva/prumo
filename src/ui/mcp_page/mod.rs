//! Gerenciador completo de servidores MCP (modal) e estado assíncrono compartilhado com a seção
//! compacta no painel de cotas (`usage_panel.rs`).

mod editor;
mod list;
mod opencode;
mod save;
mod state;

use std::path::PathBuf;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};

use crate::app::PrumoApp;
use crate::sources::mcp::McpStatus;
use crate::ui::mcp_sync_card::SyncOp;
use crate::ui::style;

pub use state::McpUiState;

/// Cor semântica do pontinho de status de um servidor MCP.
pub fn status_color(status: &McpStatus) -> Color32 {
    match status {
        McpStatus::Connected | McpStatus::Enabled => style::GREEN,
        McpStatus::Pending | McpStatus::PendingApproval | McpStatus::NeedsAuth => style::AMBER,
        McpStatus::Error(_) => style::RED,
        McpStatus::Disabled | McpStatus::Unknown => style::TEXT_MUTED,
    }
}

/// Desenha um pontinho de status de 7px centralizado verticalmente.
pub fn paint_status_dot(ui: &mut egui::Ui, color: Color32, tooltip: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
}

/// Divide uma linha de argumentos respeitando aspas simples e duplas.
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl PrumoApp {
    /// Pasta de trabalho efetiva para operações de MCP (projeto da conversa ativa ou fallback).
    pub(crate) fn active_mcp_cwd(&self) -> PathBuf {
        self.selected_cwd().unwrap_or_else(crate::config::probe_dir)
    }

    pub(crate) fn selected_cwd(&self) -> Option<PathBuf> {
        let (_, id) = self.selected()?;
        self.chats
            .get(id)
            .map(|c| c.cwd.clone())
            .or_else(|| self.selected_thread().map(|t| t.cwd.clone()))
    }

    /// Página "Servidores MCP" do modal de configurações.
    pub(crate) fn mcp_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let lang = self.config.language;
        let cwd = self.active_mcp_cwd();
        self.mcp.language = lang;
        self.mcp.codex_binary = self.config.codex_binary.clone();
        if self.mcp.opencode_binary != self.opencode_executable {
            self.mcp.opencode_binary = self.opencode_executable.clone();
            self.mcp.loaded = false;
        }
        self.mcp.ensure_loaded(self.selected_cwd(), ctx);
        if self.mcp.sync.stale && self.mcp.busy.is_none() {
            self.mcp.spawn_sync(SyncOp::Refresh, ctx);
        }
        let busy = self.mcp.busy.is_some();

        ui.horizontal(|ui| {
            crate::ui::settings::page_title(
                ui,
                lang.t("Servidores MCP", "MCP Servers"),
                lang.t(
                    "Os servidores de cada agente, com o projeto da conversa aberta.",
                    "Each agent's servers, including the active conversation's project.",
                ),
            );
            if self.mcp.loading || busy {
                ui.add(egui::Spinner::new().size(13.0));
            }
        });
        if let Some(msg) = &self.mcp.busy {
            ui.label(RichText::new(msg).size(12.0).color(style::TEXT_MUTED));
        }

        if let Some((msg, is_err)) = &self.mcp.feedback {
            ui.add_space(6.0);
            let color = if *is_err { style::RED } else { style::GREEN };
            egui::Frame::new()
                .fill(style::status_bg(color))
                .stroke(Stroke::new(1.0, style::status_line(color)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(msg).size(12.0).color(color));
                });
        }
        ui.add_space(10.0);
        self.mcp_list_ui(ui, &cwd, ctx);
    }
}

/// Comando ou URL cortado em `max` caracteres, com reticências.
pub fn command_preview(summary: &str, max: usize) -> String {
    let line = summary.lines().next().unwrap_or_default();
    if line.chars().count() <= max && line.len() == summary.trim_end().len() {
        return line.to_string();
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// Altura da lista de servidores: o espaço que sobra na página, nunca menos que 200.
pub fn mcp_list_height(available: f32) -> f32 {
    available.max(200.0)
}

#[cfg(test)]
mod tests {
    use super::{command_preview, mcp_list_height, split_args};

    #[test]
    fn comando_mostrado_nunca_passa_do_limite() {
        let longo = format!("npx -y servidor --api-key {}", "x".repeat(200));
        let curto = command_preview(&longo, 72);
        assert_eq!(curto.chars().count(), 72);
        assert!(curto.ends_with('…'));
        assert_eq!(command_preview("npx -y srv", 72), "npx -y srv");
        // Várias linhas: só a primeira, com reticências.
        assert_eq!(command_preview("a\nb", 72), "a…");
    }

    #[test]
    fn altura_da_lista_nao_depende_do_filtro() {
        // A página tem tamanho fixo; a altura vem só do espaço dela, nunca do número de itens.
        assert_eq!(mcp_list_height(420.0), 420.0);
        assert_eq!(mcp_list_height(50.0), 200.0);
    }

    #[test]
    fn divide_argumentos_com_aspas() {
        assert_eq!(
            split_args(r#"-y @pkg/mcp --path "C:\Meus Projetos\app""#),
            vec!["-y", "@pkg/mcp", "--path", r"C:\Meus Projetos\app"]
        );
    }
}
