//! Coordena a consulta ao upstream e as operações iniciadas pelo painel GitHub.

use std::path::{Path, PathBuf};

use crate::sources::SourceError;
use crate::sources::git::{GitStatus, PushRequest, PushTarget, RemoteReview};
use crate::ui::side_pane::SidePane;
use crate::worker::GitRemoteCmd;

use super::{GitEntry, GitPushEntry, PrumoApp};

#[derive(Default)]
pub(crate) struct GitRemoteEntry {
    pub(crate) review: Option<Box<RemoteReview>>,
    pub(crate) error: Option<SourceError>,
    pub(crate) loading: bool,
    pub(crate) pulling: bool,
    pub(crate) pull_result: Option<Result<(), SourceError>>,
    pull_branch: Option<(String, String)>,
}

impl GitRemoteEntry {
    pub(crate) fn pull_result_for(&self, git: &GitStatus) -> Option<&Result<(), SourceError>> {
        let (branch, upstream) = self.pull_branch.as_ref()?;
        self.pull_result.as_ref().filter(|_| {
            git.branch.as_ref() == Some(branch) && git.upstream.as_ref() == Some(upstream)
        })
    }

    pub(crate) fn current(&self, git: &GitStatus) -> Option<&RemoteReview> {
        self.review.as_deref().filter(|r| {
            !self.loading
                && self.error.is_none()
                && r.matches(git)
                && (r.ahead, r.behind) == (git.ahead, git.behind)
        })
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct PanelBranch {
    project: PathBuf,
    branch: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    counts: (u32, u32),
}

impl PrumoApp {
    pub(super) fn sync_git_panel(&mut self) {
        let project = self.current_project().filter(|p| {
            !self.selected_uses_worktree()
                && self.side_pane == Some(SidePane::Github)
                && self.config.is_github_enabled_for(p)
        });
        let Some(project) = project else {
            self.git_panel_branch = None;
            return;
        };
        let Some(git) = self.git.get(&project).and_then(GitEntry::status) else {
            return;
        };
        let branch = PanelBranch {
            project: project.clone(),
            branch: git.branch.clone(),
            head: git.head_oid.clone(),
            upstream: git.upstream.clone(),
            counts: (git.ahead, git.behind),
        };
        if self.git_panel_branch.as_ref() == Some(&branch) || self.git_remote_busy(&project) {
            return;
        }
        let opened = self
            .git_panel_branch
            .as_ref()
            .is_none_or(|old| old.project != project);
        let has_current = self
            .git_remote
            .get(&project)
            .and_then(|state| state.current(git))
            .is_some();
        self.git_panel_branch = Some(branch);
        if git.upstream.is_some() && (opened || !has_current) {
            self.refresh_git_remote(project);
        }
    }

    fn git_remote_busy(&self, project: &Path) -> bool {
        self.git_remote
            .get(project)
            .is_some_and(|state| state.loading)
            || self
                .git_push
                .get(project)
                .is_some_and(|push| push.result.is_none())
    }

    pub(super) fn refresh_git_remote(&mut self, project: PathBuf) {
        if self.config.is_github_enabled_for(&project)
            && !self.git_remote_busy(&project)
            && self
                .workers
                .git_remote(GitRemoteCmd::Refresh(project.clone()))
        {
            self.git_remote.entry(project).or_default().loading = true;
        }
    }

    pub(super) fn start_git_pull(&mut self, project: PathBuf, review: Box<RemoteReview>) {
        let branch = (review.branch.clone(), review.upstream.clone());
        let current = self
            .git
            .get(&project)
            .and_then(GitEntry::status)
            .and_then(|git| self.git_remote.get(&project)?.current(git));
        if self.config.is_github_enabled_for(&project)
            && !self.git_remote_busy(&project)
            && current == Some(review.as_ref())
            && self
                .workers
                .git_remote(GitRemoteCmd::Pull(project.clone(), review))
        {
            let state = self.git_remote.entry(project).or_default();
            state.loading = true;
            state.pulling = true;
            state.pull_branch = Some(branch);
            state.pull_result = None;
        }
    }

    pub(super) fn start_git_push(&mut self, project: PathBuf, request: PushRequest) {
        if !self.config.is_github_enabled_for(&project) || self.git_remote_busy(&project) {
            return;
        }
        let review = match &request.target {
            PushTarget::Publish(_) => None,
            PushTarget::Upstream(_) => {
                let Some(review) = self
                    .git
                    .get(&project)
                    .and_then(GitEntry::status)
                    .and_then(|git| self.git_remote.get(&project)?.current(git))
                else {
                    return;
                };
                Some(Box::new(review.clone()))
            }
        };
        if self
            .workers
            .git_remote(GitRemoteCmd::Push(project.clone(), request.clone(), review))
        {
            self.git_push.insert(
                project,
                GitPushEntry {
                    request,
                    result: None,
                },
            );
        }
    }
}
