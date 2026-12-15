//! UI completa de Memória durável por projeto (CRUD, obsolescência e limpeza com prévia)
//! e Métricas / Comparação de modelos na aba Entrega.

use std::collections::BTreeSet;
use std::path::Path;

use eframe::egui;

use crate::i18n::Language;
use crate::orchestration::memory::{self, CleanupPreview, MemoryEntry, MemoryStatus, MemoryStore};

use crate::app::PrumoApp;

/// Estado efêmero do editor de memória e prévia de limpeza na UI.
#[derive(Debug, Clone, Default)]
pub(crate) struct MemoryUiState {
    pub draft_source: String,
    pub draft_rationale: String,
    pub draft_files: String,
    pub editing_id: Option<String>,
    pub edit_rationale: String,
    pub cleanup_preview: Option<CleanupPreview>,
    pub notice: Option<String>,
}

impl PrumoApp {
    /// Desenha o gerenciamento completo de memória do projeto atual (propor, aprovar, corrigir,
    /// revogar, excluir, sinalizar obsolescência e limpeza com prévia/confirmação).
    pub(super) fn memory_tab_section(&mut self, ui: &mut egui::Ui, cwd: &Path, lang: Language) {
        let project_id = MemoryStore::project_identity(cwd);
        let dirty_files: BTreeSet<String> = self
            .orch
            .delivery
            .values()
            .find_map(|d| d.base.as_ref())
            .map(|b| b.dirty_files.iter().cloned().collect())
            .unwrap_or_default();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        // Formulário para propor uma nova decisão durável neste projeto.
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(lang.t("Propor decisão de projeto", "Propose project decision"))
                .size(11.5)
                .strong(),
        );
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.orch.memory_ui.draft_source)
                    .desired_width(110.0)
                    .hint_text(lang.t("Fonte (ex.: PR #12)", "Source (e.g. PR #12)")),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.orch.memory_ui.draft_files)
                    .desired_width(130.0)
                    .hint_text(lang.t("Arquivos (a.rs, b.rs)", "Files (a.rs, b.rs)")),
            );
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.orch.memory_ui.draft_rationale)
                    .desired_width((ui.available_width() - 90.0).max(120.0))
                    .hint_text(lang.t("Justificativa curta...", "Short rationale...")),
            );
            if ui.small_button(lang.t("Propor", "Propose")).clicked()
                && let Some(store) = &self.orch.memory
            {
                let rationale = self.orch.memory_ui.draft_rationale.trim().to_string();
                let source = if self.orch.memory_ui.draft_source.trim().is_empty() {
                    "manual".into()
                } else {
                    self.orch.memory_ui.draft_source.trim().to_string()
                };
                let files: Vec<String> = self
                    .orch
                    .memory_ui
                    .draft_files
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let entry = MemoryEntry {
                    id: format!("mem-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                    project_id: project_id.clone(),
                    source,
                    rationale,
                    files,
                    revision: "HEAD".into(),
                    expires_at_ms: None,
                    status: MemoryStatus::Proposed,
                };
                match store.propose(entry) {
                    Ok(_) => {
                        self.orch.memory_ui.draft_rationale.clear();
                        self.orch.memory_ui.draft_files.clear();
                        self.orch.memory_ui.notice = None;
                    }
                    Err(e) => self.orch.memory_ui.notice = Some(format!("{e:#}")),
                }
            }
        });

        // Lista de entradas do projeto atual com checagem de obsolescência e CRUD.
        if let Some(store) = &self.orch.memory {
            let stale_ids: BTreeSet<String> = store
                .lookup_reusable(&project_id, &dirty_files, now_ms)
                .map(|lu| lu.stale.into_iter().map(|(e, _)| e.id).collect())
                .unwrap_or_default();

            if let Ok(entries) = store.list_project(&project_id) {
                ui.add_space(4.0);
                for entry in entries {
                    let is_stale = stale_ids.contains(&entry.id);
                    ui.horizontal_wrapped(|ui| {
                        let status_tag = if is_stale {
                            lang.t("OBSOLETA", "STALE")
                        } else {
                            match entry.status {
                                MemoryStatus::Proposed => lang.t("Proposta", "Proposed"),
                                MemoryStatus::Approved => lang.t("Aprovada", "Approved"),
                                MemoryStatus::Revoked => lang.t("Revogada", "Revoked"),
                            }
                        };
                        let color = if is_stale {
                            crate::ui::style::AMBER
                        } else {
                            crate::ui::style::TEXT_PRIMARY
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "{} [{}] ({}): {}",
                                entry.id, status_tag, entry.source, entry.rationale
                            ))
                            .size(11.5)
                            .color(color),
                        );
                        if entry.status == MemoryStatus::Proposed
                            && ui.small_button(lang.t("Aprovar", "Approve")).clicked()
                        {
                            let _ = store.approve(&entry.id);
                        }
                        if entry.status == MemoryStatus::Approved
                            && ui.small_button(lang.t("Revogar", "Revoke")).clicked()
                        {
                            let _ = store.revoke(&entry.id);
                        }
                        if ui.small_button(lang.t("Editar", "Edit")).clicked() {
                            self.orch.memory_ui.editing_id = Some(entry.id.clone());
                            self.orch.memory_ui.edit_rationale = entry.rationale.clone();
                        }
                        if ui.small_button(lang.t("Excluir", "Delete")).clicked() {
                            let _ = store.delete(&entry.id);
                            if self.orch.memory_ui.editing_id.as_deref() == Some(&entry.id) {
                                self.orch.memory_ui.editing_id = None;
                            }
                        }
                    });
                }
            }

            if let Some(edit_id) = self.orch.memory_ui.editing_id.clone() {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.orch.memory_ui.edit_rationale)
                            .desired_width((ui.available_width() - 130.0).max(100.0)),
                    );
                    if ui.small_button(lang.t("Salvar", "Save")).clicked() {
                        let _ =
                            store.correct(&edit_id, &self.orch.memory_ui.edit_rationale, "HEAD");
                        self.orch.memory_ui.editing_id = None;
                    }
                    if ui.small_button(lang.t("Cancelar", "Cancel")).clicked() {
                        self.orch.memory_ui.editing_id = None;
                    }
                });
            }
        }

        // Limpeza de histórico/artefatos do Prumo com prévia e confirmação explícita.
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(lang.t("Prévia de limpeza", "Cleanup preview"))
                .clicked()
                && let Some(dir) = crate::config::data_dir().map(|d| d.join("orchestration"))
            {
                match memory::preview_cleanup(&dir, &self.orchestration_paths_in_use()) {
                    Ok(prev) => {
                        self.orch.memory_ui.cleanup_preview = Some(prev);
                        self.orch.memory_ui.notice = None;
                    }
                    Err(e) => self.orch.memory_ui.notice = Some(format!("{e:#}")),
                }
            }
            if let Some(prev) = self.orch.memory_ui.cleanup_preview.clone() {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {} ({} B) · {} {}",
                        prev.files.len(),
                        lang.t("execuções salvas", "saved run files"),
                        prev.total_bytes,
                        prev.worktrees.len(),
                        lang.t("worktrees órfãs", "orphan worktrees"),
                    ))
                    .size(11.0)
                    .color(crate::ui::style::AMBER),
                );
                if ui
                    .small_button(lang.t("Confirmar limpeza", "Confirm cleanup"))
                    .clicked()
                    && let Some(dir) = crate::config::data_dir().map(|d| d.join("orchestration"))
                {
                    match memory::confirm_cleanup(&dir, &prev, &self.orchestration_paths_in_use()) {
                        Ok(n) => {
                            self.orch.memory_ui.cleanup_preview = None;
                            self.orch.memory_ui.notice = Some(format!(
                                "{n} {}",
                                lang.t("itens removidos.", "items removed.")
                            ));
                            self.orch.saved_runs = crate::orchestration::store::list_saved_runs();
                        }
                        Err(e) => self.orch.memory_ui.notice = Some(format!("{e:#}")),
                    }
                }
                if ui.small_button(lang.t("Cancelar", "Cancel")).clicked() {
                    self.orch.memory_ui.cleanup_preview = None;
                }
            }
        });
        if let Some(msg) = &self.orch.memory_ui.notice {
            ui.label(
                egui::RichText::new(msg)
                    .size(11.0)
                    .color(crate::ui::style::TEXT_SECONDARY),
            );
        }
    }

    /// Exibe totais de consumo (execução/projeto) e comparação de modelos por papel na aba Entrega.
    pub(super) fn delivery_metrics_section(
        &self,
        ui: &mut egui::Ui,
        chat_id: &str,
        cwd: &Path,
        lang: Language,
    ) {
        let run_totals = self.orch.metrics.totals_for_run(chat_id);
        let project_id = MemoryStore::project_identity(cwd);
        let proj_totals = self.orch.metrics.totals_for_project(&project_id);
        if run_totals.attempts == 0 && proj_totals.attempts == 0 {
            return;
        }
        ui.add_space(6.0);
        ui.separator();
        ui.label(
            egui::RichText::new(lang.t(
                "Consumo e comparação de modelos",
                "Usage and model comparison",
            ))
            .size(12.0)
            .strong(),
        );
        for (label, totals) in [
            (lang.t("Execução", "Run"), run_totals),
            (lang.t("Projeto", "Project"), proj_totals),
        ] {
            if totals.attempts == 0 {
                continue;
            }
            let cost = totals
                .equivalent_cost_usd
                .map(|c| format!("US$ {c:.4}"))
                .unwrap_or_else(|| lang.t("ausente", "missing").into());
            ui.label(
                egui::RichText::new(format!(
                    "{label}: {} {} · tokens: {} (cob. {:.0}%) · {}ms · {}: {cost}",
                    totals.attempts,
                    lang.t("tentativas", "attempts"),
                    totals.known_tokens,
                    totals.coverage_pct,
                    totals.total_active_ms,
                    lang.t("custo equiv.", "equiv. cost"),
                ))
                .size(11.0)
                .color(crate::ui::style::TEXT_MUTED),
            );
        }

        for role in ["coordenacao", "executor"] {
            let comps = self.orch.metrics.compare_models(role, "orquestracao");
            for c in comps {
                let accept = c
                    .first_review_accept_rate
                    .map(|r| format!("{:.0}%", r * 100.0))
                    .unwrap_or_else(|| "—".into());
                let promo = if c.promotable {
                    lang.t("elegível", "eligible")
                } else {
                    lang.t("< 3 amostras", "< 3 samples")
                };
                ui.label(
                    egui::RichText::new(format!(
                        "{role} · {} ({}) · n={} · med={}ms · 1ª rev: {accept} · {promo}",
                        c.provider.label(),
                        c.effective_model,
                        c.samples,
                        c.median_active_ms,
                    ))
                    .size(10.5)
                    .color(crate::ui::style::TEXT_SECONDARY),
                );
            }
        }
    }
}

impl PrumoApp {
    /// Bancos, worktrees de tarefa e candidatas das execuções abertas: a limpeza nunca os toca.
    pub(crate) fn orchestration_paths_in_use(
        &self,
    ) -> std::collections::BTreeSet<std::path::PathBuf> {
        let mut out = std::collections::BTreeSet::new();
        for run in self.orch.live.values() {
            if let Some(db) = &run.db_path {
                out.insert(db.clone());
            }
            out.extend(run.driver.task_worktrees().values().cloned());
        }
        for ds in self.orch.delivery.values() {
            if let Some(cand) = &ds.candidate {
                out.insert(cand.worktree.clone());
            }
        }
        out
    }
}
