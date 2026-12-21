//! "Conversas apagadas" da página Geral: exclui de uma vez as conversas arquivadas.

use eframe::egui::Ui;

use crate::app::{Action, PrumoApp};
use crate::i18n::Language;
use crate::ui::style;

use super::{group, row};

impl PrumoApp {
    /// "Conversas apagadas": exclui de uma vez as arquivadas, pela confirmação de sempre.
    pub(super) fn deleted_conversations_group(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let keys = archived_to_delete(&self.threads, &self.config.archived, &self.config.deleted);
        let desc = match (keys.len(), lang) {
            (0, _) => lang
                .t("Nenhuma conversa arquivada.", "No archived conversations.")
                .to_string(),
            (1, _) => lang
                .t(
                    "Tira da lista do Prumo a conversa arquivada. Os arquivos do agente não são alterados.",
                    "Removes the archived conversation from Prumo's list. The agent's files are not modified.",
                )
                .to_string(),
            (n, Language::PtBr) => format!(
                "Tira da lista do Prumo as {n} conversas arquivadas. Os arquivos do agente não são alterados."
            ),
            (n, Language::En) => format!(
                "Removes the {n} archived conversations from Prumo's list. The agent's files are not modified."
            ),
        };
        group(
            ui,
            Some(lang.t("Conversas apagadas", "Deleted conversations")),
            |ui| {
                row(
                    ui,
                    lang.t(
                        "Excluir conversas arquivadas",
                        "Delete archived conversations",
                    ),
                    Some(&desc),
                    |ui| {
                        let label = lang.t("Excluir…", "Delete…");
                        let clicked = ui
                            .add_enabled_ui(!keys.is_empty(), |ui| {
                                style::danger_ghost_button(ui, label)
                            })
                            .inner
                            .clicked();
                        if clicked {
                            self.actions
                                .push(Action::RequestDeleteThreads(keys.clone()));
                        }
                    },
                );
            },
        );
    }
}

/// Chaves das conversas arquivadas que ainda aparecem na lista (sem as já excluídas nem as que o
/// agente apagou do disco), na ordem da lista.
fn archived_to_delete(
    threads: &[crate::model::Thread],
    archived: &[String],
    deleted: &[String],
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    threads
        .iter()
        .map(crate::model::Thread::key)
        .filter(|k| archived.contains(k) && !deleted.contains(k) && seen.insert(k.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::archived_to_delete;
    use crate::model::{Provider, Thread};

    fn conversa(provider: Provider, id: &str) -> Thread {
        Thread {
            provider,
            account_id: None,
            id: id.to_string(),
            title: "Conversa de exemplo".to_string(),
            cwd: std::env::temp_dir(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        }
    }

    #[test]
    fn exclui_so_as_arquivadas_que_ainda_estao_na_lista() {
        let threads = [
            conversa(Provider::Claude, "a"),
            conversa(Provider::Antigravity, "b"),
            conversa(Provider::Claude, "c"),
            conversa(Provider::Claude, "a"), // repetida
            conversa(Provider::Codex, "d"),
        ];
        let archived = [
            "claude:a".to_string(),
            "antigravity:b".to_string(),
            "claude:sumiu".to_string(), // o agente já apagou do disco
            "codex:d".to_string(),
        ];
        let deleted = ["codex:d".to_string()];
        assert_eq!(
            archived_to_delete(&threads, &archived, &deleted),
            ["claude:a", "antigravity:b"]
        );
        assert!(archived_to_delete(&threads, &[], &[]).is_empty());
    }
}
