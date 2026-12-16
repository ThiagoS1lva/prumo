//! Estado do app e o loop de desenho. Os painéis ficam em `ui/`.

mod actions;
mod agy_actions;
#[cfg(test)]
mod archived_delete_tests;
mod chats;
pub mod cli_login;
mod config_io;
mod git_sync;
pub mod mcp_login;
#[cfg(test)]
mod model_picker_tests;
mod opencode_actions;
mod opencode_catalog;
mod opencode_threads;
mod orchestration;
pub use opencode_actions::OpencodeAction;
#[cfg(test)]
mod pane_grid_tests;
#[cfg(test)]
mod pane_isolation_tests;
mod pane_status;
#[cfg(test)]
mod pane_status_tests;
mod pane_sync;
#[cfg(test)]
mod pane_sync_tests;
mod pane_tabs;
#[cfg(test)]
mod pane_tabs_tests;
mod pane_view;
#[cfg(test)]
mod pane_view_tests;
pub mod panes;
#[cfg(test)]
mod quote_menu_tests;
#[cfg(test)]
mod real_agents_tests;
#[cfg(test)]
mod settings_search_tests;
#[cfg(test)]
mod sidebar_mode_tests;
#[cfg(test)]
mod tests;
mod ui_shell;
mod updates;
mod worktrees;
pub(crate) use git_sync::GitRemoteEntry;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use eframe::egui;

use crate::chat::attachment::Prepared;
use crate::chat::session::{ChatSession, Quote, SlashCommand};
use crate::config::Config;
use crate::model::{Provider, ProviderUsage, Thread, UsageEvent};
use crate::projects::{self, ProjectView, Suggestion};
use crate::sources::SourceError;
use crate::worker::Workers;
use ui_shell::{QuoteSelectionPlugin, SelectionSink};

/// Resultado assíncrono da busca de `gh run view <id> --log-failed` para "Corrigir no chat".
pub(super) struct GhLogResult {
    pub(super) project: PathBuf,
    pub(super) run_id: u64,
    pub(super) workflow: String,
    pub(super) branch: String,
    pub(super) url: String,
    pub(super) result: Result<String, crate::sources::github::GithubError>,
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

/// Forma atual da sidebar da esquerda (derivada do `Config`, não serializada).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarMode {
    Expanded,
    Compact,
    Hidden,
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
    /// Fecha o painel de conversa de índice `idx`.
    ClosePane(usize),
    /// Abre a conversa ao lado da que está em foco.
    OpenInPane(Provider, String),
    /// Conversa arrastada da sidebar e solta no painel `target`, na zona indicada.
    PlaceInPane(Provider, String, usize, panes::DropZone),
    /// Mostra a aba `tab` do painel `pane`.
    ActivateTab(usize, usize),
    /// Fecha a aba `tab` do painel `pane` (pede confirmação se a conversa está rodando).
    CloseTab(usize, usize),
    /// Abre uma aba vazia (tela de nova conversa) no painel.
    NewTab(usize),
    /// Leva a conversa à vista (aba, painel e foco): clique num chip da faixa de status.
    RevealConversation(Provider, String),
    /// Painel arrastado pelo cabeçalho e solto sobre o painel `target`, na zona indicada.
    MovePane(usize, usize, panes::DropZone),
    /// Chat novo no projeto, num painel ao lado do que está em foco.
    NewChatBeside(Provider, PathBuf),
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
    Worktrees(PathBuf, Option<String>),
    /// Troca o provider de uma conversa nova ainda sem mensagens.
    SwitchNewChatProvider(String, Provider),
    /// Seleciona provider + modelo (em conversa nova pode trocar de provider).
    PickChatModel(String, Provider, Option<String>),
    /// Favorita ou desfavorita um modelo (`"provider:model_id"`).
    ToggleFavoriteModel(String),
    /// Envia o rascunho do chat (ou cria a sessão a partir da transcrição).
    SendChat(String),
    /// Botão "Compactar": roda o `/compact` sem perder o rascunho em edição.
    CompactChat(String),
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
    SetLanguage(crate::i18n::Language),
    SetIdleMinutes(u64),
    SetDefaultModel(Option<String>),
    SetDefaultEffort(Option<String>),
    SetDefaultMode(String),
    SetCacheWarnTokens(u64),
    SetAgyDefaultModel(Option<String>),
    SetAgyDefaultEffort(Option<String>),
    SetAgyDefaultMode(String),
    SetCodexBinary(Option<PathBuf>),
    Opencode(OpencodeAction),
    SetCodexDefaultModel(Option<String>),
    SetCodexDefaultEffort(Option<String>),
    SetCodexDefaultMode(String),
    ConfirmClose,
    CancelClose,
    /// Descarta o chat e relê a conversa do arquivo (mudou fora do Prumo).
    ReloadChat(String),
    IgnoreOutsideChange(String),
    /// Faixa do chat: login do servidor MCP (conversa, servidor).
    LoginChatMcp(String, String),
    /// Não avisar mais que este servidor MCP pede login.
    IgnoreMcpLogin(String),
    DismissCacheWarn(String),
    ConfirmSendExpiredCache(String),
    OpenFolder(PathBuf),
    OpenOrCreateFolder(PathBuf),
    /// Abre ou fecha o painel "Alterações" (`None`: projeto da conversa selecionada).
    ToggleChanges(Option<PathBuf>),
    /// Abre o painel "Alterações" no projeto (sem alternar).
    OpenChanges(PathBuf),
    CloseChanges,
    /// Relê o Git do projeto agora.
    RefreshGit(PathBuf),
    PushGit(PathBuf, crate::sources::git::PushRequest),
    PullGit(PathBuf, Box<crate::sources::git::RemoteReview>),
    /// Relê PR e CI do projeto agora (botão "Atualizar" no card do GitHub).
    RefreshGithub(PathBuf),
    ToggleGithubEnabled,
    SetOrchestration(bool, crate::orchestration::pool::Options),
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
    ToggleMcpNodeDirect,
    /// Liga o hub que compartilha os MCPs stdio entre as conversas.
    ToggleMcpShared,
    /// Marca/desmarca um MCP como "instância própria por conversa".
    ToggleMcpExclusive(String),
    /// Marca/desmarca um MCP como "instância global" (um processo para todos os projetos).
    ToggleMcpGlobal(String),
    SetToolNoise(crate::config::ToolNoise),
    StopTask(String, String),
    SetRefreshMinutes(u64),
    /// Abre as configurações; `None` volta à última página vista.
    OpenSettings(Option<crate::ui::settings::SettingsPage>),
    CloseSettings,
    OpenUsage,
    CloseUsage,
    ToggleProjectClaudeMcp(PathBuf, String),
    ToggleProjectAgyMcp(PathBuf, String),
    ToggleGlobalAgyMcp(String, bool),
    TestNotification,
    CheckAppUpdate,
    DownloadAppUpdate,
    ApplyUpdate,
    AddAgyAccount(String),
    RemoveAgyAccount(String),
    SetAgyDefaultAccount(Option<String>),
    #[allow(dead_code)]
    SetProjectAgyAccount(PathBuf, Option<String>),
    SetChatAgyAccount(String, Option<String>),
    AgyAccountLogin(Option<String>),
}

pub(crate) struct GitPushEntry {
    pub(crate) request: crate::sources::git::PushRequest,
    pub(crate) result: Option<Result<crate::sources::git::PushOutcome, SourceError>>,
}

impl GitPushEntry {
    pub(crate) fn result_for(
        &self,
        git: &crate::sources::git::GitStatus,
    ) -> Option<&Result<crate::sources::git::PushOutcome, SourceError>> {
        use crate::sources::git::PushTarget;
        let destination_matches = match &self.request.target {
            PushTarget::Upstream(upstream) => git.upstream.as_ref() == Some(upstream),
            PushTarget::Publish(_) => git
                .upstream
                .as_ref()
                .is_none_or(|upstream| upstream == &self.request.destination()),
        };
        if git.branch.as_ref() == Some(&self.request.branch)
            && git.head_oid.as_ref() == Some(&self.request.oid)
            && destination_matches
        {
            self.result.as_ref()
        } else {
            None
        }
    }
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
    pub claude_costs: Vec<UsageEvent>,
    /// Claude e Codex juntos, para o modal de uso de tokens; `usage_generation` sobe a cada troca.
    pub usage_events: std::sync::Arc<Vec<UsageEvent>>,
    pub usage_generation: u64,
    pub usage_modal: crate::ui::usage_modal::UsageModal,
    pub processes_modal: crate::ui::processes_modal::ProcessesModal,
    pub antigravity_error: Option<SourceError>,
    pub codex_error: Option<SourceError>,
    opencode_catalogs: opencode_catalog::Cache,
    pub opencode_account: crate::ui::opencode_account::OpencodeAccountState,
    pub opencode_executable: Option<PathBuf>,
    pub opencode_threads: opencode_threads::OpencodeThreads,
    pub opencode_error: Option<SourceError>,
    pub(crate) codex_models: Vec<crate::chat::codex_protocol::ModelInfo>,
    pub threads_loaded: bool,
    pub views: Vec<ProjectView>,
    pub suggestions: Vec<Suggestion>,
    pub usage: HashMap<Provider, UsageState>,
    /// Cotas das contas extras do Antigravity (indexadas pelo `id` da conta).
    pub agy_account_usage: HashMap<String, UsageState>,
    /// Estado do Git local por pasta de projeto (`config.projects[].path`).
    pub git: HashMap<PathBuf, GitEntry>,
    worktrees: worktrees::State,
    pub(crate) git_push: HashMap<PathBuf, GitPushEntry>,
    pub(crate) git_remote: HashMap<PathBuf, GitRemoteEntry>,
    git_panel_branch: Option<git_sync::PanelBranch>,
    /// Estado do GitHub (PR e CI) por pasta de projeto.
    pub github: HashMap<PathBuf, GithubState>,
    /// Painéis de conversa; a conversa selecionada é a do painel em foco (`selected()`).
    pub workspace: panes::Workspace,
    /// Os painéis salvos já foram reabertos (só depois disso o layout é gravado de volta).
    panes_restored: bool,
    /// O layout mudou e ainda não foi gravado.
    panes_dirty: bool,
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
    pub(super) keep_awake: crate::keep_awake::KeepAwake,
    pub markdown: egui_commonmark::CommonMarkCache,
    pub settings_open: bool,
    pub settings_page: crate::ui::settings::SettingsPage,
    /// Texto da busca nas configurações (limpo ao fechar o modal).
    pub settings_search: String,
    /// Conteúdo do painel lateral da direita (um por vez).
    pub side_pane: Option<crate::ui::side_pane::SidePane>,
    /// `(changes.open, md_viewer.open)` no quadro anterior, para o painel seguir os dois.
    files_open_before: (bool, bool),
    /// Largura animada da sidebar durante a troca aberta/compacta (`None` fora da animação).
    pub(crate) sidebar_anim: Option<f32>,
    /// A borda da sidebar aberta estava sendo arrastada no quadro anterior (grava ao soltar).
    sidebar_resizing: bool,
    /// Largura da área de trabalho no quadro atual (decide se a sidebar cabe com o painel direito).
    workspace_width: f32,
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
    /// Último texto selecionado na transcrição (conversa e trecho), a quem o menu de botão
    /// direito oferece "Copiar" e "Citar".
    pub quote_selection: Option<(String, String)>,
    /// Posição do menu de botão direito aberto sobre a seleção.
    pub quote_menu: Option<egui::Pos2>,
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
    pub skills: crate::ui::skills_page::SkillsUiState,
    pub(crate) orch: orchestration::OrchController,
    cli_login: cli_login::Logins,
    pub mcp_logins: mcp_login::McpLogins,
    /// Conta do Claude na página de configurações (`claude auth`).
    pub account: crate::ui::account::AccountState,
    /// Login do Antigravity na página de configurações (`agy acp --login`).
    pub agy_account: crate::ui::agy_account::AgyAccountState,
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
    /// Aba (painel, posição) com conversa rodando que o usuário pediu para fechar.
    tab_close_confirm: Option<(usize, usize)>,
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
        let (config, load_problem) = Config::load();
        let probe_dir = crate::config::probe_dir();
        let workers = Workers::start(cc.egui_ctx.clone(), &config, probe_dir.clone());
        crate::sources::mcp::set_node_direct_enabled(config.mcp_node_direct);
        crate::mcp_hub::set_enabled(config.mcp_shared);
        crate::mcp_hub::set_exclusive(config.mcp_exclusive.clone());
        crate::mcp_hub::set_global(config.mcp_global.clone());
        let mut app = Self::with_workers(&cc.egui_ctx, config, probe_dir, workers);
        if let Some(problem) = load_problem {
            app.report_config_problem(&problem);
        }
        app
    }

    pub(super) fn with_workers(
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
        let account = crate::ui::account::AccountState::new(probe_dir.clone());
        let agy_account = crate::ui::agy_account::AgyAccountState::new(probe_dir);
        let (attach_tx, attach_rx) = crossbeam_channel::unbounded();
        let (picked_tx, picked_rx) = crossbeam_channel::unbounded();
        let (gh_log_tx, gh_log_rx) = crossbeam_channel::unbounded();
        let (gh_open_tx, gh_open_rx) = crossbeam_channel::unbounded();
        let (file_index_tx, file_index_rx) = crossbeam_channel::unbounded();
        let opencode_executable =
            crate::sources::opencode_bin::find(config.opencode_binary.as_deref());
        let mut config = config;
        if opencode_executable.is_none() && config.last_provider == Provider::Opencode {
            config.last_provider = Provider::Claude;
        }
        Self {
            opencode_catalogs: Default::default(),
            opencode_account: Default::default(),
            opencode_executable,
            config,
            workers,
            threads: Vec::new(),
            claude_costs: Vec::new(),
            usage_events: Default::default(),
            usage_generation: 0,
            usage_modal: Default::default(),
            processes_modal: Default::default(),
            antigravity_error: None,
            codex_error: None,
            opencode_error: None,
            opencode_threads: Default::default(),
            codex_models: Vec::new(),
            threads_loaded: false,
            views: Vec::new(),
            suggestions: Vec::new(),
            usage: HashMap::new(),
            agy_account_usage: HashMap::new(),
            git: HashMap::new(),
            worktrees: worktrees::State::new(ctx.clone()),
            git_push: HashMap::new(),
            git_remote: HashMap::new(),
            git_panel_branch: None,
            github: HashMap::new(),
            workspace: Default::default(),
            panes_restored: false,
            panes_dirty: false,
            multi_selected: HashSet::new(),
            multi_anchor: None,
            confirm_delete: None,
            show_more: HashSet::new(),
            show_archived: HashSet::new(),
            search: String::new(),
            status: None,
            actions: Vec::new(),
            orch: Default::default(),
            app_update: crate::updater::State::Checking,
            keep_awake: crate::keep_awake::KeepAwake::new(),
            markdown: crate::ui::style::markdown_cache(),
            settings_open: false,
            settings_page: Default::default(),
            settings_search: String::new(),
            side_pane: None,
            files_open_before: (false, false),
            sidebar_anim: None,
            sidebar_resizing: false,
            workspace_width: 0.0,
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
            quote_selection: None,
            quote_menu: None,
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
            skills: Default::default(),
            cli_login: Default::default(),
            mcp_logins: Default::default(),
            account,
            agy_account,
            codex_account: Default::default(),
            changes: Default::default(),
            terminal_panel: Default::default(),
            command_cache: HashMap::new(),
            local_command_cache: HashMap::new(),
            chats: HashMap::new(),
            confirm_close: false,
            tab_close_confirm: None,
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
        let (provider, id) = self.selected()?;
        self.threads
            .iter()
            .find(|t| t.provider == *provider && &t.id == id)
    }

    pub(super) fn regroup(&mut self) {
        self.workers.set_git_projects(
            self.config
                .projects
                .iter()
                .map(|p| p.path.clone())
                .chain(self.worktree_paths().cloned())
                .collect(),
        );
        let deleted: HashSet<&str> = self.config.deleted.iter().map(String::as_str).collect();
        let active: Vec<Thread> = self
            .threads
            .iter()
            .filter(|t| !deleted.contains(t.key().as_str()))
            .cloned()
            .collect();
        self.discover_conversation_bindings(&active);
        self.views = projects::group_with(
            &self.config.projects,
            &active,
            self.config.manual_project_order,
            |thread| {
                self.config
                    .worktree_bindings
                    .get(&thread.key())
                    .map(|binding| binding.project.as_path())
                    .or_else(|| self.worktree_owner(&thread.cwd).map(PathBuf::as_path))
            },
        );
        let ignored: Vec<PathBuf> = self
            .ignored_dirs
            .iter()
            .chain(&self.config.ignored_suggestions)
            .cloned()
            .collect();
        let ungrouped: Vec<_> = active
            .into_iter()
            .filter(|thread| {
                !self.config.worktree_bindings.contains_key(&thread.key())
                    && self.worktree_owner(&thread.cwd).is_none()
            })
            .collect();
        self.suggestions =
            projects::suggestions(&self.config.projects, &ungrouped, &ignored, |p| p.is_dir());
    }

    /// Forma atual da sidebar: escondida, compacta ou aberta (derivada do `Config`).
    pub(crate) fn sidebar_mode(&self) -> SidebarMode {
        if !self.config.sidebar_visible {
            SidebarMode::Hidden
        } else if self.config.sidebar_compact {
            SidebarMode::Compact
        } else {
            SidebarMode::Expanded
        }
    }

    pub(super) fn active_cwd(&self, id: &str) -> Option<PathBuf> {
        if let Some(binding) = self.binding(id) {
            return Some(binding.path.clone());
        }
        self.chats.get(id).map(|c| c.cwd.clone()).or_else(|| {
            self.threads
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.cwd.clone())
        })
    }

    /// Estado agregado do CI do projeto ativo, para o ponto colorido na barra de título.
    pub(crate) fn active_ci_state(&self) -> Option<crate::sources::github::CiState> {
        if self.selected_uses_worktree() {
            return None;
        }
        let project = self.current_project()?;
        if !self.config.is_github_enabled_for(&project) {
            return None;
        }
        let git = self.git.get(&project)?.status()?;
        self.github
            .get(&project)?
            .result
            .as_ref()?
            .as_ref()
            .ok()?
            .ci_state(git.branch.as_deref()?, git.head_oid.as_deref()?)
    }

    /// Mantém o worker do GitHub sincronizado com o projeto ativo, branch e foco da janela.
    pub(super) fn sync_github_worker(&mut self, ctx: &egui::Context) {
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

    pub(crate) fn new_chat_cwd(&self) -> Option<PathBuf> {
        self.selected()
            .and_then(|(_, id)| {
                if let Some(binding) = self.binding(id) {
                    return Some(binding.project.clone());
                }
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
        let from_selected = self.selected().and_then(|(_, id)| {
            if let Some(binding) = self.binding(id) {
                return Some(binding.project.clone());
            }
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

    pub(crate) fn current_working_directory(&self) -> Option<PathBuf> {
        if let Some((_, id)) = self.selected() {
            if !self.worktree_available(id) {
                return None;
            }
            if let Some(cwd) = self.active_cwd(id)
                && (self.binding(id).is_some() || self.worktree_owner(&cwd).is_some())
            {
                return Some(cwd);
            }
        }
        self.current_project()
    }

    pub fn running_chats(&self) -> usize {
        self.chats
            .values()
            .filter(|c| c.running || c.tasks.has_active())
            .count()
            + self.orchestration_runs_working()
    }
}
