//! Estado do GitHub (PR da branch e execuções do Actions) via binário oficial `gh`.
//!
//! Regra do repo: o Prumo nunca lê o token do `gh` (keyring, `hosts.yml`) nem chama `gh auth token`.
//! Tudo passa por `gh` via `probe::run_raw` com argumentos literais, `CREATE_NO_WINDOW` e timeout.

mod parse;

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::SourceError;
use super::probe::{self, ProbeOutput, SpawnError};
use crate::i18n::Language;

use parse::{parse_branch_prs, parse_issues, parse_pr, parse_runs};

const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const GH_TIMEOUT: Duration = Duration::from_secs(15);
const GH_LOG_TIMEOUT: Duration = Duration::from_secs(20);
/// Limite de linhas do log de falha inseridas no compositor (evita estourar o contexto).
pub const MAX_LOG_LINES: usize = 200;

/// Repositório GitHub extraído do remote `origin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubRepo {
    pub owner: String,
    pub name: String,
}

impl GithubRepo {
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.name)
    }
}

/// Estado agregado de CI para o ponto colorido na barra de título e no card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiState {
    Success,
    Pending,
    Failure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

impl ReviewDecision {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        self.label_for(Language::PtBr)
    }

    pub fn label_for(self, lang: Language) -> &'static str {
        match self {
            Self::Approved => lang.t("Aprovado", "Approved"),
            Self::ChangesRequested => lang.t("Mudanças pedidas", "Changes requested"),
            Self::ReviewRequired => lang.t("Aguardando review", "Review required"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckSummary {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    pub skipped: u32,
}

impl CheckSummary {
    pub fn active_total(&self) -> u32 {
        self.passed + self.failed + self.pending
    }

    pub fn state(&self) -> Option<CiState> {
        if self.failed > 0 {
            Some(CiState::Failure)
        } else if self.pending > 0 {
            Some(CiState::Pending)
        } else if self.passed > 0 {
            Some(CiState::Success)
        } else {
            None
        }
    }

    /// Resumo compacto em PT-BR, ex.: "8/9 ok · 1 falhou".
    #[allow(dead_code)]
    pub fn summary(&self) -> Option<String> {
        self.summary_for(Language::PtBr)
    }

    /// Resumo compacto no idioma escolhido.
    pub fn summary_for(&self, lang: Language) -> Option<String> {
        let total = self.active_total();
        if total == 0 {
            return None;
        }
        let mut parts = vec![format!("{}/{total} ok", self.passed)];
        if self.failed > 0 {
            parts.push(match lang {
                Language::PtBr => {
                    if self.failed == 1 {
                        "1 falhou".into()
                    } else {
                        format!("{} falharam", self.failed)
                    }
                }
                Language::En => format!("{} failed", self.failed),
            });
        }
        if self.pending > 0 {
            parts.push(match lang {
                Language::PtBr => format!("{} rodando", self.pending),
                Language::En => format!("{} running", self.pending),
            });
        }
        Some(parts.join(" · "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub head_ref: String,
    pub is_draft: bool,
    pub review_decision: Option<ReviewDecision>,
    pub checks: CheckSummary,
    pub url: String,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Queued,
    InProgress,
    Completed,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunConclusion {
    Success,
    Failure,
    Cancelled,
    TimedOut,
    Skipped,
    Neutral,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    pub id: u64,
    pub workflow_name: String,
    pub display_title: String,
    pub status: RunStatus,
    pub conclusion: Option<RunConclusion>,
    pub head_branch: String,
    pub head_sha: String,
    pub event: String,
    pub url: String,
    pub created_at: Option<DateTime<Utc>>,
}

impl WorkflowRun {
    pub fn is_running(&self) -> bool {
        matches!(self.status, RunStatus::Queued | RunStatus::InProgress)
    }

    pub fn is_failed(&self) -> bool {
        matches!(
            self.conclusion,
            Some(RunConclusion::Failure | RunConclusion::TimedOut)
        )
    }

    pub fn ci_state(&self) -> Option<CiState> {
        if self.is_running() {
            return Some(CiState::Pending);
        }
        match self.conclusion {
            Some(RunConclusion::Success) => Some(CiState::Success),
            Some(RunConclusion::Failure | RunConclusion::TimedOut) => Some(CiState::Failure),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn status_label(&self) -> &'static str {
        self.status_label_for(Language::PtBr)
    }

    pub fn status_label_for(&self, lang: Language) -> &'static str {
        match self.status {
            RunStatus::Queued => lang.t("Na fila", "Queued"),
            RunStatus::InProgress => lang.t("Rodando", "Running"),
            RunStatus::Completed => match self.conclusion {
                Some(RunConclusion::Success) => "Ok",
                Some(RunConclusion::Failure) => lang.t("Falhou", "Failed"),
                Some(RunConclusion::Cancelled) => lang.t("Cancelado", "Cancelled"),
                Some(RunConclusion::TimedOut) => lang.t("Expirou", "Timed out"),
                Some(RunConclusion::Skipped) => lang.t("Ignorado", "Skipped"),
                Some(RunConclusion::Neutral) => lang.t("Neutro", "Neutral"),
                _ => lang.t("Concluído", "Completed"),
            },
            RunStatus::Other => lang.t("Em andamento", "In progress"),
        }
    }
}

/// Issue aberta atribuída ao usuário no repositório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub url: String,
    pub updated_at: Option<DateTime<Utc>>,
}

/// Snapshot retornado por uma sondagem do `gh` para um projeto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubSnapshot {
    pub repo: GithubRepo,
    pub branch: Option<String>,
    pub pr: Option<PullRequest>,
    pub runs: Vec<WorkflowRun>,
    pub issues: Vec<GithubIssue>,
}

impl GithubSnapshot {
    /// Runs da branch atual (ou todos, se não houver branch definida).
    pub fn branch_runs(&self) -> Vec<&WorkflowRun> {
        match self.branch.as_deref() {
            Some(b) => self.runs.iter().filter(|r| r.head_branch == b).collect(),
            None => self.runs.iter().collect(),
        }
    }

    /// Há alguma execução em andamento na branch atual (ou no repo se sem branch)?
    pub fn has_in_progress(&self) -> bool {
        let list = self.branch_runs();
        if !list.is_empty() {
            list.iter().any(|r| r.is_running())
        } else {
            self.runs.iter().any(|r| r.is_running())
        }
    }

    pub fn commit_runs<'a>(
        &'a self,
        branch: &'a str,
        oid: &'a str,
    ) -> impl Iterator<Item = &'a WorkflowRun> {
        let mut seen = HashSet::new();
        self.runs.iter().filter(move |run| {
            run.head_branch == branch
                && run.head_sha == oid
                && seen.insert(run.workflow_name.as_str())
        })
    }

    /// Considera a execução mais recente de cada workflow para o mesmo commit e branch.
    pub fn ci_state(&self, branch: &str, oid: &str) -> Option<CiState> {
        // Pega o run mais recente de cada workflow para não deixar uma falha antiga esconder um
        // sucesso novo do mesmo workflow, nem esconder falha de um workflow enquanto outro passou.
        let mut any_pending = false;
        let mut any_failed = false;
        let mut any_success = false;
        for run in self.commit_runs(branch, oid) {
            match run.ci_state() {
                Some(CiState::Pending) => any_pending = true,
                Some(CiState::Failure) => any_failed = true,
                Some(CiState::Success) => any_success = true,
                None => {}
            }
        }
        if any_failed {
            Some(CiState::Failure)
        } else if any_pending {
            Some(CiState::Pending)
        } else if any_success {
            Some(CiState::Success)
        } else {
            None
        }
    }
}

/// Erro classificado da integração com o GitHub.
#[derive(Debug, Clone, PartialEq)]
pub enum GithubError {
    NotInstalled,
    NotLoggedIn,
    NoRemote,
    NotGithub(String),
    Network(String),
    Other(SourceError),
}

impl GithubError {
    pub fn message(&self) -> &str {
        self.message_for(Language::PtBr)
    }

    pub fn message_for(&self, lang: Language) -> &str {
        match self {
            Self::NotInstalled => lang.t(
                "Instale o GitHub CLI (`gh`) para ver PRs e CI.",
                "Install the GitHub CLI (`gh`) to view PRs and CI.",
            ),
            Self::NotLoggedIn => lang.t(
                "Faça login no GitHub CLI (`gh auth login`).",
                "Sign in to the GitHub CLI (`gh auth login`).",
            ),
            Self::NoRemote => lang.t(
                "Repositório sem remote `origin` configurado.",
                "Repository has no `origin` remote configured.",
            ),
            Self::NotGithub(_) => lang.t(
                "Remote `origin` não aponta para o GitHub.",
                "Remote `origin` does not point to GitHub.",
            ),
            Self::Network(_) => lang.t("Sem conexão com o GitHub.", "No connection to GitHub."),
            Self::Other(e) => &e.message,
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::NotGithub(url) => Some(url.as_str()),
            Self::Network(raw) => Some(raw.as_str()),
            Self::Other(e) => e.raw.as_deref(),
            _ => None,
        }
    }
}

/// Extrai `owner/repo` de URLs do GitHub (`https://github.com/a/b(.git)`, `git@github.com:a/b.git`,
/// `ssh://git@github.com/a/b.git`). Outros hosts retornam `None`.
pub fn parse_github_remote(raw_url: &str) -> Option<GithubRepo> {
    let url = raw_url.trim();
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let mut parts = rest.split('/');
    let owner = parts.next()?.trim();
    let name = parts.next()?.trim();
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(GithubRepo {
        owner: owner.to_string(),
        name: name.to_string(),
    })
}

/// Descobre o remote `origin` local (sem rede) e verifica se é do GitHub.
pub fn detect_repo(project_dir: &Path) -> Result<GithubRepo, GithubError> {
    let out = probe::run_raw(
        "git",
        &["--no-optional-locks", "remote", "get-url", "origin"],
        project_dir,
        GIT_TIMEOUT,
    )
    .map_err(|e| GithubError::Other(e.into_source_error("git")))?;

    if !out.success {
        return Err(GithubError::NoRemote);
    }
    let url = out.stdout.trim();
    if url.is_empty() {
        return Err(GithubError::NoRemote);
    }
    parse_github_remote(url).ok_or_else(|| GithubError::NotGithub(url.to_string()))
}

/// Classifica uma falha do `gh` a partir do exit code e do stderr (verificado na Fase 0).
pub fn classify_gh_error(out: &ProbeOutput) -> GithubError {
    let err = out.stderr.trim();
    let lower = err.to_lowercase();
    if out.code == Some(4)
        || lower.contains("gh auth login")
        || lower.contains("not logged into any github hosts")
    {
        return GithubError::NotLoggedIn;
    }
    if lower.contains("none of the git remotes") || lower.contains("not a github") {
        return GithubError::NotGithub(err.to_string());
    }
    if lower.contains("dial tcp")
        || lower.contains("no such host")
        || lower.contains("proxyconnect")
        || lower.contains("connection refused")
        || lower.contains("timed out")
        || lower.contains("eof")
        || lower.contains("tls handshake")
        || lower.contains("error connecting to api.github.com")
    {
        return GithubError::Network(err.to_string());
    }
    let msg = err
        .lines()
        .next()
        .filter(|l| !l.trim().is_empty())
        .map_or_else(|| "Falha ao consultar o GitHub CLI".into(), str::to_string);
    GithubError::Other(SourceError::with_raw(msg, err.to_string()))
}

fn map_spawn_error(err: SpawnError) -> GithubError {
    match err {
        SpawnError::NotFound(_) => GithubError::NotInstalled,
        SpawnError::Timeout(t) => {
            GithubError::Network(format!("`gh` não respondeu em {}s", t.as_secs()))
        }
        SpawnError::Other(m) => GithubError::Other(SourceError::new(m)),
    }
}

/// Consulta PR da branch, últimas execuções do Actions e issues atribuídas para o projeto.
/// Nunca chama `gh` se o remote `origin` não for do GitHub (economiza cota e tempo).
pub fn fetch(project_dir: &Path, branch: Option<&str>) -> Result<GithubSnapshot, GithubError> {
    let repo = detect_repo(project_dir)?;
    let pr = match branch {
        Some(b) if !b.is_empty() => fetch_pr(project_dir, b)?,
        _ => None,
    };
    let runs = fetch_runs(project_dir)?;
    let issues = fetch_issues(project_dir)?;
    Ok(GithubSnapshot {
        repo,
        branch: branch.map(str::to_string),
        pr,
        runs,
        issues,
    })
}

/// PR com o commit do topo da branch, para casar com uma worktree.
#[derive(Debug, Clone, PartialEq)]
pub struct BranchPr {
    pub pr: PullRequest,
    pub head_oid: String,
}

impl BranchPr {
    pub fn is_merged(&self) -> bool {
        self.pr.state == "MERGED"
    }
}

/// PR da worktree: o aberto da branch ou, sem ele, o encerrado neste mesmo commit. Uma branch
/// reaproveitada depois do merge não herda o PR antigo.
pub fn pr_of<'a>(prs: &'a [BranchPr], branch: &str, oid: &str) -> Option<&'a BranchPr> {
    let mut of_branch = prs.iter().filter(|p| p.pr.head_ref == branch);
    of_branch
        .clone()
        .find(|p| p.pr.state == "OPEN")
        .or_else(|| of_branch.find(|p| p.head_oid == oid))
}

/// Últimos PRs do repositório numa consulta só, para todas as worktrees do projeto.
pub fn fetch_branch_prs(project_dir: &Path) -> Result<Vec<BranchPr>, GithubError> {
    detect_repo(project_dir)?;
    let out = probe::run_raw(
        "gh",
        &[
            "pr",
            "list",
            "--state",
            "all",
            "--limit",
            "30",
            "--json",
            "number,title,state,headRefName,headRefOid,isCrossRepository,isDraft,reviewDecision,statusCheckRollup,url",
        ],
        project_dir,
        GH_TIMEOUT,
    )
    .map_err(map_spawn_error)?;
    if !out.success {
        return Err(classify_gh_error(&out));
    }
    parse_branch_prs(&out.stdout)
        .map_err(|e| GithubError::Other(SourceError::with_raw("JSON de PRs inválido", e)))
}

fn fetch_pr(project_dir: &Path, branch: &str) -> Result<Option<PullRequest>, GithubError> {
    let out = probe::run_raw(
        "gh",
        &[
            "pr",
            "view",
            branch,
            "--json",
            "number,title,state,headRefName,isDraft,reviewDecision,statusCheckRollup,url,updatedAt",
        ],
        project_dir,
        GH_TIMEOUT,
    )
    .map_err(map_spawn_error)?;

    if !out.success {
        let lower = out.stderr.to_lowercase();
        if lower.contains("no pull requests found") {
            return Ok(None);
        }
        return Err(classify_gh_error(&out));
    }
    parse_pr(&out.stdout)
        .map(Some)
        .map_err(|e| GithubError::Other(SourceError::with_raw("JSON de PR inválido", e)))
}

fn fetch_runs(project_dir: &Path) -> Result<Vec<WorkflowRun>, GithubError> {
    let out = probe::run_raw(
        "gh",
        &[
            "run",
            "list",
            "--limit",
            "10",
            "--json",
            "databaseId,displayTitle,workflowName,status,conclusion,headBranch,headSha,event,url,createdAt",
        ],
        project_dir,
        GH_TIMEOUT,
    )
    .map_err(map_spawn_error)?;

    if !out.success {
        return Err(classify_gh_error(&out));
    }
    parse_runs(&out.stdout)
        .map_err(|e| GithubError::Other(SourceError::with_raw("JSON de runs inválido", e)))
}

fn fetch_issues(project_dir: &Path) -> Result<Vec<GithubIssue>, GithubError> {
    let out = probe::run_raw(
        "gh",
        &[
            "issue",
            "list",
            "--assignee",
            "@me",
            "--state",
            "open",
            "--limit",
            "10",
            "--json",
            "number,title,body,labels,url,updatedAt",
        ],
        project_dir,
        GH_TIMEOUT,
    )
    .map_err(map_spawn_error)?;

    if !out.success {
        let lower = out.stderr.to_lowercase();
        // Repositório com issues desabilitadas não deve derrubar PR e CI.
        if lower.contains("disabled issues") || lower.contains("issues are disabled") {
            return Ok(Vec::new());
        }
        return Err(classify_gh_error(&out));
    }
    parse_issues(&out.stdout)
        .map_err(|e| GithubError::Other(SourceError::with_raw("JSON de issues inválido", e)))
}

/// Busca o log dos passos que falharam numa execução (`gh run view <id> --log-failed`),
/// remove códigos ANSI/BOM e limita às últimas `MAX_LOG_LINES` linhas.
pub fn fetch_run_log_failed(project_dir: &Path, run_id: u64) -> Result<String, GithubError> {
    let id = run_id.to_string();
    let out = probe::run_raw(
        "gh",
        &["run", "view", &id, "--log-failed"],
        project_dir,
        GH_LOG_TIMEOUT,
    )
    .map_err(map_spawn_error)?;

    if !out.success {
        return Err(classify_gh_error(&out));
    }
    Ok(clean_failed_log(&out.stdout, MAX_LOG_LINES))
}

/// Remove códigos ANSI (`\x1b[...m`), BOM UTF-8 e o prefixo `<job>\t<step>\t<timestamp> `
/// do log do Actions, mantendo um cabeçalho `[job · step]` quando muda e cortando nas
/// últimas `max_lines` linhas.
pub fn clean_failed_log(raw: &str, max_lines: usize) -> String {
    let mut cleaned: Vec<String> = Vec::new();
    let mut current_step: Option<(String, String)> = None;

    for raw_line in raw.lines() {
        let mut parts = raw_line.splitn(3, '\t');
        let line = match (parts.next(), parts.next(), parts.next()) {
            (Some(job), Some(step), Some(body)) => {
                let key = (job.trim().to_string(), step.trim().to_string());
                if current_step.as_ref() != Some(&key) {
                    cleaned.push(format!("[{} · {}]", key.0, key.1));
                    current_step = Some(key);
                }
                strip_timestamp(body.trim_start_matches('\u{feff}'))
            }
            _ => raw_line.trim_start_matches('\u{feff}'),
        };
        let line = strip_ansi(line).trim_end().to_string();
        cleaned.push(line);
    }

    if max_lines > 0 && cleaned.len() > max_lines {
        let omitted = cleaned.len() - max_lines;
        let mut out = Vec::with_capacity(max_lines + 1);
        out.push(format!("... ({omitted} linhas anteriores omitidas)"));
        out.extend(cleaned.into_iter().skip(omitted));
        out.join("\n")
    } else {
        cleaned.join("\n")
    }
}

/// Remove um timestamp ISO-8601 no início da linha (`2026-12-02T17:51:04.1896646Z `).
fn strip_timestamp(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && let Some(pos) = s.find('Z')
        && pos <= 32
    {
        return s[pos + 1..].strip_prefix(' ').unwrap_or(&s[pos + 1..]);
    }
    s
}

/// Remove sequências CSI ANSI (`ESC [ ... <letra>`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}
