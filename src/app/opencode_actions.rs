//! Ações do OpenCode: executável, padrões das conversas novas, conta e bifurcação.
use super::PrumoApp;
use crate::model::Provider;
use eframe::egui;
use std::path::PathBuf;

pub enum OpencodeAction {
    SetBinary(Option<PathBuf>),
    /// Padrões das conversas novas: modelo, esforço (variante) e agente.
    SetDefaults {
        model: Option<String>,
        effort: Option<String>,
        agent: Option<String>,
    },
    /// Login. Com o id de uma conversa, vem do `auth_required` do chat e reenvia ao concluir.
    Login(Option<String>),
    Logout,
    /// Bifurca a conversa (`session/fork`) e abre a cópia quando ela aparecer na lista.
    Fork(String),
}

impl PrumoApp {
    pub(super) fn apply_opencode(&mut self, action: OpencodeAction, ctx: &egui::Context) {
        let lang = self.config.language;
        match action {
            OpencodeAction::SetBinary(binary) => {
                self.opencode_catalogs.clear();
                self.opencode_account.invalidate();
                self.opencode_executable = crate::sources::opencode_bin::find(binary.as_deref());
                if self.opencode_executable.is_none()
                    && self.config.last_provider == Provider::Opencode
                {
                    self.config.last_provider = Provider::Claude;
                }
                self.command_cache
                    .retain(|(provider, _), _| *provider != Provider::Opencode);
                self.workers.set_opencode_binary(binary.clone());
                self.config.opencode_binary = binary;
                self.save_config();
            }
            OpencodeAction::SetDefaults {
                model,
                effort,
                agent,
            } => {
                self.config.opencode_model = model;
                self.config.opencode_effort = effort;
                self.config.opencode_agent = agent;
                self.save_config();
            }
            OpencodeAction::Login(chat) => {
                let Some(binary) = self.opencode_executable.clone() else {
                    return;
                };
                let cwd = chat.as_deref().and_then(|id| self.active_cwd(id));
                if let Some(c) = chat.as_deref().and_then(|id| self.chats.get_mut(id)) {
                    c.auth_login = true;
                }
                self.opencode_account.login(ctx, binary, cwd, chat, lang);
            }
            OpencodeAction::Logout => {
                if let Some(binary) = self.opencode_executable.clone() {
                    self.opencode_account.logout(ctx, binary, lang);
                }
            }
            OpencodeAction::Fork(id) => self.fork_opencode_thread(id, ctx),
        }
    }

    /// Fim de login/logout: a conta e o catálogo mudam (novos provedores, outros modelos).
    /// A conversa que pediu login reabre o ACP e reenvia a mensagem que não chegou a ser
    /// aceita; o processo antigo já foi encerrado no erro do handshake.
    pub(super) fn poll_opencode_account(&mut self, ctx: &egui::Context) {
        for done in self.opencode_account.poll() {
            self.opencode_catalogs.clear();
            let Some(id) = done.chat else { continue };
            let available = self.worktree_available(&id);
            let Some(chat) = self.chats.get_mut(&id) else {
                continue;
            };
            chat.auth_login = false;
            chat.error = done.error;
            if chat.error.is_none() && available {
                chat.retry_after_login(ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Action, Config, Workers};
    use crate::sources::SourceError;

    #[test]
    fn opencode_padroes_e_fim_do_login() {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut app =
            PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
        app.opencode_account
            .inject_done(Err(SourceError::new("não concluído")), None);
        app.poll_opencode_account(&ctx);
        assert!(app.opencode_account.busy.is_none());
        assert_eq!(
            app.opencode_account.feedback,
            Some(("não concluído".into(), true))
        );
        // O login é simulado e não exige o CLI instalado na máquina de teste.
        app.opencode_executable = Some(std::env::current_exe().unwrap());
        let a = app.new_chat(Provider::Opencode, std::env::temp_dir());
        app.chats.get_mut(&a).unwrap().error = Some("Authentication required".into());
        app.chats.get_mut(&a).unwrap().auth_login = true;
        app.opencode_account.inject_done(Ok(()), Some(a.clone()));
        app.poll_opencode_account(&ctx);
        assert!(app.chats[&a].error.is_none() && !app.chats[&a].auth_login);
        assert!(!app.chats[&a].running);
        for (error, login) in [
            (Some("session/new falhou: Authentication required"), false),
            (None, true),
        ] {
            let chat = app.chats.get_mut(&a).unwrap();
            chat.error = error.map(Into::into);
            chat.auth_login = login;
            app.set_selected(Some((Provider::Opencode, a.clone())));
            let mut frame = ctx.run_ui(Default::default(), |ui| app.draw_pane(ui, &ctx));
            frame.textures_delta.clear();
        }
        app.chats.get_mut(&a).unwrap().auth_login = false;
        app.opencode_account
            .inject_done(Err(SourceError::new("não concluído")), Some(a.clone()));
        app.poll_opencode_account(&ctx);
        assert_eq!(app.chats[&a].error.as_deref(), Some("não concluído"));
        app.actions
            .push(Action::Opencode(OpencodeAction::SetDefaults {
                model: Some("local/m".into()),
                effort: Some("high".into()),
                agent: Some("plan".into()),
            }));
        app.apply_actions(&ctx);
        assert_eq!(app.config.opencode_model.as_deref(), Some("local/m"));
        assert_eq!(app.config.opencode_effort.as_deref(), Some("high"));
        assert_eq!(app.config.opencode_agent.as_deref(), Some("plan"));
    }
}
