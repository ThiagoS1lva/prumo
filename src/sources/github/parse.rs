//! Deserialização dos JSONs retornados pelo `gh`.

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{
    BranchPr, CheckSummary, GithubIssue, PullRequest, ReviewDecision, RunConclusion, RunStatus,
    WorkflowRun,
};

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBranchPr {
    #[serde(flatten)]
    pr: RawPr,
    head_ref_oid: String,
    #[serde(default)]
    is_cross_repository: bool,
}

/// PRs do repositório (`gh pr list`), na ordem do `gh`: mais novos primeiro. Os de forks saem:
/// a branch deles pode ter o mesmo nome de uma local.
pub fn parse_branch_prs(json: &str) -> Result<Vec<BranchPr>, String> {
    let raw: Vec<RawBranchPr> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(raw
        .into_iter()
        .filter(|item| !item.is_cross_repository)
        .map(|item| BranchPr {
            pr: item.pr.into(),
            head_oid: item.head_ref_oid,
        })
        .collect())
}

pub fn parse_pr(json: &str) -> Result<PullRequest, String> {
    serde_json::from_str::<RawPr>(json)
        .map(PullRequest::from)
        .map_err(|e| e.to_string())
}

impl From<RawPr> for PullRequest {
    fn from(raw: RawPr) -> Self {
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
        PullRequest {
            number: raw.number,
            title: raw.title,
            state: raw.state,
            head_ref: raw.head_ref_name,
            is_draft: raw.is_draft,
            review_decision,
            checks,
            url: raw.url,
            updated_at,
        }
    }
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
    use super::super::super::probe::ProbeOutput;
    use super::super::{
        CiState, GithubError, GithubRepo, GithubSnapshot, classify_gh_error, clean_failed_log,
        parse_github_remote,
    };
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
        let json = include_str!("../../../tests/fixtures/git/gh-pr-view.json");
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
        let json = include_str!("../../../tests/fixtures/git/gh-run-list.json");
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
        let failed_oid = &snap.runs[0].head_sha;
        assert_eq!(snap.ci_state("main", failed_oid), Some(CiState::Failure));
        assert_eq!(snap.ci_state("outra-branch", failed_oid), None);
        assert_eq!(snap.ci_state("main", "commit-novo"), None);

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
        assert_eq!(
            snap2.ci_state("main", &snap2.runs[0].head_sha),
            Some(CiState::Pending)
        );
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
    fn pr_da_worktree_casa_branch_e_commit_e_ignora_fork() {
        let json = include_str!("../../../tests/fixtures/git/gh-pr-list.json");
        let prs = parse_branch_prs(json).unwrap();
        let (um, dois) = ("1".repeat(40), "2".repeat(40));
        let numero =
            |branch: &str, oid: &str| super::super::pr_of(&prs, branch, oid).map(|p| p.pr.number);
        assert_eq!(
            numero("tarefa/exemplo", &um),
            Some(12),
            "o do fork não vale"
        );
        assert_eq!(
            numero("tarefa/exemplo", &dois),
            Some(12),
            "aberto com commit local novo"
        );
        assert_eq!(numero("tarefa/pronta", &dois), Some(9));
        assert_eq!(numero("tarefa/pronta", &um), None, "commit depois do merge");
        assert_eq!(numero("outra", &um), None);
        assert!(
            super::super::pr_of(&prs, "tarefa/pronta", &dois)
                .unwrap()
                .is_merged()
        );
        assert_eq!(prs[0].pr.checks.state(), Some(CiState::Failure));
    }

    /// `cargo test dados_reais_prs_por_branch -- --ignored --nocapture` (só leitura, 0 tokens).
    #[test]
    #[ignore]
    fn dados_reais_prs_por_branch() {
        let started = std::time::Instant::now();
        let prs = super::super::fetch_branch_prs(std::path::Path::new(env!("CARGO_MANIFEST_DIR")))
            .unwrap();
        let merged = prs.iter().filter(|p| p.is_merged()).count();
        println!(
            "{} PRs, {merged} mesclados, em {:?}",
            prs.len(),
            started.elapsed()
        );
        assert!(prs.iter().all(|p| p.head_oid.len() == 40));
    }

    #[test]
    fn limpa_ansi_bom_e_corta_log_de_falha() {
        let raw = include_str!("../../../tests/fixtures/git/gh-log-failed.txt");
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
        let json = include_str!("../../../tests/fixtures/git/gh-issue-list.json");
        let issues = parse_issues(json).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 17);
        assert_eq!(issues[0].title, "Corrigir aviso clippy::type_complexity");
        assert_eq!(issues[0].labels, ["bug"]);
        assert!(issues[0].body.contains("tupla aninhada"));
    }

    #[test]
    fn check_summary_e_review_decision() {
        let empty = CheckSummary {
            passed: 0,
            failed: 0,
            pending: 0,
            skipped: 2,
        };
        assert_eq!(empty.state(), None);
        assert_eq!(empty.summary(), None);

        let mixed = CheckSummary {
            passed: 7,
            failed: 1,
            pending: 2,
            skipped: 0,
        };
        assert_eq!(mixed.state(), Some(CiState::Failure));
        assert_eq!(
            mixed.summary().as_deref(),
            Some("7/10 ok · 1 falhou · 2 rodando")
        );

        assert_eq!(ReviewDecision::Approved.label(), "Aprovado");
        assert_eq!(ReviewDecision::ChangesRequested.label(), "Mudanças pedidas");
        assert_eq!(ReviewDecision::ReviewRequired.label(), "Aguardando review");
    }
}
