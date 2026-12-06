//! Workers em segundo plano: leitura das sessões e sondagem das cotas. Mandam os resultados para
//! a UI por canal e pedem um repaint.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::chat::codex_protocol::{ModelInfo, SkillInfo};
use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::sources::commands::{self, SlashCommand};
use crate::sources::git::{self, GitChanges, GitStatus};
use crate::sources::github::{self, GithubError, GithubSnapshot};
use crate::sources::{SourceError, agy_sessions, agy_usage, claude_sessions, claude_usage, mcp};
use crate::ui::mcp_sync_card::{self, SyncView};

pub enum Update {
    Threads {
        claude: Vec<Thread>,
        /// Gasto de cada resposta do Claude (com subagentes), para somar por janela.
        claude_costs: Vec<CostEvent>,
        antigravity: Result<Vec<Thread>, SourceError>,
        codex: Result<Vec<Thread>, SourceError>,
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
    UsageStarted(Provider),
    AppUpdateState(crate::updater::State),
    Usage {
        provider: Provider,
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
enum UsageCmd {
    /// Sondar agora (botão "Atualizar").
    Now,
    /// Sondar só o Antigravity após um turno (no máximo uma vez por minuto).
    AntigravityTurnDone,
    /// Novo intervalo entre sondagens, em minutos.
    Interval(u64),
}

enum CodexCatalogCmd {
    Load { cwd: PathBuf, request_id: u64 },
    SetBinary(Option<PathBuf>),
}

/// Pedidos para a thread do Git.
enum GitCmd {
    /// Pastas dos projetos; uma lista nova reconfigura o watcher e lê os projetos novos.
    SetProjects(Vec<PathBuf>),
    /// Reler o projeto que contém esta pasta (ex.: fim de turno de um chat nela).
    Refresh(PathBuf),
    /// Projeto cujo painel "Alterações" está aberto (lista os arquivos a cada leitura).
    WatchChanges(Option<PathBuf>),
}

/// Pedidos para a thread do GitHub (`gh`).
enum GithubCmd {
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
    github_cmds: Sender<GithubCmd>,
    /// Caminho configurado do `codex`, para o observador dos MCPs.
    mcp_cmds: Sender<Option<PathBuf>>,
    update_cmds: Sender<crate::updater::Command>,
}

#[derive(Default)]
struct CodexService {
    binary: Option<PathBuf>,
    rpc: Option<crate::sources::codex_rpc::CodexRpc>,
    home: Option<PathBuf>,
}

type CodexServiceHandle = Arc<Mutex<CodexService>>;

impl Workers {
    #[cfg(test)]
    pub(crate) fn with_test_updates() -> (Self, Sender<Update>) {
        let (tx, updates) = unbounded();
        let workers = Self {
            updates,
            usage_cmds: unbounded().0,
            codex_catalog_cmds: unbounded().0,
            git_cmds: unbounded().0,
            github_cmds: unbounded().0,
            mcp_cmds: unbounded().0,
            update_cmds: unbounded().0,
        };
        (workers, tx)
    }

    pub fn start(
        ctx: egui::Context,
        refresh_minutes: u64,
        codex_binary: Option<PathBuf>,
        github_enabled: bool,
        github_refresh_minutes: u64,
        probe_dir: PathBuf,
    ) -> Self {
        let (tx, updates) = unbounded();
        let (usage_cmds, refresh_rx) = unbounded();
        let (codex_catalog_cmds, codex_catalog_rx) = unbounded();
        let (git_cmds, git_rx) = unbounded();
        let (github_cmds, github_rx) = unbounded();
        let (mcp_cmds, mcp_rx) = unbounded();
        spawn_mcp(ctx.clone(), tx.clone(), mcp_rx, codex_binary.clone());
        let codex_service = Arc::new(Mutex::new(CodexService {
            binary: codex_binary,
            ..Default::default()
        }));
        spawn_sessions(ctx.clone(), tx.clone(), codex_service.clone());
        spawn_codex_catalog(
            ctx.clone(),
            tx.clone(),
            codex_catalog_rx,
            codex_service.clone(),
            usage_cmds.clone(),
        );
        spawn_git(ctx.clone(), tx.clone(), git_rx);
        spawn_github(
            ctx.clone(),
            tx.clone(),
            github_rx,
            github_enabled,
            github_refresh_minutes,
        );
        let update_cmds = crate::updater::spawn(ctx.clone(), tx.clone());
        spawn_command_probe(ctx.clone(), tx.clone(), probe_dir.clone());
        spawn_usage(
            ctx,
            tx,
            refresh_rx,
            refresh_minutes,
            probe_dir,
            codex_service,
        );
        Self {
            updates,
            usage_cmds,
            codex_catalog_cmds,
            git_cmds,
            github_cmds,
            mcp_cmds,
            update_cmds,
        }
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
        let _ = self.mcp_cmds.send(binary.clone());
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
    pub fn notify_agy_turn_done(&self) {
        let _ = self.usage_cmds.send(UsageCmd::AntigravityTurnDone);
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
}

const SESSIONS_POLL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_millis(800);

fn spawn_sessions(ctx: egui::Context, tx: Sender<Update>, codex_service: CodexServiceHandle) {
    std::thread::Builder::new()
        .name("sessoes".into())
        .spawn(move || {
            let projects_dir = claude_sessions::claude_dir().map(|d| d.join("projects"));
            let (fs_tx, fs_rx) = unbounded::<notify::Result<notify::Event>>();
            let (codex_fs_tx, codex_fs_rx) = unbounded::<notify::Result<notify::Event>>();
            // Sem o watcher (pasta inexistente, erro do SO), a releitura a cada 30 s cobre.
            let _watcher = projects_dir.as_ref().and_then(|dir| {
                let callback_tx = fs_tx.clone();
                let mut w = notify::recommended_watcher(move |event| {
                    let _ = callback_tx.send(event);
                })
                .ok()?;
                w.watch(dir, notify::RecursiveMode::Recursive).ok()?;
                Some(w)
            });
            let mut codex_watcher: Option<notify::RecommendedWatcher> = None;
            let mut codex_watch_path = None;

            let mut cache = claude_sessions::ClaudeSessionCache::default();
            loop {
                let claude = projects_dir
                    .as_deref()
                    .map(|d| cache.scan(d))
                    .unwrap_or_default();
                let antigravity = agy_sessions::read_all(&agy_sessions::db_paths());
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
                        antigravity,
                        codex,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();

                // Espera uma mudança em disco (ou o tempo de releitura) e junta a rajada de
                // eventos que o Claude gera ao escrever.
                let changed = crossbeam_channel::select! {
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

fn spawn_usage(
    ctx: egui::Context,
    tx: Sender<Update>,
    refresh_rx: Receiver<UsageCmd>,
    refresh_minutes: u64,
    probe_dir: PathBuf,
    codex_service: CodexServiceHandle,
) {
    let minutes = |m: u64| Duration::from_secs(m.max(1) * 60);
    let mut interval = minutes(refresh_minutes);
    let agy_cooldown = Duration::from_secs(60);
    let probe_one = |provider: Provider, tx: Sender<Update>, ctx: egui::Context, dir: PathBuf| {
        std::thread::spawn(move || {
            let _ = tx.send(Update::UsageStarted(provider));
            ctx.request_repaint();
            let result = match provider {
                Provider::Claude => claude_usage::fetch(&dir),
                Provider::Antigravity => agy_usage::fetch(&dir),
                Provider::Codex => Err(crate::sources::SourceError::new(
                    "Falha interna ao sondar a cota do Codex",
                )),
            };
            let _ = tx.send(Update::Usage {
                provider,
                result,
                at: Utc::now(),
            });
            ctx.request_repaint();
        })
    };
    std::thread::Builder::new()
        .name("cotas".into())
        .spawn(move || {
            loop {
                let mut last_agy = std::time::Instant::now();
                let handles: Vec<_> = [Provider::Claude, Provider::Antigravity]
                    .into_iter()
                    .map(|provider| probe_one(provider, tx.clone(), ctx.clone(), probe_dir.clone()))
                    .collect();
                let _ = tx.send(Update::UsageStarted(Provider::Codex));
                ctx.request_repaint();
                if let Some(update) = read_codex_models(&codex_service, &probe_dir, &ctx) {
                    let _ = tx.send(update);
                    ctx.request_repaint();
                }
                let codex_result = poll_codex_usage(&codex_service, &probe_dir, &ctx);
                let _ = tx.send(Update::Usage {
                    provider: Provider::Codex,
                    result: codex_result,
                    at: Utc::now(),
                });
                ctx.request_repaint();
                for h in handles {
                    let _ = h.join();
                }

                // Espera o intervalo ou um "Atualizar"; trocar o intervalo recomeça a espera.
                let mut deadline = Instant::now() + interval;
                let mut refresh_now = false;
                loop {
                    let wait = if refresh_now {
                        Duration::ZERO
                    } else {
                        deadline.saturating_duration_since(Instant::now())
                    };
                    match refresh_rx.recv_timeout(wait) {
                        Ok(UsageCmd::Now) => refresh_now = true,
                        Ok(UsageCmd::AntigravityTurnDone) => {
                            if last_agy.elapsed() >= agy_cooldown {
                                last_agy = std::time::Instant::now();
                                let _ = probe_one(
                                    Provider::Antigravity,
                                    tx.clone(),
                                    ctx.clone(),
                                    probe_dir.clone(),
                                );
                            }
                        }
                        Ok(UsageCmd::Interval(m)) => {
                            interval = minutes(m);
                            deadline = std::time::Instant::now() + interval;
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => break,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .expect("thread de cotas");
}

fn spawn_codex_catalog(
    ctx: egui::Context,
    tx: Sender<Update>,
    commands: Receiver<CodexCatalogCmd>,
    service: CodexServiceHandle,
    usage_cmds: Sender<UsageCmd>,
) {
    std::thread::Builder::new()
        .name("codex-skills".into())
        .spawn(move || {
            let tick = crossbeam_channel::tick(Duration::from_millis(500));
            loop {
                crossbeam_channel::select! {
                    recv(commands) -> command => match command {
                        Ok(CodexCatalogCmd::Load { cwd, request_id }) => {
                            let mut service = service.lock().unwrap();
                            let result = ensure_codex_service(&mut service, &cwd, &ctx)
                                .map_err(|error| error.message)
                                .and_then(|rpc| rpc.list_skills(&cwd).map_err(|error| format!("{error:#}")));
                            let _ = tx.send(Update::CodexSkills { cwd, request_id, result });
                            ctx.request_repaint();
                        }
                        Ok(CodexCatalogCmd::SetBinary(binary)) => {
                            let mut service = service.lock().unwrap();
                            if service.binary != binary {
                                reset_codex_service(&mut service);
                                service.binary = binary;
                                let _ = usage_cmds.send(UsageCmd::Now);
                            }
                        }
                        Err(_) => break,
                    },
                    recv(tick) -> _ => {
                        if let Ok(mut service) = service.try_lock()
                            && let Some(rpc) = &mut service.rpc
                            && rpc.take_notifications().iter().any(|event| event["method"] == "skills/changed")
                        {
                            let _ = tx.send(Update::CodexSkillsChanged);
                            ctx.request_repaint();
                        }
                    }
                }
            }
        })
        .expect("thread de skills do Codex");
}

fn read_codex_models(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Option<Update> {
    let mut service = service.lock().unwrap();
    let models = ensure_codex_service(&mut service, cwd, ctx)
        .ok()?
        .list_models()
        .ok()?;
    Some(Update::CodexModels {
        binary: service.binary.clone(),
        models,
    })
}

fn poll_codex_usage(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<ProviderUsage, SourceError> {
    let mut service = service.lock().unwrap();
    let rpc = ensure_codex_service(&mut service, cwd, ctx)?;
    let result = crate::sources::codex_usage::read(rpc);
    if result.is_err() {
        reset_codex_service(&mut service);
    }
    result
}

fn list_codex_threads(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<Vec<Thread>, SourceError> {
    let mut service = service.lock().unwrap();
    let rpc = ensure_codex_service(&mut service, cwd, ctx)?;
    let result = crate::sources::codex_sessions::list(rpc);
    if result.is_err() {
        reset_codex_service(&mut service);
    }
    result
}

fn ensure_codex_service<'a>(
    service: &'a mut CodexService,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<&'a mut crate::sources::codex_rpc::CodexRpc, SourceError> {
    if service.rpc.as_mut().is_some_and(|rpc| !rpc.is_alive()) {
        reset_codex_service(service);
    }
    if service.rpc.is_none() {
        let mut rpc =
            crate::sources::codex_rpc::CodexRpc::spawn(service.binary.as_deref(), cwd, ctx)
                .map_err(|error| SourceError::new(error.to_string()))?;
        let init = rpc
            .initialize(
                "prumo",
                "Prumo",
                env!("CARGO_PKG_VERSION"),
                Duration::from_secs(10),
            )
            .map_err(|error| SourceError::new(error.to_string()).check_login(Provider::Codex))?;
        if !init.codex_home.is_empty() {
            service.home = Some(PathBuf::from(init.codex_home));
        }
        service.rpc = Some(rpc);
    }
    Ok(service.rpc.as_mut().unwrap())
}

fn reset_codex_service(service: &mut CodexService) {
    if let Some(mut rpc) = service.rpc.take() {
        rpc.shutdown();
    }
    service.home = None;
}

fn codex_home(service: &CodexServiceHandle) -> Option<PathBuf> {
    service.lock().ok()?.home.clone()
}

/// Releitura dos MCPs, caso um evento se perca ou a pasta ainda não exista.
const MCP_POLL: Duration = Duration::from_secs(60);
const MCP_DEBOUNCE: Duration = Duration::from_secs(1);
/// O Claude regrava o `~/.claude.json` o tempo todo.
const MCP_MIN_GAP: Duration = Duration::from_secs(5);

/// Observa as configurações de MCP dos três providers e replica os servidores novos, depois da
/// primeira sincronização aprovada (`docs/mcp-sync.md`).
fn spawn_mcp(
    ctx: egui::Context,
    tx: Sender<Update>,
    cmd_rx: Receiver<Option<PathBuf>>,
    mut codex_binary: Option<PathBuf>,
) {
    std::thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            let files: Vec<PathBuf> = [
                mcp::claude_json_path(),
                mcp::agy_mcp_config_path(),
                mcp::codex_config_path(),
            ]
            .into_iter()
            .flatten()
            .collect();
            let (fs_tx, fs_rx) = unbounded::<notify::Result<notify::Event>>();
            let mut watcher = notify::recommended_watcher(move |ev| {
                let _ = fs_tx.send(ev);
            })
            .ok();
            let mut watched_dirs: HashSet<PathBuf> = HashSet::new();
            let mut last = None;
            let mut last_run = Instant::now() - MCP_MIN_GAP;
            let mut due = Instant::now();
            loop {
                let timeout = due.saturating_duration_since(Instant::now());
                crossbeam_channel::select! {
                    recv(cmd_rx) -> msg => match msg {
                        Ok(binary) => {
                            codex_binary = binary;
                            due = due.min(Instant::now() + MCP_DEBOUNCE);
                        }
                        Err(_) => return,
                    },
                    recv(fs_rx) -> ev => {
                        if let Ok(Ok(ev)) = ev
                            && ev.paths.iter().any(|path| is_one_of(path, &files))
                        {
                            // Sem adiar uma leitura já marcada (veja o worker do Git).
                            let at = (Instant::now() + MCP_DEBOUNCE).max(last_run + MCP_MIN_GAP);
                            due = due.min(at);
                        }
                    },
                    default(timeout) => {}
                }
                if Instant::now() < due {
                    continue;
                }
                // As pastas podem nascer depois (provider instalado com o Prumo aberto). Observa a
                // pasta, não o arquivo: os CLIs trocam o arquivo por outro ao gravar.
                if let Some(w) = watcher.as_mut() {
                    for dir in files.iter().filter_map(|f| f.parent()) {
                        if !watched_dirs.contains(dir)
                            && w.watch(dir, notify::RecursiveMode::NonRecursive).is_ok()
                        {
                            watched_dirs.insert(dir.to_path_buf());
                        }
                    }
                }
                last_run = Instant::now();
                due = last_run + MCP_POLL;
                if let Some(view) = mcp_sync_card::run_watched(codex_binary.as_deref(), &mut last) {
                    if tx.send(Update::Mcp(view.map(Box::new))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        })
        .expect("thread dos MCPs");
}

/// O Windows não diferencia maiúsculas nos caminhos.
fn is_one_of(path: &std::path::Path, files: &[PathBuf]) -> bool {
    let path = path.as_os_str().to_string_lossy().to_lowercase();
    files
        .iter()
        .any(|f| f.as_os_str().to_string_lossy().to_lowercase() == path)
}

/// Releitura de todos os repositórios, para pegar edições feitas fora do Git (editor, agente).
const GIT_POLL: Duration = Duration::from_secs(60);
/// Junta a rajada de eventos de uma operação do Git (commit, checkout, rebase).
const GIT_DEBOUNCE: Duration = Duration::from_millis(1000);
/// Intervalo mínimo entre leituras disparadas por eventos em `.git`: editores e outras ADEs rodam
/// `git status` a cada poucos segundos e regravam o `index` o tempo todo.
const GIT_MIN_GAP: Duration = Duration::from_secs(5);
/// Pequena espera num pedido explícito, para juntar pedidos seguidos.
const GIT_REFRESH_DELAY: Duration = Duration::from_millis(300);

/// Evento dentro de `.git` que pode mudar o `git status`? Ignora objetos, logs e travas, que
/// mudam muito e não dizem nada sozinhos (o `index`, o `HEAD` e as refs mudam junto).
fn relevant_git_event(rel: &std::path::Path) -> bool {
    let first = rel
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    if matches!(first.as_deref(), Some("objects" | "logs" | "lfs" | "hooks")) {
        return false;
    }
    rel.extension().is_none_or(|e| e != "lock")
}

/// Worker do Git: lê `git status` dos projetos ao abrir, a cada mudança em `.git` (com debounce),
/// a pedido (fim de turno) e a cada minuto. Nunca roda na thread da UI.
fn spawn_git(ctx: egui::Context, tx: Sender<Update>, cmd_rx: Receiver<GitCmd>) {
    std::thread::Builder::new()
        .name("git".into())
        .spawn(move || {
            let (fs_tx, fs_rx) = unbounded::<notify::Result<notify::Event>>();
            // Sem o watcher, a releitura a cada minuto e o fim de turno cobrem.
            let mut watcher = notify::recommended_watcher(move |ev| {
                let _ = fs_tx.send(ev);
            })
            .ok();
            let mut projects: Vec<PathBuf> = Vec::new();
            // Pasta `.git` observada -> projetos dentro daquele repositório.
            let mut watched: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
            let mut pending: HashSet<PathBuf> = HashSet::new();
            let mut flush_at: Option<Instant> = None;
            let mut next_poll = Instant::now() + GIT_POLL;
            let mut last_flush = Instant::now() - GIT_MIN_GAP;
            let mut changes_of: Option<PathBuf> = None;
            loop {
                let deadline = flush_at.map_or(next_poll, |f| f.min(next_poll));
                let timeout = deadline.saturating_duration_since(Instant::now());
                crossbeam_channel::select! {
                    recv(cmd_rx) -> msg => match msg {
                        Ok(GitCmd::SetProjects(list)) => {
                            if list != projects {
                                if let Some(w) = watcher.as_mut() {
                                    for dir in watched.keys() {
                                        let _ = w.unwatch(dir);
                                    }
                                }
                                watched.clear();
                                for p in &list {
                                    if let Some(g) = git::find_git_dir(p) {
                                        watched.entry(g).or_default().push(p.clone());
                                    }
                                }
                                if let Some(w) = watcher.as_mut() {
                                    for dir in watched.keys() {
                                        let _ = w.watch(dir, notify::RecursiveMode::Recursive);
                                    }
                                }
                                pending.extend(
                                    list.iter().filter(|p| !projects.contains(p)).cloned(),
                                );
                                projects = list;
                                flush_at = Some(Instant::now());
                            }
                        }
                        Ok(GitCmd::Refresh(path)) => {
                            let target = crate::projects::norm(&path);
                            for p in &projects {
                                if crate::projects::is_within(&target, &crate::projects::norm(p)) {
                                    pending.insert(p.clone());
                                }
                            }
                            flush_at.get_or_insert(Instant::now() + GIT_REFRESH_DELAY);
                        }
                        Ok(GitCmd::WatchChanges(project)) => {
                            if project != changes_of {
                                if let Some(p) = &project {
                                    pending.insert(p.clone());
                                    flush_at = Some(Instant::now());
                                }
                                changes_of = project;
                            }
                        }
                        Err(_) => return,
                    },
                    recv(fs_rx) -> ev => {
                        if let Ok(Ok(ev)) = ev {
                            for path in &ev.paths {
                                for (dir, ps) in &watched {
                                    if let Ok(rel) = path.strip_prefix(dir)
                                        && relevant_git_event(rel)
                                    {
                                        pending.extend(ps.iter().cloned());
                                        // Agenda sem adiar uma leitura já marcada: com eventos
                                        // contínuos, adiar a cada um nunca deixava ler.
                                        let at = (Instant::now() + GIT_DEBOUNCE)
                                            .max(last_flush + GIT_MIN_GAP);
                                        flush_at = Some(flush_at.map_or(at, |f| f.min(at)));
                                    }
                                }
                            }
                        }
                    },
                    default(timeout) => {}
                }

                let now = Instant::now();
                if now >= next_poll {
                    pending.extend(projects.iter().cloned());
                    next_poll = now + GIT_POLL;
                    flush_at = Some(now);
                }
                if flush_at.is_some_and(|f| now >= f) {
                    flush_at = None;
                    last_flush = now;
                    for path in pending.drain() {
                        let result = git::status(&path);
                        if changes_of.as_ref() == Some(&path)
                            && let Ok(Some(status)) = &result
                        {
                            let update = Update::GitChanges {
                                path: path.clone(),
                                result: git::changes(&path, status),
                                at: Utc::now(),
                            };
                            if tx.send(update).is_err() {
                                return;
                            }
                        }
                        let update = Update::Git {
                            path,
                            result,
                            at: Utc::now(),
                        };
                        if tx.send(update).is_err() {
                            return;
                        }
                    }
                    ctx.request_repaint();
                }
            }
        })
        .expect("thread do git");
}

/// Intervalo de sondagem do GitHub quando a janela está fora de foco (economiza cota).
const GITHUB_UNFOCUSED_POLL: Duration = Duration::from_secs(10 * 60);
/// Intervalo curto enquanto há um workflow rodando na branch ativa.
const GITHUB_RUNNING_POLL: Duration = Duration::from_secs(30);
/// Espera após detectar `git push` para o Actions registrar o run.
const GITHUB_AFTER_PUSH: Duration = Duration::from_secs(15);

/// Worker do GitHub (`gh`): sonda só o projeto ativo, nunca dispara duas chamadas simultâneas
/// para o mesmo projeto, acelera para 30 s enquanto houver CI rodando e 15 s após um push.
fn spawn_github(
    ctx: egui::Context,
    tx: Sender<Update>,
    cmd_rx: Receiver<GithubCmd>,
    initial_enabled: bool,
    initial_minutes: u64,
) {
    std::thread::Builder::new()
        .name("github".into())
        .spawn(move || {
            let (done_tx, done_rx) = unbounded::<(PathBuf, bool)>();
            let mut global_enabled = initial_enabled;
            let mut focus_interval = Duration::from_secs(initial_minutes.max(1) * 60);
            let mut focused = true;
            // (path, branch, enabled_for_project)
            let mut active: Option<(PathBuf, Option<String>, bool)> = None;
            let mut in_flight: HashSet<PathBuf> = HashSet::new();
            let mut last_fetched: HashMap<PathBuf, Instant> = HashMap::new();
            let mut last_branch: HashMap<PathBuf, Option<String>> = HashMap::new();
            let mut has_running: HashMap<PathBuf, bool> = HashMap::new();
            let mut push_due: Option<(Instant, PathBuf, Option<String>)> = None;

            let launch =
                |path: PathBuf,
                 branch: Option<String>,
                 in_flight: &mut HashSet<PathBuf>,
                 last_fetched: &mut HashMap<PathBuf, Instant>,
                 last_branch: &mut HashMap<PathBuf, Option<String>>| {
                    if !in_flight.insert(path.clone()) {
                        return;
                    }
                    last_fetched.insert(path.clone(), Instant::now());
                    last_branch.insert(path.clone(), branch.clone());
                    let _ = tx.send(Update::GithubStarted(path.clone()));
                    ctx.request_repaint();
                    let tx = tx.clone();
                    let ctx = ctx.clone();
                    let done_tx = done_tx.clone();
                    let _ = std::thread::Builder::new()
                        .name("gh-fetch".into())
                        .spawn(move || {
                            let result = github::fetch(&path, branch.as_deref());
                            let running =
                                result.as_ref().is_ok_and(GithubSnapshot::has_in_progress);
                            let _ = tx.send(Update::Github {
                                path: path.clone(),
                                result,
                                at: Utc::now(),
                            });
                            ctx.request_repaint();
                            let _ = done_tx.send((path, running));
                        });
                };

            loop {
                let now = Instant::now();
                let mut next_due: Option<Instant> = push_due.as_ref().map(|(at, _, _)| *at);
                if global_enabled
                    && let Some((path, _, true)) = &active
                    && !in_flight.contains(path)
                {
                    let period = if has_running.get(path).copied().unwrap_or(false) {
                        GITHUB_RUNNING_POLL
                    } else if focused {
                        focus_interval
                    } else {
                        focus_interval.max(GITHUB_UNFOCUSED_POLL)
                    };
                    let due = last_fetched.get(path).map_or(now, |last| *last + period);
                    next_due = Some(next_due.map_or(due, |d| d.min(due)));
                }

                let timeout = next_due.map_or(Duration::from_secs(60), |d| {
                    d.saturating_duration_since(now)
                });
                crossbeam_channel::select! {
                    recv(cmd_rx) -> msg => match msg {
                        Ok(GithubCmd::SetActive { path, branch, enabled }) => {
                            let changed = match (&active, &path) {
                                (Some((ap, ab, ae)), Some(p)) => {
                                    ap != p || ab != &branch || *ae != enabled
                                }
                                (None, None) => false,
                                _ => true,
                            };
                            if changed {
                                active = path.map(|p| (p, branch, enabled));
                                if global_enabled
                                    && let Some((p, b, true)) = active.clone()
                                {
                                    let branch_changed =
                                        last_branch.get(&p).is_some_and(|prev| prev != &b);
                                    let stale = last_fetched
                                        .get(&p)
                                        .is_none_or(|t| t.elapsed() >= focus_interval);
                                    if branch_changed || stale {
                                        launch(
                                            p,
                                            b,
                                            &mut in_flight,
                                            &mut last_fetched,
                                            &mut last_branch,
                                        );
                                    }
                                }
                            }
                        }
                        Ok(GithubCmd::SetFocused(f)) => {
                            focused = f;
                        }
                        Ok(GithubCmd::SetConfig { enabled, interval_minutes }) => {
                            global_enabled = enabled;
                            focus_interval = Duration::from_secs(interval_minutes.max(1) * 60);
                        }
                        Ok(GithubCmd::RefreshNow { path, branch }) => {
                            launch(
                                path,
                                branch,
                                &mut in_flight,
                                &mut last_fetched,
                                &mut last_branch,
                            );
                        }
                        Ok(GithubCmd::PushDetected { path, branch }) => {
                            if global_enabled {
                                push_due = Some((Instant::now() + GITHUB_AFTER_PUSH, path, branch));
                            }
                        }
                        Err(_) => return,
                    },
                    recv(done_rx) -> done => {
                        if let Ok((path, running)) = done {
                            in_flight.remove(&path);
                            has_running.insert(path, running);
                        }
                    },
                    default(timeout) => {}
                }

                let now = Instant::now();
                if let Some((at, path, branch)) = &push_due
                    && now >= *at
                {
                    let (p, b) = (path.clone(), branch.clone());
                    push_due = None;
                    if global_enabled {
                        launch(p, b, &mut in_flight, &mut last_fetched, &mut last_branch);
                    }
                }
                if global_enabled
                    && let Some((path, branch, true)) = active.clone()
                    && !in_flight.contains(&path)
                {
                    let period = if has_running.get(&path).copied().unwrap_or(false) {
                        GITHUB_RUNNING_POLL
                    } else if focused {
                        focus_interval
                    } else {
                        focus_interval.max(GITHUB_UNFOCUSED_POLL)
                    };
                    if last_fetched
                        .get(&path)
                        .is_none_or(|last| now.duration_since(*last) >= period)
                    {
                        launch(
                            path,
                            branch,
                            &mut in_flight,
                            &mut last_fetched,
                            &mut last_branch,
                        );
                    }
                }
            }
        })
        .expect("thread do github");
}

/// Probe único na inicialização: pergunta ao `claude -p` (0 tokens, sem persistir sessão)
/// a lista exata de comandos `/` e skills instalados.
fn spawn_command_probe(ctx: egui::Context, tx: Sender<Update>, probe_dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("comandos".into())
        .spawn(move || {
            let _ = std::fs::create_dir_all(&probe_dir);
            if let Ok(cmds) = commands::probe_claude_commands(&probe_dir)
                && !cmds.is_empty()
            {
                let _ = tx.send(Update::Commands {
                    provider: Provider::Claude,
                    cwd: None,
                    commands: cmds,
                });
                ctx.request_repaint();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{is_one_of, relevant_git_event};
    use std::path::{Path, PathBuf};

    #[test]
    fn so_os_arquivos_de_mcp_disparam_a_leitura() {
        let files = [PathBuf::from("C:/Users/x/.claude.json")];
        assert!(is_one_of(Path::new("C:/users/X/.claude.json"), &files));
        assert!(!is_one_of(Path::new("C:/Users/x/.claude.json.tmp"), &files));
        assert!(!is_one_of(Path::new("C:/Users/x/.gitconfig"), &files));
    }

    #[test]
    fn ignora_objetos_logs_e_travas_do_git() {
        assert!(relevant_git_event(Path::new("index")));
        assert!(relevant_git_event(Path::new("HEAD")));
        assert!(relevant_git_event(Path::new("refs/heads/main")));
        assert!(!relevant_git_event(Path::new("objects/ab/cdef")));
        assert!(!relevant_git_event(Path::new("logs/HEAD")));
        assert!(!relevant_git_event(Path::new("index.lock")));
    }
}
