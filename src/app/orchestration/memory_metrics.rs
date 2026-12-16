//! UI completa de Memória durável por projeto (CRUD, obsolescência e limpeza com prévia)
//! e Métricas / Comparação de modelos na aba Entrega.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
    /// Lista lida do SQLite; refeita só ao mudar de projeto, depois de uma ação ou a cada 30 s.
    view: Option<MemoryView>,
    /// `canonicalize` por pasta, uma vez só.
    project_ids: HashMap<PathBuf, String>,
}

/// Entradas de memória do projeto e quais estão obsoletas, como lidas na última vez.
#[derive(Debug, Clone)]
struct MemoryView {
    cwd: PathBuf,
    dirty: BTreeSet<String>,
    entries: Vec<MemoryEntry>,
    stale: BTreeSet<String>,
    read_at: Instant,
}

/// Validade da lista (obsolescência por prazo, memória gravada por outra execução).
const MEMORY_VIEW_TTL: Duration = Duration::from_secs(30);

impl MemoryUiState {
    /// Identidade do projeto da pasta, calculada uma vez.
    pub fn project_id(&mut self, cwd: &Path) -> String {
        self.project_ids
            .entry(cwd.to_path_buf())
            .or_insert_with(|| MemoryStore::project_identity(cwd))
            .clone()
    }

    /// A lista guardada ainda vale para esta pasta e estes arquivos alterados.
    fn view_is_fresh(&self, cwd: &Path, dirty: &BTreeSet<String>) -> bool {
        self.view.as_ref().is_some_and(|v| {
            v.cwd == cwd && &v.dirty == dirty && v.read_at.elapsed() < MEMORY_VIEW_TTL
        })
    }

    /// Esquece a lista (uma ação mudou a memória).
    pub fn invalidate(&mut self) {
        self.view = None;
    }
}

impl PrumoApp {
    /// Desenha o gerenciamento completo de memória do projeto atual (propor, aprovar, corrigir,
    /// revogar, excluir, sinalizar obsolescência e limpeza com prévia/confirmação).
    pub(super) fn memory_tab_section(&mut self, ui: &mut egui::Ui, cwd: &Path, lang: Language) {
        let project_id = self.orch.memory_ui.project_id(cwd);
        // Base Git de uma execução deste mesmo projeto (nunca a de outra pasta aberta).
        let base = self
            .orch
            .delivery
            .values()
            .filter_map(|d| d.base.as_ref())
            .find(|b| cwd.starts_with(&b.repo_root) || b.repo_root.starts_with(cwd))
            .cloned();
        let dirty_files: BTreeSet<String> = base
            .as_ref()
            .map(|b| b.dirty_files.iter().cloned().collect())
            .unwrap_or_default();
        let revision = base
            .as_ref()
            .map(|b| b.base_rev.clone())
            .unwrap_or_else(|| "HEAD".into());
        let now_ms = super::now_ms();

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
                    revision: revision.clone(),
                    expires_at_ms: None,
                    status: MemoryStatus::Proposed,
                };
                self.orch.memory_ui.invalidate();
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
        if !self.orch.memory_ui.view_is_fresh(cwd, &dirty_files)
            && let Some(store) = &self.orch.memory
        {
            let read = store
                .lookup_reusable(&project_id, &dirty_files, now_ms)
                .and_then(|lu| Ok((lu, store.list_project(&project_id)?)));
            match read {
                Ok((lookup, entries)) => {
                    self.orch.memory_ui.view = Some(MemoryView {
                        cwd: cwd.to_path_buf(),
                        dirty: dirty_files.clone(),
                        entries,
                        stale: lookup.stale.into_iter().map(|(e, _)| e.id).collect(),
                        read_at: Instant::now(),
                    });
                }
                Err(e) => {
                    self.orch.memory_ui.view = None;
                    self.orch.memory_ui.notice = Some(format!(
                        "{}: {e:#}",
                        lang.t("Memória indisponível", "Memory unavailable")
                    ));
                }
            }
        }
        let mut changed = false;
        let mut failure: Option<String> = None;
        let mut note = |r: anyhow::Result<()>| {
            if let Err(e) = r {
                failure = Some(format!("{e:#}"));
            }
        };
        if let Some(store) = &self.orch.memory {
            let (entries, stale_ids) = self
                .orch
                .memory_ui
                .view
                .as_ref()
                .map(|v| (v.entries.clone(), v.stale.clone()))
                .unwrap_or_default();
            {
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
                            note(store.approve(&entry.id));
                            changed = true;
                        }
                        if entry.status == MemoryStatus::Approved
                            && ui.small_button(lang.t("Revogar", "Revoke")).clicked()
                        {
                            note(store.revoke(&entry.id));
                            changed = true;
                        }
                        if ui.small_button(lang.t("Editar", "Edit")).clicked() {
                            self.orch.memory_ui.editing_id = Some(entry.id.clone());
                            self.orch.memory_ui.edit_rationale = entry.rationale.clone();
                        }
                        if ui.small_button(lang.t("Excluir", "Delete")).clicked() {
                            note(store.delete(&entry.id));
                            changed = true;
                            if self.orch.memory_ui.editing_id.as_deref() == Some(&entry.id) {
                                self.orch.memory_ui.editing_id = None;
                            }
                        }
                    });
                }
            }

            // A edição pertence ao projeto em que começou: trocar de projeto não a mostra aqui.
            let editing_here = self.orch.memory_ui.editing_id.clone().filter(|id| {
                self.orch
                    .memory_ui
                    .view
                    .as_ref()
                    .is_some_and(|v| v.entries.iter().any(|e| &e.id == id))
            });
            if let Some(edit_id) = editing_here {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.orch.memory_ui.edit_rationale)
                            .desired_width((ui.available_width() - 130.0).max(100.0)),
                    );
                    if ui.small_button(lang.t("Salvar", "Save")).clicked() {
                        note(store.correct(
                            &edit_id,
                            &self.orch.memory_ui.edit_rationale,
                            &revision,
                        ));
                        changed = true;
                        self.orch.memory_ui.editing_id = None;
                    }
                    if ui.small_button(lang.t("Cancelar", "Cancel")).clicked() {
                        self.orch.memory_ui.editing_id = None;
                    }
                });
            }
        }

        if changed {
            self.orch.memory_ui.invalidate();
            self.orch.memory_ui.notice = failure;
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
        &mut self,
        ui: &mut egui::Ui,
        chat_id: &str,
        cwd: &Path,
        lang: Language,
    ) {
        let run_totals = self.orch.metrics.totals_for_run(chat_id);
        let project_id = self.orch.memory_ui.project_id(cwd);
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
            out.extend(ds.retained.iter().map(|c| c.worktree.clone()));
            if let Some(cand) = &ds.candidate {
                out.insert(cand.worktree.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_de_memoria_vale_ate_mudar_projeto_arquivos_ou_uma_acao() {
        let mut state = MemoryUiState::default();
        let cwd = std::env::temp_dir();
        let id = state.project_id(&cwd);
        assert_eq!(state.project_id(&cwd), id);
        assert_eq!(state.project_ids.len(), 1, "canonicalize uma vez por pasta");

        let dirty: BTreeSet<String> = ["a.rs".to_string()].into();
        assert!(!state.view_is_fresh(&cwd, &dirty));
        state.view = Some(MemoryView {
            cwd: cwd.clone(),
            dirty: dirty.clone(),
            entries: Vec::new(),
            stale: BTreeSet::new(),
            read_at: Instant::now(),
        });
        assert!(state.view_is_fresh(&cwd, &dirty));
        assert!(!state.view_is_fresh(&cwd.join("outro"), &dirty));
        assert!(!state.view_is_fresh(&cwd, &BTreeSet::new()));
        state.invalidate();
        assert!(!state.view_is_fresh(&cwd, &dirty));
    }
}
