//! Integração de worktrees isoladas, montagem da candidata e revisão independente na aba Entrega.

use std::collections::BTreeSet;

use eframe::egui;

use crate::i18n::Language;
use crate::orchestration::domain::SessionKey;
use crate::orchestration::github_flow::{
    CiVerdict, CliGitHubService, DraftPr, PublishApproval, PublishPreview, Publisher,
};
use crate::orchestration::workspace::{
    self, BaseSnapshot, CandidateBuild, ReviewVerdict, TaskChangeset,
};

use crate::app::PrumoApp;

/// Estado de publicação GitHub (prévia local, aprovações separadas e CI pelo SHA exato).
#[derive(Debug, Clone)]
pub(crate) struct PublishUiState {
    pub remote: String,
    pub branch: String,
    pub base_branch: String,
    pub commit_message: String,
    pub pr_title: String,
    pub pr_body: String,
    pub issue_ref: Option<u64>,
    pub committed_sha: Option<String>,
    pub pushed: bool,
    pub pr: Option<DraftPr>,
    pub ci: Option<CiVerdict>,
    /// Aprovação dada no commit, vinculada a remoto, branch, base e candidata. Push e PR
    /// conferem a prévia atual contra ela: mudar qualquer um desses campos exige novo commit.
    pub approval: Option<PublishApproval>,
    pub notice: Option<String>,
}

impl PublishUiState {
    /// Esquece commit, push, PR, CI e aprovação (a candidata mudou).
    fn reset_progress(&mut self) {
        self.committed_sha = None;
        self.pushed = false;
        self.pr = None;
        self.ci = None;
        self.approval = None;
    }
}

impl Default for PublishUiState {
    fn default() -> Self {
        Self {
            remote: "origin".into(),
            branch: "orquestracao/entrega".into(),
            base_branch: "main".into(),
            commit_message: "feat: entrega de orquestracao".into(),
            pr_title: "Entrega de orquestração".into(),
            pr_body: String::new(),
            issue_ref: None,
            committed_sha: None,
            pushed: false,
            pr: None,
            ci: None,
            approval: None,
            notice: None,
        }
    }
}

/// Estado de workspace, candidata e revisão independente por execução na UI.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeliveryState {
    pub base: Option<BaseSnapshot>,
    pub candidate: Option<CandidateBuild>,
    pub review: Option<ReviewVerdict>,
    pub review_status: Option<Result<String, String>>,
    pub review_criterion: String,
    pub review_evidence: String,
    pub review_tests_ok: bool,
    pub workspace_notice: Option<String>,
    pub publish: PublishUiState,
}

impl PrumoApp {
    /// Desenha a seção de base Git, worktrees, candidata e revisão independente na aba Entrega.
    pub(super) fn delivery_workspace_section(
        &mut self,
        ui: &mut egui::Ui,
        chat_id: &str,
        lang: Language,
    ) {
        let base = self
            .orch
            .delivery
            .get(chat_id)
            .and_then(|d| d.base.clone())
            .or_else(|| {
                self.orch
                    .live
                    .get(chat_id)
                    .and_then(|r| r.driver.base_snapshot().cloned())
            });

        let Some(base) = base else {
            return;
        };

        ui.add_space(6.0);
        ui.separator();
        ui.label(
            egui::RichText::new(lang.t(
                "Isolamento, candidata e revisão",
                "Isolation, candidate, and review",
            ))
            .size(12.0)
            .strong()
            .color(crate::ui::style::PRUMO),
        );

        let short_rev = &base.base_rev[..base.base_rev.len().min(8)];
        ui.label(
            egui::RichText::new(format!(
                "Base Git: {short_rev} · {} {}",
                base.dirty_files.len(),
                lang.t(
                    "alterações prévias fora da base",
                    "pre-existing dirty files"
                )
            ))
            .size(11.0)
            .color(if base.dirty_files.is_empty() {
                crate::ui::style::TEXT_MUTED
            } else {
                crate::ui::style::AMBER
            }),
        );

        let wt_count = self
            .orch
            .live
            .get(chat_id)
            .map(|r| r.driver.task_worktrees().len())
            .unwrap_or(0);
        if wt_count > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "{}: {wt_count}",
                    lang.t("Worktrees de executores", "Executor worktrees")
                ))
                .size(11.0)
                .color(crate::ui::style::TEXT_MUTED),
            );
        }

        let mut assemble_clicked = false;
        let mut validate_review_clicked = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(lang.t("Montar candidata", "Assemble candidate"))
                .clicked()
            {
                assemble_clicked = true;
            }
            if ui
                .small_button(lang.t("Validar revisão", "Validate review"))
                .clicked()
            {
                validate_review_clicked = true;
            }
        });

        if assemble_clicked {
            self.assemble_run_candidate(chat_id, &base);
        }

        if let Some(ds) = self.orch.delivery.get_mut(chat_id) {
            if let Some(msg) = &ds.workspace_notice {
                ui.label(
                    egui::RichText::new(msg)
                        .size(11.0)
                        .color(crate::ui::style::TEXT_SECONDARY),
                );
            }
            if let Some(cand) = &ds.candidate {
                let short_hash = &cand.content_hash[..cand.content_hash.len().min(12)];
                ui.label(
                    egui::RichText::new(format!(
                        "{}: {short_hash} · {} {}",
                        lang.t("Candidata", "Candidate"),
                        cand.touched_files.len(),
                        lang.t("arquivos", "files")
                    ))
                    .size(11.0)
                    .color(crate::ui::style::GREEN),
                );
                ui.label(
                    egui::RichText::new(cand.worktree.display().to_string())
                        .size(10.5)
                        .color(crate::ui::style::TEXT_MUTED),
                );

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut ds.review_criterion)
                            .desired_width(110.0)
                            .hint_text(lang.t("Critério", "Criterion")),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut ds.review_evidence)
                            .desired_width(130.0)
                            .hint_text(lang.t("Evidência", "Evidence")),
                    );
                });
                ui.horizontal(|ui| {
                    ui.checkbox(
                        &mut ds.review_tests_ok,
                        lang.t("Testes na candidata OK", "Candidate tests OK"),
                    );
                    if ui
                        .small_button(lang.t("Registrar parecer", "Record verdict"))
                        .clicked()
                    {
                        let crit = if ds.review_criterion.trim().is_empty() {
                            "Critério principal".into()
                        } else {
                            ds.review_criterion.trim().to_string()
                        };
                        let ev = ds.review_evidence.trim().to_string();
                        ds.review = Some(ReviewVerdict {
                            candidate_hash: cand.content_hash.clone(),
                            // Sessão revisora independente fora do intervalo de implementadores.
                            reviewer: SessionKey(u64::MAX),
                            criteria: vec![(crit, !ev.is_empty(), ev)],
                            tests_passed: ds.review_tests_ok,
                        });
                        validate_review_clicked = true;
                    }
                });
            }
            if let Some(status) = &ds.review_status {
                let (txt, color) = match status {
                    Ok(ok) => (ok.as_str(), crate::ui::style::GREEN),
                    Err(err) => (err.as_str(), crate::ui::style::RED),
                };
                ui.label(egui::RichText::new(txt).size(11.0).color(color));
            }
        }

        if validate_review_clicked {
            self.validate_run_review(chat_id, lang);
        }

        self.delivery_github_section(ui, chat_id, lang);
    }

    fn delivery_github_section(&mut self, ui: &mut egui::Ui, chat_id: &str, lang: Language) {
        ui.add_space(6.0);
        ui.separator();
        ui.label(
            egui::RichText::new(lang.t(
                "Publicação GitHub (aprovações separadas)",
                "GitHub publishing (separate approvals)",
            ))
            .size(12.0)
            .strong()
            .color(crate::ui::style::PRUMO),
        );

        let mut action: Option<u8> = None;
        let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
        // Publicar exige candidata montada (nunca a pasta do projeto) e revisão válida para o
        // hash exato dela.
        let candidate = ds.candidate.clone();
        let review_ok = candidate.as_ref().is_some_and(|c| {
            matches!(ds.review_status, Some(Ok(_)))
                && ds
                    .review
                    .as_ref()
                    .is_some_and(|r| r.candidate_hash == c.content_hash)
        });

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Branch:").size(11.0));
            ui.add(egui::TextEdit::singleline(&mut ds.publish.branch).desired_width(130.0));
            ui.label(egui::RichText::new("Base:").size(11.0));
            ui.add(egui::TextEdit::singleline(&mut ds.publish.base_branch).desired_width(70.0));
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Commit:").size(11.0));
            ui.add(egui::TextEdit::singleline(&mut ds.publish.commit_message).desired_width(210.0));
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("PR:").size(11.0));
            ui.add(egui::TextEdit::singleline(&mut ds.publish.pr_title).desired_width(210.0));
        });

        if !review_ok {
            ui.label(
                egui::RichText::new(lang.t(
                    "Monte a candidata e valide a revisão independente antes de publicar.",
                    "Assemble the candidate and validate the independent review before publishing.",
                ))
                .size(11.0)
                .color(crate::ui::style::AMBER),
            );
        }
        let has_commit = ds.publish.committed_sha.is_some();
        let has_push = ds.publish.pushed;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    review_ok,
                    egui::Button::new(lang.t("1. Aprovar Commit", "1. Approve Commit")).small(),
                )
                .clicked()
            {
                action = Some(1);
            }
            if ui
                .add_enabled(
                    has_commit,
                    egui::Button::new(lang.t("2. Aprovar Push", "2. Approve Push")).small(),
                )
                .clicked()
            {
                action = Some(2);
            }
            if ui
                .add_enabled(
                    has_push,
                    egui::Button::new(lang.t("3. Aprovar PR rascunho", "3. Approve Draft PR"))
                        .small(),
                )
                .clicked()
            {
                action = Some(3);
            }
            if ui
                .add_enabled(
                    has_commit,
                    egui::Button::new(lang.t("CI (SHA exato)", "CI (exact SHA)")).small(),
                )
                .clicked()
            {
                action = Some(4);
            }
        });

        if let Some(sha) = &ds.publish.committed_sha {
            ui.label(
                egui::RichText::new(format!("Commit: {}", &sha[..sha.len().min(10)]))
                    .size(11.0)
                    .color(crate::ui::style::TEXT_MUTED),
            );
        }
        if let Some(pr) = &ds.publish.pr {
            ui.label(
                egui::RichText::new(format!("PR #{}: {}", pr.number, pr.url))
                    .size(11.0)
                    .color(crate::ui::style::GREEN),
            );
        }
        if let Some(ci) = &ds.publish.ci {
            let ci_txt = match ci {
                CiVerdict::Pending => lang.t("CI: pendente", "CI: pending").to_string(),
                CiVerdict::Passed { commit_sha } => {
                    format!("CI: OK ({})", &commit_sha[..commit_sha.len().min(8)])
                }
                CiVerdict::Failed {
                    commit_sha,
                    summary,
                } => format!(
                    "CI: FALHOU ({}): {summary}",
                    &commit_sha[..commit_sha.len().min(8)]
                ),
            };
            ui.label(egui::RichText::new(ci_txt).size(11.0));
        }
        if let Some(notice) = &ds.publish.notice {
            ui.label(
                egui::RichText::new(notice)
                    .size(11.0)
                    .color(crate::ui::style::TEXT_SECONDARY),
            );
        }

        let Some(step) = action else {
            return;
        };
        let Some(cand) = candidate.filter(|_| review_ok || step == 4) else {
            ds.publish.notice = Some(
                lang.t(
                    "Publicação bloqueada: falta candidata com revisão válida.",
                    "Publishing blocked: no candidate with a valid review.",
                )
                .into(),
            );
            return;
        };
        let preview = PublishPreview {
            remote: ds.publish.remote.clone(),
            branch: ds.publish.branch.clone(),
            base_branch: ds.publish.base_branch.clone(),
            candidate_hash: cand.content_hash.clone(),
            commit_message: ds.publish.commit_message.clone(),
            pr_title: ds.publish.pr_title.clone(),
            pr_body: ds.publish.pr_body.clone(),
            issue_ref: ds.publish.issue_ref,
        };
        let mut publisher = Publisher::new(CliGitHubService {
            worktree: cand.worktree.clone(),
        });
        publisher.committed_sha = ds.publish.committed_sha.clone();
        publisher.pushed = ds.publish.pushed;
        publisher.pr = ds.publish.pr.clone();
        let stored = ds.publish.approval.clone();
        let no_approval = || {
            anyhow::anyhow!(
                "{}",
                lang.t(
                    "aprove o commit antes (a aprovação vale para remoto, branch, base e candidata)",
                    "approve the commit first (the approval covers remote, branch, base and candidate)",
                )
            )
        };

        match step {
            1 => {
                let approval = PublishApproval::for_preview(&preview);
                match publisher.approve_commit(&preview, &approval) {
                    Ok(sha) => {
                        ds.publish.reset_progress();
                        ds.publish.committed_sha = Some(sha);
                        ds.publish.approval = Some(approval);
                        ds.publish.notice = Some(
                            lang.t("Commit aprovado concluído.", "Approved commit done.")
                                .into(),
                        );
                    }
                    Err(e) => ds.publish.notice = Some(format!("{e:#}")),
                }
            }
            2 => match stored
                .ok_or_else(no_approval)
                .and_then(|a| publisher.approve_push(&preview, &a))
            {
                Ok(()) => {
                    ds.publish.pushed = true;
                    ds.publish.notice = Some(
                        lang.t("Push aprovado concluído.", "Approved push done.")
                            .into(),
                    );
                }
                Err(e) => ds.publish.notice = Some(format!("{e:#}")),
            },
            3 => match stored
                .ok_or_else(no_approval)
                .and_then(|a| publisher.approve_draft_pr(&preview, &a))
            {
                Ok(pr) => {
                    ds.publish.pr = Some(pr);
                    ds.publish.notice =
                        Some(lang.t("PR em rascunho pronto.", "Draft PR ready.").into());
                }
                Err(e) => ds.publish.notice = Some(format!("{e:#}")),
            },
            4 => match publisher.check_ci(&preview) {
                Ok(verdict) => {
                    ds.publish.ci = Some(verdict);
                    ds.publish.notice = None;
                }
                Err(e) => ds.publish.notice = Some(format!("{e:#}")),
            },
            _ => {}
        }
    }

    fn assemble_run_candidate(&mut self, chat_id: &str, base: &BaseSnapshot) {
        let mut changesets: Vec<TaskChangeset> = Vec::new();
        if let Some(run) = self.orch.live.get(chat_id) {
            for (&session, wt_path) in run.driver.task_worktrees() {
                let task_id = run
                    .driver
                    .task_for_session(session)
                    .unwrap_or(crate::orchestration::domain::TaskId(session.0));
                match workspace::collect_changeset(task_id, session, wt_path, &base.base_rev, &[]) {
                    Ok(cs) => changesets.push(cs),
                    Err(e) => {
                        let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
                        ds.workspace_notice = Some(format!("Bloqueado na coleta: {e:#}"));
                        return;
                    }
                }
            }
        }
        let dest = crate::config::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("orchestration")
            .join("candidates")
            .join(uuid::Uuid::new_v4().to_string());
        let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
        match workspace::assemble_candidate(&base.repo_root, &base.base_rev, &dest, &changesets) {
            Ok(build) => {
                // Candidata nova: revisão, commit, push, PR e CI anteriores não valem mais.
                ds.candidate = Some(build);
                ds.review = None;
                ds.review_status = None;
                ds.publish.reset_progress();
                ds.workspace_notice =
                    Some("Candidata montada; revisão e publicação anteriores invalidadas.".into());
            }
            Err(e) => {
                ds.workspace_notice = Some(format!("Integração bloqueada: {e:#}"));
            }
        }
    }

    fn validate_run_review(&mut self, chat_id: &str, lang: Language) {
        let implementers: BTreeSet<SessionKey> = self
            .orch
            .live
            .get(chat_id)
            .map(|r| r.driver.task_worktrees().keys().copied().collect())
            .unwrap_or_default();
        let ds = self.orch.delivery.entry(chat_id.to_string()).or_default();
        let Some(cand) = &ds.candidate else {
            ds.review_status = Some(Err(lang
                .t(
                    "Monte uma candidata antes de validar a revisão.",
                    "Assemble a candidate before validating review.",
                )
                .into()));
            return;
        };
        let Some(verdict) = &ds.review else {
            ds.review_status = Some(Err(lang
                .t(
                    "Nenhum parecer independente registrado.",
                    "No independent review verdict recorded.",
                )
                .into()));
            return;
        };
        ds.review_status = Some(match verdict.validate(&cand.content_hash, &implementers) {
            Ok(()) => Ok(lang
                .t(
                    "Revisão independente válida para o hash atual da candidata.",
                    "Independent review valid for current candidate hash.",
                )
                .into()),
            Err(e) => Err(format!("{e:#}")),
        });
    }
}
