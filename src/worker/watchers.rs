//! Observadores de arquivos (MCP e Git) e worker de polling do GitHub.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::sources::github::{self, GithubSnapshot};
use crate::sources::{SourceError, git, mcp};
use crate::ui::mcp_sync_card;

use super::{GitCmd, GitRemoteCmd, GithubCmd, Update};

/// Releitura dos MCPs, caso um evento se perca ou a pasta ainda não exista.
const MCP_POLL: Duration = Duration::from_secs(60);
const MCP_DEBOUNCE: Duration = Duration::from_secs(1);
/// O Claude regrava o `~/.claude.json` o tempo todo.
const MCP_MIN_GAP: Duration = Duration::from_secs(5);

/// Executável trocado nas configurações.
pub(super) enum McpCmd {
    Codex(Option<PathBuf>),
    Opencode(Option<PathBuf>),
}

/// Observa as configurações de MCP dos providers e replica os servidores novos, depois da
/// primeira sincronização aprovada (`docs/mcp-sync.md`).
pub(super) fn spawn_mcp(
    ctx: egui::Context,
    tx: Sender<Update>,
    cmd_rx: Receiver<McpCmd>,
    mut codex_binary: Option<PathBuf>,
    mut opencode_binary: Option<PathBuf>,
) {
    std::thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            let opencode_files = mcp::opencode::global_dir()
                .map(|dir| mcp::opencode::config_files(mcp::McpScope::User, Some(&dir), None))
                .unwrap_or_default();
            let files: Vec<PathBuf> = [
                mcp::claude_json_path(),
                mcp::agy_mcp_config_path(),
                mcp::codex_config_path(),
            ]
            .into_iter()
            .flatten()
            .chain(opencode_files)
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
                        Ok(cmd) => {
                            match cmd {
                                McpCmd::Codex(binary) => codex_binary = binary,
                                McpCmd::Opencode(binary) => opencode_binary = binary,
                            }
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
                if let Some(view) = mcp_sync_card::run_watched(
                    codex_binary.as_deref(),
                    opencode_binary.as_deref(),
                    &mut last,
                ) {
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
pub(super) fn spawn_git(ctx: egui::Context, tx: Sender<Update>, cmd_rx: Receiver<GitCmd>) {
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
                                        pending.extend(changes_of.iter().cloned());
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
                    pending.extend(changes_of.iter().cloned());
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

/// Separa a rede das leituras locais e serializa operações, inclusive para caminhos
/// diferentes que apontam para o mesmo repositório.
pub(super) fn spawn_git_remote(
    ctx: egui::Context,
    tx: Sender<Update>,
    commands: Receiver<GitRemoteCmd>,
) {
    std::thread::Builder::new()
        .name("git-remoto".into())
        .spawn(move || {
            while let Ok(command) = commands.recv() {
                let (path, update) = match command {
                    GitRemoteCmd::Push(path, request, review) => {
                        let result = match review {
                            Some(review) => git::push_reviewed(&path, &request, &review),
                            None => git::push(&path, &request),
                        };
                        let update = Update::GitPushed {
                            path: path.clone(),
                            result,
                        };
                        (path, update)
                    }
                    GitRemoteCmd::Refresh(path) => remote_update(path, None),
                    GitRemoteCmd::Pull(path, review) => {
                        let result = git::pull_reviewed(&path, &review);
                        remote_update(path, Some(result))
                    }
                };
                let result = git::status(&path);
                if tx
                    .send(Update::Git {
                        path,
                        result,
                        at: Utc::now(),
                    })
                    .is_err()
                    || tx.send(update).is_err()
                {
                    return;
                }
                ctx.request_repaint();
            }
        })
        .expect("thread do git remoto");
}

fn remote_update(path: PathBuf, pull: Option<Result<(), SourceError>>) -> (PathBuf, Update) {
    let review = git::refresh_remote(&path).map(|review| review.map(Box::new));
    let update = Update::GitRemote {
        path: path.clone(),
        review,
        pull,
    };
    (path, update)
}

/// Intervalo de sondagem do GitHub quando a janela está fora de foco (economiza cota).
const GITHUB_UNFOCUSED_POLL: Duration = Duration::from_secs(10 * 60);
/// Intervalo curto enquanto há um workflow rodando na branch ativa.
const GITHUB_RUNNING_POLL: Duration = Duration::from_secs(30);
/// Espera após detectar `git push` para o Actions registrar o run.
const GITHUB_AFTER_PUSH: Duration = Duration::from_secs(15);

/// Worker do GitHub (`gh`): sonda só o projeto ativo, nunca dispara duas chamadas simultâneas
/// para o mesmo projeto, acelera para 30 s enquanto houver CI rodando e 15 s após um push.
pub(super) fn spawn_github(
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
