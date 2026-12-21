//! Catálogo assíncrono e vínculo entre o projeto e a pasta de cada conversa.

pub(crate) mod cleanup;
mod dialog;
pub(crate) mod groups;
pub(crate) mod prs;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::config::WorktreeBinding;
use crate::projects::{is_within, norm};
use crate::sources::SourceError;
use crate::sources::git::worktrees::{self, Inventory, Worktree};

use super::PrumoApp;

enum Command {
    Poll {
        inspect: bool,
    },
    List,
    Create {
        branch: String,
        base: String,
        path: PathBuf,
    },
    Remove {
        tree: Worktree,
        common: PathBuf,
    },
    /// Procura worktrees com PR mesclado (consulta o `gh` na hora).
    Scan,
    Clean(Vec<cleanup::Item>),
}

struct Request {
    project: PathBuf,
    command: Command,
}

struct Reply {
    project: PathBuf,
    background: bool,
    inventory: Result<Inventory, SourceError>,
    blocked: HashMap<String, SourceError>,
    outcome: Option<Result<(), SourceError>>,
    created: Option<PathBuf>,
    cleanup: Option<cleanup::Outcome>,
}

pub(crate) struct State {
    tx: Sender<Request>,
    rx: Receiver<Reply>,
    inventories: HashMap<PathBuf, Result<Inventory, SourceError>>,
    blocked: HashMap<String, SourceError>,
    pending: HashSet<PathBuf>,
    polling: HashSet<PathBuf>,
    requested_at: Option<Instant>,
    modal: Option<dialog::Dialog>,
    /// Pastas com remoção em andamento: as conversas delas ficam bloqueadas.
    removing: Vec<PathBuf>,
    /// Grupo de cada conversa na sidebar, pela chave da conversa (sem entrada = pasta principal).
    pub(crate) places: HashMap<String, groups::Place>,
    /// Grupos abertos ou fechados à mão, contra o padrão (`groups::Kind::key`).
    pub(crate) toggled: HashSet<PathBuf>,
    pub(crate) prs: prs::Prs,
    last_changes_target: Option<(String, Option<PathBuf>, bool)>,
}

impl State {
    pub(super) fn new(ctx: egui::Context) -> Self {
        let prs = prs::Prs::new(ctx.clone());
        let (tx, requests) = unbounded::<Request>();
        let (replies, rx) = unbounded();
        std::thread::spawn(move || {
            for Request { project, command } in requests {
                let background = matches!(command, Command::Poll { .. });
                let inspect = !matches!(
                    command,
                    Command::Poll { inspect: false } | Command::Scan | Command::Clean(_)
                );
                let mut cleanup = None;
                let (outcome, created) = match command {
                    Command::Poll { .. } | Command::List => (None, None),
                    Command::Scan => {
                        cleanup = Some(cleanup::Outcome::Scanned(cleanup::scan(&project)));
                        (None, None)
                    }
                    Command::Clean(items) => {
                        cleanup = Some(cleanup::Outcome::Cleaned(cleanup::run(&project, &items)));
                        (None, None)
                    }
                    Command::Create { branch, base, path } => (
                        Some(worktrees::create(&project, &branch, &base, &path)),
                        Some(path),
                    ),
                    Command::Remove { tree, common } => {
                        (Some(worktrees::remove(&project, &tree, &common)), None)
                    }
                };
                let inventory = worktrees::inventory(&project);
                let mut blocked = HashMap::new();
                if inspect && let Ok(list) = &inventory {
                    for tree in &list.trees {
                        if !tree.main
                            && !tree.locked
                            && !tree.missing
                            && let Err(error) =
                                worktrees::removal_check(&project, tree, &list.common)
                        {
                            blocked.insert(norm(&tree.path), error);
                        }
                    }
                }
                if replies
                    .send(Reply {
                        project,
                        background,
                        inventory,
                        outcome,
                        created,
                        blocked,
                        cleanup,
                    })
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            tx,
            rx,
            inventories: Default::default(),
            blocked: Default::default(),
            pending: Default::default(),
            polling: Default::default(),
            requested_at: None,
            modal: None,
            removing: Vec::new(),
            places: Default::default(),
            toggled: Default::default(),
            prs,
            last_changes_target: None,
        }
    }

    fn request(&mut self, project: PathBuf, command: Command) -> bool {
        let background = matches!(command, Command::Poll { .. });
        if self.pending.contains(&project) || (background && self.polling.contains(&project)) {
            return false;
        }
        if self
            .tx
            .send(Request {
                project: project.clone(),
                command,
            })
            .is_ok()
        {
            if background {
                self.polling.insert(project);
            } else {
                self.pending.insert(project);
            }
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(super) fn set_inventory(&mut self, project: PathBuf, list: Inventory) {
        self.inventories.insert(project, Ok(list));
    }

    fn inventory(&self, project: &Path) -> Option<&Inventory> {
        self.inventories.get(project)?.as_ref().ok()
    }
}

impl PrumoApp {
    pub(super) fn worktrees_open(&self) -> bool {
        self.worktrees.modal.is_some()
    }

    pub(crate) fn selected_uses_worktree(&self) -> bool {
        self.selected().is_some_and(|(_, id)| {
            self.binding(id).is_some()
                || self
                    .active_cwd(id)
                    .is_some_and(|cwd| self.worktree_owner(&cwd).is_some())
        })
    }

    pub(super) fn selected_worktree_unavailable(&self) -> bool {
        self.selected()
            .is_some_and(|(_, id)| !self.worktree_available(id))
    }

    pub(super) fn sync_worktree_changes(&mut self) {
        let next = self.selected().map(|(_, id)| {
            (
                id.clone(),
                self.current_working_directory(),
                self.binding(id).is_some()
                    || self
                        .active_cwd(id)
                        .is_some_and(|cwd| self.worktree_owner(&cwd).is_some()),
            )
        });
        let last = std::mem::replace(&mut self.worktrees.last_changes_target, next.clone());
        if self.changes.open
            && last != next
            && (last.is_some_and(|(_, _, linked)| linked)
                || next.as_ref().is_some_and(|(_, _, linked)| *linked))
        {
            let target = next.and_then(|(_, target, _)| target);
            if let Some(path) = &target {
                self.changes.open_for(path.clone());
            }
            self.workers.watch_git_changes(target);
        }
    }

    pub(super) fn poll_worktrees(&mut self, ctx: &egui::Context) {
        let mut regroup = false;
        while let Ok(reply) = self.worktrees.rx.try_recv() {
            if reply.background {
                self.worktrees.polling.remove(&reply.project);
                // O worker serializa as ações. A ação manual já enfileirada trará
                // um inventário mais recente, com a inspeção do diálogo.
                if self.worktrees.pending.contains(&reply.project) {
                    continue;
                }
            } else {
                self.worktrees.pending.remove(&reply.project);
            }
            if reply.outcome.is_some()
                || matches!(reply.cleanup, Some(cleanup::Outcome::Cleaned(_)))
            {
                self.worktrees.removing.clear();
            }
            let prior = self.worktrees.inventory(&reply.project);
            let next = reply.inventory.as_ref().ok();
            regroup |= prior != next;
            self.worktrees
                .inventories
                .insert(reply.project.clone(), reply.inventory);
            let Some(modal) = self
                .worktrees
                .modal
                .as_mut()
                .filter(|modal| modal.project == reply.project)
            else {
                continue;
            };
            self.worktrees.blocked = reply.blocked;
            if let (Some(outcome), dialog::Page::Cleanup(page)) = (reply.cleanup, &mut modal.page) {
                page.apply(outcome);
            }
            if let Some(outcome) = reply.outcome {
                match outcome {
                    Ok(()) => {
                        modal.page = dialog::Page::List;
                        modal.error = None;
                        if let (Some(id), Some(path)) = (modal.draft.clone(), reply.created)
                            && let Some(path) = self
                                .worktrees
                                .inventory(&reply.project)
                                .and_then(|list| list.find_checkout(&path))
                                .map(|tree| tree.path.clone())
                        {
                            self.select_worktree(&id, &reply.project, path);
                            self.worktrees.modal = None;
                        }
                    }
                    Err(error) => modal.error = Some(error.message),
                }
            }
        }
        if regroup {
            self.regroup();
        }
        self.poll_worktree_prs();
        let period = Duration::from_secs(5);
        if self
            .worktrees
            .requested_at
            .is_none_or(|at| at.elapsed() >= period)
        {
            self.worktrees.requested_at = Some(Instant::now());
            let modal = self
                .worktrees
                .modal
                .as_ref()
                .map(|modal| modal.project.clone());
            for project in &self.config.projects {
                let inspect = modal.as_ref() == Some(&project.path);
                self.worktrees
                    .request(project.path.clone(), Command::Poll { inspect });
            }
        }
        ctx.request_repaint_after(period);
    }

    pub(super) fn open_worktrees(&mut self, project: PathBuf, draft: Option<String>) {
        self.worktrees.blocked.clear();
        self.worktrees.modal = Some(dialog::Dialog::new(project.clone(), draft));
        self.worktrees.request(project, Command::List);
    }

    /// Abre a limpeza e já procura as worktrees mescladas.
    pub(super) fn open_cleanup(&mut self, project: PathBuf) {
        let mut modal = dialog::Dialog::new(project.clone(), None);
        modal.page = dialog::Page::Cleanup(cleanup::Page::default());
        self.worktrees.modal = Some(modal);
        self.worktrees.request(project, Command::Scan);
    }

    pub(super) fn worktree_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.config.projects.iter().flat_map(|project| {
            self.worktrees
                .inventory(&project.path)
                .into_iter()
                .flat_map(|list| {
                    list.trees
                        .iter()
                        .filter(|tree| !tree.missing)
                        .map(|tree| &tree.path)
                })
        })
    }

    pub(super) fn worktree_owner(&self, cwd: &Path) -> Option<&PathBuf> {
        let registered = self
            .config
            .find_project(cwd)
            .map(|project| norm(&project.path));
        let cwd = norm(cwd);
        self.config.projects.iter().find_map(|project| {
            self.worktrees
                .inventory(&project.path)?
                .trees
                .iter()
                .any(|tree| {
                    let path = norm(&tree.path);
                    !tree.main
                        && !tree.missing
                        && is_within(&cwd, &path)
                        && registered
                            .as_ref()
                            .is_none_or(|configured| !is_within(configured, &path))
                })
                .then_some(&project.path)
        })
    }

    pub(super) fn binding(&self, id: &str) -> Option<&WorktreeBinding> {
        let provider = self.chats.get(id).map(|chat| chat.provider).or_else(|| {
            self.threads
                .iter()
                .find(|thread| thread.id == id)
                .map(|thread| thread.provider)
        })?;
        self.config
            .worktree_bindings
            .get(&format!("{}:{id}", provider.slug()))
    }

    pub(super) fn discover_conversation_bindings(&mut self, threads: &[crate::model::Thread]) {
        let mut discovered = Vec::new();
        for thread in threads {
            let key = thread.key();
            if !self.config.worktree_bindings.contains_key(&key)
                && let Some(project) = self.worktree_owner(&thread.cwd)
                && let Some(list) = self.worktrees.inventory(project)
            {
                let cwd = norm(&thread.cwd);
                if let Some(tree) = list
                    .trees
                    .iter()
                    .filter(|tree| {
                        !tree.main && !tree.missing && is_within(&cwd, &norm(&tree.path))
                    })
                    .max_by_key(|tree| tree.path.as_os_str().len())
                {
                    discovered.push((
                        key,
                        WorktreeBinding {
                            project: project.clone(),
                            path: thread.cwd.clone(),
                            common: list.common.clone(),
                            checkout: tree.path.clone(),
                        },
                    ));
                }
            }
        }
        if !discovered.is_empty() {
            self.config.worktree_bindings.extend(discovered);
            if let Err(error) = self.config.save() {
                self.status = Some(error.to_string());
            }
        }
    }

    pub(crate) fn worktree_available(&self, id: &str) -> bool {
        let Some(binding) = self.binding(id) else {
            return self.worktrees.removing.iter().all(|path| {
                self.active_cwd(id)
                    .is_none_or(|cwd| !is_within(&norm(&cwd), &norm(path)))
            });
        };
        self.worktrees
            .removing
            .iter()
            .all(|path| !is_within(&norm(&binding.path), &norm(path)))
            && binding.path.is_dir()
            && self
                .worktrees
                .inventory(&binding.project)
                .is_some_and(|list| {
                    let checkout = if binding.checkout.as_os_str().is_empty() {
                        &binding.path
                    } else {
                        &binding.checkout
                    };
                    norm(&list.common) == norm(&binding.common)
                        && list.find_checkout(checkout).is_some_and(|tree| {
                            tree.git_link.as_ref().is_none_or(|expected| {
                                worktrees::read_git_link(&tree.path)
                                    .is_some_and(|current| &current == expected)
                            })
                        })
                })
    }

    pub(crate) fn worktree_label(&self, id: &str) -> Option<(PathBuf, String)> {
        let cwd = self.active_cwd(id)?;
        let project = self
            .binding(id)
            .map(|binding| &binding.project)
            .or_else(|| self.worktree_owner(&cwd))
            .or_else(|| self.config.find_project(&cwd).map(|project| &project.path))?;
        let lang = self.config.language;
        let label = if !self.worktree_available(id) {
            lang.t("Pasta indisponível", "Folder unavailable")
                .to_owned()
        } else {
            let key = norm(&cwd);
            self.worktrees
                .inventory(project)?
                .trees
                .iter()
                .filter(|tree| is_within(&key, &norm(&tree.path)))
                .max_by_key(|tree| tree.path.as_os_str().len())?
                .branch
                .clone()
                .unwrap_or_else(|| lang.t("HEAD destacado", "Detached HEAD").to_owned())
        };
        Some((cwd, label))
    }

    pub(super) fn select_worktree(&mut self, id: &str, project: &Path, path: PathBuf) {
        let Some(chat) = self.chats.get(id) else {
            return;
        };
        if !chat.is_new || chat.running || chat.pending_send.is_some() {
            return;
        }
        let Some(list) = self.worktrees.inventory(project) else {
            return;
        };
        let key = format!("{}:{id}", chat.provider.slug());
        if norm(&path) == norm(project) {
            self.config.worktree_bindings.remove(&key);
        } else {
            self.config.worktree_bindings.insert(
                key,
                WorktreeBinding {
                    project: project.to_owned(),
                    path: path.clone(),
                    common: list.common.clone(),
                    checkout: path.clone(),
                },
            );
        }
        self.replace_draft_session(id, chat.provider, Some(path));
        self.save_config();
    }

    /// Chat novo já vinculado à worktree. Sem ela no inventário não cria nada: a conversa
    /// nasceria na pasta principal.
    pub(super) fn new_chat_in(&mut self, project: &Path, path: PathBuf) {
        let known = self
            .worktrees
            .inventory(project)
            .is_some_and(|list| list.find_checkout(&path).is_some());
        if known && let Some(id) = self.try_new_chat(self.config.last_provider, project.into()) {
            self.select_worktree(&id, project, path);
        }
    }

    fn worktree_in_use(&self, path: &Path) -> bool {
        self.worktree_open_in_app(path)
            || self
                .orchestration_paths_in_use()
                .iter()
                .any(|p| norm(p) == norm(path))
    }
    pub(super) fn worktree_open_in_app(&self, path: &Path) -> bool {
        let key = norm(path);
        self.terminal_panel.is_open_in(path)
            || self
                .chats
                .values()
                .any(|chat| is_within(&norm(&chat.cwd), &key) && chat.uses_working_directory())
            // O agente pode ter entrado na pasta no meio da conversa.
            || self.threads.iter().any(|thread| {
                thread
                    .work_dir
                    .as_ref()
                    .is_some_and(|dir| is_within(&norm(dir), &key))
                    && self
                        .chats
                        .get(&thread.id)
                        .is_some_and(|chat| chat.uses_working_directory())
            })
    }
}
