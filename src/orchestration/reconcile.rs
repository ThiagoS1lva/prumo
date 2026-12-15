//! A reconciliação só consulta metadados. Histórico ausente nunca prova que um envio falhou.
use super::domain::SessionKey;
use super::driver::SessionFactory;
use super::journal::{Entry, Journal};
use crate::model::{Provider, Thread};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scope {
    pub project: PathBuf,
    pub git: Option<PathBuf>,
    pub revision: Option<String>,
    pub accounts: Vec<(Provider, String)>,
}

impl Scope {
    pub fn capture(
        factory: &impl SessionFactory,
        cwd: &Path,
        providers: impl IntoIterator<Item = Provider>,
    ) -> Result<Self> {
        let project = cwd.canonicalize()?;
        ensure!(project.is_dir(), "pasta indisponível");
        let git = crate::sources::git::find_git_dir(cwd)
            .map(|p| p.canonicalize())
            .transpose()?;
        let revision = crate::sources::git::status(cwd)?.and_then(|s| s.head_oid);
        let mut accounts = std::collections::BTreeMap::new();
        for provider in providers {
            if let std::collections::btree_map::Entry::Vacant(e) = accounts.entry(provider) {
                let account = factory.account(provider, cwd)?;
                ensure!(
                    !account.trim().is_empty(),
                    "conta sem identidade verificável"
                );
                e.insert(account);
            }
        }
        Ok(Self {
            project,
            git,
            revision,
            accounts: accounts.into_iter().collect(),
        })
    }

    pub fn verify(&self, factory: &impl SessionFactory, cwd: &Path) -> Result<()> {
        let now = Self::capture(factory, cwd, self.accounts.iter().map(|(p, _)| *p))?;
        ensure!(
            self.project == now.project && self.git == now.git,
            "a pasta ou o repositório mudou"
        );
        ensure!(self.revision == now.revision, "a revisão do projeto mudou");
        ensure!(self.accounts == now.accounts, "a conta do provedor mudou");
        Ok(())
    }
}

pub fn scope(journal: &Journal) -> Option<&Scope> {
    journal.records().iter().find_map(|r| {
        if let Entry::Scope(s) = &r.entry {
            Some(s)
        } else {
            None
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    pub session: SessionKey,
    pub provider: Provider,
    pub id: String,
    pub found: bool,
}

pub fn history(journal: &Journal, threads: &[Thread]) -> Result<Vec<Link>> {
    let scope =
        scope(journal).ok_or_else(|| anyhow::anyhow!("diário sem identidade de projeto"))?;
    let mut links = std::collections::BTreeMap::new();
    for r in journal.records() {
        if let Entry::Bound {
            session,
            provider,
            id,
            account,
        } = &r.entry
        {
            links.insert(*session, (*provider, id, account));
        }
    }
    links
        .into_iter()
        .map(|(session, (provider, id, account))| {
            let found = threads
                .iter()
                .find(|t| t.provider == provider && &t.id == id && &t.account_id == account);
            if let Some(t) = found {
                ensure!(
                    t.cwd.canonicalize()? == scope.project,
                    "sessão vinculada a outra pasta"
                );
            }
            Ok(Link {
                session,
                provider,
                id: id.clone(),
                found: found.is_some(),
            })
        })
        .collect()
}

/// Prévia local. Inclui apenas o vínculo à sessão anterior, o objetivo e a situação de cada
/// tarefa, sem transcrições.
pub fn summary(journal: &Journal) -> String {
    let mut lines = Vec::new();
    let root_id = journal.records().iter().rev().find_map(|r| match &r.entry {
        Entry::Bound { session, id, .. } if session.0 == 0 => Some(id.as_str()),
        _ => None,
    });
    if let Some(id) = root_id {
        lines.push(format!("Sessão anterior: {id}"));
    }
    if let Some(text) = journal.records().iter().find_map(|r| match &r.entry {
        Entry::UserMessage(s) => Some(s),
        _ => None,
    }) {
        lines.push(text.chars().take(1200).collect());
    }
    if let Some(state) = super::state::RunState::replay(journal.records()) {
        for (id, t) in state.tasks {
            let objective = t
                .prompt
                .lines()
                .find_map(|l| l.strip_prefix("Objetivo: "))
                .unwrap_or("");
            let status = match t.state {
                super::domain::TaskState::Done => "done",
                super::domain::TaskState::Failed(_) => "failed",
                super::domain::TaskState::Canceled => "canceled",
                _ => "uncertain",
            };
            lines.push(format!(
                "{id} · {} · {status} · {}",
                t.target.label(),
                objective.chars().take(240).collect::<String>()
            ));
        }
    }
    lines.join("\n")
}
