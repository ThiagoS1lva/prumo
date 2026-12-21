//! Drenagem de updates dos workers em segundo plano e polling de chats, anexos e índices.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use eframe::egui;

use crate::chat::session::{Notice, Quote, SlashCommand};
use crate::model::{Provider, ProviderUsage};
use crate::projects;
use crate::sources::commands;
use crate::worker::Update;

use super::{CodexSkillCatalog, FILE_INDEX_TTL, FileIndexEntry, GitEntry, PrumoApp};

fn background_notice_title(
    lang: crate::i18n::Language,
    (notifications, focused): (bool, bool),
    provider: &str,
    notice: &Notice,
) -> Option<String> {
    if !notifications || focused {
        return None;
    }
    let event = match notice {
        Notice::TurnDone { failed: false } => lang.t("terminou", "finished"),
        Notice::TurnDone { failed: true } => lang.t("parou com erro", "stopped with an error"),
        Notice::NeedsApproval(kind) => kind.waiting_text_for(lang),
        _ => return None,
    };
    Some(format!("{provider} {event}"))
}

impl PrumoApp {
    pub(super) fn drain_updates(&mut self) {
        let mut regroup = false;
        while let Ok(update) = self.workers.updates.try_recv() {
            match update {
                Update::Threads {
                    claude,
                    claude_costs,
                    other_tokens,
                    antigravity,
                    codex,
                    opencode,
                } => {
                    let previous = std::mem::replace(&mut self.threads, claude);
                    self.set_usage_events(&claude_costs, other_tokens);
                    self.claude_costs = claude_costs;
                    match antigravity {
                        Ok(list) => {
                            self.threads.extend(list);
                            self.antigravity_error = None;
                        }
                        Err(e) => self.antigravity_error = Some(e),
                    }
                    for (provider, result, error) in [
                        (Provider::Codex, codex, &mut self.codex_error),
                        (Provider::Opencode, opencode, &mut self.opencode_error),
                    ] {
                        match result {
                            Ok(list) => {
                                self.threads.extend(list);
                                *error = None;
                            }
                            Err(e) => {
                                self.threads.extend(
                                    previous.iter().filter(|t| t.provider == provider).cloned(),
                                );
                                *error = Some(e);
                            }
                        }
                    }
                    crate::orchestration::teams::clean_thread_titles(&mut self.threads);
                    crate::model::localize_untitled(&mut self.threads, self.config.language);
                    self.threads_loaded = true;
                    self.restore_panes();
                    regroup = true;
                }
                Update::CodexModels { binary, models } => {
                    if binary == self.config.codex_binary {
                        self.codex_models = models;
                    }
                }
                Update::CodexSkills {
                    cwd,
                    request_id,
                    result,
                } => {
                    if matches!(self.codex_skills.get(&cwd), Some(CodexSkillCatalog::Loading(id)) if *id == request_id)
                    {
                        let catalog = match result {
                            Ok(skills) => CodexSkillCatalog::Ready(
                                skills
                                    .into_iter()
                                    .map(|skill| SlashCommand {
                                        description: skill.description,
                                        name: skill.name.clone(),
                                        argument_hint: None,
                                        aliases: Vec::new(),
                                        kind: commands::CommandKind::CodexSkill(
                                            crate::chat::codex_protocol::SkillInvocation {
                                                name: skill.name,
                                                path: skill.path,
                                            },
                                        ),
                                    })
                                    .collect(),
                            ),
                            Err(error) => CodexSkillCatalog::Failed(error),
                        };
                        self.codex_skills.insert(cwd, catalog);
                    }
                }
                Update::CodexSkillsChanged => {
                    self.codex_skills
                        .retain(|_, catalog| matches!(catalog, CodexSkillCatalog::Loading(_)));
                }
                Update::Mcp(view) => {
                    if self.config.notifications
                        && let Some((body, failed)) =
                            view.as_deref().and_then(crate::ui::mcp_sync_card::feedback)
                    {
                        let lang = self.config.language;
                        let title = if failed {
                            lang.t("Falha ao sincronizar os MCPs", "Could not sync MCPs")
                        } else {
                            lang.t("MCPs sincronizados", "MCPs synced")
                        };
                        crate::alerts::show(
                            &self.toast_app_id,
                            crate::alerts::Alert {
                                title: title.into(),
                                body,
                            },
                        );
                    }
                    self.mcp.on_watched(view);
                }
                Update::AppUpdateState(state) => self.app_update = state,
                Update::UsageStarted(key) => match key.account_id {
                    Some(id) => self.agy_account_usage.entry(id).or_default().loading = true,
                    None => self.usage.entry(key.provider).or_default().loading = true,
                },
                Update::Usage { key, result, at } => {
                    if let Ok(usage) = &result
                        && key.account_id.is_none()
                    {
                        // O rastreador observa sempre (para não acumular avisos velhos), mas só
                        // notifica com a opção ligada.
                        for alert in
                            self.alerts
                                .observe_for(self.config.language, key.provider, usage, at)
                        {
                            if self.config.notifications {
                                crate::alerts::show(&self.toast_app_id, alert);
                            }
                        }
                    }
                    let state = match key.account_id {
                        Some(id) => self.agy_account_usage.entry(id).or_default(),
                        None => self.usage.entry(key.provider).or_default(),
                    };
                    state.loading = false;
                    state.result = Some(result);
                    state.at = Some(at);
                }
                Update::Git { path, result, at } => {
                    if self.changes.project.as_ref() == Some(&path) {
                        match &result {
                            Ok(None) => self.changes.set_not_a_repo(at),
                            Err(e) => self.changes.apply(Err(e.clone()), at),
                            Ok(Some(_)) => {}
                        }
                    }
                    // Se `ahead` caiu a 0 na mesma branch, houve `git push`: agenda consulta de CI.
                    if let Ok(Some(new_st)) = &result
                        && new_st.ahead == 0
                        && let Some(prev_st) = self.git.get(&path).and_then(GitEntry::status)
                        && prev_st.ahead > 0
                        && prev_st.branch == new_st.branch
                        && self.config.is_github_enabled_for(&path)
                    {
                        self.workers
                            .notify_git_push(path.clone(), new_st.branch.clone());
                    }
                    self.git.insert(path, GitEntry { result, at });
                }
                Update::GitChanges { path, result, at } => {
                    if self.changes.project.as_ref() == Some(&path) {
                        self.changes.apply(result, at);
                    }
                }
                Update::GithubStarted(path) => {
                    self.github.entry(path).or_default().loading = true;
                }
                Update::GitPushed { path, result } => {
                    if let Some(push) = self.git_push.get_mut(&path) {
                        if matches!(
                            result,
                            Ok(crate::sources::git::PushOutcome::Published
                                | crate::sources::git::PushOutcome::PublishedWithoutUpstream)
                        ) && self.config.is_github_enabled_for(&path)
                        {
                            self.workers
                                .notify_git_push(path.clone(), Some(push.request.branch.clone()));
                        }
                        push.result = Some(result);
                    }
                    self.refresh_git_remote(path);
                }
                Update::GitRemote { path, review, pull } => {
                    if pull.is_some() {
                        self.workers.refresh_git(path.clone());
                    }
                    let state = self.git_remote.entry(path).or_default();
                    state.loading = false;
                    state.pulling = false;
                    match review {
                        Ok(review) => {
                            state.review = review;
                            state.error = None;
                        }
                        Err(error) => state.error = Some(error),
                    }
                    if let Some(pull) = pull {
                        state.pull_result = Some(pull);
                    }
                }
                Update::Github { path, result, at } => {
                    if let Ok(snap) = &result {
                        let name = projects::project_name(&path);
                        for alert in
                            self.github_alerts
                                .observe_for(self.config.language, &path, &name, snap)
                        {
                            if self.config.notifications {
                                crate::alerts::show(&self.toast_app_id, alert);
                            }
                        }
                    }
                    let state = self.github.entry(path).or_default();
                    state.loading = false;
                    state.result = Some(result);
                    state.at = Some(at);
                }
                Update::Commands {
                    provider,
                    cwd,
                    commands,
                } => {
                    self.cache_commands(provider, cwd, commands);
                }
            }
        }
        if regroup {
            self.regroup();
        }
    }

    pub(super) fn poll_attachments(&mut self, ctx: &egui::Context) {
        let picked: Vec<_> = self.picked_rx.try_iter().collect();
        for (id, files) in picked {
            self.attach(&id, files, Vec::new(), ctx);
        }
        let done: Vec<_> = self.attach_rx.try_iter().collect();
        let mut errors = Vec::new();
        for (seq, result) in done {
            let list = self
                .workspace
                .idle_attachment_lists_mut()
                .chain(self.chats.values_mut().map(|c| &mut c.attachments))
                .find(|l| l.iter().any(|a| a.id == seq));
            // Removido pelo usuário antes de ficar pronto.
            let Some(list) = list else {
                continue;
            };
            match result {
                Ok(prepared) => {
                    self.images
                        .insert_thumb(ctx, prepared.attachment.key, prepared.thumb);
                    if let Some(a) = list.iter_mut().find(|a| a.id == seq) {
                        a.ready = Some(prepared.attachment);
                    }
                }
                Err(e) => {
                    list.retain(|a| a.id != seq);
                    errors.push(e);
                }
            }
        }
        if let Some(e) = errors.pop() {
            self.notice(e);
        }
        if self
            .attach_notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6))
        {
            self.attach_notice = None;
        }
    }

    /// Recebe listagens de arquivos concluídas em segundo plano.
    pub(super) fn poll_file_index(&mut self, ctx: &egui::Context) {
        let done: Vec<_> = self.file_index_rx.try_iter().collect();
        if done.is_empty() {
            return;
        }
        for (dir, files) in done {
            self.file_index.insert(
                dir,
                FileIndexEntry {
                    files: std::sync::Arc::new(files),
                    loading: false,
                    at: Some(Instant::now()),
                },
            );
        }
        ctx.request_repaint();
    }

    /// Garante que a lista de arquivos do projeto `dir` esteja em cache ou sendo carregada em fundo.
    pub fn ensure_project_files(
        &mut self,
        dir: &std::path::Path,
        ctx: &egui::Context,
    ) -> (
        std::sync::Arc<Vec<crate::sources::files::ProjectFile>>,
        bool,
    ) {
        let needs_refresh = match self.file_index.get(dir) {
            None => true,
            Some(entry) => {
                !entry.loading && entry.at.is_some_and(|at| at.elapsed() >= FILE_INDEX_TTL)
            }
        };
        if needs_refresh {
            let prev_files = self
                .file_index
                .get(dir)
                .map(|e| e.files.clone())
                .unwrap_or_default();
            let prev_at = self.file_index.get(dir).and_then(|e| e.at);
            self.file_index.insert(
                dir.to_path_buf(),
                FileIndexEntry {
                    files: prev_files,
                    loading: true,
                    at: prev_at,
                },
            );
            let tx = self.file_index_tx.clone();
            let dir_buf = dir.to_path_buf();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("files".into())
                .spawn(move || {
                    let files = crate::sources::files::list_project_files(&dir_buf);
                    let _ = tx.send((dir_buf, files));
                    ctx.request_repaint();
                });
        }
        let entry = self
            .file_index
            .get(dir)
            .expect("entrada recém-inserida no file_index");
        (entry.files.clone(), entry.loading)
    }

    /// Caminhos com alteração local no Git para desempate no popup `@`, quando disponíveis.
    pub fn changed_files_for(&self, dir: &std::path::Path) -> Option<HashSet<String>> {
        if self.changes.project.as_deref() != Some(dir) {
            return None;
        }
        let data = self.changes.data.as_ref()?;
        Some(data.worktree.iter().map(|f| f.path.clone()).collect())
    }

    /// Recebe logs de falha do CI e URLs resolvidas do GitHub em segundo plano.
    pub(super) fn poll_gh_bridge(&mut self, ctx: &egui::Context) {
        let logs: Vec<_> = self.gh_log_rx.try_iter().collect();
        for item in logs {
            if self.gh_log_loading == Some(item.run_id) {
                self.gh_log_loading = None;
            }
            let prompt = format!(
                "O CI falhou em `{}` na branch `{}` (run #{}). Investigue e corrija:",
                item.workflow, item.branch, item.run_id
            );
            match item.result {
                Ok(log) if !log.trim().is_empty() => {
                    let quote = Quote {
                        text: log,
                        comment: format!("Log do CI: {}", item.url),
                    };
                    self.prefill_chat(item.project, prompt, Some(quote));
                }
                Ok(_) => {
                    self.prefill_chat(item.project, format!("{prompt}\n{}", item.url), None);
                }
                Err(e) => {
                    self.status = Some(format!("Erro ao baixar log do CI: {}", e.message()));
                    self.prefill_chat(item.project, format!("{prompt}\n{}", item.url), None);
                }
            }
        }
        let urls: Vec<_> = self.gh_open_rx.try_iter().collect();
        for res in urls {
            match res {
                Ok(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
                Err(msg) => self.status = Some(msg),
            }
        }
    }

    /// Lê os eventos dos chats, avisa (toast, ponto azul, cotas) e encerra processos parados.
    pub(super) fn poll_chats(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        let idle = Duration::from_secs(self.config.idle_minutes.max(1) * 60);
        let mut toasts: Vec<(String, String)> = Vec::new();
        let mut rate_limits = Vec::new();
        let mut live_usage = Vec::new();
        let mut live_commands: Vec<(Provider, PathBuf, Vec<SlashCommand>)> = Vec::new();
        let mut live_mcp_status = Vec::new();
        let mut agy_turns: Vec<Option<String>> = Vec::new();
        // O agente provavelmente mexeu nos arquivos: relê o Git das pastas destes chats.
        let mut git_turns: Vec<PathBuf> = Vec::new();
        let mut orch_root_turns: Vec<(String, bool)> = Vec::new();
        let mut rekey: Vec<(String, String, Provider)> = Vec::new();
        for (id, chat) in &mut self.chats {
            // Visível: algum painel a mostra e a janela tem o foco.
            let visible = focused && self.workspace.shows(id);
            let provider = chat.provider.label();
            for notice in chat.poll(ctx) {
                let shown = (self.config.notifications, focused);
                if let Some(title) =
                    background_notice_title(self.config.language, shown, provider, &notice)
                {
                    toasts.push((title, chat.id.clone()));
                }
                match notice {
                    Notice::TurnDone { failed } => {
                        git_turns.push(chat.cwd.clone());
                        if self.orch.live.contains_key(id) {
                            orch_root_turns.push((chat.id.clone(), failed));
                        }
                        if chat.provider == Provider::Antigravity {
                            agy_turns.push(chat.agy_account.clone());
                        }
                        if !visible {
                            chat.unseen = true;
                        }
                    }
                    Notice::NeedsApproval(_) => {}
                    Notice::RateLimit(rl) => rate_limits.push(rl),
                    Notice::Usage(provider, usage) => live_usage.push((provider, usage)),
                    Notice::Commands(cmds) => {
                        live_commands.push((chat.provider, chat.cwd.clone(), cmds));
                    }
                    Notice::McpStatus(list) => live_mcp_status.push(list),
                }
            }
            if visible {
                chat.unseen = false;
            }
            chat.reap_idle(idle);
            chat.check_outside();
            if chat.id != *id {
                rekey.push((id.clone(), chat.id.clone(), chat.provider));
            }
        }
        let mut worktree_rekeyed = false;
        for (old_id, new_id, provider) in rekey {
            let old_key = format!("{}:{old_id}", provider.slug());
            if let Some(binding) = self.config.worktree_bindings.remove(&old_key) {
                self.config
                    .worktree_bindings
                    .insert(format!("{}:{new_id}", provider.slug()), binding);
                worktree_rekeyed = true;
            }
            if let Some(chat) = self.chats.remove(&old_id) {
                self.chats.insert(new_id.clone(), chat);
            }
            self.rekey_orchestration(provider, &old_id, &new_id);
            self.workspace
                .rename_conversation(&(provider, old_id), (provider, new_id));
        }
        for (chat_id, failed) in orch_root_turns {
            self.on_orchestration_root_turn_done(&chat_id, failed);
        }
        if worktree_rekeyed {
            self.save_config();
        }
        for account_id in agy_turns {
            self.workers.notify_agy_turn_done(account_id);
        }
        for cwd in git_turns {
            self.workers.refresh_git(cwd);
        }
        if !toasts.is_empty() {
            // No Windows, Informational pisca só a barra e encerra quando a janela ganha foco.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        for (title, id) in toasts {
            let body = self
                .threads
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.title.clone())
                .or_else(|| self.live_chat_title(&id))
                .unwrap_or_else(|| {
                    crate::i18n::common::new_conversation(self.config.language).into()
                });
            crate::alerts::show(&self.toast_app_id, crate::alerts::Alert { title, body });
        }
        for rl in rate_limits {
            self.apply_rate_limit(rl);
        }
        for (provider, usage) in live_usage {
            self.apply_live_usage(provider, usage);
        }
        for (provider, cwd, cmds) in live_commands {
            self.cache_commands(provider, Some(cwd), cmds);
        }
        for list in live_mcp_status {
            self.mcp.apply_live_claude_status(list);
        }
        for name in self
            .mcp_logins
            .poll()
            .into_iter()
            .chain(self.mcp.connected.drain(..))
        {
            self.mcp
                .health_overrides
                .insert(name.clone(), crate::sources::mcp::McpStatus::Connected);
            for chat in self.chats.values_mut() {
                chat.mcp_logged_in(&name);
            }
        }
        // Com chat aberto, um quadro por segundo mantém a checagem de "alterada fora" e a
        // inatividade em dia sem depender do watcher de arquivos.
        if !self.chats.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Atualiza as janelas de 5h e semanal do Claude com o evento de rate limit do chat.
    /// Se a sondagem inicial falhou, cria a visão a partir do evento ao vivo.
    fn apply_rate_limit(&mut self, rl: crate::chat::protocol::RateLimit) {
        if rl.five_hour.is_none() && rl.seven_day.is_none() {
            return;
        }
        let state = self.usage.entry(Provider::Claude).or_default();
        let usage = match &mut state.result {
            Some(Ok(usage)) => {
                crate::model::apply_rate_limit(usage, rl.five_hour, rl.seven_day);
                usage.clone()
            }
            _ => {
                let Some(usage) = crate::model::usage_from_rate_limit(rl.five_hour, rl.seven_day)
                else {
                    return;
                };
                state.result = Some(Ok(usage.clone()));
                usage
            }
        };
        let now = Utc::now();
        state.at = Some(now);
        for alert in self
            .alerts
            .observe_for(self.config.language, Provider::Claude, &usage, now)
        {
            if self.config.notifications {
                crate::alerts::show(&self.toast_app_id, alert);
            }
        }
    }

    fn apply_live_usage(&mut self, provider: Provider, usage: ProviderUsage) {
        let now = Utc::now();
        let state = self.usage.entry(provider).or_default();
        state.result = Some(Ok(usage.clone()));
        state.at = Some(now);
        for alert in self
            .alerts
            .observe_for(self.config.language, provider, &usage, now)
        {
            if self.config.notifications {
                crate::alerts::show(&self.toast_app_id, alert);
            }
        }
    }

    fn cache_commands(
        &mut self,
        provider: Provider,
        cwd: Option<PathBuf>,
        cmds: Vec<SlashCommand>,
    ) {
        if provider == Provider::Opencode {
            // Os comandos e skills são específicos da pasta da sessão.
            self.command_cache.insert((provider, cwd), cmds);
            return;
        }
        if cmds.is_empty() {
            return;
        }
        if let Some(dir) = cwd {
            self.command_cache
                .insert((provider, Some(dir)), cmds.clone());
            self.command_cache.entry((provider, None)).or_insert(cmds);
        } else {
            self.command_cache.insert((provider, None), cmds);
        }
    }

    pub(crate) fn request_codex_skills(&mut self, cwd: &std::path::Path, retry: bool) {
        match self.codex_skills.get(cwd) {
            None => {}
            Some(CodexSkillCatalog::Failed(_)) if retry => {}
            _ => return,
        }
        self.codex_skills_request_id += 1;
        let id = self.codex_skills_request_id;
        self.codex_skills
            .insert(cwd.to_owned(), CodexSkillCatalog::Loading(id));
        self.workers.load_codex_skills(cwd.to_owned(), id);
    }

    /// Comandos `/` e skills disponíveis para a conversa atual: prioriza a lista viva da sessão,
    /// depois o cache do harness/probe (mesclado com skills do projeto) e, por fim, o scan local.
    pub(crate) fn commands_for(
        &mut self,
        id: &str,
        provider: Provider,
        cwd: Option<&std::path::Path>,
    ) -> Vec<SlashCommand> {
        if provider == Provider::Codex {
            let mut commands = commands::local_commands_for(self.config.language, provider, None);
            if let Some(cwd) = cwd {
                self.request_codex_skills(cwd, false);
                if let Some(CodexSkillCatalog::Ready(skills)) = self.codex_skills.get(cwd) {
                    commands.extend_from_slice(skills);
                }
            }
            return commands;
        }

        if let Some(chat) = self.chats.get(id) {
            let live = chat.available_commands();
            if !live.is_empty() {
                return live.to_vec();
            }
        }
        let cwd_key = cwd.map(std::path::Path::to_path_buf);
        if let Some(cached) = self.command_cache.get(&(provider, cwd_key.clone())) {
            return cached.clone();
        }
        if let Some(global) = self.command_cache.get(&(provider, None)).cloned() {
            let merged = commands::merge_project_skills(provider, &global, cwd);
            if let Some(dir) = cwd_key {
                self.command_cache
                    .insert((provider, Some(dir)), merged.clone());
            }
            return merged;
        }
        self.local_command_cache
            .entry((provider, cwd_key))
            .or_insert_with(|| commands::local_commands_for(self.config.language, provider, cwd))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_update(
        opencode: Result<Vec<crate::model::Thread>, crate::sources::SourceError>,
    ) -> Update {
        Update::Threads {
            claude: vec![],
            claude_costs: vec![],
            other_tokens: vec![],
            antigravity: Ok(vec![]),
            codex: Ok(vec![]),
            opencode,
        }
    }

    #[test]
    fn opencode_preserva_lista_em_erro_e_limpa_quando_removido() {
        let ctx = egui::Context::default();
        let (workers, tx) = crate::worker::Workers::with_test_updates();
        let mut config = crate::config::Config::default();
        let dir = PathBuf::from("D:/projeto-teste");
        config.add_project(&dir);
        let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
        let thread = crate::model::Thread {
            id: "exemplo".into(),
            provider: Provider::Opencode,
            cwd: dir,
            account_id: None,
            title: "Sessão".into(),
            model: None,
            cost_usd: None,
            work_dir: None,
            created_at: None,
            last_activity: Utc::now(),
        };
        tx.send(session_update(Ok(vec![thread.clone()]))).unwrap();
        app.drain_updates();
        assert!(app.views.iter().any(|v| v.threads.contains(&thread)));
        app.set_selected(Some((Provider::Opencode, thread.id.clone())));
        tx.send(session_update(Err(crate::sources::SourceError::new(
            "ocupado",
        ))))
        .unwrap();
        app.drain_updates();
        assert_eq!(app.selected_thread(), Some(&thread));
        assert!(app.opencode_error.is_some());
        tx.send(session_update(Ok(vec![]))).unwrap();
        app.drain_updates();
        assert!(app.selected_thread().is_none());
        assert!(app.opencode_error.is_none());
    }

    #[test]
    #[ignore = "abre uma conversa real do OpenCode somente para leitura"]
    fn dados_reais_opencode_painel() {
        let ctx = egui::Context::default();
        let (workers, tx) = crate::worker::Workers::with_test_updates();
        let path = crate::sources::opencode_sessions::db_path().unwrap();
        let list = crate::sources::opencode_sessions::read_db(&path).unwrap();
        let Some(first) = list.first() else {
            return;
        };
        let mut config = crate::config::Config::default();
        config.add_project(&first.cwd);
        let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
        let id = first.id.clone();
        tx.send(session_update(Ok(list))).unwrap();
        app.drain_updates();
        app.set_selected(Some((Provider::Opencode, id.clone())));
        let start = Instant::now();
        loop {
            let mut frame = ctx.run_ui(Default::default(), |ui| app.draw_pane(ui, &ctx));
            frame.textures_delta.clear();
            let panel = app.workspace.focused().transcript.as_ref().unwrap();
            if let Some(items) = &panel.items {
                assert!(items.as_ref().is_ok_and(|v| !v.is_empty()));
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.chats.contains_key(&id));
    }

    #[test]
    fn avisa_em_segundo_plano_em_conclusao_erro_ou_aprovacao() {
        use crate::chat::request::RequestKind;
        use crate::i18n::Language::{En, PtBr};
        for (lang, notice, expected) in [
            (PtBr, Notice::TurnDone { failed: false }, "Claude terminou"),
            (
                PtBr,
                Notice::TurnDone { failed: true },
                "Claude parou com erro",
            ),
            (
                PtBr,
                Notice::NeedsApproval(RequestKind::Permission),
                "Claude pede aprovação",
            ),
            (En, Notice::TurnDone { failed: false }, "Claude finished"),
            (
                En,
                Notice::NeedsApproval(RequestKind::Plan("x".into())),
                "Claude proposes a plan",
            ),
        ] {
            let title = |shown| background_notice_title(lang, shown, "Claude", &notice);
            assert_eq!(title((true, false)).as_deref(), Some(expected));
            assert_eq!(title((true, true)), None);
            assert_eq!(title((false, false)), None);
        }
        assert_eq!(
            background_notice_title(PtBr, (true, false), "Claude", &Notice::Commands(Vec::new())),
            None
        );
    }
}
