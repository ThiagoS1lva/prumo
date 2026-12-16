//! Envio de mensagens, gerenciamento de anexos e ciclo de vida das sessões de chat.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;

use crate::chat::attachment::{self, PendingAttachment, Prepared};
use crate::chat::session::{ChatSession, Outgoing, Quote};
use crate::i18n::sources as i18n;
use crate::model::Provider;
use crate::projects;

use super::PrumoApp;

/// Histórico, estado do cache e contexto com que um chat nasce.
pub(super) type ChatSeed = (
    Vec<crate::sources::claude_transcript::Item>,
    Option<crate::chat::cache_ttl::CacheState>,
    Option<(u64, u64)>,
);

impl PrumoApp {
    pub(super) fn send_chat(&mut self, id: &str, ctx: &egui::Context) {
        if !self.worktree_available(id) {
            self.status = Some(
                self.config
                    .language
                    .t("Pasta indisponível.", "Folder unavailable.")
                    .into(),
            );
            return;
        }
        let draft_raw = match self.chats.get(id) {
            Some(c) => c.draft.clone(),
            None => self.workspace.idle(id).draft.clone(),
        };
        let trimmed = draft_raw.trim();
        let (command, arguments) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        if command == "/artifact"
            && self
                .chats
                .get(id)
                .map(|c| c.provider)
                .or_else(|| self.threads.iter().find(|t| t.id == id).map(|t| t.provider))
                != Some(Provider::Opencode)
        {
            let filter = Some(arguments.trim()).filter(|arg| !arg.is_empty());
            if let Some(c) = self.chats.get_mut(id) {
                c.draft.clear();
                c.draft_skill = None;
            } else {
                let idle = self.workspace.idle_mut(id);
                idle.draft.clear();
                idle.draft_skill = None;
            }
            let artifacts = crate::ui::md_viewer::conversation_artifacts(id);
            if !artifacts.is_empty() {
                self.md_viewer.open_artifacts(artifacts, filter);
            } else if let Some(q) = filter
                && let Some(path) = crate::ui::md_viewer::resolve_markdown_url(
                    q,
                    self.active_cwd(id).as_deref(),
                    Some(id),
                )
            {
                self.md_viewer.open_file(path);
            } else {
                self.status = Some(i18n::no_artifacts_yet(self.config.language).into());
                return;
            }
            self.bring_markdown_to_front();
            ctx.request_repaint();
            return;
        }

        // Conversa armada: o compositor é a única entrada e o envio inicia a orquestração
        // com o texto como objetivo (não sai como turno comum).
        if let Some(team_id) = self.orch.armed.get(id).cloned()
            && !trimmed.is_empty()
        {
            let objective = trimmed.to_string();
            self.start_orchestration_run(id, &team_id, &objective, ctx);
            if !self.orch.errors.contains_key(id) {
                match self.chats.get_mut(id) {
                    Some(c) => c.draft.clear(),
                    None => self.workspace.idle_mut(id).draft.clear(),
                }
            }
            return;
        }

        let mut sent_for_orch: Option<(String, bool)> = None;
        self.ensure_chat(id);
        if let Some(chat) = self.chats.get_mut(id) {
            if chat.provider == Provider::Codex {
                use crate::chat::backend::CodexAction;
                if matches!(command, "/skills" | "/model" | "/compact" | "/review")
                    && !arguments.trim().is_empty()
                {
                    chat.error = Some(i18n::command_without_args(self.config.language, command));
                    return;
                }
                let consumed = match command {
                    "/skills" => {
                        self.open_codex_skills = Some(id.into());
                        chat.draft = "/".into();
                        chat.draft_skill = None;
                        ctx.request_repaint();
                        return;
                    }
                    "/model" => {
                        self.open_chat_model_picker = Some(id.into());
                        ctx.request_repaint();
                        true
                    }
                    "/compact" | "/review" => {
                        let action = if command == "/compact" {
                            CodexAction::Compact
                        } else {
                            CodexAction::Review
                        };
                        if !chat.run_codex_action(action, ctx) {
                            return;
                        }
                        true
                    }
                    _ => false,
                };
                if consumed {
                    chat.draft.clear();
                    chat.draft_skill = None;
                    return;
                }
            }

            // Imagem ainda em preparo: o botão já fica desligado, mas o Enter chega aqui.
            if chat.attachments.iter().any(PendingAttachment::is_preparing) {
                return;
            }
            // No Claude, avisa antes de enviar se o cache expirou e o contexto passa do limite.
            if chat.provider == Provider::Claude
                && !chat.running
                && !chat.cache_warn_dismissed
                && command != "/compact"
                && let (Some(cache), Some((used, _))) = (chat.cache, chat.context)
                && cache.should_warn(chrono::Utc::now(), used, self.config.cache_warn_tokens)
            {
                chat.cache_warn_confirming = true;
                ctx.request_repaint();
                return;
            }
            let draft = crate::ui::composer::normalize_bullets_to_markdown(&std::mem::take(
                &mut chat.draft,
            ));
            let quotes = std::mem::take(&mut chat.quotes);
            let pending = std::mem::take(&mut chat.attachments);
            let files: Vec<PathBuf> = pending.iter().filter_map(|a| a.file.clone()).collect();
            let images = pending.into_iter().filter_map(|a| a.ready).collect();
            let skill = chat
                .draft_skill
                .take()
                .filter(|skill| skill.matches_draft(&draft));
            let text = attachment::with_files(Quote::compose(&quotes, &draft), &files);
            let queued_before = chat.queue.len();
            let orch_text = text.clone();
            chat.send(
                Outgoing {
                    text,
                    display_text: None,
                    images,
                    skill,
                },
                ctx,
            );
            sent_for_orch = Some((orch_text, chat.queue.len() > queued_before));
        }
        if let Some((sent_text, queued)) = sent_for_orch {
            self.notify_orchestration_root_user_message(id, &sent_text, queued);
        }
    }

    /// Compacta a conversa pelo mesmo caminho do comando `/compact`, guardando o rascunho,
    /// as citações e os anexos que o usuário estava montando (o envio os consumiria).
    pub(super) fn compact_chat(&mut self, id: &str, ctx: &egui::Context) {
        if !self.worktree_available(id) {
            return;
        }
        self.ensure_chat(id);
        let Some(chat) = self.chats.get_mut(id) else {
            return;
        };
        if chat.running || chat.is_new {
            return;
        }
        let draft = std::mem::replace(&mut chat.draft, "/compact".into());
        let skill = chat.draft_skill.take();
        let quotes = std::mem::take(&mut chat.quotes);
        let attachments = std::mem::take(&mut chat.attachments);
        self.send_chat(id, ctx);
        if let Some(chat) = self.chats.get_mut(id) {
            chat.draft = draft;
            chat.draft_skill = skill;
            chat.quotes = quotes;
            chat.attachments = attachments;
        }
    }

    /// Lista de anexos do compositor da conversa (da sessão, ou do app sem chat aberto).
    pub(crate) fn attachments_of(&self, id: &str) -> &[PendingAttachment] {
        match self.chats.get(id) {
            Some(c) => &c.attachments,
            None => &self.workspace.idle(id).attachments,
        }
    }

    pub(super) fn attachments_mut(&mut self, id: &str) -> &mut Vec<PendingAttachment> {
        match self.chats.get_mut(id) {
            Some(c) => &mut c.attachments,
            None => &mut self.workspace.idle_mut(id).attachments,
        }
    }

    pub(super) fn notice(&mut self, text: impl Into<String>) {
        self.attach_notice = Some((text.into(), Instant::now()));
    }

    /// Começa a preparar as imagens numa thread cada; a miniatura aparece quando ficar pronta.
    pub(super) fn attach(
        &mut self,
        id: &str,
        files: Vec<PathBuf>,
        pasted: Vec<Arc<egui::ColorImage>>,
        ctx: &egui::Context,
    ) {
        let images_ok = self.chats.get(id).is_none_or(|c| c.supports_images());
        let mut jobs: Vec<Box<dyn FnOnce() -> Result<Prepared, String> + Send>> = Vec::new();
        let mut plain_files = Vec::new();
        let mut refused = Vec::new();
        let mut no_images = false;
        for path in files {
            if attachment::has_image_extension(&path) {
                if images_ok {
                    jobs.push(Box::new(move || attachment::prepare_file(&path)));
                } else {
                    no_images = true;
                }
            } else if path.is_file() {
                plain_files.push(path);
            } else {
                refused.push(
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
        }
        for image in pasted {
            if images_ok {
                jobs.push(Box::new(move || attachment::prepare_color_image(&image)));
            } else {
                no_images = true;
            }
        }
        let room = attachment::MAX_PER_MESSAGE.saturating_sub(self.attachments_of(id).len());
        let over = jobs.len() + plain_files.len() > room;
        let room = {
            let take = plain_files.len().min(room);
            for path in plain_files.into_iter().take(take) {
                if self
                    .attachments_of(id)
                    .iter()
                    .any(|a| a.file.as_ref() == Some(&path))
                {
                    continue;
                }
                self.attach_seq += 1;
                let seq = self.attach_seq;
                self.attachments_mut(id).push(PendingAttachment {
                    id: seq,
                    ready: None,
                    file: Some(path),
                });
            }
            room - take
        };
        for job in jobs.into_iter().take(room) {
            self.attach_seq += 1;
            let seq = self.attach_seq;
            self.attachments_mut(id).push(PendingAttachment {
                id: seq,
                ready: None,
                file: None,
            });
            let tx = self.attach_tx.clone();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("anexo".into())
                .spawn(move || {
                    let _ = tx.send((seq, job()));
                    ctx.request_repaint();
                });
        }
        let lang = self.config.language;
        if over {
            self.notice(i18n::max_attachments_notice(
                lang,
                attachment::MAX_PER_MESSAGE,
            ));
        } else if no_images {
            self.notice(i18n::model_no_images_notice(lang));
        } else if !refused.is_empty() {
            self.notice(i18n::files_only_notice(lang, &refused.join(", ")));
        }
    }

    /// MCPs desligados e injetados do projeto (vazios se o projeto não está na lista).
    pub(super) fn project_mcp_overrides(&self, cwd: &Path) -> (Vec<String>, Vec<String>) {
        self.config
            .find_project(cwd)
            .map(|p| (p.mcp_disabled.clone(), p.mcp_enabled.clone()))
            .unwrap_or_default()
    }

    pub(super) fn apply_project_mcp(&self, session: &mut ChatSession) {
        let key = format!("{}:{}", session.provider.slug(), session.id);
        let project = self
            .config
            .worktree_bindings
            .get(&key)
            .map(|binding| binding.project.as_path())
            .or_else(|| self.worktree_owner(&session.cwd).map(PathBuf::as_path))
            .unwrap_or(&session.cwd);
        if let Some(proj) = self.config.find_project(project) {
            session.mcp_disabled = proj.mcp_disabled.clone();
            session.mcp_enabled = proj.mcp_enabled.clone();
        }
    }

    pub(super) fn ensure_chat(&mut self, id: &str) {
        self.ensure_chat_seeded(id, None);
    }

    /// Como `ensure_chat`, com o histórico vindo de `seed` em vez do painel em foco.
    pub(super) fn ensure_chat_seeded(&mut self, id: &str, seed: Option<ChatSeed>) {
        if !self.chats.contains_key(id) {
            let Some(thread) = self.threads.iter().find(|t| t.id == id).cloned() else {
                return;
            };
            let cwd = self
                .binding(id)
                .map(|binding| binding.path.clone())
                .unwrap_or_else(|| thread.cwd.clone());
            let (history, transcript_cache, transcript_context) = seed.unwrap_or_else(|| {
                self.workspace
                    .focused()
                    .transcript
                    .as_ref()
                    .filter(|t| t.id == id)
                    .map(|t| {
                        let items = t
                            .items
                            .as_ref()
                            .and_then(|r| r.as_ref().ok())
                            .map(|items| items.as_ref().clone())
                            .unwrap_or_default();
                        (items, t.cache, t.context)
                    })
                    .unwrap_or_default()
            });
            let mut session = match thread.provider {
                Provider::Claude => ChatSession::new_claude(
                    id.to_string(),
                    cwd.clone(),
                    false,
                    history,
                    self.config.model.clone(),
                    self.config.effort.clone(),
                    self.config.permission_mode.clone(),
                ),
                Provider::Opencode => {
                    let Some(binary) = &self.opencode_executable else {
                        return;
                    };
                    let mut session = crate::chat::opencode::session(
                        binary,
                        &self.config,
                        id,
                        cwd,
                        false,
                        history,
                    );
                    session.active_model = thread.model.clone();
                    session
                }
                Provider::Codex => ChatSession::new_codex(
                    id.to_string(),
                    cwd.clone(),
                    false,
                    history,
                    thread.model.clone().or(self.config.codex_model.clone()),
                    self.config.codex_effort.clone(),
                    self.config.codex_permission_mode.clone(),
                    self.config.codex_binary.clone(),
                ),
                Provider::Antigravity => ChatSession::new_antigravity(
                    id.to_string(),
                    cwd,
                    false,
                    history,
                    self.config.agy_model.clone(),
                    self.config.agy_effort.clone(),
                    self.config.agy_permission_mode.clone(),
                    thread.account_id.clone(),
                ),
            };
            self.apply_project_mcp(&mut session);
            session.cache = transcript_cache;
            session.context = transcript_context;
            // Pergunta ou plano que ficou pendente quando o processo morreu.
            if thread.provider == Provider::Claude
                && let Some(card) = crate::chat::pending::load(id, thread.last_activity)
            {
                session.approvals.push(card);
            }
            let idle = self.workspace.idle_mut(id);
            session.draft = std::mem::take(&mut idle.draft);
            if let Some((key, skill)) = idle.draft_skill.take()
                && key == id
                && session.provider == Provider::Codex
            {
                session.draft_skill = Some(skill);
            }
            session.quotes = std::mem::take(&mut idle.quotes);
            session.attachments = std::mem::take(&mut idle.attachments);
            self.chats.insert(id.to_string(), session);
        }
    }

    pub(super) fn replace_draft_session(
        &mut self,
        id: &str,
        provider: Provider,
        cwd: Option<PathBuf>,
    ) {
        if !Provider::chat_providers(self.opencode_executable.is_some()).contains(&provider)
            || self
                .chats
                .get(id)
                .is_some_and(|chat| !chat.is_new || chat.running || chat.pending_send.is_some())
        {
            return;
        }
        let Some(old) = self.chats.remove(id) else {
            return;
        };
        let cwd = cwd.unwrap_or_else(|| old.cwd.clone());
        let old_key = format!("{}:{id}", old.provider.slug());
        let new_key = format!("{}:{id}", provider.slug());
        if old_key != new_key
            && let Some(binding) = self.config.worktree_bindings.remove(&old_key)
        {
            self.config
                .worktree_bindings
                .insert(new_key.clone(), binding);
        }
        let mut session = match provider {
            Provider::Claude => ChatSession::new_claude(
                id.to_owned(),
                cwd,
                true,
                Vec::new(),
                self.config.model.clone(),
                self.config.effort.clone(),
                self.config.permission_mode.clone(),
            ),
            Provider::Antigravity => {
                let account_project = self
                    .config
                    .worktree_bindings
                    .get(&new_key)
                    .map(|binding| binding.project.as_path())
                    .unwrap_or(&cwd);
                let account = self.config.effective_agy_account(account_project);
                ChatSession::new_antigravity(
                    id.to_owned(),
                    cwd,
                    true,
                    Vec::new(),
                    self.config.agy_model.clone(),
                    self.config.agy_effort.clone(),
                    self.config.agy_permission_mode.clone(),
                    account,
                )
            }
            Provider::Opencode => crate::chat::opencode::session(
                self.opencode_executable
                    .as_deref()
                    .expect("executável verificado"),
                &self.config,
                id,
                cwd,
                true,
                vec![],
            ),
            Provider::Codex => ChatSession::new_codex(
                id.to_owned(),
                cwd,
                true,
                Vec::new(),
                self.config.codex_model.clone(),
                self.config.codex_effort.clone(),
                self.config.codex_permission_mode.clone(),
                self.config.codex_binary.clone(),
            ),
        };
        if old.provider == provider {
            session.set_model_effort(old.model, old.effort);
            session.set_mode(&old.mode);
            session.previous_agent = old.previous_agent;
        }
        session.draft = old.draft;
        if session.provider == Provider::Codex && old.provider == Provider::Codex {
            session.draft_skill = old.draft_skill;
        }
        session.quotes = old.quotes;
        session.attachments = old.attachments;
        self.apply_project_mcp(&mut session);
        self.chats.insert(id.to_owned(), session);
        self.set_selected(Some((provider, id.to_owned())));
        if self.config.last_provider != provider {
            self.config.last_provider = provider;
            self.save_config();
        }
    }

    /// Abre uma conversa nova (ainda sem sessão do provider) no projeto e a seleciona.
    #[cfg(test)]
    pub(super) fn new_chat(&mut self, provider: Provider, cwd: PathBuf) -> String {
        self.try_new_chat(provider, cwd).expect("provider com chat")
    }

    pub(super) fn try_new_chat(&mut self, provider: Provider, cwd: PathBuf) -> Option<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut session = match provider {
            Provider::Claude => ChatSession::new_claude(
                id.clone(),
                cwd,
                true,
                Vec::new(),
                self.config.model.clone(),
                self.config.effort.clone(),
                self.config.permission_mode.clone(),
            ),
            Provider::Antigravity => {
                let account = self.config.effective_agy_account(&cwd);
                ChatSession::new_antigravity(
                    id.clone(),
                    cwd,
                    true,
                    Vec::new(),
                    self.config.agy_model.clone(),
                    self.config.agy_effort.clone(),
                    self.config.agy_permission_mode.clone(),
                    account,
                )
            }
            Provider::Opencode => crate::chat::opencode::session(
                self.opencode_executable.as_deref()?,
                &self.config,
                &id,
                cwd,
                true,
                vec![],
            ),
            Provider::Codex => ChatSession::new_codex(
                id.clone(),
                cwd,
                true,
                Vec::new(),
                self.config.codex_model.clone(),
                self.config.codex_effort.clone(),
                self.config.codex_permission_mode.clone(),
                self.config.codex_binary.clone(),
            ),
        };
        self.md_viewer.close();
        self.apply_project_mcp(&mut session);
        self.chats.insert(id.clone(), session);
        self.set_selected(Some((provider, id.clone())));
        if self.config.last_provider != provider {
            self.config.last_provider = provider;
            self.save_config();
        }
        Some(id)
    }

    pub(super) fn prefill_chat(&mut self, project: PathBuf, text: String, quote: Option<Quote>) {
        let project_key = projects::norm(&project);
        let target = self.selected().map(|(_, id)| id.clone()).filter(|id| {
            self.active_cwd(id)
                .is_some_and(|cwd| projects::is_within(&projects::norm(&cwd), &project_key))
        });
        let Some(id) = target.or_else(|| self.try_new_chat(self.config.last_provider, project))
        else {
            return;
        };
        let (draft, quotes) = match self.chats.get_mut(&id) {
            Some(c) => (&mut c.draft, &mut c.quotes),
            None => {
                let idle = self.workspace.idle_mut(&id);
                (&mut idle.draft, &mut idle.quotes)
            }
        };
        let text = text.trim();
        if !text.is_empty() {
            if draft.trim().is_empty() {
                *draft = text.to_string();
            } else {
                draft.push_str("\n\n");
                draft.push_str(text);
            }
        }
        if let Some(q) = quote {
            quotes.push(q);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn opencode_ausente_preserva_rascunho_e_instalado_aceita_a_troca() {
        use super::*;
        use crate::app::{Action, Config, Workers};
        let oc = Provider::Opencode;
        assert_eq!(Provider::from_slug("opencode"), Some(oc));
        assert_eq!(oc.label(), "OpenCode");
        assert!(crate::ui::model_picker::parse_favorite_key("opencode:local/modelo").is_some());
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut app =
            PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
        app.opencode_executable = None;
        assert!(app.try_new_chat(oc, std::env::temp_dir()).is_none());
        let provider = app.config.last_provider;
        let id = app.new_chat(provider, std::env::temp_dir());
        app.chats.get_mut(&id).unwrap().draft = "preservar".into();
        app.actions
            .push(Action::SwitchNewChatProvider(id.clone(), oc));
        app.actions
            .push(Action::PickChatModel(id.clone(), oc, None));
        app.apply_actions(&ctx);
        assert_eq!(app.chats[&id].provider, provider);
        assert_eq!(app.chats[&id].draft, "preservar");
        assert_eq!(app.config.last_provider, provider);
        app.opencode_executable = Some(std::env::current_exe().unwrap());
        app.config.last_provider = oc;
        app.config.opencode_agent = Some("plan".into());
        app.replace_draft_session(&id, oc, None);
        let chat = &app.chats[&id];
        assert_eq!(chat.provider, oc);
        assert_eq!(chat.mode, "plan");
        assert_eq!(chat.draft, "preservar");
        assert!(chat.is_new && !chat.uses_working_directory());
        let new = app.new_chat(oc, std::env::temp_dir());
        assert!(!app.chats[&new].uses_working_directory());
    }

    #[test]
    fn opencode_painel_novo_sem_iniciar_processo() {
        use super::*;
        use crate::app::{Config, Workers};
        use crate::i18n::Language;
        for language in [Language::PtBr, Language::En] {
            let ctx = egui::Context::default();
            let (workers, _updates) = Workers::with_test_updates();
            let mut config = Config {
                language,
                ..Config::default()
            };
            let cwd = std::env::temp_dir();
            config.add_project(&cwd);
            let mut app = PrumoApp::with_workers(&ctx, config, cwd.clone(), workers);
            app.opencode_executable = Some(std::env::current_exe().unwrap());
            app.config.last_provider = Provider::Opencode;
            let id = app.new_chat(Provider::Opencode, cwd);
            for width in [320., 740.] {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 650.),
                    )),
                    ..Default::default()
                };
                let mut frame = ctx.run_ui(input, |ui| app.draw_pane(ui, &ctx));
                frame.textures_delta.clear();
                assert!(!app.chats[&id].uses_working_directory());
            }
        }
    }
}
