//! Workers em segundo plano: leitura das sessões e sondagem das cotas. Mandam os resultados para
//! a UI por canal e pedem um repaint.

mod codex;
mod opencode;
mod watchers;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::chat::codex_protocol::{ModelInfo, SkillInfo};
use crate::model::{Provider, ProviderUsage, Thread, UsageEvent, UsageKey};
use crate::sources::commands::{self, SlashCommand};
use crate::sources::git::{GitChanges, GitStatus};
use crate::sources::git::{PushRequest, RemoteReview};
use crate::sources::github::{GithubError, GithubSnapshot};
use crate::sources::{
    SourceError, agy_sessions, agy_tokens, claude_sessions, cli_models, codex_tokens,
};
use crate::ui::mcp_sync_card::SyncView;
use codex::{
    CodexService, CodexServiceHandle, codex_home, list_codex_threads, spawn_codex_catalog,
    spawn_usage,
};
use watchers::{McpCmd, spawn_git, spawn_git_remote, spawn_github, spawn_mcp};

pub enum Update {
    Threads {
        claude: Vec<Thread>,
        /// Gasto de cada resposta do Claude (com subagentes), para somar por janela.
        claude_costs: Vec<UsageEvent>,
        /// Eventos do Codex e do Antigravity para o visualizador de uso.
        other_tokens: Vec<UsageEvent>,
        antigravity: Result<Vec<Thread>, SourceError>,
        codex: Result<Vec<Thread>, SourceError>,
        opencode: Result<Vec<Thread>, SourceError>,
    },
    CodexModels {
        binary: Option<PathBuf>,
        models: Vec<ModelInfo>,
    },
    CodexSkills {
        cwd: PathBuf,
        request_id: u64,
        result: Result<Vec<SkillInfo>, String>,
    },
    CodexSkillsChanged,
    UsageStarted(UsageKey),
    AppUpdateState(crate::updater::State),
    Usage {
        key: UsageKey,
        result: Result<ProviderUsage, SourceError>,
        at: DateTime<Utc>,
    },
    /// Estado do Git local de um projeto (`Ok(None)`: a pasta não é um repositório).
    Git {
        path: PathBuf,
        result: Result<Option<GitStatus>, SourceError>,
        at: DateTime<Utc>,
    },
    /// Arquivos alterados do projeto aberto no painel "Alterações".
    GitChanges {
        path: PathBuf,
        result: Result<GitChanges, SourceError>,
        at: DateTime<Utc>,
    },
    GitPushed {
        path: PathBuf,
        result: Result<crate::sources::git::PushOutcome, SourceError>,
    },
    GitRemote {
        path: PathBuf,
        review: Result<Option<Box<RemoteReview>>, SourceError>,
        pull: Option<Result<(), SourceError>>,
    },
    /// Sondagem do GitHub iniciada para este projeto.
    GithubStarted(PathBuf),
    /// Estado do GitHub (PR da branch e execuções do Actions) de um projeto.
    Github {
        path: PathBuf,
        result: Result<GithubSnapshot, GithubError>,
        at: DateTime<Utc>,
    },
    /// Os MCPs de um provider mudaram; com a sincronização aprovada, traz o resultado dela.
    Mcp(Option<Box<SyncView>>),
    /// Lista de comandos `/` e skills descoberta via probe em segundo plano.
    Commands {
        provider: Provider,
        cwd: Option<PathBuf>,
        commands: Vec<SlashCommand>,
    },
}

/// Pedidos para a thread de cotas.
pub(super) enum UsageCmd {
    /// Sondar agora (botão "Atualizar").
    Now,
    /// Sondar só uma conta do Antigravity após um turno (no máximo uma vez por minuto).
    AntigravityTurnDone(Option<String>),
    /// Novo intervalo entre sondagens, em minutos.
    Interval(u64),
    /// Atualiza a lista de contas extras do Antigravity e sonda imediatamente.
    SetAgyAccounts(Vec<String>),
    /// Caminho configurado do OpenCode (`None` = busca automática); sonda imediatamente.
    SetOpencodeBinary(Option<PathBuf>),
}

pub(super) enum CodexCatalogCmd {
    Load { cwd: PathBuf, request_id: u64 },
    SetBinary(Option<PathBuf>),
}

/// Pedidos para a thread do Git.
pub(super) enum GitCmd {
    /// Pastas dos projetos; uma lista nova reconfigura o watcher e lê os projetos novos.
    SetProjects(Vec<PathBuf>),
    /// Reler o projeto que contém esta pasta (ex.: fim de turno de um chat nela).
    Refresh(PathBuf),
    /// Projeto cujo painel "Alterações" está aberto (lista os arquivos a cada leitura).
    WatchChanges(Option<PathBuf>),
}

pub(crate) enum GitRemoteCmd {
    Refresh(PathBuf),
    Pull(PathBuf, Box<RemoteReview>),
    Push(PathBuf, PushRequest, Option<Box<RemoteReview>>),
}

/// Pedidos para a thread do GitHub (`gh`).
pub(super) enum GithubCmd {
    /// Projeto selecionado no momento, sua branch e se a integração está ligada para ele.
    SetActive {
        path: Option<PathBuf>,
        branch: Option<String>,
        enabled: bool,
    },
    /// Janela em foco (2 min) ou fora de foco (10 min).
    SetFocused(bool),
    /// Configuração global (liga/desliga e intervalo em foco).
    SetConfig {
        enabled: bool,
        interval_minutes: u64,
    },
    /// Botão "Atualizar" do card do GitHub.
    RefreshNow {
        path: PathBuf,
        branch: Option<String>,
    },
    /// Detectamos um `git push` (ahead caiu a 0): agenda leitura de runs em 15 s.
    PushDetected {
        path: PathBuf,
        branch: Option<String>,
    },
}

pub struct Workers {
    pub updates: Receiver<Update>,
    usage_cmds: Sender<UsageCmd>,
    codex_catalog_cmds: Sender<CodexCatalogCmd>,
    git_cmds: Sender<GitCmd>,
    git_remote_cmds: Sender<GitRemoteCmd>,
    github_cmds: Sender<GithubCmd>,
    /// Caminho configurado do `codex`, para o observador dos MCPs.
    mcp_cmds: Sender<McpCmd>,
    opencode_cmds: Sender<Option<PathBuf>>,
    update_cmds: Sender<crate::updater::Command>,
    /// Lista compartilhada de IDs de contas extras do Antigravity (lida pelo worker de sessões).
    agy_accounts: Arc<Mutex<Vec<String>>>,
}

impl Workers {
    #[cfg(test)]
    pub(crate) fn with_test_updates() -> (Self, Sender<Update>) {
        let (tx, updates) = unbounded();
        let workers = Self {
            updates,
            usage_cmds: unbounded().0,
            codex_catalog_cmds: unbounded().0,
            git_cmds: unbounded().0,
            git_remote_cmds: unbounded().0,
            github_cmds: unbounded().0,
            mcp_cmds: unbounded().0,
            opencode_cmds: unbounded().0,
            update_cmds: unbounded().0,
            agy_accounts: Arc::new(Mutex::new(Vec::new())),
        };
        (workers, tx)
    }

    pub fn start(ctx: egui::Context, config: &crate::config::Config, probe_dir: PathBuf) -> Self {
        let codex_binary = config.codex_binary.clone();
        let agy_account_ids = config.agy_account_ids();
        let (opencode_cmds, opencode_rx) = unbounded();
        let _ = opencode_cmds.send(config.opencode_binary.clone());
        let (tx, updates) = unbounded();
        let (usage_cmds, refresh_rx) = unbounded();
        let (codex_catalog_cmds, codex_catalog_rx) = unbounded();
        let (git_cmds, git_rx) = unbounded();
        let (git_remote_cmds, git_remote_rx) = unbounded();
        let (github_cmds, github_rx) = unbounded();
        let (mcp_cmds, mcp_rx) = unbounded();
        let agy_accounts = Arc::new(Mutex::new(agy_account_ids.clone()));
        spawn_mcp(
            ctx.clone(),
            tx.clone(),
            mcp_rx,
            codex_binary.clone(),
            config.opencode_binary.clone(),
        );
        let codex_service = Arc::new(Mutex::new(CodexService {
            binary: codex_binary,
            ..Default::default()
        }));
        spawn_sessions(
            ctx.clone(),
            tx.clone(),
            codex_service.clone(),
            agy_accounts.clone(),
            opencode_rx,
        );
        spawn_codex_catalog(
            ctx.clone(),
            tx.clone(),
            codex_catalog_rx,
            codex_service.clone(),
            usage_cmds.clone(),
        );
        spawn_git(ctx.clone(), tx.clone(), git_rx);
        spawn_git_remote(ctx.clone(), tx.clone(), git_remote_rx);
        spawn_github(
            ctx.clone(),
            tx.clone(),
            github_rx,
            config.github_enabled,
            config.github_refresh_minutes,
        );
        let update_cmds = crate::updater::spawn(ctx.clone(), tx.clone());
        spawn_command_probe(ctx.clone(), tx.clone(), probe_dir.clone());
        spawn_usage(
            ctx,
            tx,
            refresh_rx,
            config.refresh_minutes,
            probe_dir,
            codex_service,
            agy_account_ids,
            config.opencode_binary.clone(),
        );
        Self {
            updates,
            usage_cmds,
            codex_catalog_cmds,
            git_cmds,
            git_remote_cmds,
            github_cmds,
            mcp_cmds,
            opencode_cmds,
            update_cmds,
            agy_accounts,
        }
    }

    pub fn set_opencode_binary(&self, binary: Option<PathBuf>) {
        let _ = self
            .usage_cmds
            .send(UsageCmd::SetOpencodeBinary(binary.clone()));
        let _ = self.mcp_cmds.send(McpCmd::Opencode(binary.clone()));
        let _ = self.opencode_cmds.send(binary);
    }

    pub fn request_app_update(&self, command: crate::updater::Command) -> bool {
        self.update_cmds.send(command).is_ok()
    }

    /// Informa as pastas dos projetos ao worker do Git (lista igual à anterior não faz nada).
    pub fn set_git_projects(&self, paths: Vec<PathBuf>) {
        let _ = self.git_cmds.send(GitCmd::SetProjects(paths));
    }

    /// Liga a lista de alterações do projeto (painel aberto) ou desliga (`None`).
    pub fn watch_git_changes(&self, project: Option<PathBuf>) {
        let _ = self.git_cmds.send(GitCmd::WatchChanges(project));
    }

    /// Relê o estado do Git do projeto que contém `path`.
    pub fn refresh_git(&self, path: PathBuf) {
        let _ = self.git_cmds.send(GitCmd::Refresh(path));
    }

    /// Pede uma nova sondagem das cotas agora (botão "Atualizar").
    pub fn refresh_usage(&self) {
        let _ = self.usage_cmds.send(UsageCmd::Now);
    }

    pub fn set_codex_binary(&self, binary: Option<PathBuf>) {
        let _ = self.mcp_cmds.send(McpCmd::Codex(binary.clone()));
        let _ = self
            .codex_catalog_cmds
            .send(CodexCatalogCmd::SetBinary(binary));
    }

    pub fn load_codex_skills(&self, cwd: PathBuf, request_id: u64) {
        let _ = self
            .codex_catalog_cmds
            .send(CodexCatalogCmd::Load { cwd, request_id });
    }

    /// Avisa que um turno do Antigravity terminou: dispara `/usage` no máximo uma vez por minuto.
    pub fn notify_agy_turn_done(&self, account_id: Option<String>) {
        let _ = self
            .usage_cmds
            .send(UsageCmd::AntigravityTurnDone(account_id));
    }

    /// Atualiza as contas extras do Antigravity nos workers de sessões e de cotas.
    pub fn set_agy_accounts(&self, ids: Vec<String>) {
        if let Ok(mut guard) = self.agy_accounts.lock() {
            *guard = ids.clone();
        }
        let _ = self.usage_cmds.send(UsageCmd::SetAgyAccounts(ids));
    }

    /// Muda o intervalo das sondagens automáticas (vale a partir da próxima espera).
    pub fn set_usage_interval(&self, minutes: u64) {
        let _ = self.usage_cmds.send(UsageCmd::Interval(minutes));
    }

    /// Informa ao worker do GitHub qual projeto/branch está ativo e se o GitHub está ligado nele.
    pub fn set_github_active(&self, path: Option<PathBuf>, branch: Option<String>, enabled: bool) {
        let _ = self.github_cmds.send(GithubCmd::SetActive {
            path,
            branch,
            enabled,
        });
    }

    pub fn set_github_focused(&self, focused: bool) {
        let _ = self.github_cmds.send(GithubCmd::SetFocused(focused));
    }

    pub fn set_github_config(&self, enabled: bool, interval_minutes: u64) {
        let _ = self.github_cmds.send(GithubCmd::SetConfig {
            enabled,
            interval_minutes,
        });
    }

    pub fn refresh_github(&self, path: PathBuf, branch: Option<String>) {
        let _ = self
            .github_cmds
            .send(GithubCmd::RefreshNow { path, branch });
    }

    pub fn notify_git_push(&self, path: PathBuf, branch: Option<String>) {
        let _ = self
            .github_cmds
            .send(GithubCmd::PushDetected { path, branch });
    }

    pub(crate) fn git_remote(&self, command: GitRemoteCmd) -> bool {
        self.git_remote_cmds.send(command).is_ok()
    }
}

const SESSIONS_POLL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_millis(800);

fn spawn_sessions(
    ctx: egui::Context,
    tx: Sender<Update>,
    codex_service: CodexServiceHandle,
    agy_accounts: Arc<Mutex<Vec<String>>>,
    opencode_rx: Receiver<Option<PathBuf>>,
) {
    std::thread::Builder::new()
        .name("sessoes".into())
        .spawn(move || {
            let projects_dir = claude_sessions::claude_dir().map(|d| d.join("projects"));
            let (fs_tx, fs_rx) = unbounded::<notify::Result<notify::Event>>();
            let (codex_fs_tx, codex_fs_rx) = unbounded::<notify::Result<notify::Event>>();
            // Sem o watcher (pasta ainda inexistente ou erro do SO), a releitura a cada 30 s cobre
            // e o watcher tenta anexar novamente assim que a pasta for criada.
            let mut oc = opencode::Index::default();
            let mut claude_watcher: Option<notify::RecommendedWatcher> = None;
            let mut codex_watcher: Option<notify::RecommendedWatcher> = None;
            let mut codex_watch_path = None;

            let mut cache = claude_sessions::ClaudeSessionCache::default();
            let mut codex_cache = codex_tokens::CodexTokenCache::default();
            let mut agy_cache = agy_tokens::AgyTokenCache::default();
            loop {
                if claude_watcher.is_none()
                    && let Some(dir) = &projects_dir
                    && dir.is_dir()
                {
                    let callback_tx = fs_tx.clone();
                    if let Ok(mut w) = notify::recommended_watcher(move |event| {
                        let _ = callback_tx.send(event);
                    }) && w.watch(dir, notify::RecursiveMode::Recursive).is_ok()
                    {
                        claude_watcher = Some(w);
                    }
                }
                for binary in opencode_rx.try_iter() {
                    oc.configure(binary);
                }
                let opencode = oc.scan(&fs_tx);
                let opencode_events = oc.usage_events();
                let claude = projects_dir
                    .as_deref()
                    .map(|d| cache.scan(d))
                    .unwrap_or_default();
                let mut other_tokens = codex_home(&codex_service)
                    .or_else(codex_tokens::codex_dir)
                    .map(|dir| codex_cache.scan(&dir))
                    .unwrap_or_default();
                let agy_ids = agy_accounts.lock().map(|g| g.clone()).unwrap_or_default();
                let agy_entries = agy_sessions::db_paths_all(&agy_ids);
                let antigravity = agy_sessions::read_all_with_accounts(&agy_entries);
                if let Ok(threads) = &antigravity {
                    let agy_paths: Vec<PathBuf> = agy_entries.into_iter().map(|(_, p)| p).collect();
                    other_tokens.extend(agy_cache.scan(&agy_paths, threads));
                }
                other_tokens.extend(opencode_events);
                let codex = list_codex_threads(
                    &codex_service,
                    &std::env::current_dir().unwrap_or_default(),
                    &ctx,
                );
                let desired_watch = codex_home(&codex_service).map(|home| {
                    let sessions = home.join("sessions");
                    if sessions.is_dir() {
                        (sessions, notify::RecursiveMode::Recursive)
                    } else {
                        (home, notify::RecursiveMode::NonRecursive)
                    }
                });
                if desired_watch.as_ref().map(|(path, _)| path) != codex_watch_path.as_ref() {
                    let old_watcher = codex_watcher.take();
                    drop(old_watcher);
                    codex_watch_path = None;
                    if let Some((path, mode)) = desired_watch
                        && path.is_dir()
                    {
                        let callback_tx = codex_fs_tx.clone();
                        if let Ok(mut watcher) = notify::recommended_watcher(move |event| {
                            let _ = callback_tx.send(event);
                        }) && watcher.watch(&path, mode).is_ok()
                        {
                            codex_watcher = Some(watcher);
                            codex_watch_path = Some(path);
                        }
                    }
                }
                if tx
                    .send(Update::Threads {
                        claude: claude.threads,
                        claude_costs: claude.costs,
                        other_tokens,
                        antigravity,
                        codex,
                        opencode,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();

                // Espera uma mudança em disco (ou o tempo de releitura) e junta a rajada de
                // eventos que o Claude gera ao escrever.
                let changed = crossbeam_channel::select! {
                    recv(opencode_rx) -> binary => {
                        let Ok(binary) = binary else { return; };
                        oc.configure(binary);
                        continue;
                    },
                    recv(fs_rx) -> event => event.is_ok(),
                    recv(codex_fs_rx) -> event => event.is_ok(),
                    default(SESSIONS_POLL) => false,
                };
                if changed {
                    loop {
                        crossbeam_channel::select! {
                            recv(fs_rx) -> _ => {},
                            recv(codex_fs_rx) -> _ => {},
                            default(DEBOUNCE) => break,
                        }
                    }
                }
            }
        })
        .expect("thread de sessões");
}

/// Probe único na inicialização: pergunta ao `claude -p` (0 tokens, sem persistir sessão)
/// a lista exata de comandos `/`, skills instalados e modelos, e ao `agy models` os modelos dele.
fn spawn_command_probe(ctx: egui::Context, tx: Sender<Update>, probe_dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("comandos".into())
        .spawn(move || {
            let _ = std::fs::create_dir_all(&probe_dir);
            if let Ok(Some(response)) = commands::probe_claude_init(&probe_dir) {
                cli_models::set(Provider::Claude, cli_models::parse_claude(&response));
                let cmds = commands::parse_claude_commands(&response);
                if !cmds.is_empty() {
                    let _ = tx.send(Update::Commands {
                        provider: Provider::Claude,
                        cwd: None,
                        commands: cmds,
                    });
                }
                ctx.request_repaint();
            }
            if let Ok(models) = cli_models::fetch_agy(&probe_dir) {
                cli_models::set(Provider::Antigravity, models);
                ctx.request_repaint();
            }
        });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    #[test]
    fn workers_dispara_comandos_nos_canais_sem_panico() {
        let (workers, _tx) = super::Workers::with_test_updates();
        workers.set_git_projects(vec![PathBuf::from("C:/proj")]);
        workers.watch_git_changes(Some(PathBuf::from("C:/proj")));
        workers.refresh_git(PathBuf::from("C:/proj"));
        workers.refresh_usage();
        workers.set_codex_binary(None);
        workers.load_codex_skills(PathBuf::from("C:/proj"), 1);
        workers.notify_agy_turn_done(None);
        workers.set_agy_accounts(vec!["trabalho".into()]);
        workers.set_usage_interval(10);
        workers.set_github_active(Some(PathBuf::from("C:/proj")), Some("main".into()), true);
        workers.set_github_focused(true);
        workers.set_github_config(true, 5);
        workers.refresh_github(PathBuf::from("C:/proj"), Some("main".into()));
        workers.notify_git_push(PathBuf::from("C:/proj"), Some("main".into()));
        assert!(!workers.request_app_update(crate::updater::Command::Check));
    }
}
