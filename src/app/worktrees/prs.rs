//! PRs das worktrees do projeto ativo: uma consulta do `gh` por projeto, numa thread própria.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::app::PrumoApp;
use crate::sources::github::{self, BranchPr, GithubError};

type Reply = (PathBuf, Result<Vec<BranchPr>, GithubError>);

/// Fora de foco, o mesmo intervalo mínimo da sondagem do painel do GitHub.
const UNFOCUSED: Duration = Duration::from_secs(600);

pub(crate) struct Prs {
    tx: Sender<PathBuf>,
    rx: Receiver<Reply>,
    /// Última lista lida com sucesso: uma falha de rede não apaga o que já se sabia.
    lists: HashMap<PathBuf, (Vec<BranchPr>, DateTime<Utc>)>,
    requested: HashMap<PathBuf, Instant>,
    loading: Option<PathBuf>,
}

impl Prs {
    pub(super) fn new(ctx: egui::Context) -> Self {
        let (tx, projects) = unbounded::<PathBuf>();
        let (replies, rx) = unbounded();
        std::thread::spawn(move || {
            for project in projects {
                let result = github::fetch_branch_prs(&project);
                if replies.send((project, result)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            tx,
            rx,
            lists: Default::default(),
            requested: Default::default(),
            loading: None,
        }
    }

    pub(crate) fn of(&self, project: &Path) -> &[BranchPr] {
        self.lists.get(project).map_or(&[], |(prs, _)| prs)
    }

    pub(crate) fn updated_at(&self, project: &Path) -> Option<DateTime<Utc>> {
        self.lists.get(project).map(|(_, at)| *at)
    }

    pub(in crate::app) fn set(&mut self, project: PathBuf, prs: Vec<BranchPr>) {
        self.lists.insert(project, (prs, Utc::now()));
    }

    /// Lê de novo na próxima passada (botão "Atualizar" do GitHub).
    pub(in crate::app) fn expire(&mut self, project: &Path) {
        self.requested.remove(project);
    }

    fn poll(&mut self, target: Option<PathBuf>, period: Duration) {
        while let Ok((project, result)) = self.rx.try_recv() {
            self.loading = None;
            if let Ok(prs) = result {
                self.set(project, prs);
            }
        }
        let Some(project) = target else {
            return;
        };
        let last = self.requested.get(&project).map(Instant::elapsed);
        if self.loading.is_none() && is_due(last, period) && self.tx.send(project.clone()).is_ok() {
            self.requested.insert(project.clone(), Instant::now());
            self.loading = Some(project);
        }
    }
}

fn is_due(since_last: Option<Duration>, period: Duration) -> bool {
    since_last.is_none_or(|elapsed| elapsed >= period)
}

impl PrumoApp {
    /// Consulta só o projeto ativo, com o GitHub ligado e alguma worktree com branch.
    pub(super) fn poll_worktree_prs(&mut self) {
        let target = self.current_project().filter(|project| {
            self.config.is_github_enabled_for(project)
                && self.worktrees.inventory(project).is_some_and(|list| {
                    list.trees
                        .iter()
                        .any(|tree| !tree.main && !tree.missing && tree.branch.is_some())
                })
        });
        let focused = Duration::from_secs(self.config.github_refresh_minutes.max(1) * 60);
        let period = if self.last_focused == Some(false) {
            focused.max(UNFOCUSED)
        } else {
            focused
        };
        self.worktrees.prs.poll(target, period);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consulta_uma_vez_por_intervalo_e_nunca_em_paralelo() {
        let (tx, pedidos) = unbounded();
        let (respostas, rx) = unbounded();
        let mut prs = Prs {
            tx,
            rx,
            lists: Default::default(),
            requested: Default::default(),
            loading: None,
        };
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let minuto = Duration::from_secs(60);
        prs.poll(None, minuto);
        assert!(pedidos.is_empty(), "sem alvo não consulta");
        for _ in 0..50 {
            prs.poll(Some(a.clone()), minuto);
        }
        prs.poll(Some(b.clone()), minuto);
        assert_eq!(pedidos.try_iter().collect::<Vec<_>>(), vec![a.clone()]);

        respostas.send((a.clone(), Ok(vec![]))).unwrap();
        prs.poll(Some(a.clone()), minuto);
        assert!(pedidos.is_empty(), "ainda dentro do intervalo");
        assert!(prs.updated_at(&a).is_some());
        prs.expire(&a);
        prs.poll(Some(a.clone()), minuto);
        assert_eq!(pedidos.try_iter().count(), 1);

        // Falha de rede mantém a última lista.
        let erro = GithubError::Network(String::new());
        respostas.send((a.clone(), Err(erro))).unwrap();
        prs.poll(None, minuto);
        assert!(prs.updated_at(&a).is_some());
        assert!(is_due(Some(minuto), minuto) && !is_due(Some(minuto / 2), minuto));
    }
}
