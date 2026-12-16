//! Integração de worktrees isoladas, montagem da candidata e revisão independente na aba Entrega.

use std::collections::BTreeSet;

use eframe::egui;

use crate::i18n::Language;
use crate::orchestration::domain::SessionKey;
use crate::orchestration::github_flow::{CiVerdict, DraftPr, PublishApproval, PublishPreview};
use crate::orchestration::workspace::{BaseSnapshot, CandidateBuild, ReviewVerdict};

use super::delivery_jobs::{DeliveryJob, PublishInput, PublishStep};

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
    pub(super) fn reset_progress(&mut self) {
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
    pub candidate_events: Vec<String>,
    pub review: Option<ReviewVerdict>,
    pub review_status: Option<Result<String, String>>,
    pub review_criterion: String,
    pub review_evidence: String,
    pub review_tests_ok: bool,
    pub workspace_notice: Option<String>,
    pub publish: PublishUiState,
    /// Trabalho de git/gh rodando fora da thread da interface.
    pub job: Option<DeliveryJob>,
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

        let busy = self.delivery_busy(chat_id);
        let mut assemble_clicked = false;
        let mut validate_review_clicked = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    busy.is_none(),
                    egui::Button::new(lang.t("Montar candidata", "Assemble candidate")).small(),
                )
                .clicked()
            {
                assemble_clicked = true;
            }
            if ui
                .add_enabled(
                    busy.is_none(),
                    egui::Button::new(lang.t("Validar revisão", "Validate review")).small(),
                )
                .clicked()
            {
                validate_review_clicked = true;
            }
        });
        if let Some(label) = &busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    egui::RichText::new(format!("{}: {label}", lang.t("Em andamento", "Running")))
                        .size(11.0)
                        .color(crate::ui::style::TEXT_SECONDARY),
                );
            });
        }

        if assemble_clicked {
            let ctx = ui.ctx().clone();
            self.start_assemble_job(chat_id, base.clone(), &ctx);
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

        let mut action: Option<PublishStep> = None;
        let idle = self.delivery_busy(chat_id).is_none();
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

        // Quebra a linha no painel estreito (320 px) em vez de passar da borda.
        ui.horizontal_wrapped(|ui| {
            let w = ui.available_width();
            ui.label(egui::RichText::new("Branch:").size(11.0));
            ui.add(
                egui::TextEdit::singleline(&mut ds.publish.branch)
                    .desired_width((w - 60.0).clamp(80.0, 160.0)),
            );
            ui.label(egui::RichText::new("Base:").size(11.0));
            ui.add(
                egui::TextEdit::singleline(&mut ds.publish.base_branch)
                    .desired_width((w * 0.3).clamp(60.0, 90.0)),
            );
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
                    idle && review_ok,
                    egui::Button::new(lang.t("1. Aprovar Commit", "1. Approve Commit")).small(),
                )
                .clicked()
            {
                action = Some(PublishStep::Commit);
            }
            if ui
                .add_enabled(
                    idle && has_commit,
                    egui::Button::new(lang.t("2. Aprovar Push", "2. Approve Push")).small(),
                )
                .clicked()
            {
                action = Some(PublishStep::Push);
            }
            if ui
                .add_enabled(
                    idle && has_push,
                    egui::Button::new(lang.t("3. Aprovar PR rascunho", "3. Approve Draft PR"))
                        .small(),
                )
                .clicked()
            {
                action = Some(PublishStep::DraftPr);
            }
            if ui
                .add_enabled(
                    idle && has_commit,
                    egui::Button::new(lang.t("CI (SHA exato)", "CI (exact SHA)")).small(),
                )
                .clicked()
            {
                action = Some(PublishStep::Ci);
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
                    "{} ({}): {summary}",
                    lang.t("CI: falhou", "CI: failed"),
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
        let Some(cand) = candidate.filter(|_| review_ok || step == PublishStep::Ci) else {
            ds.publish.notice = Some(
                lang.t(
                    "Publicação bloqueada: falta candidata com revisão válida.",
                    "Publishing blocked: no candidate with a valid review.",
                )
                .into(),
            );
            return;
        };
        let input = PublishInput {
            worktree: cand.worktree.clone(),
            preview: PublishPreview {
                remote: ds.publish.remote.clone(),
                branch: ds.publish.branch.clone(),
                base_branch: ds.publish.base_branch.clone(),
                candidate_hash: cand.content_hash.clone(),
                commit_message: ds.publish.commit_message.clone(),
                pr_title: ds.publish.pr_title.clone(),
                pr_body: ds.publish.pr_body.clone(),
                issue_ref: ds.publish.issue_ref,
            },
            committed_sha: ds.publish.committed_sha.clone(),
            pushed: ds.publish.pushed,
            pr: ds.publish.pr.clone(),
            approval: ds.publish.approval.clone(),
        };
        let ctx = ui.ctx().clone();
        self.start_publish_job(chat_id, step, input, &ctx);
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
        if let Some(accepted) = verdict.first_review_outcome(&cand.content_hash, &implementers)
            && self
                .orch
                .metrics
                .record_first_review(&ds.candidate_events, accepted)
            && let Some(path) = &self.orch.metrics_path
            && let Err(e) = self.orch.metrics.save(path)
        {
            ds.workspace_notice = Some(format!(
                "{} ({e})",
                lang.t("Métricas não gravadas", "Metrics not saved")
            ));
        }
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
