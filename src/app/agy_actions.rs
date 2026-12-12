//! Ações de multi-conta do Antigravity (adicionar, remover, login, conta padrão e por projeto).

use std::path::PathBuf;

use eframe::egui;

use super::PrumoApp;
use crate::chat::session::ChatSession;
use crate::config::AgyAccountConfig;
use crate::model::Provider;
use crate::sources::agy_accounts;

impl PrumoApp {
    pub(super) fn add_agy_account(&mut self, label: String) {
        let label = label.trim().to_string();
        if label.is_empty() {
            return;
        }
        let existing = self.config.agy_account_ids();
        let id = agy_accounts::slugify_account_id(&label, &existing);
        let _ = std::fs::create_dir_all(agy_accounts::account_gemini_dir(&id));
        self.config
            .agy_accounts
            .push(AgyAccountConfig { id, label });
        self.save_config();
        self.workers.set_agy_accounts(self.config.agy_account_ids());
    }

    pub(super) fn remove_agy_account(&mut self, id: &str) {
        self.config.agy_accounts.retain(|a| a.id != id);
        if self.config.agy_default_account.as_deref() == Some(id) {
            self.config.agy_default_account = None;
        }
        for p in &mut self.config.projects {
            if p.agy_account.as_deref() == Some(id) {
                p.agy_account = None;
            }
        }
        self.agy_account_usage.remove(id);
        // Encerra chats abertos dessa conta para liberar arquivos antes de apagar a pasta.
        for chat in self.chats.values_mut() {
            if chat.provider == Provider::Antigravity && chat.agy_account.as_deref() == Some(id) {
                chat.shutdown();
            }
        }
        if let Err(e) = agy_accounts::delete_account_dir(id) {
            let lang = self.config.language;
            self.agy_account.feedback = Some((
                format!(
                    "{}: {e}",
                    lang.t(
                        "Conta removida, mas não foi possível apagar a pasta",
                        "Account removed, but its folder could not be deleted"
                    )
                ),
                true,
            ));
        }
        self.save_config();
        self.workers.set_agy_accounts(self.config.agy_account_ids());
    }

    pub(super) fn set_agy_default_account(&mut self, account_id: Option<String>) {
        self.config.agy_default_account = account_id;
        self.save_config();
    }

    pub(super) fn set_project_agy_account(&mut self, path: PathBuf, account_id: Option<String>) {
        if let Some(p) = self.config.find_project_mut(&path) {
            p.agy_account = account_id;
            self.save_config();
        }
    }

    pub(super) fn set_chat_agy_account(&mut self, id: String, account_id: Option<String>) {
        let can_switch = self.chats.get(&id).is_some_and(|c| {
            c.provider == Provider::Antigravity
                && c.is_new
                && c.items().is_empty()
                && !c.running
                && c.pending_send.is_none()
        });
        if !can_switch {
            return;
        }
        if let Some(old) = self.chats.remove(&id) {
            let mut session = ChatSession::new_antigravity(
                id.clone(),
                old.cwd,
                true,
                Vec::new(),
                old.model,
                old.effort,
                old.mode,
                account_id,
            );
            session.draft = old.draft;
            session.quotes = old.quotes;
            session.attachments = old.attachments;
            self.apply_project_mcp(&mut session);
            self.chats.insert(id, session);
        }
    }

    pub(super) fn start_agy_account_login(
        &mut self,
        account_id: Option<String>,
        ctx: &egui::Context,
    ) {
        self.agy_account
            .login(account_id, ctx, self.config.language);
    }
}
