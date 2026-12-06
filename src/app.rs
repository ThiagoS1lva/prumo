//! Estado do app e o loop de desenho. Os painéis ficam em `ui/`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use eframe::egui;

use crate::chat::attachment::{self, PendingAttachment, Prepared};
use crate::chat::session::{ChatSession, Notice, Outgoing, Quote, SlashCommand};
use crate::config::Config;
use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::projects::{self, ProjectView, Suggestion};
use crate::sources::{SourceError, commands};
use crate::worker::{Update, Workers};

/// Resultado assíncrono da busca de `gh run view <id> --log-failed` para "Corrigir no chat".
struct GhLogResult {
    project: PathBuf,
    run_id: u64,
    workflow: String,
    branch: String,
    url: String,
    result: Result<String, crate::sources::github::GithubError>,
}

/// Popover flutuante de "Citar" aberto logo abaixo de um trecho selecionado na conversa.
pub struct PendingQuote {
    pub chat_id: String,
    pub text: String,
    pub comment: String,
    pub pos: egui::Pos2,
    pub just_opened: bool,
}

#[derive(Default)]
pub struct UsageState {
    pub loading: bool,
    pub result: Option<Result<ProviderUsage, SourceError>>,
    pub at: Option<DateTime<Utc>>,
}

#[derive(Default)]
pub struct GithubState {
    pub loading: bool,
    pub result:
        Option<Result<crate::sources::github::GithubSnapshot, crate::sources::github::GithubError>>,
    pub at: Option<DateTime<Utc>>,
}

/// Ações disparadas pela UI e aplicadas depois do desenho, para não brigar com o borrow do estado.
pub enum Action {
    ToggleCollapse(usize),
    RemoveProject(usize),
    MoveProject(usize, isize),
    ResetProjectOrder,
    IgnoreSuggestion(PathBuf),
    RestoreSuggestions,
    AddProject(PathBuf),
    PickProjectFolder,
    ToggleShowMore(PathBuf),
    ToggleShowArchived(PathBuf),
    TogglePin(String),
    ToggleArchive(String),
    Select(Provider, String),
    /// Seleção múltipla por intervalo (Shift+Click) dentro de um projeto.
    RangeSelect(PathBuf, Vec<String>, String),
    /// Alterna uma conversa na seleção múltipla (Ctrl+Click) dentro de um projeto.
    ToggleMultiSelect(PathBuf, String),
    ClearMultiSelect,
    RequestDeleteThreads(Vec<String>),
    ConfirmDeleteThreads,
    CancelDeleteThreads,
    /// Chat novo na pasta do projeto, com o provider escolhido.
    NewChat(Provider, PathBuf),
    /// Troca o provider de uma conversa nova ainda sem mensagens.
    SwitchNewChatProvider(String, Provider),
    /// Seleciona provider + modelo (em conversa nova pode trocar de provider).
    PickChatModel(String, Provider, Option<String>),
    /// Favorita ou desfavorita um modelo (`"provider:model_id"`).
    ToggleFavoriteModel(String),
    /// Envia o rascunho do chat (ou cria a sessão a partir da transcrição).
    SendChat(String),
    AddQuote(String, Quote),
    RemoveQuote(String, usize),
    /// Arquivos soltos na conversa ou escolhidos no seletor.
    AttachFiles(String, Vec<PathBuf>),
    /// Imagem colada com Ctrl+V.
    AttachPasted(String, Arc<egui::ColorImage>),
    RemoveAttachment(String, u64),
    /// Abre o seletor de imagens (numa thread, para a janela continuar desenhando).
    PickImages(String),
    Interrupt(String),
    AnswerApproval(String, usize, crate::chat::session::Answer),
    SetupCodexSandbox(String),
    CancelQueued(String, usize),
    RetrySend(String),
    DiscardSend(String),
    SetChatMode(String, String),
    SetChatModelEffort(String, Option<String>, Option<String>),
    SetIdleMinutes(u64),
    SetDefaultModel(Option<String>),
    SetDefaultEffort(Option<String>),
    SetDefaultMode(String),
    SetAgyDefaultModel(Option<String>),
    SetAgyDefaultEffort(Option<String>),
    SetAgyDefaultMode(String),
    SetCodexBinary(Option<PathBuf>),
    SetCodexDefaultModel(Option<String>),
    SetCodexDefaultEffort(Option<String>),
    SetCodexDefaultMode(String),
    ConfirmClose,
    CancelClose,
    /// Descarta o chat e relê a conversa do arquivo (mudou fora do Prumo).
    ReloadChat(String),
    IgnoreOutsideChange(String),
    OpenFolder(PathBuf),
    /// Abre ou fecha o painel "Alterações" (`None`: projeto da conversa selecionada).
    ToggleChanges(Option<PathBuf>),
    /// Abre o painel "Alterações" no projeto (sem alternar).
    OpenChanges(PathBuf),
    CloseChanges,
    /// Relê o Git do projeto agora.
    RefreshGit(PathBuf),
    /// Relê PR e CI do projeto agora (botão "Atualizar" no card do GitHub).
    RefreshGithub(PathBuf),
    ToggleGithubEnabled,
    SetGithubRefreshMinutes(u64),
    ToggleProjectGithub(PathBuf),
    /// Busca `gh run view <id> --log-failed` em thread e insere no compositor (nunca envia sozinho).
    FixCiInChat {
        project: PathBuf,
        run_id: u64,
        workflow: String,
        branch: String,
        url: String,
    },
    /// Abre o repositório do projeto no GitHub pelo navegador.
    OpenGithubRepo(PathBuf),
    /// Abre uma conversa nova no projeto preenchida com o contexto de uma issue (não envia sozinho).
    StartIssueChat {
        project: PathBuf,
        prompt: String,
        quote: Option<Quote>,
    },
    /// Leva texto e/ou citação ao compositor da conversa selecionada, se for do projeto, ou de
    /// uma conversa nova nele. Nunca envia sozinho.
    PrefillChat(PathBuf, String, Option<Quote>),
    RefreshUsage,
    ToggleNotifications,
    ToggleShowThinking,
    SetRefreshMinutes(u64),
    /// Abre as configurações; `None` volta à última página vista.
    OpenSettings(Option<crate::ui::settings::SettingsPage>),
    CloseSettings,
    ToggleProjectClaudeMcp(PathBuf, String),
    ToggleProjectAgyMcp(PathBuf, String),
    ToggleGlobalAgyMcp(String, bool),
    TestNotification,
    CheckAppUpdate,
    DownloadAppUpdate,
    ApplyUpdate,
}

/// Última leitura do Git de um projeto.
pub struct GitEntry {
    /// `Ok(None)`: a pasta não é um repositório Git.
    pub result: Result<Option<crate::sources::git::GitStatus>, SourceError>,
    pub at: chrono::DateTime<chrono::Utc>,
}

impl GitEntry {
    pub fn status(&self) -> Option<&crate::sources::git::GitStatus> {
        self.result.as_ref().ok().and_then(Option::as_ref)
    }
}

/// Entrada do cache em memória de arquivos do projeto para menções `@`.
pub struct FileIndexEntry {
    pub files: std::sync::Arc<Vec<crate::sources::files::ProjectFile>>,
    pub loading: bool,
    pub at: Option<Instant>,
}

const FILE_INDEX_TTL: Duration = Duration::from_secs(30);

pub(crate) enum CodexSkillCatalog {
    Loading(u64),
    Ready(Vec<SlashCommand>),
    Failed(String),
}

pub struct PrumoApp {
    pub config: Config,
    workers: Workers,
    pub threads: Vec<Thread>,
    pub claude_costs: Vec<CostEvent>,
    pub antigravity_error: Option<SourceError>,
    pub codex_error: Option<SourceError>,
    pub(crate) codex_models: Vec<crate::chat::codex_protocol::ModelInfo>,
    pub threads_loaded: bool,
    pub views: Vec<ProjectView>,
    pub suggestions: Vec<Suggestion>,
    pub usage: HashMap<Provider, UsageState>,
    /// Estado do Git local por pasta de projeto (`config.projects[].path`).
    pub git: HashMap<PathBuf, GitEntry>,
    /// Estado do GitHub (PR e CI) por pasta de projeto.
    pub github: HashMap<PathBuf, GithubState>,
    pub selected: Option<(Provider, String)>,
    /// Chaves (`Thread::key`) selecionadas em massa dentro de um projeto (Shift+Click / Ctrl+Click).
    pub multi_selected: HashSet<String>,
    /// Última conversa clicada no projeto, usada como âncora do Shift+Click.
    pub multi_anchor: Option<(PathBuf, String)>,
    /// Chaves aguardando confirmação de exclusão.
    pub confirm_delete: Option<Vec<String>>,
    pub show_more: HashSet<PathBuf>,
    pub show_archived: HashSet<PathBuf>,
    /// Texto da busca na sidebar.
    pub search: String,
    pub status: Option<String>,
    pub actions: Vec<Action>,
    pub app_update: crate::updater::State,
    /// Transcrição da conversa do Claude selecionada.
    pub transcript: Option<crate::transcript::Transcript>,
    pub markdown: egui_commonmark::CommonMarkCache,
    /// Alturas medidas dos itens da transcrição (pula os fora da tela) e Markdown já formatado.
    pub transcript_layout: crate::ui::transcript::TranscriptLayout,
    pub settings_open: bool,
    pub settings_page: crate::ui::settings::SettingsPage,
    pub show_sidebar: bool,
    /// Conteúdo do painel lateral da direita (um por vez).
    pub side_pane: Option<crate::ui::side_pane::SidePane>,
    /// `(changes.open, md_viewer.open)` no quadro anterior, para o painel seguir os dois.
    files_open_before: (bool, bool),
    /// Rascunho do compositor de uma conversa sem chat aberto.
    pub draft: String,
    pub(crate) draft_skill: Option<(String, crate::chat::codex_protocol::SkillInvocation)>,
    /// Citações anexadas quando a conversa ainda não tem `ChatSession`.
    pub quotes: Vec<Quote>,
    /// Imagens anexadas quando a conversa ainda não tem `ChatSession`.
    pub attachments: Vec<PendingAttachment>,
    /// Texturas das imagens do chat (miniaturas e visualizador).
    pub images: crate::ui::images::ImageCache,
    /// Aviso do compositor sobre anexos (formato recusado, limite), some sozinho.
    pub attach_notice: Option<(String, Instant)>,
    attach_seq: u64,
    attach_tx: crossbeam_channel::Sender<(u64, Result<Prepared, String>)>,
    attach_rx: crossbeam_channel::Receiver<(u64, Result<Prepared, String>)>,
    picked_tx: crossbeam_channel::Sender<(String, Vec<PathBuf>)>,
    picked_rx: crossbeam_channel::Receiver<(String, Vec<PathBuf>)>,
    gh_log_tx: crossbeam_channel::Sender<GhLogResult>,
    gh_log_rx: crossbeam_channel::Receiver<GhLogResult>,
    /// Run do Actions cujo log de falha está sendo baixado para "Corrigir no chat".
    pub gh_log_loading: Option<u64>,
    gh_open_tx: crossbeam_channel::Sender<Result<String, String>>,
    gh_open_rx: crossbeam_channel::Receiver<Result<String, String>>,
    /// Popover flutuante de "Citar" para texto selecionado na transcrição.
    pub pending_quote: Option<PendingQuote>,
    /// Área da transcrição no quadro atual (filtra seleções fora da conversa).
    pub transcript_rect: Option<egui::Rect>,
    /// Seleção de texto capturada no `on_end_pass` (após `LabelSelectionState`).
    pub settled_selection: SelectionSink,
    /// Estado da busca e aba ativa no seletor unificado de modelo/esforço.
    pub picker_search: String,
    /// Estado do popup de autocomplete `/` no compositor.
    pub slash_menu: crate::ui::composer::SlashMenuState,
    pub(crate) open_codex_skills: Option<String>,
    pub(crate) open_chat_model_picker: Option<String>,
    pub(crate) codex_skills: HashMap<PathBuf, CodexSkillCatalog>,
    codex_skills_request_id: u64,
    /// Estado do popup de autocomplete `@` no compositor.
    pub mention_menu: crate::ui::composer::MentionMenuState,
    /// Cache em memória de arquivos por pasta do projeto (para menções `@`).
    file_index: HashMap<PathBuf, FileIndexEntry>,
    file_index_tx: crossbeam_channel::Sender<(PathBuf, Vec<crate::sources::files::ProjectFile>)>,
    file_index_rx: crossbeam_channel::Receiver<(PathBuf, Vec<crate::sources::files::ProjectFile>)>,
    /// Painel lateral direito de leitura de arquivos Markdown (`.md`).
    pub md_viewer: crate::ui::md_viewer::MdViewerState,
    /// Estado do gerenciador de MCPs (seção em Cotas + modal completo).
    pub mcp: crate::ui::mcp_page::McpUiState,
    /// Conta do Claude na página de configurações (`claude auth`).
    pub account: crate::ui::account::AccountState,
    pub codex_account: crate::ui::codex_account::CodexAccountState,
    /// Painel lateral "Alterações" (arquivos alterados e diffs do Git).
    pub changes: crate::ui::changes_panel::ChangesState,
    pub(crate) terminal_panel: crate::ui::terminal_panel::TerminalPanel,
    /// Cache de comandos `/` recebidos ao vivo dos harnesses ou do probe, por `(provider, cwd)`.
    command_cache: HashMap<(Provider, Option<PathBuf>), Vec<SlashCommand>>,
    /// Cache preguiçoso da varredura local de skills em disco (evita I/O a cada frame).
    local_command_cache: HashMap<(Provider, Option<PathBuf>), Vec<SlashCommand>>,
    /// Conversas com chat aberto, pelo ID da sessão.
    pub chats: HashMap<String, ChatSession>,
    /// Pedido de fechar com conversas ou terminais abertos, esperando confirmação.
    pub confirm_close: bool,
    allow_close: bool,
    ignored_dirs: Vec<PathBuf>,
    alerts: crate::alerts::AlertTracker,
    github_alerts: crate::alerts::GithubAlertTracker,
    last_focused: Option<bool>,
    last_gh_active: Option<(Option<PathBuf>, Option<String>, bool)>,
    toast_app_id: String,
}

impl PrumoApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = Config::load();
        let probe_dir = crate::config::probe_dir();
        let workers = Workers::start(
            cc.egui_ctx.clone(),
            config.refresh_minutes,
            config.codex_binary.clone(),
            config.github_enabled,
            config.github_refresh_minutes,
            probe_dir.clone(),
        );
        Self::with_workers(&cc.egui_ctx, config, probe_dir, workers)
    }

    fn with_workers(
        ctx: &egui::Context,
        config: Config,
        probe_dir: PathBuf,
        workers: Workers,
    ) -> Self {
        ctx.set_theme(egui::Theme::Dark);
        egui_extras::install_image_loaders(ctx);
        crate::ui::style::apply(ctx);

        // Registra um plugin próprio via `add_plugin` (após os built-ins como
        // `LabelSelectionState`), pois `ctx.on_end_pass` usa `CallbackPlugin` que roda ANTES
        // do `LabelSelectionState` e não enxergava `OutputCommand::TextSelectionSettled`.
        let settled_selection: SelectionSink = std::sync::Arc::new(std::sync::Mutex::new(None));
        ctx.add_plugin(QuoteSelectionPlugin::new(settled_selection.clone()));

        let ignored_dirs = vec![probe_dir.clone(), std::env::temp_dir()];
        let account = crate::ui::account::AccountState::new(probe_dir);
        let (attach_tx, attach_rx) = crossbeam_channel::unbounded();
        let (picked_tx, picked_rx) = crossbeam_channel::unbounded();
        let (gh_log_tx, gh_log_rx) = crossbeam_channel::unbounded();
        let (gh_open_tx, gh_open_rx) = crossbeam_channel::unbounded();
        let (file_index_tx, file_index_rx) = crossbeam_channel::unbounded();
        Self {
            config,
            workers,
            threads: Vec::new(),
            claude_costs: Vec::new(),
            antigravity_error: None,
            codex_error: None,
            codex_models: Vec::new(),
            threads_loaded: false,
            views: Vec::new(),
            suggestions: Vec::new(),
            usage: HashMap::new(),
            git: HashMap::new(),
            github: HashMap::new(),
            selected: None,
            multi_selected: HashSet::new(),
            multi_anchor: None,
            confirm_delete: None,
            show_more: HashSet::new(),
            show_archived: HashSet::new(),
            search: String::new(),
            status: None,
            actions: Vec::new(),
            app_update: crate::updater::State::Checking,
            transcript: None,
            markdown: crate::ui::style::markdown_cache(),
            transcript_layout: Default::default(),
            settings_open: false,
            settings_page: Default::default(),
            show_sidebar: true,
            side_pane: None,
            files_open_before: (false, false),
            draft: String::new(),
            draft_skill: None,
            quotes: Vec::new(),
            attachments: Vec::new(),
            images: Default::default(),
            attach_notice: None,
            attach_seq: 0,
            attach_tx,
            attach_rx,
            picked_tx,
            picked_rx,
            gh_log_tx,
            gh_log_rx,
            gh_log_loading: None,
            gh_open_tx,
            gh_open_rx,
            pending_quote: None,
            transcript_rect: None,
            settled_selection,
            picker_search: String::new(),
            slash_menu: Default::default(),
            open_codex_skills: None,
            open_chat_model_picker: None,
            codex_skills: HashMap::new(),
            codex_skills_request_id: 0,
            mention_menu: Default::default(),
            file_index: HashMap::new(),
            file_index_tx,
            file_index_rx,
            md_viewer: Default::default(),
            mcp: Default::default(),
            account,
            codex_account: Default::default(),
            changes: Default::default(),
            terminal_panel: Default::default(),
            command_cache: HashMap::new(),
            local_command_cache: HashMap::new(),
            chats: HashMap::new(),
            confirm_close: false,
            allow_close: false,
            ignored_dirs,
            alerts: Default::default(),
            github_alerts: Default::default(),
            last_focused: None,
            last_gh_active: None,
            toast_app_id: crate::updater::toast_app_id(),
        }
    }

    pub fn selected_thread(&self) -> Option<&Thread> {
        let (provider, id) = self.selected.as_ref()?;
        self.threads
            .iter()
            .find(|t| t.provider == *provider && &t.id == id)
    }

    fn drain_updates(&mut self) {
        let mut regroup = false;
        while let Ok(update) = self.workers.updates.try_recv() {
            match update {
                Update::Threads {
                    claude,
                    claude_costs,
                    antigravity,
                    codex,
                } => {
                    let previous_codex: Vec<_> = self
                        .threads
                        .iter()
                        .filter(|thread| thread.provider == Provider::Codex)
                        .cloned()
                        .collect();
                    self.threads = claude;
                    self.claude_costs = claude_costs;
                    match antigravity {
                        Ok(list) => {
                            self.threads.extend(list);
                            self.antigravity_error = None;
                        }
                        Err(e) => self.antigravity_error = Some(e),
                    }
                    match codex {
                        Ok(list) => {
                            self.threads.extend(list);
                            self.codex_error = None;
                        }
                        Err(error) => {
                            self.threads.extend(previous_codex);
                            self.codex_error = Some(error);
                        }
                    }
                    self.threads_loaded = true;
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
                        let title = if failed {
                            "Falha ao sincronizar os MCPs"
                        } else {
                            "MCPs sincronizados"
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
                Update::UsageStarted(provider) => {
                    self.usage.entry(provider).or_default().loading = true;
                }
                Update::Usage {
                    provider,
                    result,
                    at,
                } => {
                    if let Ok(usage) = &result {
                        // O rastreador observa sempre (para não acumular avisos velhos), mas só
                        // notifica com a opção ligada.
                        for alert in self.alerts.observe(provider, usage, at) {
                            if self.config.notifications {
                                crate::alerts::show(&self.toast_app_id, alert);
                            }
                        }
                    }
                    let state = self.usage.entry(provider).or_default();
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
                Update::Github { path, result, at } => {
                    if let Ok(snap) = &result {
                        let name = projects::project_name(&path);
                        for alert in self.github_alerts.observe(&path, &name, snap) {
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

    fn regroup(&mut self) {
        self.workers.set_git_projects(
            self.config
                .projects
                .iter()
                .map(|p| p.path.clone())
                .collect(),
        );
        let deleted: HashSet<&str> = self.config.deleted.iter().map(String::as_str).collect();
        let active: Vec<Thread> = self
            .threads
            .iter()
            .filter(|t| !deleted.contains(t.key().as_str()))
            .cloned()
            .collect();
        self.views = projects::group(
            &self.config.projects,
            &active,
            self.config.manual_project_order,
        );
        let ignored: Vec<PathBuf> = self
            .ignored_dirs
            .iter()
            .chain(&self.config.ignored_suggestions)
            .cloned()
            .collect();
        self.suggestions =
            projects::suggestions(&self.config.projects, &active, &ignored, |p| p.is_dir());
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.status = Some(format!("Não foi possível salvar a configuração: {e}"));
        }
        self.regroup();
    }

    /// Envia o rascunho da conversa. Sem chat aberto, cria a sessão com o histórico já lido.
    fn send_chat(&mut self, id: &str, ctx: &egui::Context) {
        let draft_raw = match self.chats.get(id) {
            Some(c) => c.draft.clone(),
            None => self.draft.clone(),
        };
        let trimmed = draft_raw.trim();
        let (command, arguments) = trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, ""));
        if command == "/artifact" {
            let filter = Some(arguments.trim()).filter(|arg| !arg.is_empty());
            if let Some(c) = self.chats.get_mut(id) {
                c.draft.clear();
                c.draft_skill = None;
            } else {
                self.draft.clear();
                self.draft_skill = None;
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
                self.status = Some("Esta conversa ainda não tem artefatos .md.".into());
                return;
            }
            self.bring_markdown_to_front();
            ctx.request_repaint();
            return;
        }

        self.ensure_chat(id);
        if let Some(chat) = self.chats.get_mut(id) {
            if chat.provider == Provider::Codex {
                use crate::chat::backend::CodexAction;
                if matches!(command, "/skills" | "/model" | "/compact" | "/review")
                    && !arguments.trim().is_empty()
                {
                    chat.error = Some(format!("Use {command} sem argumentos."));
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
            if chat.attachments.iter().any(|a| a.ready.is_none()) {
                return;
            }
            let draft = crate::ui::composer::normalize_bullets_to_markdown(&std::mem::take(
                &mut chat.draft,
            ));
            let quotes = std::mem::take(&mut chat.quotes);
            let images = std::mem::take(&mut chat.attachments)
                .into_iter()
                .filter_map(|a| a.ready)
                .collect();
            let skill = chat
                .draft_skill
                .take()
                .filter(|skill| skill.matches_draft(&draft));
            let text = Quote::compose(&quotes, &draft);
            chat.send(
                Outgoing {
                    text,
                    images,
                    skill,
                },
                ctx,
            );
        }
    }

    /// Lista de anexos do compositor da conversa (da sessão, ou do app sem chat aberto).
    pub(crate) fn attachments_of(&self, id: &str) -> &[PendingAttachment] {
        match self.chats.get(id) {
            Some(c) => &c.attachments,
            None => &self.attachments,
        }
    }

    fn attachments_mut(&mut self, id: &str) -> &mut Vec<PendingAttachment> {
        match self.chats.get_mut(id) {
            Some(c) => &mut c.attachments,
            None => &mut self.attachments,
        }
    }

    fn notice(&mut self, text: impl Into<String>) {
        self.attach_notice = Some((text.into(), Instant::now()));
    }

    /// Começa a preparar as imagens numa thread cada; a miniatura aparece quando ficar pronta.
    fn attach(
        &mut self,
        id: &str,
        files: Vec<PathBuf>,
        pasted: Vec<Arc<egui::ColorImage>>,
        ctx: &egui::Context,
    ) {
        if !self.chats.get(id).is_none_or(|c| c.supports_images()) {
            self.notice("Este modelo não aceita imagens");
            return;
        }
        let mut refused = Vec::new();
        let mut jobs: Vec<Box<dyn FnOnce() -> Result<Prepared, String> + Send>> = Vec::new();
        for path in files {
            if attachment::has_image_extension(&path) {
                jobs.push(Box::new(move || attachment::prepare_file(&path)));
            } else {
                refused.push(
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
        }
        for image in pasted {
            jobs.push(Box::new(move || attachment::prepare_color_image(&image)));
        }
        let room = attachment::MAX_PER_MESSAGE.saturating_sub(self.attachments_of(id).len());
        let over = jobs.len() > room;
        for job in jobs.into_iter().take(room) {
            self.attach_seq += 1;
            let seq = self.attach_seq;
            self.attachments_mut(id).push(PendingAttachment {
                id: seq,
                ready: None,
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
        if over {
            self.notice(format!(
                "Até {} imagens por mensagem",
                attachment::MAX_PER_MESSAGE
            ));
        } else if !refused.is_empty() {
            self.notice(format!(
                "{}: formato não suportado (use PNG, JPEG, GIF ou WebP)",
                refused.join(", ")
            ));
        }
    }

    /// Recebe as imagens preparadas e os arquivos escolhidos no seletor.
    fn poll_attachments(&mut self, ctx: &egui::Context) {
        let picked: Vec<_> = self.picked_rx.try_iter().collect();
        for (id, files) in picked {
            self.attach(&id, files, Vec::new(), ctx);
        }
        let done: Vec<_> = self.attach_rx.try_iter().collect();
        let mut errors = Vec::new();
        for (seq, result) in done {
            let list = std::iter::once(&mut self.attachments)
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
    fn poll_file_index(&mut self, ctx: &egui::Context) {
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
    fn poll_gh_bridge(&mut self, ctx: &egui::Context) {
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

    fn active_cwd(&self, id: &str) -> Option<PathBuf> {
        self.chats.get(id).map(|c| c.cwd.clone()).or_else(|| {
            self.threads
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.cwd.clone())
        })
    }

    /// Estado agregado do CI do projeto ativo, para o ponto colorido na barra de título.
    pub(crate) fn active_ci_state(&self) -> Option<crate::sources::github::CiState> {
        let project = self.current_project()?;
        if !self.config.is_github_enabled_for(&project) {
            return None;
        }
        self.github
            .get(&project)?
            .result
            .as_ref()?
            .as_ref()
            .ok()?
            .ci_state()
    }

    /// Mantém o worker do GitHub sincronizado com o projeto ativo, branch e foco da janela.
    fn sync_github_worker(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.last_focused != Some(focused) {
            self.last_focused = Some(focused);
            self.workers.set_github_focused(focused);
        }
        let project = self.current_project();
        let (branch, enabled) = match &project {
            Some(p) => {
                let b = self
                    .git
                    .get(p)
                    .and_then(GitEntry::status)
                    .and_then(|s| s.branch.clone());
                (b, self.config.is_github_enabled_for(p))
            }
            None => (None, false),
        };
        let key = (project, branch, enabled);
        if self.last_gh_active.as_ref() != Some(&key) {
            self.workers
                .set_github_active(key.0.clone(), key.1.clone(), key.2);
            self.last_gh_active = Some(key);
        }
    }

    /// Intercepta cliques em links `.md` na transcrição para abrir no leitor lateral interno
    /// em vez de disparar o aplicativo externo do sistema.
    fn intercept_markdown_links(&mut self, ctx: &egui::Context) {
        let active_id = self.selected.as_ref().map(|(_, id)| id.clone());
        let active_cwd = active_id.as_deref().and_then(|id| self.active_cwd(id));
        let mut open_md: Option<PathBuf> = None;
        ctx.output_mut(|o| {
            o.commands.retain(|cmd| {
                if let egui::OutputCommand::OpenUrl(open) = cmd
                    && let Some(path) = crate::ui::md_viewer::resolve_markdown_url(
                        &open.url,
                        active_cwd.as_deref(),
                        active_id.as_deref(),
                    )
                {
                    open_md = Some(path);
                    return false;
                }
                true
            });
        });
        if let Some(path) = open_md {
            self.md_viewer.open_file(path);
            self.bring_markdown_to_front();
            ctx.request_repaint();
        }
    }

    fn bring_markdown_to_front(&mut self) {
        self.changes.show_markdown = true;
        self.side_pane = Some(crate::ui::side_pane::SidePane::Files);
    }

    /// Abre a sessão de chat de uma conversa existente (sem processo ainda), com o histórico
    /// já lido e o rascunho do compositor.
    fn apply_project_mcp(&self, session: &mut ChatSession) {
        if let Some(proj) = self.config.find_project(&session.cwd) {
            session.mcp_disabled = proj.mcp_disabled.clone();
            session.mcp_enabled = proj.mcp_enabled.clone();
        }
    }

    fn ensure_chat(&mut self, id: &str) {
        if !self.chats.contains_key(id) {
            let Some(thread) = self.threads.iter().find(|t| t.id == id).cloned() else {
                return;
            };
            let history = self
                .transcript
                .as_ref()
                .filter(|t| t.id == id)
                .and_then(|t| t.items.as_ref())
                .and_then(|r| r.as_ref().ok())
                .map(|items| items.as_ref().clone())
                .unwrap_or_default();
            let mut session = match thread.provider {
                Provider::Claude => ChatSession::new_claude(
                    id.to_string(),
                    thread.cwd.clone(),
                    false,
                    history,
                    self.config.model.clone(),
                    self.config.effort.clone(),
                    self.config.permission_mode.clone(),
                ),
                Provider::Codex => ChatSession::new_codex(
                    id.to_string(),
                    thread.cwd.clone(),
                    false,
                    history,
                    thread.model.clone().or(self.config.codex_model.clone()),
                    self.config.codex_effort.clone(),
                    self.config.codex_permission_mode.clone(),
                    self.config.codex_binary.clone(),
                ),
                Provider::Antigravity => ChatSession::new_antigravity(
                    id.to_string(),
                    thread.cwd.clone(),
                    false,
                    self.config.agy_model.clone(),
                    self.config.agy_effort.clone(),
                    self.config.agy_permission_mode.clone(),
                ),
            };
            self.apply_project_mcp(&mut session);
            session.draft = std::mem::take(&mut self.draft);
            if let Some((key, skill)) = self.draft_skill.take()
                && key == id
                && session.provider == Provider::Codex
            {
                session.draft_skill = Some(skill);
            }
            session.quotes = std::mem::take(&mut self.quotes);
            session.attachments = std::mem::take(&mut self.attachments);
            self.chats.insert(id.to_string(), session);
        }
    }

    /// Abre uma conversa nova (ainda sem sessão do provider) no projeto e a seleciona.
    fn new_chat(&mut self, provider: Provider, cwd: PathBuf) -> String {
        self.md_viewer.close();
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
            Provider::Antigravity => ChatSession::new_antigravity(
                id.clone(),
                cwd,
                true,
                self.config.agy_model.clone(),
                self.config.agy_effort.clone(),
                self.config.agy_permission_mode.clone(),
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
        self.apply_project_mcp(&mut session);
        self.chats.insert(id.clone(), session);
        self.selected = Some((provider, id.clone()));
        if self.config.last_provider != provider {
            self.config.last_provider = provider;
            self.save_config();
        }
        id
    }

    /// Pasta de uma conversa nova (Ctrl+N e faixa): o projeto da conversa selecionada, ou o
    /// primeiro da sidebar.
    pub(crate) fn new_chat_cwd(&self) -> Option<PathBuf> {
        self.selected
            .as_ref()
            .and_then(|(_, id)| {
                self.views
                    .iter()
                    .find(|v| v.threads.iter().any(|t| &t.id == id))
                    .map(|v| v.path.clone())
                    .or_else(|| self.chats.get(id).map(|c| c.cwd.clone()))
            })
            .or_else(|| self.views.first().map(|v| v.path.clone()))
    }

    /// Projeto da conversa selecionada (o primeiro da sidebar, sem seleção).
    pub(crate) fn current_project(&self) -> Option<PathBuf> {
        let from_selected = self.selected.as_ref().and_then(|(_, id)| {
            self.views
                .iter()
                .find(|v| v.threads.iter().any(|t| &t.id == id))
                .map(|v| v.path.clone())
                .or_else(|| {
                    let cwd = projects::norm(&self.chats.get(id)?.cwd);
                    self.views
                        .iter()
                        .find(|v| projects::is_within(&cwd, &projects::norm(&v.path)))
                        .map(|v| v.path.clone())
                })
        });
        from_selected.or_else(|| self.views.first().map(|v| v.path.clone()))
    }

    /// Leva texto e/ou citação ao compositor: da conversa selecionada se ela for do projeto,
    /// senão de uma conversa nova nele. O usuário revisa e envia.
    fn prefill_chat(&mut self, project: PathBuf, text: String, quote: Option<Quote>) {
        let project_key = projects::norm(&project);
        let target = self
            .selected
            .as_ref()
            .map(|(_, id)| id.clone())
            .filter(|id| {
                self.active_cwd(id)
                    .is_some_and(|cwd| projects::is_within(&projects::norm(&cwd), &project_key))
            });
        let id = match target {
            Some(id) => id,
            None => self.new_chat(self.config.last_provider, project),
        };
        let (draft, quotes) = match self.chats.get_mut(&id) {
            Some(c) => (&mut c.draft, &mut c.quotes),
            None => (&mut self.draft, &mut self.quotes),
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

    /// Lê os eventos dos chats, avisa (toast, ponto azul, cotas) e encerra processos parados.
    fn poll_chats(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        let idle = Duration::from_secs(self.config.idle_minutes.max(1) * 60);
        let selected = self.selected.as_ref().map(|(_, id)| id.clone());
        let mut toasts: Vec<(String, String)> = Vec::new();
        let mut rate_limits = Vec::new();
        let mut live_usage = Vec::new();
        let mut live_commands: Vec<(Provider, PathBuf, Vec<SlashCommand>)> = Vec::new();
        let mut live_mcp_status = Vec::new();
        let mut agy_turn_done = false;
        // O agente provavelmente mexeu nos arquivos: relê o Git das pastas destes chats.
        let mut git_turns: Vec<PathBuf> = Vec::new();
        let mut rekey: Vec<(String, String, Provider)> = Vec::new();
        for (id, chat) in &mut self.chats {
            let visible = focused && selected.as_deref() == Some(id.as_str());
            let provider = chat.provider.label();
            for notice in chat.poll(ctx) {
                match notice {
                    Notice::TurnDone { failed } => {
                        git_turns.push(chat.cwd.clone());
                        if chat.provider == Provider::Antigravity {
                            agy_turn_done = true;
                        }
                        if !visible {
                            chat.unseen = true;
                            let title = if failed {
                                format!("{provider} parou com erro")
                            } else {
                                format!("{provider} terminou")
                            };
                            toasts.push((title, chat.id.clone()));
                        }
                    }
                    Notice::NeedsApproval => {
                        if !visible {
                            toasts.push((format!("{provider} pede aprovação"), chat.id.clone()));
                        }
                    }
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
        for (old_id, new_id, provider) in rekey {
            if let Some(chat) = self.chats.remove(&old_id) {
                self.chats.insert(new_id.clone(), chat);
            }
            if self.selected.as_ref() == Some(&(provider, old_id)) {
                self.selected = Some((provider, new_id));
            }
        }
        if agy_turn_done {
            self.workers.notify_agy_turn_done();
        }
        for cwd in git_turns {
            self.workers.refresh_git(cwd);
        }
        if self.config.notifications && !focused {
            for (title, id) in toasts {
                let body = self
                    .threads
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone())
                    .or_else(|| self.chats.get(&id).and_then(|c| c.title.clone()))
                    .unwrap_or_else(|| "Nova conversa".into());
                crate::alerts::show(&self.toast_app_id, crate::alerts::Alert { title, body });
            }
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
        // Com chat aberto, um quadro por segundo mantém a checagem de "alterada fora" e a
        // inatividade em dia sem depender do watcher de arquivos.
        if !self.chats.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Atualiza as janelas de 5h e semanal do Claude com o evento de rate limit do chat.
    fn apply_rate_limit(&mut self, rl: crate::chat::protocol::RateLimit) {
        let Some(state) = self.usage.get_mut(&Provider::Claude) else {
            return;
        };
        let Some(Ok(usage)) = &mut state.result else {
            return;
        };
        crate::model::apply_rate_limit(usage, rl.five_hour, rl.seven_day);
        let now = Utc::now();
        state.at = Some(now);
        let usage = usage.clone();
        for alert in self.alerts.observe(Provider::Claude, &usage, now) {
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
        for alert in self.alerts.observe(provider, &usage, now) {
            if self.config.notifications {
                crate::alerts::show(&self.toast_app_id, alert);
            }
        }
    }

    pub fn running_chats(&self) -> usize {
        self.chats.values().filter(|c| c.running).count()
    }

    fn cache_commands(
        &mut self,
        provider: Provider,
        cwd: Option<PathBuf>,
        cmds: Vec<SlashCommand>,
    ) {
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
            let mut commands = commands::local_commands(provider, None);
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
            .or_insert_with(|| commands::local_commands(provider, cwd))
            .clone()
    }

    fn apply_actions(&mut self, ctx: &egui::Context) {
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
                        .set_title("Adicionar projeto")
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
                    self.save_config();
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
                    if self.selected.as_ref() != Some(&(provider, id.clone())) {
                        self.md_viewer.close();
                    }
                    self.selected = Some((provider, id));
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
                        if let Some((p, id)) = &self.selected {
                            let sel_key = format!("{}:{id}", p.slug());
                            if key_set.contains(sel_key.as_str()) {
                                self.selected = None;
                                self.transcript = None;
                                self.md_viewer.close();
                            }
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
                Action::RefreshGithub(project) => {
                    let branch = self
                        .git
                        .get(&project)
                        .and_then(GitEntry::status)
                        .and_then(|s| s.branch.clone());
                    self.workers.refresh_github(project, branch);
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
                        Provider::Antigravity => ChatSession::new_antigravity(
                            id.clone(),
                            old.cwd,
                            true,
                            self.config.agy_model.clone(),
                            self.config.agy_effort.clone(),
                            self.config.agy_permission_mode.clone(),
                        ),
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
                    self.selected = Some((provider, id));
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
                                Provider::Antigravity => ChatSession::new_antigravity(
                                    id.clone(),
                                    old.cwd,
                                    true,
                                    model.clone(),
                                    self.config.agy_effort.clone(),
                                    self.config.agy_permission_mode.clone(),
                                ),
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
                            self.selected = Some((provider, id));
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
                Action::AddQuote(id, quote) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.quotes.push(quote);
                    } else {
                        self.quotes.push(quote);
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
                                .set_title("Anexar imagens")
                                .add_filter("Imagens", &attachment::EXTENSIONS)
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
                        None => &mut self.quotes,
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
                        c.answer(index, answer);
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
                    self.transcript = None;
                }
                Action::IgnoreOutsideChange(id) => {
                    if let Some(c) = self.chats.get_mut(&id) {
                        c.changed_outside = false;
                    }
                }
                Action::OpenFolder(path) => {
                    self.status = crate::terminal::open_folder(&path).err();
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
                Action::CloseSettings => {
                    self.settings_open = false;
                    self.mcp.editor = None;
                    self.mcp.confirm_remove = None;
                }
                Action::ToggleProjectClaudeMcp(cwd, name) => {
                    let now_enabled = self.config.toggle_project_claude_mcp(&cwd, &name);
                    self.save_config();
                    let target = projects::norm(&cwd);
                    let (disabled, enabled) = self
                        .config
                        .find_project(&cwd)
                        .map(|p| (p.mcp_disabled.clone(), p.mcp_enabled.clone()))
                        .unwrap_or_default();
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
                    let (disabled, enabled) = self
                        .config
                        .find_project(&cwd)
                        .map(|p| (p.mcp_disabled.clone(), p.mcp_enabled.clone()))
                        .unwrap_or_default();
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
                        self.status = crate::updater::apply_and_restart(package).err();
                    }
                }
            }
        }
    }
}

impl eframe::App for PrumoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_updates();
        let ctx = ui.ctx().clone();
        self.sync_github_worker(&ctx);
        self.poll_chats(&ctx);
        self.images.poll(&ctx);
        self.poll_attachments(&ctx);
        self.poll_gh_bridge(&ctx);
        self.poll_file_index(&ctx);
        self.mcp.poll(&ctx);
        if self.account.poll(&ctx) {
            self.workers.refresh_usage();
        }
        if self.codex_account.poll(&ctx) {
            self.codex_skills.clear();
            self.workers.refresh_usage();
        }
        crate::ui::style::set_active_provider(
            ui,
            crate::ui::style::active_provider(
                self.selected.as_ref().map(|(p, _)| *p),
                self.config.last_provider,
            ),
        );

        // Fechar com chat rodando ou terminal aberto pede confirmação.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && (self.running_chats() > 0 || self.terminal_panel.open_count() > 0)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        self.side_pane = crate::ui::side_pane::follow_files(
            self.side_pane,
            self.files_open_before,
            (self.changes.open, self.md_viewer.open),
        );
        self.files_open_before = (self.changes.open, self.md_viewer.open);
        if self.side_pane != Some(crate::ui::side_pane::SidePane::Terminal) {
            self.terminal_panel.hide(&ctx);
        }
        self.global_shortcuts(&ctx, self.projects_sidebar_fits(ui.available_width()));

        self.titlebar(ui);

        // Moldura: faixa de ícones sobre o fundo, e sidebar, conversa e painel lateral como
        // cartões com `GAP` entre eles (veja docs/DESIGN.md, seção 5).
        use crate::ui::style::{BG_BASE, GAP, panel_frame};
        let gap = GAP as i8;
        let workspace_width = ui.available_width();
        let projects_fit = self.projects_sidebar_fits(workspace_width);
        egui::Panel::left("faixa")
            .exact_size(crate::ui::rail::RAIL_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BG_BASE))
            .show(ui, |ui| self.rail(ui, projects_fit));

        // Em janelas estreitas o painel direito ocupa temporariamente o espaço da lista.
        let show_projects = self.show_sidebar && self.projects_sidebar_fits(workspace_width);
        if show_projects {
            let reserve_pane = if self.side_pane.is_some() {
                MIN_SIDE_PANE
            } else {
                0.0
            };
            let sidebar_max =
                (ui.available_width() - MIN_CENTER - reserve_pane).clamp(MIN_SIDEBAR, 480.0);
            egui::Panel::left("sidebar")
                .resizable(true)
                .default_size(264.0)
                .size_range(MIN_SIDEBAR..=sidebar_max)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
                    left: 0,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    panel_frame()
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.sidebar(ui);
                        });
                });
        }

        // Um só painel lateral, declarado antes da conversa para ficar na extrema direita.
        let pane = self.side_pane;
        if let Some(pane) = pane {
            use crate::ui::side_pane::SidePane;
            egui::Panel::right("painel_lateral")
                .resizable(true)
                .default_size(400.0)
                .size_range(
                    MIN_SIDE_PANE..=(ui.available_width() - MIN_CENTER).clamp(MIN_SIDE_PANE, 780.0),
                )
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    panel_frame()
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.side_pane_toolbar(ui, 0.0);
                            match pane {
                                SidePane::Files => self.side_panel(ui),
                                SidePane::Github => self.github_panel(ui),
                                SidePane::Usage => self.usage_panel(ui),
                                SidePane::Terminal => {
                                    let project = self.current_project();
                                    let interactive = !self.settings_open
                                        && !self.confirm_close
                                        && self.confirm_delete.is_none()
                                        && !self.allow_close;
                                    self.terminal_panel.show(ui, project, interactive);
                                }
                            }
                        });
                });
        }

        // Modais: o último mostrado no quadro fica por cima e recebe o Esc. As confirmações vêm
        // depois das configurações para aparecer sobre elas.
        if self.settings_open {
            self.settings(ui.ctx());
        }
        if !self.confirm_close && self.confirm_delete.is_none() {
            self.terminal_panel.stop_dialog(&ctx);
        }
        if self.confirm_close {
            self.close_dialog(&ctx);
        }
        if self.confirm_delete.is_some() {
            self.delete_dialog(&ctx);
        }

        self.transcript_rect = None;
        let central = egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
            left: if show_projects { 0 } else { 2 },
            right: if pane.is_some() { 0 } else { gap },
            top: 0,
            bottom: gap,
        });
        egui::CentralPanel::default().frame(central).show(ui, |ui| {
            panel_frame()
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    if pane.is_none() {
                        // Mesmo alinhamento de quando a barra está dentro do painel direito.
                        ui.add_space(4.0);
                        self.side_pane_toolbar(ui, 6.0);
                    }
                    self.central(ui, &ctx);
                });
        });

        self.images.viewer_ui(&ctx);
        self.intercept_markdown_links(&ctx);
        self.check_quote_selection(&ctx);
        self.quote_popover(&ctx);

        self.apply_actions(&ctx);
        // Os tempos relativos ("26m", "reseta em 2d 17h") andam sozinhos.
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.terminal_panel.shutdown();
    }
}

const MIN_CENTER: f32 = 380.0;
const MIN_SIDE_PANE: f32 = 320.0;
const MIN_SIDEBAR: f32 = 220.0;

impl PrumoApp {
    fn projects_sidebar_fits(&self, workspace_width: f32) -> bool {
        self.side_pane.is_none()
            || workspace_width
                >= crate::ui::rail::RAIL_WIDTH + MIN_SIDEBAR + MIN_CENTER + MIN_SIDE_PANE
    }

    pub(crate) fn toggle_projects_sidebar(&mut self, projects_fit: bool) {
        if projects_fit {
            self.show_sidebar = !self.show_sidebar;
        } else {
            self.show_sidebar = true;
            self.side_pane = None;
        }
    }

    /// Conteúdo do cartão central: a conversa selecionada ou a tela inicial.
    fn central(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let thread = self.selected_thread().cloned();
        match self.selected.clone() {
            Some((Provider::Claude, id)) if thread.is_some() || self.chats.contains_key(&id) => {
                if let Some(thread) = &thread
                    && self.transcript.as_ref().is_none_or(|t| t.id != thread.id)
                {
                    self.transcript = Some(crate::transcript::Transcript::new(
                        thread,
                        self.config.codex_binary.clone(),
                    ));
                }
                self.conversation(ui, &id, thread.as_ref());
            }
            Some((Provider::Antigravity, id))
                if thread.is_some() || self.chats.contains_key(&id) =>
            {
                if !self.chats.contains_key(&id)
                    && let Some(thread) = &thread
                {
                    let mut session = ChatSession::new_antigravity(
                        id.clone(),
                        thread.cwd.clone(),
                        false,
                        self.config.agy_model.clone(),
                        self.config.agy_effort.clone(),
                        self.config.agy_permission_mode.clone(),
                    );
                    self.apply_project_mcp(&mut session);
                    session.start_load(ctx);
                    self.chats.insert(id.clone(), session);
                }
                self.conversation(ui, &id, thread.as_ref());
            }
            Some((Provider::Codex, id)) if thread.is_some() || self.chats.contains_key(&id) => {
                if let Some(thread) = &thread
                    && self.transcript.as_ref().is_none_or(|t| t.id != thread.id)
                {
                    self.transcript = Some(crate::transcript::Transcript::new(
                        thread,
                        self.config.codex_binary.clone(),
                    ));
                }
                self.conversation(ui, &id, thread.as_ref());
            }
            _ => self.detail(ui),
        }
    }

    /// Atalhos que valem com qualquer painel aberto ou fechado.
    fn global_shortcuts(&mut self, ctx: &egui::Context, projects_fit: bool) {
        if self.confirm_close
            || self.terminal_panel.confirming_stop()
            || (!self.settings_open && self.terminal_panel.has_focus(ctx))
        {
            return;
        }
        let (ctrl_b, ctrl_n, ctrl_comma, ctrl_f, ctrl_shift_g) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::B),
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::N),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::G,
                ),
            )
        });
        if ctrl_b {
            self.toggle_projects_sidebar(projects_fit);
        }
        // A busca fica na sidebar: Ctrl+F com ela escondida mostra e foca (no `search_box`).
        if ctrl_f {
            self.show_sidebar = true;
            if !projects_fit {
                self.side_pane = None;
            }
        }
        if ctrl_n && let Some(cwd) = self.new_chat_cwd() {
            self.actions
                .push(Action::NewChat(self.config.last_provider, cwd));
        }
        if ctrl_comma {
            self.actions.push(Action::OpenSettings(None));
        }
        if ctrl_shift_g {
            self.actions.push(Action::ToggleChanges(None));
        }
    }
}

/// Texto selecionado ao soltar o mouse, com posição final e origem do arraste.
pub struct SettledSelection {
    pub text: String,
    pub pos: egui::Pos2,
    pub origin: Option<egui::Pos2>,
}

pub type SelectionSink = std::sync::Arc<std::sync::Mutex<Option<SettledSelection>>>;

/// Distância mínima em pixels de arraste para abrir o popover de "Citar" (evita clique simples).
const QUOTE_MIN_DRAG_PX: f32 = 6.0;

/// Plugin registrado depois do `LabelSelectionState` para capturar `TextSelectionSettled`
/// somente quando houve arraste real do mouse (clicar + arrastar).
struct QuoteSelectionPlugin {
    sink: SelectionSink,
    drag_start: Option<egui::Pos2>,
    max_drag_dist: f32,
}

impl QuoteSelectionPlugin {
    fn new(sink: SelectionSink) -> Self {
        Self {
            sink,
            drag_start: None,
            max_drag_dist: 0.0,
        }
    }
}

impl egui::Plugin for QuoteSelectionPlugin {
    fn debug_name(&self) -> &'static str {
        "PrumoQuoteSelection"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let (pressed, down, released, pointer_pos, origin) = ui.ctx().input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.interact_pos().or(i.pointer.latest_pos()),
                i.pointer.press_origin(),
            )
        });

        if pressed {
            self.drag_start = pointer_pos;
            self.max_drag_dist = 0.0;
        }
        if (down || released)
            && let (Some(start), Some(cur)) = (self.drag_start, pointer_pos)
        {
            self.max_drag_dist = self.max_drag_dist.max(start.distance(cur));
        }

        let settled = ui.ctx().output(|o| {
            o.commands.iter().rev().find_map(|cmd| match cmd {
                egui::OutputCommand::TextSelectionSettled(s) => Some(s.clone()),
                _ => None,
            })
        });
        if let Some(text) = settled
            && !text.trim().is_empty()
            && self.max_drag_dist >= QUOTE_MIN_DRAG_PX
            && let Some(pos) = pointer_pos
        {
            *self.sink.lock().unwrap() = Some(SettledSelection {
                text,
                pos,
                origin: self.drag_start.or(origin),
            });
            ui.ctx().request_repaint();
        }

        if released || (!down && !pressed) {
            self.drag_start = None;
            self.max_drag_dist = 0.0;
        }
    }
}

/// Devolve o intervalo inclusivo de chaves entre `anchor` e `target` dentro de `ordered`.
fn select_range(ordered: &[String], anchor: Option<&str>, target: &str) -> Vec<String> {
    let Some(t_idx) = ordered.iter().position(|k| k == target) else {
        return vec![target.to_string()];
    };
    let a_idx = anchor
        .and_then(|a| ordered.iter().position(|k| k == a))
        .unwrap_or(t_idx);
    let (lo, hi) = if a_idx <= t_idx {
        (a_idx, t_idx)
    } else {
        (t_idx, a_idx)
    };
    ordered[lo..=hi].to_vec()
}

#[cfg(test)]
mod tests {
    use super::{QuoteSelectionPlugin, select_range};
    use eframe::egui;

    #[cfg(windows)]
    /// Cartão de sincronização com um item de cada tipo e nomes compridos.
    fn sync_view_with_everything() -> crate::ui::mcp_sync_card::SyncView {
        use crate::model::Provider;
        use crate::sources::mcp_apply::SyncReport;
        use crate::sources::mcp_sync::SyncAction;

        let name = || "servidor-com-um-nome-bem-comprido-para-a-janela-estreita".to_string();
        let all = Provider::ALL.to_vec();
        let (from, to) = (Provider::Claude, Provider::Codex);
        crate::ui::mcp_sync_card::SyncView {
            ignored: vec![name(), name()],
            report: SyncReport {
                pending: vec![
                    SyncAction::Add {
                        name: name(),
                        from,
                        to,
                        automatic: false,
                    },
                    SyncAction::Blocked {
                        name: name(),
                        to,
                        reason: "motivo ".repeat(30),
                    },
                    SyncAction::Conflict {
                        name: name(),
                        providers: all.clone(),
                    },
                    SyncAction::Changed {
                        name: name(),
                        source: from,
                        targets: all.clone(),
                    },
                    SyncAction::Removed {
                        name: name(),
                        gone: all.clone(),
                        remaining: all,
                    },
                    SyncAction::Duplicate {
                        first: name(),
                        second: name(),
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A página com um servidor de cada provider não pode passar da largura que recebeu: um filho
    /// largo estica o `Ui` e empurra o resto para fora do modal. 676 é a largura do corpo na
    /// janela padrão (1100 px) e 548 na de 900 px.
    #[test]
    fn pagina_cabe_na_largura_do_modal() {
        use super::{PrumoApp, Workers};
        use crate::model::Provider;
        use crate::sources::mcp::{McpScope, McpServer, McpStatus, McpTransport};
        use eframe::egui;

        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let config = crate::config::Config::default();
        let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
        app.mcp.loaded = true;
        app.mcp.sync.stale = false;
        app.mcp.sync.view = Some(sync_view_with_everything());
        // O resultado do "Conectar" com o texto mais longo também precisa caber.
        let long = crate::sources::mcp_probe::ProbeResult::NotTested("motivo ".repeat(30));
        app.mcp.servers = Provider::ALL
            .into_iter()
            .map(|provider| McpServer {
                name: format!("servidor-com-um-nome-bem-comprido-{}", provider.label()),
                provider,
                scope: McpScope::Project,
                transport: McpTransport::Stdio {
                    command: "npx.cmd".into(),
                    args: vec!["x".repeat(300)],
                    env: Default::default(),
                },
                enabled: true,
                status: McpStatus::NeedsAuth,
                tools: vec!["a".into()],
                non_portable: Vec::new(),
            })
            .collect();
        for server in app.mcp.servers.clone() {
            app.mcp.set_test_result(&server, long.clone());
        }

        for width in [676.0_f32, 548.0] {
            let mut used = 0.0;
            for _ in 0..3 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let body = egui::Rect::from_min_size(egui::Pos2::ZERO, [width, 600.0].into());
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
                    let ctx = child.ctx().clone();
                    app.mcp_page(&mut child, &ctx);
                    used = child.min_rect().width();
                });
                out.textures_delta.clear();
            }
            assert!(used <= width + 1.0, "largura {width}: usou {used}");
        }
    }

    #[test]
    fn terminal_preserva_sessoes_ao_alternar_projetos_e_arquivos() {
        use super::{Action, Config, Provider, PrumoApp, Workers};
        use crate::config::ProjectConfig;
        use crate::ui::side_pane::SidePane;
        use eframe::App as _;
        use std::time::{Duration, Instant};

        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let (first, second) = (std::env::temp_dir(), std::env::current_dir().unwrap());
        let config = Config {
            last_provider: Provider::Codex,
            projects: [&first, &second]
                .into_iter()
                .map(|path| ProjectConfig {
                    path: path.clone(),
                    collapsed: false,
                    mcp_disabled: vec![],
                    mcp_enabled: vec![],
                    github: None,
                })
                .collect(),
            ..Default::default()
        };
        let mut app = PrumoApp::with_workers(&ctx, config, first.clone(), workers);
        app.views = crate::projects::group(&app.config.projects, &[], true);
        let second_id = app.new_chat(Provider::Codex, second.clone());
        let first_id = app.new_chat(Provider::Codex, first.clone());
        app.terminal_panel.insert_test_script(&first,
            "$line = Read-Host 'A_PRONTO'; Start-Sleep -Milliseconds 600; Write-Host ('A_FUNDO=' + $line); Start-Sleep -Seconds 30",
            ctx.clone());
        app.terminal_panel.insert_test_script(&second,
            "$line = Read-Host 'B_PRONTO'; Write-Host ('B_ATIVO=' + $line); Start-Sleep -Seconds 30",
            ctx.clone());

        let mut frame = eframe::Frame::_new_kittest();
        let mut render = |app: &mut PrumoApp, width, events, markdown: Option<&str>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 640.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if let Some(path) = markdown {
                    ctx.open_url(egui::OpenUrl::same_tab(path));
                }
                app.ui(ui, &mut frame);
            });
            output.textures_delta.clear();
        };
        let wait_for = |app: &PrumoApp, project: &std::path::Path, marker: &str| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while !app.terminal_panel.test_contains(project, marker) {
                assert!(Instant::now() < deadline, "Saída esperada: {marker}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let submit = |text: &str| {
            vec![
                egui::Event::Paste(text.to_owned()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };

        app.side_pane = Some(SidePane::Terminal);
        render(&mut app, 1100.0, vec![], None);
        wait_for(&app, &first, "A_PRONTO");
        assert!(app.terminal_panel.has_focus(&ctx));
        render(&mut app, 1100.0, submit("ação"), None);
        app.side_pane = None;
        app.actions
            .push(Action::Select(Provider::Codex, second_id.clone()));
        render(&mut app, 640.0, vec![], None);
        wait_for(&app, &first, "A_FUNDO=ação");
        assert_eq!(app.side_pane, None);
        assert!(app.chats[&first_id].draft.is_empty());
        assert_eq!(app.current_project(), Some(second.clone()));

        app.side_pane = Some(SidePane::Terminal);
        render(&mut app, 640.0, vec![], None);
        wait_for(&app, &second, "B_PRONTO");
        render(&mut app, 640.0, submit("outra sessão"), None);
        wait_for(&app, &second, "B_ATIVO=outra sessão");
        assert!(app.chats[&second_id].draft.is_empty());

        for _ in 0..2 {
            app.side_pane = Some(SidePane::Terminal);
            app.actions.push(Action::OpenChanges(second.clone()));
            render(&mut app, 1100.0, vec![], None);
            render(&mut app, 1100.0, vec![], None);
            assert_eq!(app.side_pane, Some(SidePane::Files));
        }
        for file in ["docs/DESIGN.md", "docs/PLANO.md"] {
            app.side_pane = Some(SidePane::Terminal);
            render(&mut app, 1100.0, vec![], Some(file));
            assert_eq!(app.side_pane, Some(SidePane::Files));
            assert!(app.changes.show_markdown);
            assert_eq!(
                app.md_viewer.active_path.as_deref(),
                Some(second.join(file).as_path())
            );
        }
        assert_eq!(app.terminal_panel.open_count(), 2);
        app.on_exit(None);
        assert_eq!(app.terminal_panel.open_count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn fechar_prumo_pede_confirmacao_com_terminais_em_segundo_plano() {
        use super::{Action, Config, PrumoApp, Workers};
        use eframe::App as _;

        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let cwd = std::env::temp_dir();
        let mut app = PrumoApp::with_workers(&ctx, Config::default(), cwd.clone(), workers);
        app.terminal_panel
            .insert_test_session(&cwd.join("projeto-1"), ctx.clone());
        app.terminal_panel
            .insert_test_session(&cwd.join("projeto-2"), ctx.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut render = |app: &mut PrumoApp, close_requested| {
            let mut input = egui::RawInput::default();
            if close_requested {
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            output.textures_delta.clear();
            output
                .viewport_output
                .remove(&egui::ViewportId::ROOT)
                .unwrap()
                .commands
        };

        assert!(render(&mut app, true).contains(&egui::ViewportCommand::CancelClose));
        assert!(app.confirm_close);
        app.actions.push(Action::CancelClose);
        assert!(!render(&mut app, false).contains(&egui::ViewportCommand::Close));
        assert!(!app.confirm_close);
        assert_eq!(app.terminal_panel.open_count(), 2);

        assert!(render(&mut app, true).contains(&egui::ViewportCommand::CancelClose));
        app.actions.push(Action::ConfirmClose);
        assert!(render(&mut app, false).contains(&egui::ViewportCommand::Close));
        app.on_exit(None);
        assert_eq!(app.terminal_panel.open_count(), 0);
    }

    #[test]
    fn botoes_do_painel_direito_ficam_fixos_ao_alternar() {
        use super::{Config, PrumoApp, Workers};
        use crate::ui::{side_pane::SidePane, widgets::SolarIcon};
        use eframe::App as _;

        for width in [1100.0, 640.0] {
            let ctx = egui::Context::default();
            let (workers, _updates) = Workers::with_test_updates();
            let mut app =
                PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
            app.changes.open_for(std::env::temp_dir());
            app.files_open_before = (true, false);
            let mut frame = eframe::Frame::_new_kittest();
            let buttons = [
                SolarIcon::Run,
                SolarIcon::Gauge,
                SolarIcon::Github,
                SolarIcon::Changes,
            ];
            let mut render = |app: &mut PrumoApp, events| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 640.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
                output.textures_delta.clear();
                buttons.map(|icon| {
                    ctx.read_response(egui::Id::unique(("navigation_button", icon)))
                        .expect("o botão está visível")
                        .rect
                })
            };

            let closed = render(&mut app, vec![]);
            for (index, pane) in [
                SidePane::Terminal,
                SidePane::Usage,
                SidePane::Github,
                SidePane::Files,
            ]
            .into_iter()
            .enumerate()
            {
                let pos = closed[index].center();
                for expected in [Some(pane), None] {
                    render(&mut app, vec![egui::Event::PointerMoved(pos)]);
                    for pressed in [true, false] {
                        render(
                            &mut app,
                            vec![egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            }],
                        );
                    }
                    assert_eq!(app.side_pane, expected);
                    assert_eq!(render(&mut app, vec![]), closed);
                }
            }
            assert!(app.changes.open, "recolher preserva o diff aberto");
        }
    }

    #[test]
    fn arrastar_o_titulo_da_conversa_move_a_janela() {
        use super::{Config, PathBuf, Provider, PrumoApp, Workers};

        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut app = PrumoApp::with_workers(
            &ctx,
            Config {
                last_provider: Provider::Codex,
                ..Default::default()
            },
            std::env::temp_dir(),
            workers,
        );
        let id = app.new_chat(Provider::Codex, PathBuf::from("C:/projeto"));
        let title = "Uma conversa aberta na barra superior";
        app.chats.get_mut(&id).unwrap().title = Some(title.into());

        let mut render = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 400.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.titlebar(ui));
            out.textures_delta.clear();
            out
        };
        let first = render(vec![]);
        let start = first
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == title => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("o título da conversa foi desenhado na barra");
        render(vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let drag = render(vec![egui::Event::PointerMoved(
            start + egui::vec2(24.0, 0.0),
        )]);
        assert!(
            drag.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag))
        );
    }

    #[test]
    fn menu_codex_recarrega_apos_falha_e_completa_skill_antes_do_primeiro_turno() {
        use super::{CodexSkillCatalog, Config, PathBuf, Provider, PrumoApp, Update, Workers};
        use crate::chat::codex_protocol::SkillInfo;

        let ctx = egui::Context::default();
        let (workers, updates) = Workers::with_test_updates();
        let mut app = PrumoApp::with_workers(
            &ctx,
            Config {
                last_provider: Provider::Codex,
                ..Default::default()
            },
            std::env::temp_dir(),
            workers,
        );
        let cwd = PathBuf::from("C:/projeto-a");
        let id = app.new_chat(Provider::Codex, cwd.clone());
        let render = |app: &mut PrumoApp, id: &str, key: Option<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                events: key.into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.add_space(400.0);
                    app.composer(ui, id);
                });
            });
            out.textures_delta.clear();
        };
        let open_skills = |app: &mut PrumoApp| {
            app.chats.get_mut(&id).unwrap().draft = "/skills".into();
            app.send_chat(&id, &ctx);
            render(app, &id, None);
        };

        open_skills(&mut app);
        assert!(app.slash_menu.last_popup_rect.is_some());
        let Some(CodexSkillCatalog::Loading(first)) = app.codex_skills.get(&cwd) else {
            panic!("o menu não solicitou skills");
        };
        let first = *first;
        updates
            .send(Update::CodexSkills {
                cwd: cwd.clone(),
                request_id: first,
                result: Err("Tempo esgotado".into()),
            })
            .unwrap();
        app.drain_updates();
        render(&mut app, &id, None);
        assert!(matches!(
            app.codex_skills.get(&cwd),
            Some(CodexSkillCatalog::Failed(_))
        ));
        assert!(app.slash_menu.last_popup_rect.is_some());

        open_skills(&mut app);
        let Some(CodexSkillCatalog::Loading(retry)) = app.codex_skills.get(&cwd) else {
            panic!("reabrir o menu não repetiu a consulta");
        };
        assert_ne!(*retry, first);
        let path = cwd.join(".agents/skills/validar/SKILL.md");
        updates
            .send(Update::CodexSkills {
                cwd: cwd.clone(),
                request_id: *retry,
                result: Ok(vec![SkillInfo {
                    name: "validar".into(),
                    description: "Validar alterações".into(),
                    path: path.clone(),
                    enabled: true,
                }]),
            })
            .unwrap();
        app.drain_updates();
        render(&mut app, &id, None);
        render(
            &mut app,
            &id,
            Some(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }),
        );
        let chat = app.chats.get(&id).unwrap();
        assert!(chat.is_new);
        assert_eq!(chat.draft, "$validar ");
        assert_eq!(chat.draft_skill.as_ref().unwrap().path, path);

        app.chats.get_mut(&id).unwrap().draft = "$diferente argumento".into();
        render(&mut app, &id, None);
        assert!(app.chats.get(&id).unwrap().draft_skill.is_none());
        let other = PathBuf::from("C:/projeto-b");
        let other_id = app.new_chat(Provider::Codex, other.clone());
        render(&mut app, &other_id, None);
        assert!(matches!(
            app.codex_skills.get(&other),
            Some(CodexSkillCatalog::Loading(_))
        ));
        assert!(
            app.commands_for(&other_id, Provider::Codex, Some(&other))
                .iter()
                .all(|cmd| cmd.codex_skill().is_none())
        );
    }

    #[test]
    fn shift_click_seleciona_intervalo_nos_dois_sentidos() {
        let keys: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| (*s).into()).collect();
        assert_eq!(select_range(&keys, Some("b"), "d"), ["b", "c", "d"]);
        assert_eq!(select_range(&keys, Some("d"), "b"), ["b", "c", "d"]);
        assert_eq!(select_range(&keys, None, "c"), ["c"]);
    }

    #[test]
    fn plugin_captura_texto_selecionado_ao_soltar_mouse() {
        let ctx = egui::Context::default();
        let sink = std::sync::Arc::new(std::sync::Mutex::new(None));
        ctx.add_plugin(QuoteSelectionPlugin::new(sink.clone()));

        let mut label_rect = egui::Rect::NOTHING;
        let run_frame = |events: Vec<egui::Event>, rect_out: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let resp = ui.label("Olá! Como posso ajudar você hoje?");
                    *rect_out = resp.rect;
                });
            });
            out.textures_delta.clear();
        };

        // Frame 1: layout inicial para descobrir onde o label foi desenhado.
        run_frame(vec![], &mut label_rect);
        assert!(label_rect.width() > 20.0);
        let start = egui::pos2(label_rect.left() + 10.0, label_rect.center().y);
        let end = egui::pos2(label_rect.right() - 10.0, label_rect.center().y);

        // Frame 2: pressiona o botão no início do texto.
        run_frame(
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut label_rect,
        );
        // Frame 3: arrasta até quase o fim do texto.
        run_frame(vec![egui::Event::PointerMoved(end)], &mut label_rect);
        // Frame 4: solta o botão do mouse.
        run_frame(
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut label_rect,
        );

        let captured = sink.lock().unwrap().take();
        assert!(
            captured.is_some(),
            "QuoteSelectionPlugin deveria capturar TextSelectionSettled ao soltar o mouse"
        );
        let settled = captured.unwrap();
        assert!(
            settled.text.contains("posso ajudar"),
            "texto capturado inesperado: {:?}",
            settled.text
        );
        assert!(label_rect.expand(20.0).contains(settled.pos));
    }

    #[test]
    fn plugin_ignora_clique_simples_sem_arrasto() {
        let ctx = egui::Context::default();
        let sink = std::sync::Arc::new(std::sync::Mutex::new(None));
        ctx.add_plugin(QuoteSelectionPlugin::new(sink.clone()));

        let mut label_rect = egui::Rect::NOTHING;
        let run_frame = |events: Vec<egui::Event>, rect_out: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let resp = ui.label("Olá! Como posso ajudar você hoje?");
                    *rect_out = resp.rect;
                });
            });
            out.textures_delta.clear();
        };

        run_frame(vec![], &mut label_rect);
        let p = egui::pos2(label_rect.center().x, label_rect.center().y);

        // Clique simples (pressiona e solta no mesmo ponto, sem arrastar).
        run_frame(
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut label_rect,
        );
        run_frame(
            vec![egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut label_rect,
        );

        assert!(
            sink.lock().unwrap().take().is_none(),
            "clique simples sem arrasto não deve abrir o popover de citar"
        );
    }
}
