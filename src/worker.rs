//! Workers em segundo plano: leitura das sessões e sondagem das cotas. Mandam os resultados para
//! a UI por canal e pedem um repaint.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::sources::commands::{self, SlashCommand};
use crate::sources::git::{self, GitChanges, GitStatus};
use crate::sources::{SourceError, agy_sessions, agy_usage, claude_sessions, claude_usage};

pub enum Update {
    Threads {
        claude: Vec<Thread>,
        /// Gasto de cada resposta do Claude (com subagentes), para somar por janela.
        claude_costs: Vec<CostEvent>,
        antigravity: Result<Vec<Thread>, SourceError>,
    },
    UsageStarted(Provider),
    /// Uma versão nova do Prumo foi baixada e está pronta para aplicar.
    AppUpdateReady {
        version: String,
        info: Box<velopack::UpdateInfo>,
    },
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

/// Pedidos para a thread do Git.
enum GitCmd {
    /// Pastas dos projetos; uma lista nova reconfigura o watcher e lê os projetos novos.
    SetProjects(Vec<PathBuf>),
    /// Reler o projeto que contém esta pasta (ex.: fim de turno de um chat nela).
    Refresh(PathBuf),
    /// Projeto cujo painel "Alterações" está aberto (lista os arquivos a cada leitura).
    WatchChanges(Option<PathBuf>),
}

pub struct Workers {
    pub updates: Receiver<Update>,
    usage_cmds: Sender<UsageCmd>,
    git_cmds: Sender<GitCmd>,
}

impl Workers {
    pub fn start(ctx: egui::Context, refresh_minutes: u64, probe_dir: PathBuf) -> Self {
        let (tx, updates) = unbounded();
        let (usage_cmds, refresh_rx) = unbounded();
        let (git_cmds, git_rx) = unbounded();
        spawn_sessions(ctx.clone(), tx.clone());
        spawn_git(ctx.clone(), tx.clone(), git_rx);
        crate::updater::spawn(ctx.clone(), tx.clone());
        spawn_command_probe(ctx.clone(), tx.clone(), probe_dir.clone());
        spawn_usage(ctx, tx, refresh_rx, refresh_minutes, probe_dir);
        Self {
            updates,
            usage_cmds,
            git_cmds,
        }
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

    /// Avisa que um turno do Antigravity terminou: dispara `/usage` no máximo uma vez por minuto.
    pub fn notify_agy_turn_done(&self) {
        let _ = self.usage_cmds.send(UsageCmd::AntigravityTurnDone);
    }

    /// Muda o intervalo das sondagens automáticas (vale a partir da próxima espera).
    pub fn set_usage_interval(&self, minutes: u64) {
        let _ = self.usage_cmds.send(UsageCmd::Interval(minutes));
    }
}

const SESSIONS_POLL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_millis(800);

fn spawn_sessions(ctx: egui::Context, tx: Sender<Update>) {
    std::thread::Builder::new()
        .name("sessoes".into())
        .spawn(move || {
            let projects_dir = claude_sessions::claude_dir().map(|d| d.join("projects"));
            let (fs_tx, fs_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
            // Sem o watcher (pasta inexistente, erro do SO), a releitura a cada 30 s cobre.
            let _watcher = projects_dir.as_ref().and_then(|dir| {
                let mut w = notify::recommended_watcher(fs_tx).ok()?;
                w.watch(dir, notify::RecursiveMode::Recursive).ok()?;
                Some(w)
            });

            let mut cache = claude_sessions::ClaudeSessionCache::default();
            loop {
                let claude = projects_dir
                    .as_deref()
                    .map(|d| cache.scan(d))
                    .unwrap_or_default();
                let antigravity = agy_sessions::read_all(&agy_sessions::db_paths());
                if tx
                    .send(Update::Threads {
                        claude: claude.threads,
                        claude_costs: claude.costs,
                        antigravity,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();

                // Espera uma mudança em disco (ou o tempo de releitura) e junta a rajada de
                // eventos que o Claude gera ao escrever.
                if fs_rx.recv_timeout(SESSIONS_POLL).is_ok() {
                    while fs_rx.recv_timeout(DEBOUNCE).is_ok() {}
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
                for h in handles {
                    let _ = h.join();
                }

                // Espera o intervalo ou um "Atualizar"; trocar o intervalo recomeça a espera.
                let mut deadline = std::time::Instant::now() + interval;
                loop {
                    let wait = deadline.saturating_duration_since(std::time::Instant::now());
                    match refresh_rx.recv_timeout(wait) {
                        Ok(UsageCmd::Now) => {
                            // Cliques repetidos em "Atualizar" viram uma sondagem só.
                            while refresh_rx.try_recv().is_ok() {}
                            break;
                        }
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
    use super::relevant_git_event;
    use std::path::Path;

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
