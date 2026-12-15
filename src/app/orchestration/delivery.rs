//! Integração de worktrees isoladas, montagem da candidata e revisão independente na aba Entrega.

use std::collections::BTreeSet;

use eframe::egui;

use crate::i18n::Language;
use crate::orchestration::domain::SessionKey;
use crate::orchestration::workspace::{
    self, BaseSnapshot, CandidateBuild, ReviewVerdict, TaskChangeset,
};

use crate::app::PrumoApp;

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
    }

    fn assemble_run_candidate(&mut self, chat_id: &str, base: &BaseSnapshot) {
        let mut changesets: Vec<TaskChangeset> = Vec::new();
        if let Some(run) = self.orch.live.get(chat_id) {
            for (&session, wt_path) in run.driver.task_worktrees() {
                let task_id = run
                    .driver
                    .task_for_session(session)
                    .unwrap_or(crate::orchestration::domain::TaskId(session.0));
                match workspace::collect_changeset(task_id, session, wt_path, &[]) {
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
                ds.candidate = Some(build);
                ds.review_status = None;
                ds.workspace_notice =
                    Some("Candidata montada; revisão anterior invalidada.".into());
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
