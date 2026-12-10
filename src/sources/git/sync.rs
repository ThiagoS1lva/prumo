//! Consulta uma branch remota e fixa os commits exibidos para a próxima operação.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::Duration;

use super::push::{checked_git, send, upstream_target};
use super::{GitStatus, PushOutcome, PushRequest, SourceError, find_git_dir, git, status};

const NETWORK_TIMEOUT: Duration = Duration::from_secs(45);
const MERGE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Upstream {
    remote: String,
    branch_ref: String,
    tracking_ref: String,
    urls: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteReview {
    pub branch: String,
    pub upstream: String,
    pub head: String,
    remote_oid: String,
    target: Upstream,
    pub ahead: u32,
    pub behind: u32,
    pub outgoing: Vec<String>,
    pub incoming: Vec<String>,
}

impl RemoteReview {
    pub fn matches(&self, git: &GitStatus) -> bool {
        git.branch.as_ref() == Some(&self.branch)
            && git.head_oid.as_ref() == Some(&self.head)
            && git.upstream.as_ref() == Some(&self.upstream)
    }

    #[cfg(test)]
    pub(crate) fn incoming_example() -> Self {
        Self {
            branch: "main".into(),
            upstream: "origin/main".into(),
            head: "local".into(),
            remote_oid: "remote".into(),
            target: Upstream {
                remote: "origin".into(),
                branch_ref: "refs/heads/main".into(),
                tracking_ref: "refs/remotes/origin/main".into(),
                urls: 0,
            },
            ahead: 0,
            behind: 1,
            outgoing: Vec::new(),
            incoming: vec!["5a172da Incoming".into()],
        }
    }
}

fn target(project: &Path, branch: &str) -> Result<Upstream, SourceError> {
    let (remote, branch_ref, tracking_ref) =
        upstream_target(project, &format!("refs/heads/{branch}"))?;
    if !tracking_ref.starts_with("refs/remotes/") {
        return Err(SourceError::new(
            "A referência de rastreamento não está em refs/remotes.",
        ));
    }
    let mut urls = DefaultHasher::new();
    git(project, &["remote", "get-url", "--", &remote])?.hash(&mut urls);
    git(
        project,
        &["remote", "get-url", "--push", "--all", "--", &remote],
    )?
    .hash(&mut urls);
    Ok(Upstream {
        remote,
        branch_ref,
        tracking_ref,
        urls: urls.finish(),
    })
}

pub fn refresh_remote(project: &Path) -> Result<Option<RemoteReview>, SourceError> {
    let Some(git_status) = status(project)? else {
        return Ok(None);
    };
    let (Some(branch), Some(head), Some(upstream)) =
        (git_status.branch, git_status.head_oid, git_status.upstream)
    else {
        return Ok(None);
    };
    let target = target(project, &branch)?;
    let refspec = format!("+{}:{}", target.branch_ref, target.tracking_ref);
    let out = checked_git(
        project,
        &[
            "fetch",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--refmap=",
            "--",
            &target.remote,
            &refspec,
        ],
        NETWORK_TIMEOUT,
    )?;
    if !out.success {
        // A saída do transporte pode incluir a URL com credenciais.
        return Err(SourceError::new(
            "Não foi possível consultar a branch remota.",
        ));
    }
    let remote_oid = git(project, &["rev-parse", "--verify", &target.tracking_ref])?
        .trim()
        .to_owned();
    let range = format!("{head}...{remote_oid}");
    let counts = git(project, &["rev-list", "--left-right", "--count", &range])?;
    let Some((ahead, behind)) = counts
        .trim()
        .split_once('\t')
        .and_then(|(left, right)| Some((left.parse::<u32>().ok()?, right.parse::<u32>().ok()?)))
    else {
        return Err(SourceError::new(
            "Não foi possível comparar os commits da branch.",
        ));
    };
    Ok(Some(RemoteReview {
        outgoing: commits(project, &remote_oid, &head, ahead)?,
        incoming: commits(project, &head, &remote_oid, behind)?,
        branch,
        upstream,
        head,
        remote_oid,
        target,
        ahead,
        behind,
    }))
}

fn commits(project: &Path, base: &str, tip: &str, count: u32) -> Result<Vec<String>, SourceError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let range = format!("{base}..{tip}");
    let log = git(project, &["log", "--format=%h %s", &range, "--"])?;
    Ok(log.lines().map(str::to_owned).collect())
}

fn verify_review(project: &Path, reviewed: &RemoteReview) -> Result<GitStatus, SourceError> {
    let changed =
        || SourceError::new("A branch ou os commits mudaram. Revise o estado atualizado.");
    if refresh_remote(project)?.as_ref() != Some(reviewed) {
        return Err(changed());
    }
    let current = status(project)?.ok_or_else(changed)?;
    if !reviewed.matches(&current) || target(project, &reviewed.branch)? != reviewed.target {
        return Err(changed());
    }
    Ok(current)
}

pub fn pull_reviewed(project: &Path, reviewed: &RemoteReview) -> Result<(), SourceError> {
    if reviewed.ahead != 0 || reviewed.behind == 0 {
        return Err(SourceError::new(
            "O pull exige uma branch atrás do remoto e sem divergência.",
        ));
    }
    let current = verify_review(project, reviewed)?;
    if current.conflicts > 0 {
        return Err(SourceError::new(
            "Resolva os conflitos locais antes de trazer commits.",
        ));
    }
    if find_git_dir(project).is_some_and(|dir| {
        [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
        ]
        .iter()
        .any(|marker| dir.join(marker).exists())
    }) {
        return Err(SourceError::new(
            "Conclua a operação Git em andamento antes de trazer commits.",
        ));
    }
    // Usa o SHA revisado mesmo se uma consulta externa atualizar a referência de rastreamento.
    let out = checked_git(
        project,
        &[
            "-c",
            "submodule.recurse=false",
            "merge",
            "--ff-only",
            "--no-autostash",
            "--no-squash",
            "--",
            &reviewed.remote_oid,
        ],
        MERGE_TIMEOUT,
    )?;
    if !out.success {
        let details = format!("{}\n{}", out.stdout.trim(), out.stderr.trim());
        return Err(SourceError::with_raw(
            "O Git recusou o pull.",
            details.trim().to_owned(),
        ));
    }
    Ok(())
}

pub fn push_reviewed(
    project: &Path,
    request: &PushRequest,
    reviewed: &RemoteReview,
) -> Result<PushOutcome, SourceError> {
    let current = verify_review(project, reviewed)?;
    if PushRequest::from_status(&current).as_ref() != Some(request)
        || reviewed.ahead == 0
        || reviewed.behind != 0
    {
        return Err(SourceError::new(
            "Os commits a enviar mudaram. Revise o estado atualizado.",
        ));
    }
    // A contagem de divergência garante que o SHA exigido é ancestral do SHA enviado.
    // A exigência explícita também recusa um remoto que recuou após a consulta.
    send(
        project,
        request,
        &reviewed.target.remote,
        &reviewed.target.branch_ref,
        Some(&reviewed.remote_oid),
    )?;
    Ok(PushOutcome::Sent)
}
