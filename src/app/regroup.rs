//! Remonta os projetos da sidebar quando mudam as conversas, a configuração ou as worktrees.

use std::collections::HashSet;
use std::path::PathBuf;

use super::PrumoApp;
use crate::model::Thread;
use crate::projects;

impl PrumoApp {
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
        self.place_threads();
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
}
