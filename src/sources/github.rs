//! Estado do GitHub (PR da branch e execuções do Actions) via binário oficial `gh`.
//!
//! Regra do repo: o Prumo nunca lê o token do `gh` (keyring, `hosts.yml`) nem chama `gh auth token`.
//! Tudo passa por `gh` via `probe::run_raw` com argumentos literais, `CREATE_NO_WINDOW` e timeout.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::SourceError;
use super::probe::{self, ProbeOutput, SpawnError};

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
    pub fn label(self) -> &'static str {
        match self {
            Self::Approved => "Aprovado",
            Self::ChangesRequested => "Mudanças pedidas",
            Self::ReviewRequired => "Aguardando review",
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
    pub fn summary(&self) -> Option<String> {
        let total = self.active_total();
        if total == 0 {
            return None;
        }
        let mut parts = vec![format!("{}/{total} ok", self.passed)];
        if self.failed > 0 {
            parts.push(if self.failed == 1 {
                "1 falhou".into()
            } else {
                format!("{} falharam", self.failed)
            });
        }
        if self.pending > 0 {
            parts.push(if self.pending == 1 {
                "1 rodando".into()
            } else {
                format!("{} rodando", self.pending)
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

    pub fn status_label(&self) -> &'static str {
        match self.status {
            RunStatus::Queued => "Na fila",
            RunStatus::InProgress => "Rodando",
            RunStatus::Completed => match self.conclusion {
                Some(RunConclusion::Success) => "Ok",
                Some(RunConclusion::Failure) => "Falhou",
                Some(RunConclusion::Cancelled) => "Cancelado",
                Some(RunConclusion::TimedOut) => "Expirou",
                Some(RunConclusion::Skipped) => "Ignorado",
                Some(RunConclusion::Neutral) => "Neutro",
                _ => "Concluído",
            },
            RunStatus::Other => "Em andamento",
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

    /// Estado agregado do CI da branch atual (considera o último run de cada workflow da branch,
    /// ou o último run do repositório se a branch ainda não tem runs).
    pub fn ci_state(&self) -> Option<CiState> {
        let mut branch_runs = self.branch_runs();
        if branch_runs.is_empty() {
            // Sem runs na branch: usa o estado dos checks do PR, se houver, ou último run do repo.
            if let Some(pr_state) = self.pr.as_ref().and_then(|pr| pr.checks.state()) {
                return Some(pr_state);
            }
            branch_runs = self.runs.iter().take(3).collect();
        }
        // Pega o run mais recente de cada workflow para não deixar uma falha antiga esconder um
        // sucesso novo do mesmo workflow, nem esconder falha de um workflow enquanto outro passou.
        let mut seen = HashSet::new();
        let mut any_pending = false;
        let mut any_failed = false;
        let mut any_success = false;
        for run in branch_runs {
            if !seen.insert(run.workflow_name.as_str()) {
                continue;
            }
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
        match self {
            Self::NotInstalled => "Instale o GitHub CLI (`gh`) para ver PRs e CI.",
            Self::NotLoggedIn => "Faça login no GitHub CLI (`gh auth login`).",
            Self::NoRemote => "Repositório sem remote `origin` configurado.",
            Self::NotGithub(_) => "Remote `origin` não aponta para o GitHub.",
            Self::Network(_) => "Sem conexão com o GitHub.",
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

// --- Deserialização dos JSONs do `gh` ---

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPr {
    number: u64,
    title: String,
    state: String,
    head_ref_name: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    status_check_rollup: Vec<RawCheck>,
    url: String,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCheck {
    #[serde(rename = "__typename", default)]
    typename: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    /// Usado em `StatusContext` (commit status legado).
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRun {
    database_id: u64,
    workflow_name: String,
    #[serde(default)]
    display_title: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    head_branch: String,
    head_sha: String,
    event: String,
    url: String,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    number: u64,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    labels: Vec<RawLabel>,
    url: String,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct RawLabel {
    name: String,
}

pub fn parse_issues(json: &str) -> Result<Vec<GithubIssue>, String> {
    let raw: Vec<RawIssue> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(raw
        .into_iter()
        .map(|i| {
            let updated_at = i
                .updated_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            GithubIssue {
                number: i.number,
                title: i.title,
                body: i.body,
                labels: i.labels.into_iter().map(|l| l.name).collect(),
                url: i.url,
                updated_at,
            }
        })
        .collect())
}

pub fn parse_pr(json: &str) -> Result<PullRequest, String> {
    let raw: RawPr = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let review_decision = match raw.review_decision.as_deref() {
        Some("APPROVED") => Some(ReviewDecision::Approved),
        Some("CHANGES_REQUESTED") => Some(ReviewDecision::ChangesRequested),
        Some("REVIEW_REQUIRED") => Some(ReviewDecision::ReviewRequired),
        _ => None,
    };
    let mut checks = CheckSummary::default();
    for item in &raw.status_check_rollup {
        if item.typename == "StatusContext" {
            match item.state.as_deref() {
                Some("SUCCESS") => checks.passed += 1,
                Some("FAILURE" | "ERROR") => checks.failed += 1,
                Some("PENDING" | "EXPECTED") => checks.pending += 1,
                _ => {}
            }
            continue;
        }
        let status = item.status.as_deref().unwrap_or("");
        if !status.eq_ignore_ascii_case("COMPLETED") && !status.is_empty() {
            checks.pending += 1;
            continue;
        }
        match item.conclusion.as_deref().unwrap_or("") {
            "SUCCESS" => checks.passed += 1,
            "FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED" | "CANCELLED" => {
                checks.failed += 1;
            }
            "SKIPPED" | "NEUTRAL" | "STALE" => checks.skipped += 1,
            "" => checks.pending += 1,
            _ => checks.skipped += 1,
        }
    }
    let updated_at = raw
        .updated_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    Ok(PullRequest {
        number: raw.number,
        title: raw.title,
        state: raw.state,
        head_ref: raw.head_ref_name,
        is_draft: raw.is_draft,
        review_decision,
        checks,
        url: raw.url,
        updated_at,
    })
}

pub fn parse_runs(json: &str) -> Result<Vec<WorkflowRun>, String> {
    let raw: Vec<RawRun> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(raw
        .into_iter()
        .map(|r| {
            let status = match r.status.to_lowercase().as_str() {
                "queued" | "waiting" | "pending" | "requested" => RunStatus::Queued,
                "in_progress" => RunStatus::InProgress,
                "completed" => RunStatus::Completed,
                _ => RunStatus::Other,
            };
            let conclusion = r.conclusion.as_deref().filter(|c| !c.is_empty()).map(|c| {
                match c.to_lowercase().as_str() {
                    "success" => RunConclusion::Success,
                    "failure" | "startup_failure" | "action_required" => RunConclusion::Failure,
                    "cancelled" => RunConclusion::Cancelled,
                    "timed_out" => RunConclusion::TimedOut,
                    "skipped" => RunConclusion::Skipped,
                    "neutral" | "stale" => RunConclusion::Neutral,
                    _ => RunConclusion::Other,
                }
            });
            let created_at = r
                .created_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            WorkflowRun {
                id: r.database_id,
                workflow_name: r.workflow_name,
                display_title: r.display_title,
                status,
                conclusion,
                head_branch: r.head_branch,
                head_sha: r.head_sha,
                event: r.event,
                url: r.url,
                created_at,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrai_dono_e_repo_de_remotes_github() {
        assert_eq!(
            parse_github_remote("https://github.com/ThiagoS1lva/prumo.git"),
            Some(GithubRepo {
                owner: "ThiagoS1lva".into(),
                name: "prumo".into(),
            })
        );
        assert_eq!(
            parse_github_remote("https://github.com/ThiagoS1lva/prumo/"),
            Some(GithubRepo {
                owner: "ThiagoS1lva".into(),
                name: "prumo".into(),
            })
        );
        assert_eq!(
            parse_github_remote("git@github.com:ThiagoS1lva/prumo.git"),
            Some(GithubRepo {
                owner: "ThiagoS1lva".into(),
                name: "prumo".into(),
            })
        );
        assert_eq!(
            parse_github_remote("ssh://git@github.com/owner/repo.git"),
            Some(GithubRepo {
                owner: "owner".into(),
                name: "repo".into(),
            })
        );
        assert_eq!(
            parse_github_remote("https://gitlab.com/acme/demo.git"),
            None
        );
        assert_eq!(
            parse_github_remote("https://dev.azure.com/org/proj/_git/repo"),
            None
        );
    }

    #[test]
    fn parse_fixture_pr_view_com_checks_e_review() {
        let json = include_str!("../../tests/fixtures/git/gh-pr-view.json");
        let pr = parse_pr(json).unwrap();
        assert_eq!(pr.number, 42);
        assert_eq!(pr.head_ref, "feat/github-panel");
        assert!(!pr.is_draft);
        assert_eq!(pr.review_decision, Some(ReviewDecision::Approved));
        assert_eq!(pr.checks.passed, 1);
        assert_eq!(pr.checks.failed, 1);
        assert_eq!(pr.checks.skipped, 1);
        assert_eq!(pr.checks.pending, 0);
        assert_eq!(pr.checks.state(), Some(CiState::Failure));
        assert_eq!(pr.checks.summary().as_deref(), Some("1/2 ok · 1 falhou"));
    }

    #[test]
    fn parse_fixture_run_list_e_estado_do_ci() {
        let json = include_str!("../../tests/fixtures/git/gh-run-list.json");
        let runs = parse_runs(json).unwrap();
        assert_eq!(runs.len(), 4);
        assert_eq!(runs[0].workflow_name, "CI");
        assert_eq!(runs[0].conclusion, Some(RunConclusion::Failure));
        assert!(runs[3].is_running());

        // Na branch `main`, o run mais recente do workflow `CI` (id 46934756573) falhou e há um
        // in_progress mais abaixo; o mais recente no array vence por workflow.
        let snap = GithubSnapshot {
            repo: GithubRepo {
                owner: "owner".into(),
                name: "repo".into(),
            },
            branch: Some("main".into()),
            pr: None,
            runs: runs.clone(),
            issues: Vec::new(),
        };
        assert!(snap.has_in_progress());
        assert_eq!(snap.ci_state(), Some(CiState::Failure));

        // Se o run em andamento vier primeiro (como a API devolve por ordem decrescente de data),
        // o estado da branch fica Pending.
        let mut reordered = runs;
        reordered.rotate_right(1);
        let snap2 = GithubSnapshot {
            repo: GithubRepo {
                owner: "owner".into(),
                name: "repo".into(),
            },
            branch: Some("main".into()),
            pr: None,
            runs: reordered,
            issues: Vec::new(),
        };
        assert_eq!(snap2.ci_state(), Some(CiState::Pending));
    }

    #[test]
    fn classifica_erros_reais_do_gh() {
        let sem_login = ProbeOutput {
            code: Some(4),
            success: false,
            stdout: String::new(),
            stderr: "To get started with GitHub CLI, please run:  gh auth login\n".into(),
        };
        assert_eq!(classify_gh_error(&sem_login), GithubError::NotLoggedIn);

        let sem_rede = ProbeOutput {
            code: Some(1),
            success: false,
            stdout: String::new(),
            stderr:
                "failed to get runs: Get \"https://api.github.com/...\": dial tcp: no such host\n"
                    .into(),
        };
        assert!(matches!(
            classify_gh_error(&sem_rede),
            GithubError::Network(_)
        ));

        let nao_github = ProbeOutput {
            code: Some(1),
            success: false,
            stdout: String::new(),
            stderr: "none of the git remotes configured for this repository point to a known GitHub host".into(),
        };
        assert!(matches!(
            classify_gh_error(&nao_github),
            GithubError::NotGithub(_)
        ));
    }

    #[test]
    fn limpa_ansi_bom_e_corta_log_de_falha() {
        let raw = include_str!("../../tests/fixtures/git/gh-log-failed.txt");
        let cleaned = clean_failed_log(raw, 200);
        assert!(!cleaned.contains('\x1b'));
        assert!(!cleaned.contains('\u{feff}'));
        assert!(cleaned.starts_with("[check · Run cargo clippy --all-targets -- -D warnings]\n"));
        assert!(cleaned.contains("error: could not compile `prumo`"));
        assert!(cleaned.contains("##[error]Process completed with exit code 1."));

        let truncated = clean_failed_log(raw, 2);
        assert!(truncated.starts_with("... (4 linhas anteriores omitidas)\n"));
        assert_eq!(truncated.lines().count(), 3);
    }

    #[test]
    fn parse_fixture_issue_list() {
        let json = include_str!("../../tests/fixtures/git/gh-issue-list.json");
        let issues = parse_issues(json).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 17);
        assert_eq!(issues[0].title, "Corrigir aviso clippy::type_complexity");
        assert_eq!(issues[0].labels, ["bug"]);
        assert!(issues[0].body.contains("tupla aninhada"));
    }
}
