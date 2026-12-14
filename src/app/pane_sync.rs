//! Liga os painéis ao `config.toml`: reabre os que estavam abertos e grava as mudanças.

use eframe::egui;

use super::PrumoApp;
use super::panes::{Conversation, Workspace};

impl PrumoApp {
    /// Reabre os painéis salvos, uma vez, quando a lista de conversas chega (só então dá para
    /// saber quais ainda existem). Conversa apagada ou arquivada some do painel.
    pub(super) fn restore_panes(&mut self) {
        if self.panes_restored {
            return;
        }
        self.panes_restored = true;
        let exists = |(provider, id): &Conversation| {
            let key = format!("{}:{id}", provider.slug());
            self.threads
                .iter()
                .any(|t| t.provider == *provider && t.id == *id)
                && !self.config.archived.contains(&key)
                && !self.config.deleted.contains(&key)
        };
        if let Some(workspace) = Workspace::from_saved(&self.config.panes, exists) {
            self.workspace = workspace;
        }
    }

    /// Anota no config o layout atual e o grava quando o mouse está solto (arrastar o divisor
    /// muda a proporção a cada quadro; só a posição final vai para o disco).
    pub(super) fn sync_panes_config(&mut self, ctx: &egui::Context) {
        if !self.panes_restored {
            return;
        }
        let saved = self.workspace.to_saved();
        if saved != self.config.panes {
            self.config.panes = saved;
            self.panes_dirty = true;
        }
        if self.panes_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.flush_panes_config();
        }
    }

    /// Grava o layout se mudou desde a última gravação (também ao sair do app).
    pub(super) fn flush_panes_config(&mut self) {
        if !self.panes_restored {
            return;
        }
        let saved = self.workspace.to_saved();
        if saved != self.config.panes {
            self.config.panes = saved;
            self.panes_dirty = true;
        }
        if !self.panes_dirty {
            return;
        }
        self.panes_dirty = false;
        if let Err(e) = self.config.save() {
            let lang = self.config.language;
            self.status = Some(crate::i18n::settings::config_save_failed(lang, &e));
        }
    }
}
