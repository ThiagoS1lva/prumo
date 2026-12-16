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
        // O primeiro provider é o da raiz: sem conta verificável não há execução. Os demais
        // podem estar deslogados (ou sem identidade exposta) e só ficam de fora do registro;
        // a sessão deles falha ao abrir, se algum dia for usada.
        let mut accounts = std::collections::BTreeMap::new();
        for (index, provider) in providers.into_iter().enumerate() {
            if let std::collections::btree_map::Entry::Vacant(e) = accounts.entry(provider) {
                match factory.account(provider, cwd) {
                    Ok(account) if !account.trim().is_empty() => {
                        e.insert(account);
                    }
                    Ok(_) if index == 0 => anyhow::bail!("conta sem identidade verificável"),
                    Err(error) if index == 0 => return Err(error),
                    _ => {}
                }
            }
        }
        Ok(Self {
            project,
            git,
            revision,
            accounts: accounts.into_iter().collect(),
        })
    }

    /// Confere pasta, repositório e contas. O HEAD que andou não bloqueia (veja
    /// `revision_changed`); conta que agora não se identifica também não, só conta diferente.
    pub fn verify(&self, factory: &impl SessionFactory, cwd: &Path) -> Result<()> {
        let project = cwd.canonicalize()?;
        ensure!(project.is_dir(), "pasta indisponível");
        let git = crate::sources::git::find_git_dir(cwd)
            .map(|p| p.canonicalize())
            .transpose()?;
        ensure!(
            self.project == project && self.git == git,
            "a pasta ou o repositório mudou"
        );
        for (provider, recorded) in &self.accounts {
            if let Ok(now) = factory.account(*provider, cwd)
                && !now.trim().is_empty()
            {
                ensure!(
                    now == *recorded,
                    "a conta do provedor {} mudou",
                    provider.label()
                );
            }
        }
        Ok(())
    }

    /// O HEAD do projeto não é mais o do início da execução.
    pub fn revision_changed(&self, cwd: &Path) -> bool {
        let now = crate::sources::git::status(cwd)
            .ok()
            .flatten()
            .and_then(|s| s.head_oid);
        now != self.revision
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

/// `path` dentro de `dir`, comparando sem caixa, sem o prefixo `\\?\` e com qualquer barra.
fn path_inside(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
        let s = s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s);
        s.trim_end_matches('\\').to_owned()
    };
    let (path, dir) = (norm(path), norm(dir));
    path.starts_with(&format!("{dir}\\"))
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
                // A raiz roda no projeto. Executores rodam numa worktree da orquestração, que
                // pode já ter sido movida ou removida (pool): vale o caminho, sem `canonicalize`.
                let in_project = t.cwd.canonicalize().is_ok_and(|c| c == scope.project);
                let in_worktree = session != super::state::RunState::ROOT
                    && crate::config::data_dir()
                        .is_some_and(|d| path_inside(&t.cwd, &d.join("orchestration")));
                ensure!(in_project || in_worktree, "sessão vinculada a outra pasta");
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
/// Último ID de conversa vinculado à raiz (muda quando o ACP troca o ID provisório).
pub fn bound_root(journal: &Journal) -> Option<&str> {
    journal.records().iter().rev().find_map(|r| match &r.entry {
        Entry::Bound { session, id, .. } if *session == super::state::RunState::ROOT => {
            Some(id.as_str())
        }
        _ => None,
    })
}

pub fn summary(journal: &Journal) -> String {
    let mut lines = Vec::new();
    if let Some(id) = bound_root(journal) {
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
            let objective = t.display_objective();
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
