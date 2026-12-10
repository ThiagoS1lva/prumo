//! Despacho central de `Action`s disparadas pela UI e atalhos.

use std::collections::HashSet;

use eframe::egui;

use crate::chat::attachment;
use crate::chat::session::ChatSession;
use crate::config::Config;
use crate::model::Provider;
use crate::projects;

use super::ui_shell::select_range;
use super::{Action, GhLogResult, GitEntry, PrumoApp};

impl PrumoApp {
    pub(super) fn apply_actions(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.actions) {
            match action {
                Action::ToggleCollapse(i) => {
                    if let Some(p) = self.config.projects.get_mut(i) {
                        p.collapsed = !p.collapsed;
                        self.save_config();
                    }
                }
                Action::RemoveProject(i) => {
                    if i < self.config.projects.len() {
                        self.config.projects.remove(i);
                        self.save_config();
                    }
                }
                Action::MoveProject(index, delta) => {
                    let order: Vec<usize> = self.views.iter().map(|v| v.config_index).collect();
                    self.config.move_project(&order, index, delta);
                    self.save_config();
                }
                Action::ResetProjectOrder => {
                    self.config.manual_project_order = false;
                    self.save_config();
                }
                Action::IgnoreSuggestion(path) => {
                    self.config.ignored_suggestions.push(path);
                    self.save_config();
                }
                Action::RestoreSuggestions => {
                    self.config.ignored_suggestions.clear();
                    self.save_config();
                }
                Action::AddProject(path) => {
                    if self.config.add_project(&path) {
                        self.save_config();
                    }
                }
                Action::PickProjectFolder => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title(self.config.language.t("Adicionar projeto", "Add project"))
                        .pick_folder()
                        && self.config.add_project(&path)
                    {
                        self.save_config();
                    }
                }
                Action::ToggleShowMore(path) => {
                    if !self.show_more.remove(&path) {
                        self.show_more.insert(path);
                    }
                }
                Action::ToggleShowArchived(path) => {
                    if !self.show_archived.remove(&path) {
                        self.show_archived.insert(path);
                    }
                }
                Action::TogglePin(key) => {
                    Config::toggle(&mut self.config.pinned, &key);
                    self.save_config();
                }
                Action::ToggleArchive(key) => {
                    Config::toggle(&mut self.config.archived, &key);
                    if self.config.archived.contains(&key) {
                        // Arquivada some da tela, também do painel onde estava aberta.
                        self.workspace
                            .drop_conversations(|(p, id)| format!("{}:{id}", p.slug()) == key);
                    }
                    self.save_config();
                }
                Action::ClosePane(idx) => self.close_pane(idx),
                Action::ActivateTab(pane, tab) => self.workspace.activate_tab(pane, tab),
                Action::CloseTab(pane, tab) => self.request_close_tab(pane, tab),
                Action::NewTab(pane) => self.workspace.new_tab(pane),
                Action::RevealConversation(provider, id) => {
                    if self.workspace.reveal(&(provider, id)).is_some() {
                        self.md_viewer.close();
                    }
                }
                Action::MovePane(from, target, zone) => {
                    self.workspace.move_pane(from, target, zone);
                }
                Action::OpenInPane(provider, id) => self.open_in_pane(provider, id),
                Action::PlaceInPane(provider, id, target, zone) => {
                    self.place_in_pane(provider, id, target, zone)
                }
                Action::NewChatBeside(provider, cwd) => {
                    self.workspace.open_empty_beside();
                    self.new_chat(provider, cwd);
                }
                Action::Select(provider, id) => {
                    let key = format!("{}:{id}", provider.slug());
                    if let Some(view) = self.views.iter().find(|v| {
                        v.threads
                            .iter()
                            .any(|t| t.provider == provider && t.id == id)
                    }) {
                        self.multi_anchor = Some((view.path.clone(), key));
                    }
                    self.multi_selected.clear();
                    if self.selected() != Some(&(provider, id.clone())) {
                        self.md_viewer.close();
                    }
                    self.set_selected(Some((provider, id)));
                }
                Action::RangeSelect(project, ordered_keys, target_key) => {
                    let anchor = self
                        .multi_anchor
                        .as_ref()
                        .filter(|(p, _)| *p == project)
                        .map(|(_, k)| k.as_str());
                    let range = select_range(&ordered_keys, anchor, &target_key);
                    self.multi_selected = range.into_iter().collect();
                    if self
                        .multi_anchor
                        .as_ref()
                        .is_none_or(|(p, _)| *p != project)
                    {
                        self.multi_anchor = Some((project, target_key));
                    }
                }
                Action::ToggleMultiSelect(project, key) => {
                    if self
                        .multi_anchor
                        .as_ref()
                        .is_some_and(|(p, _)| *p != project)
                    {
                        self.multi_selected.clear();
                    }
                    if !self.multi_selected.remove(&key) {
                        self.multi_selected.insert(key.clone());
                    }
                    self.multi_anchor = Some((project, key));
                }
                Action::ClearMultiSelect => self.multi_selected.clear(),
                Action::RequestDeleteThreads(keys) => {
                    if !keys.is_empty() {
                        self.confirm_delete = Some(keys);
                    }
                }
                Action::ConfirmDeleteThreads => {
                    if let Some(keys) = self.confirm_delete.take() {
                        let key_set: HashSet<&str> = keys.iter().map(String::as_str).collect();
                        for k in &keys {
                            if !self.config.deleted.contains(k) {
                                self.config.deleted.push(k.clone());
                            }
                            if let Some((_, id)) = k.split_once(':') {
                                self.chats.remove(id);
                            }
                        }
                        self.config.pinned.retain(|k| !key_set.contains(k.as_str()));
                        self.config
                            .archived
                            .retain(|k| !key_set.contains(k.as_str()));
                        let open_before = self.workspace.open_conversations();
                        self.workspace.drop_conversations(|(p, id)| {
                            key_set.contains(format!("{}:{id}", p.slug()).as_str())
                        });
                        if self.workspace.open_conversations() != open_before {
                            self.md_viewer.close();
                        }
                        self.multi_selected.clear();
                        self.save_config();
                    }
                }
                Action::CancelDeleteThreads => self.confirm_delete = None,
                Action::NewChat(provider, cwd) => {
                    self.new_chat(provider, cwd);
                }
                Action::ToggleChanges(project) => {
                    let project = project.or_else(|| self.current_project());
                    let shown = self.side_pane == Some(crate::ui::side_pane::SidePane::Files)
                        && !(self.md_viewer.open && self.changes.show_markdown);
                    if self.changes.open
                        && !shown
                        && (project.is_none() || project == self.changes.project)
                    {
                        // Aberto, mas escondido atrás de outro painel ou da aba do `.md`.
                        self.side_pane = Some(crate::ui::side_pane::SidePane::Files);
                        self.changes.show_markdown = false;
                    } else if self.changes.open
                        && (project.is_none() || project == self.changes.project)
                    {
                        self.changes.close();
                        self.workers.watch_git_changes(None);
                    } else if let Some(project) = project {
                        self.changes.open_for(project.clone());
                        self.workers.watch_git_changes(Some(project));
                    }
                }
                Action::OpenChanges(project) => {
                    self.changes.open_for(project.clone());
                    self.side_pane = Some(crate::ui::side_pane::SidePane::Files);
                    self.workers.watch_git_changes(Some(project));
                }
                Action::CloseChanges => {
                    self.changes.close();
                    self.workers.watch_git_changes(None);
                }
                Action::RefreshGit(project) => self.workers.refresh_git(project),
                Action::PushGit(project, request) => {
                    self.start_git_push(project, request);
                }
                Action::PullGit(project, review) => self.start_git_pull(project, review),
                Action::RefreshGithub(project) => {
                    let branch = self
                        .git
                        .get(&project)
                        .and_then(GitEntry::status)
                        .and_then(|s| s.branch.clone());
                    self.workers.refresh_github(project.clone(), branch);
                    self.refresh_git_remote(project);
                }
                Action::ToggleGithubEnabled => {
                    self.config.github_enabled = !self.config.github_enabled;
                    self.workers.set_github_config(
                        self.config.github_enabled,
                        self.config.github_refresh_minutes,
                    );
                    self.save_config();
                }
                Action::SetGithubRefreshMinutes(m) => {
                    self.config.github_refresh_minutes = m;
                    self.workers
                        .set_github_config(self.config.github_enabled, m);
                    self.save_config();
                }
                Action::ToggleProjectGithub(project) => {
                    let now_enabled = self.config.toggle_project_github(&project);
                    self.save_config();
                    if now_enabled {
                        let branch = self
                            .git
                            .get(&project)
                            .and_then(GitEntry::status)
                            .and_then(|s| s.branch.clone());
                        self.workers.refresh_github(project, branch);
                    }
                }
                Action::FixCiInChat {
                    project,
                    run_id,
                    workflow,
                    branch,
                    url,
                } => {
                    if self.gh_log_loading == Some(run_id) {
                        continue;
                    }
                    self.gh_log_loading = Some(run_id);
                    let tx = self.gh_log_tx.clone();
                    let ctx = ctx.clone();
                    let _ = std::thread::Builder::new()
                        .name("gh-log".into())
                        .spawn(move || {
                            let result =
                                crate::sources::github::fetch_run_log_failed(&project, run_id);
                            let _ = tx.send(GhLogResult {
                                project,
                                run_id,
                                workflow,
                                branch,
                                url,
                                result,
                            });
                            ctx.request_repaint();
                        });
                }
                Action::OpenGithubRepo(project) => {
                    if let Some(Ok(snap)) =
                        self.github.get(&project).and_then(|s| s.result.as_ref())
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(snap.repo.url()));
                    } else {
                        let tx = self.gh_open_tx.clone();
                        let ctx = ctx.clone();
                        let _ =
                            std::thread::Builder::new()
                                .name("gh-open".into())
                                .spawn(move || {
                                    let res = crate::sources::github::detect_repo(&project)
                                        .map(|r| r.url())
                                        .map_err(|e| e.message().to_string());
                                    let _ = tx.send(res);
                                    ctx.request_repaint();
                                });
                    }
                }
                Action::StartIssueChat {
                    project,
                    prompt,
                    quote,
                } => {
                    let id = self.new_chat(self.config.last_provider, project);
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.draft = prompt;
                        if let Some(q) = quote {
                            chat.quotes.push(q);
                        }
                    }
                }
                Action::PrefillChat(project, text, quote) => {
                    self.prefill_chat(project, text, quote);
                }
                Action::SwitchNewChatProvider(id, provider) => {
                    if self
                        .chats
                        .get(&id)
                        .is_some_and(|chat| chat.pending_send.is_some())
                    {
                        continue;
                    }
                    let Some(old) = self.chats.remove(&id) else {
                        continue;
                    };
                    let mut session = match provider {
                        Provider::Claude => ChatSession::new_claude(
                            id.clone(),
                            old.cwd,
                            true,
                            Vec::new(),
                            self.config.model.clone(),
                            self.config.effort.clone(),
                            self.config.permission_mode.clone(),
                        ),
                        Provider::Antigravity => {
                            let account = self.config.effective_agy_account(&old.cwd);
                            ChatSession::new_antigravity(
                                id.clone(),
                                old.cwd,
                                true,
                                self.config.agy_model.clone(),
                                self.config.agy_effort.clone(),
                                self.config.agy_permission_mode.clone(),
                                account,
                            )
                        }
                        Provider::Codex => ChatSession::new_codex(
                            id.clone(),
                            old.cwd,
                            true,
                            Vec::new(),
                            self.config.codex_model.clone(),
                            self.config.codex_effort.clone(),
                            self.config.codex_permission_mode.clone(),
                            self.config.codex_binary.clone(),
                        ),
                    };
                    session.draft = old.draft;
                    if session.provider == Provider::Codex && old.provider == Provider::Codex {
                        session.draft_skill = old.draft_skill;
                    }
                    session.quotes = old.quotes;
                    session.attachments = old.attachments;
                    self.apply_project_mcp(&mut session);
                    self.chats.insert(id.clone(), session);
                    self.set_selected(Some((provider, id)));
                    if self.config.last_provider != provider {
                        self.config.last_provider = provider;
                        self.save_config();
                    }
                }
                Action::ToggleFavoriteModel(key) => {
                    Config::toggle(&mut self.config.favorite_models, &key);
                    self.save_config();
                }
                Action::PickChatModel(id, provider, model) => {
                    self.ensure_chat(&id);
                    let can_switch = self.chats.get(&id).is_some_and(|c| {
                        c.is_new && c.items().is_empty() && !c.running && c.pending_send.is_none()
                    });
                    let current_provider = self.chats.get(&id).map(|c| c.provider);
                    if current_provider != Some(provider) {
                        if !can_switch {
                            continue;
                        }
                        if let Some(old) = self.chats.remove(&id) {
                            let mut session = match provider {
                                Provider::Claude => ChatSession::new_claude(
                                    id.clone(),
                                    old.cwd,
                                    true,
                                    Vec::new(),
                                    model.clone(),
                                    self.config.effort.clone(),
                                    self.config.permission_mode.clone(),
                                ),
                                Provider::Antigravity => {
                                    let account = self.config.effective_agy_account(&old.cwd);
                                    ChatSession::new_antigravity(
                                        id.clone(),
                                        old.cwd,
                                        true,
                                        model.clone(),
                                        self.config.agy_effort.clone(),
                                        self.config.agy_permission_mode.clone(),
                                        account,
                                    )
                                }
                                Provider::Codex => ChatSession::new_codex(
                                    id.clone(),
                                    old.cwd,
                                    true,
                                    Vec::new(),
                                    model.clone(),
                                    self.config.codex_effort.clone(),
                                    self.config.codex_permission_mode.clone(),
                                    self.config.codex_binary.clone(),
                                ),
                            };
                            session.draft = old.draft;
                            session.quotes = old.quotes;
                            session.attachments = old.attachments;
                            self.apply_project_mcp(&mut session);
                            self.chats.insert(id.clone(), session);
                            self.set_selected(Some((provider, id)));
                            self.config.last_provider = provider;
                        }
                    } else if let Some(c) = self.chats.get_mut(&id) {
                        let effort = c.effort.clone();
                        c.set_model_effort(model.clone(), effort);
                    }
                    match provider {
                        Provider::Claude => self.config.model = model,
                        Provider::Antigravity => self.config.agy_model = model,
                        Provider::Codex => self.config.codex_model = model,
                    }
                    self.save_config();
                }
                Action::SendChat(id) => self.send_chat(&id, ctx),
                Action::CompactChat(id) => self.compact_chat(&id, ctx),
                Action::AddQuote(id, quote) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.quotes.push(quote);
                    } else {
                        self.workspace.idle_mut(&id).quotes.push(quote);
                    }
                }
                Action::AttachFiles(id, files) => self.attach(&id, files, Vec::new(), ctx),
                Action::AttachPasted(id, image) => self.attach(&id, Vec::new(), vec![image], ctx),
                Action::RemoveAttachment(id, seq) => {
                    self.attachments_mut(&id).retain(|a| a.id != seq);
                }
                Action::PickImages(id) => {
                    let tx = self.picked_tx.clone();
                    let ctx = ctx.clone();
                    let _ = std::thread::Builder::new()
                        .name("seletor-imagens".into())
                        .spawn(move || {
                            let files = rfd::FileDialog::new()
                                .set_title("Anexar imagens e arquivos")
                                .add_filter("Imagens", &attachment::EXTENSIONS)
                                .add_filter("Todos os arquivos", &["*"])
                                .pick_files()
                                .unwrap_or_default();
                            if !files.is_empty() {
                                let _ = tx.send((id, files));
                                ctx.request_repaint();
                            }
                        });
                }
                Action::RemoveQuote(id, index) => {
                    let list = match self.chats.get_mut(&id) {
                        Some(c) => &mut c.quotes,
                        None => &mut self.workspace.idle_mut(&id).quotes,
                    };
                    if index < list.len() {
                        list.remove(index);
                    }
                }
                Action::Interrupt(id) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.interrupt();
                    }
                }
                Action::AnswerApproval(id, index, answer) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.answer(index, answer, ctx);
                    }
                }
                Action::SetupCodexSandbox(id) => {
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.setup_sandbox();
                    }
                }
                Action::CancelQueued(id, index) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.cancel_queued(index);
                    }
                }
                Action::RetrySend(id) => {
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.retry_send(ctx);
                    }
                }
                Action::DiscardSend(id) => {
                    if let Some(chat) = self.chats.get_mut(&id) {
                        chat.discard_send(ctx);
                    }
                }
                Action::SetChatMode(id, mode) => {
                    self.ensure_chat(&id);
                    let provider = if let Some(c) = self.chats.get_mut(&id) {
                        c.set_mode(&mode);
                        c.provider
                    } else {
                        Provider::Claude
                    };
                    // Conversa nova começa no último modo usado daquele provider.
                    match provider {
                        Provider::Claude => self.config.permission_mode = mode,
                        Provider::Antigravity => self.config.agy_permission_mode = mode,
                        Provider::Codex => self.config.codex_permission_mode = mode,
                    }
                    self.save_config();
                }
                Action::SetChatModelEffort(id, model, effort) => {
                    self.ensure_chat(&id);
                    let provider = if let Some(c) = self.chats.get_mut(&id) {
                        c.set_model_effort(model.clone(), effort.clone());
                        c.provider
                    } else {
                        Provider::Claude
                    };
                    // No Codex, só escolher um modelo muda o padrão dos próximos chats.
                    match provider {
                        Provider::Claude => {
                            self.config.model = model;
                            self.config.effort = effort;
                        }
                        Provider::Antigravity => {
                            self.config.agy_model = model;
                            self.config.agy_effort = effort;
                        }
                        Provider::Codex => {
                            self.config.codex_effort = effort;
                        }
                    }
                    self.save_config();
                }
                Action::SetLanguage(lang) => {
                    if self.config.language != lang {
                        self.config.language = lang;
                        self.local_command_cache.clear();
                        self.workspace.clear_layouts();
                        self.save_config();
                    }
                }
                Action::SetIdleMinutes(m) => {
                    self.config.idle_minutes = m;
                    self.save_config();
                }
                Action::SetDefaultModel(m) => {
                    self.config.model = m;
                    self.save_config();
                }
                Action::SetDefaultEffort(e) => {
                    self.config.effort = e;
                    self.save_config();
                }
                Action::SetDefaultMode(m) => {
                    self.config.permission_mode = m;
                    self.save_config();
                }
                Action::SetCacheWarnTokens(tokens) => {
                    self.config.cache_warn_tokens = tokens;
                    self.save_config();
                }
                Action::SetAgyDefaultModel(m) => {
                    self.config.agy_model = m;
                    self.save_config();
                }
                Action::SetAgyDefaultEffort(e) => {
                    self.config.agy_effort = e;
                    self.save_config();
                }
                Action::SetAgyDefaultMode(m) => {
                    self.config.agy_permission_mode = m;
                    self.save_config();
                }
                Action::SetCodexBinary(binary) => {
                    if binary != self.config.codex_binary {
                        self.workers.set_codex_binary(binary.clone());
                        self.config.codex_binary = binary;
                        self.codex_models.clear();
                        self.codex_skills.clear();
                        self.codex_account.invalidate();
                        self.save_config();
                    }
                }
                Action::SetCodexDefaultModel(model) => {
                    self.config.codex_model = model;
                    self.save_config();
                }
                Action::SetCodexDefaultEffort(effort) => {
                    self.config.codex_effort = effort;
                    self.save_config();
                }
                Action::SetCodexDefaultMode(mode) => {
                    self.config.codex_permission_mode = mode;
                    self.save_config();
                }
                Action::ConfirmClose => {
                    self.confirm_close = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Action::CancelClose => self.confirm_close = false,
                Action::ReloadChat(id) => {
                    // Derrubar a sessão encerra o processo; a transcrição relê o arquivo.
                    self.chats.remove(&id);
                    self.workspace.focused_mut().transcript = None;
                }
                Action::IgnoreOutsideChange(id) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.changed_outside = false;
                    }
                }
                Action::LoginChatMcp(id, name) => {
                    if let Some(c) = self.chats.get(&id) {
                        self.mcp_logins.start(c.cwd.clone(), name, ctx);
                    }
                }
                Action::IgnoreMcpLogin(name) => {
                    if !self.config.mcp_login_ignored.contains(&name) {
                        self.config.mcp_login_ignored.push(name);
                        self.save_config();
                    }
                }
                Action::DismissCacheWarn(id) => {
                    self.ensure_chat(&id);
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.cache_warn_dismissed = true;
                        c.cache_warn_confirming = false;
                    }
                }
                Action::ConfirmSendExpiredCache(id) => {
                    self.ensure_chat(&id);
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.cache_warn_dismissed = true;
                        c.cache_warn_confirming = false;
                    }
                    self.send_chat(&id, ctx);
                }
                Action::OpenFolder(path) => {
                    self.status = crate::terminal::open_folder(&path).err();
                }
                Action::OpenOrCreateFolder(path) => {
                    self.status = std::fs::create_dir_all(&path)
                        .map_err(|e| format!("Não foi possível criar a pasta: {e}"))
                        .and_then(|()| crate::terminal::open_folder(&path))
                        .err();
                }
                Action::RefreshUsage => self.workers.refresh_usage(),
                Action::ToggleNotifications => {
                    self.config.notifications = !self.config.notifications;
                    self.save_config();
                }
                Action::ToggleShowThinking => {
                    self.config.show_thinking = !self.config.show_thinking;
                    self.save_config();
                }
                Action::ToggleMcpNodeDirect => {
                    self.config.mcp_node_direct = !self.config.mcp_node_direct;
                    crate::sources::mcp::set_node_direct_enabled(self.config.mcp_node_direct);
                    self.save_config();
                }
                Action::SetToolNoise(noise) => {
                    self.config.tool_noise = noise;
                    self.save_config();
                }
                Action::StopTask(chat_id, task_id) => {
                    if let Some(chat) = self.chats.get_mut(&chat_id) {
                        chat.stop_task(&task_id);
                    }
                }
                Action::SetRefreshMinutes(m) => {
                    self.config.refresh_minutes = m;
                    self.workers.set_usage_interval(m);
                    self.save_config();
                }
                Action::OpenSettings(page) => {
                    self.settings_open = true;
                    self.account.invalidate();
                    self.codex_account.invalidate();
                    if let Some(page) = page {
                        self.settings_page = page;
                    }
                    if self.settings_page == crate::ui::settings::SettingsPage::Mcp {
                        self.mcp.request_refresh(self.selected_cwd(), ctx);
                    }
                }
                Action::OpenUsage => self.usage_modal.open = true,
                Action::CloseUsage => self.usage_modal.open = false,
                Action::CloseSettings => {
                    self.settings_open = false;
                    self.mcp.editor = None;
                    self.mcp.confirm_remove = None;
                }
                Action::ToggleProjectClaudeMcp(cwd, name) => {
                    let now_enabled = self.config.toggle_project_claude_mcp(&cwd, &name);
                    self.save_config();
                    let target = projects::norm(&cwd);
                    let (disabled, enabled) = self.project_mcp_overrides(&cwd);
                    for chat in self.chats.values_mut() {
                        if chat.provider == Provider::Claude && projects::norm(&chat.cwd) == target
                        {
                            chat.mcp_disabled = disabled.clone();
                            chat.mcp_enabled = enabled.clone();
                            chat.toggle_mcp(&name, now_enabled);
                        }
                    }
                }
                Action::ToggleProjectAgyMcp(cwd, name) => {
                    self.config.toggle_project_agy_mcp(&cwd, &name);
                    self.save_config();
                    let target = projects::norm(&cwd);
                    let (disabled, enabled) = self.project_mcp_overrides(&cwd);
                    for chat in self.chats.values_mut() {
                        if chat.provider == Provider::Antigravity
                            && projects::norm(&chat.cwd) == target
                        {
                            chat.set_mcp_overrides(disabled.clone(), enabled.clone());
                        }
                    }
                }
                Action::ToggleGlobalAgyMcp(name, enabled) => {
                    let cwd = self.active_mcp_cwd();
                    self.mcp.spawn_agy_toggle(name, enabled, cwd, ctx);
                }
                Action::TestNotification => crate::alerts::show(
                    &self.toast_app_id,
                    crate::alerts::Alert {
                        title: "Prumo · aviso de teste".into(),
                        body: "Assim aparecem os avisos de ritmo e de cota no fim.".into(),
                    },
                ),
                Action::CheckAppUpdate => {
                    use crate::updater::{Command, State};
                    if matches!(self.app_update, State::UpToDate | State::CheckFailed(_)) {
                        self.app_update = if self.workers.request_app_update(Command::Check) {
                            State::Checking
                        } else {
                            State::Unavailable
                        };
                        ctx.request_repaint();
                    }
                }
                Action::DownloadAppUpdate => {
                    use crate::updater::{Command, State};
                    if let State::Available { info, .. } = &self.app_update {
                        let version = info.TargetFullRelease.Version.clone();
                        self.app_update = if self
                            .workers
                            .request_app_update(Command::Download(info.clone()))
                        {
                            State::Downloading(version)
                        } else {
                            State::Unavailable
                        };
                        ctx.request_repaint();
                    }
                }
                Action::ApplyUpdate => {
                    if let crate::updater::State::Ready(package) = &self.app_update {
                        // Em caso de sucesso o processo termina aqui e o Velopack reabre o app.
                        self.status =
                            crate::updater::apply_and_restart_for(self.config.language, package)
                                .err();
                    }
                }
                Action::AddAgyAccount(label) => self.add_agy_account(label),
                Action::RemoveAgyAccount(id) => self.remove_agy_account(&id),
                Action::SetAgyDefaultAccount(acc) => self.set_agy_default_account(acc),
                Action::SetProjectAgyAccount(p, acc) => self.set_project_agy_account(p, acc),
                Action::SetChatAgyAccount(id, acc) => self.set_chat_agy_account(id, acc),
                Action::AgyAccountLogin(acc) => self.start_agy_account_login(acc, ctx),
            }
        }
    }
}
