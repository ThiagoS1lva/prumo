//! Página "Skills" no modal de configurações: listagem, filtros, CRUD e sincronização.

mod editor;
pub mod state;

use std::fs;
use std::path::PathBuf;

use eframe::egui::{self, RichText, TextEdit, Ui};

use crate::app::PrumoApp;
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::sources::skills::SkillScope;
use crate::sources::skills_sync::SkillSyncAction;
use crate::ui::style;
use crate::ui::widgets;

use editor::{EditorAction, default_skill_template, show_editor};
pub use state::SkillsUiState;
use state::{EditorTarget, ScopeFilter, SkillEditorState, matches_scope};

impl PrumoApp {
    /// Página "Skills" do modal de configurações.
    pub(crate) fn skills_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let lang = self.config.language;
        let cwd = self.selected_cwd();
        if self.skills.poll(ctx) {
            self.codex_skills.clear();
        }
        self.skills.ensure_loaded(cwd.clone(), ctx);
        let busy = self.skills.busy.is_some();

        // Cabeçalho
        ui.horizontal(|ui| {
            crate::ui::settings::page_title(
                ui,
                i18n::skills::title(lang),
                i18n::skills::subtitle(lang),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::primary_button(ui, i18n::skills::new_skill(lang), !busy).clicked() {
                    self.skills.editor = Some(SkillEditorState {
                        is_new: true,
                        folder: String::new(),
                        target: EditorTarget::All,
                        content: default_skill_template(),
                        legacy_file: None,
                    });
                }
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        style::secondary_button(ui, i18n::skills::import_git(lang))
                    })
                    .inner
                    .clicked()
                {
                    self.skills.show_git_import = !self.skills.show_git_import;
                }
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        style::secondary_button(ui, i18n::skills::import_folder(lang))
                    })
                    .inner
                    .clicked()
                {
                    let target = self.skills.provider_filter.unwrap_or(Provider::Claude);
                    self.skills.spawn_import_folder(target, cwd.clone(), ctx);
                }
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        style::secondary_button(ui, i18n::skills::refresh(lang))
                    })
                    .inner
                    .clicked()
                {
                    self.skills.spawn_refresh(cwd.clone(), ctx);
                }
            });
        });
        ui.add_space(8.0);

        if let Some(msg) = &self.skills.busy {
            ui.label(RichText::new(msg).color(style::PRUMO).size(12.0));
            ui.add_space(4.0);
        } else if let Some((ok, msg)) = &self.skills.feedback {
            let color = if *ok { style::GREEN } else { style::RED };
            ui.label(RichText::new(msg).color(color).size(12.0));
            ui.add_space(4.0);
        }

        if self.skills.show_git_import {
            style::card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.skills.git_url_input)
                            .desired_width(360.0)
                            .hint_text(i18n::skills::git_url_hint(lang)),
                    );
                    let can_clone = !busy && !self.skills.git_url_input.trim().is_empty();
                    if style::primary_button(ui, i18n::skills::import_git(lang), can_clone)
                        .clicked()
                    {
                        let url = self.skills.git_url_input.trim().to_string();
                        let target = self.skills.provider_filter.unwrap_or(Provider::Claude);
                        self.skills.show_git_import = false;
                        self.skills.git_url_input.clear();
                        self.skills.spawn_import_git(url, target, cwd.clone(), ctx);
                    }
                    if style::ghost_button(ui, i18n::skills::cancel(lang)).clicked() {
                        self.skills.show_git_import = false;
                    }
                });
            });
            ui.add_space(6.0);
        }

        // Editor inline quando aberto
        if let Some(mut ed) = self.skills.editor.take() {
            match show_editor(ui, lang, &mut ed) {
                EditorAction::None => self.skills.editor = Some(ed),
                EditorAction::Cancel => {}
                EditorAction::Save {
                    is_new,
                    folder,
                    target,
                    content,
                    legacy_file,
                } => {
                    if is_new {
                        self.skills
                            .spawn_create(folder, target, content, cwd.clone(), ctx);
                    } else if let EditorTarget::Single(provider) = target {
                        self.skills.spawn_update(
                            provider,
                            folder,
                            content,
                            legacy_file,
                            cwd.clone(),
                            ctx,
                        );
                    }
                }
            }
            return;
        }

        // Cartão de sincronização (quando há ações pendentes)
        let pending_sync: Vec<SkillSyncAction> = self
            .skills
            .sync_actions
            .iter()
            .filter(|a| !matches!(a, SkillSyncAction::RecordOnly { .. }))
            .cloned()
            .collect();
        if !pending_sync.is_empty() {
            self.skills_sync_card(ui, lang, &pending_sync, busy, cwd.clone(), ctx);
            ui.add_space(8.0);
        }

        // Barra de filtros
        ui.horizontal_wrapped(|ui| {
            for (opt, label) in [
                (None, i18n::skills::all(lang)),
                (Some(Provider::Claude), "Claude"),
                (Some(Provider::Antigravity), "Antigravity"),
                (Some(Provider::Codex), "Codex"),
            ] {
                if ui
                    .selectable_label(self.skills.provider_filter == opt, label)
                    .clicked()
                {
                    self.skills.provider_filter = opt;
                }
            }
            ui.separator();
            for (opt, label) in [
                (ScopeFilter::All, i18n::skills::all(lang)),
                (ScopeFilter::Global, i18n::skills::scope_global(lang)),
                (ScopeFilter::Project, i18n::skills::scope_project(lang)),
                (ScopeFilter::Builtin, i18n::skills::scope_builtin(lang)),
            ] {
                if ui
                    .selectable_label(self.skills.scope_filter == opt, label)
                    .clicked()
                {
                    self.skills.scope_filter = opt;
                }
            }
            ui.add(
                TextEdit::singleline(&mut self.skills.search)
                    .desired_width(170.0)
                    .hint_text(i18n::skills::search_hint(lang)),
            );
        });
        ui.add_space(8.0);

        // Lista filtrável com altura fixa (evita o bug do ScrollArea dentro de Modal no egui)
        let list_h = ui.available_height().max(160.0);
        let query = self.skills.search.trim().to_ascii_lowercase();
        let filtered: Vec<_> = self
            .skills
            .entries
            .iter()
            .filter(|e| {
                self.skills.provider_filter.is_none_or(|p| p == e.provider)
                    && matches_scope(e, self.skills.scope_filter)
                    && (query.is_empty()
                        || e.name.to_ascii_lowercase().contains(&query)
                        || e.description.to_ascii_lowercase().contains(&query))
            })
            .cloned()
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("skills_list_scroll")
            .min_scrolled_height(list_h)
            .max_height(list_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(list_h);
                if filtered.is_empty() {
                    ui.label(
                        RichText::new(i18n::skills::empty_list(lang))
                            .color(style::TEXT_MUTED)
                            .size(13.0),
                    );
                    return;
                }
                for entry in &filtered {
                    self.skill_row(ui, lang, entry, busy, cwd.clone(), ctx);
                    ui.add_space(6.0);
                }
            });
    }

    fn skills_sync_card(
        &mut self,
        ui: &mut Ui,
        lang: Language,
        actions: &[SkillSyncAction],
        busy: bool,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        style::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::skills::sync_title(lang))
                        .strong()
                        .color(style::PRUMO)
                        .size(13.0),
                );
                let has_copies = actions
                    .iter()
                    .any(|a| matches!(a, SkillSyncAction::Copy { .. }));
                if has_copies {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::primary_button(ui, i18n::skills::approve_sync(lang), !busy)
                            .clicked()
                        {
                            self.skills.spawn_approve_sync(cwd.clone(), ctx);
                        }
                    });
                }
            });
            ui.add_space(4.0);
            for action in actions.iter().take(6) {
                match action {
                    SkillSyncAction::Copy {
                        folder, from, to, ..
                    } => {
                        ui.label(
                            RichText::new(format!(
                                "• {folder}: {} -> {}",
                                from.label(),
                                to.label()
                            ))
                            .color(style::TEXT_SECONDARY)
                            .size(12.0),
                        );
                    }
                    SkillSyncAction::AskUpdate {
                        folder,
                        changed,
                        targets,
                        ..
                    } => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "• {folder} alterada em {}",
                                    changed.label()
                                ))
                                .color(style::AMBER)
                                .size(12.0),
                            );
                            if ui
                                .add_enabled_ui(!busy, |ui| {
                                    style::secondary_button(ui, i18n::skills::apply_update(lang))
                                })
                                .inner
                                .clicked()
                            {
                                self.skills.spawn_propagate_update(
                                    folder.clone(),
                                    *changed,
                                    targets.clone(),
                                    cwd.clone(),
                                    ctx,
                                );
                            }
                        });
                    }
                    SkillSyncAction::Conflict { folder, .. } => {
                        ui.label(
                            RichText::new(format!("• Conflito em '{folder}' (versões diferentes)"))
                                .color(style::RED)
                                .size(12.0),
                        );
                    }
                    SkillSyncAction::AskRemoval {
                        folder,
                        missing_from,
                        ..
                    } => {
                        let names: Vec<_> = missing_from.iter().map(|p| p.label()).collect();
                        ui.label(
                            RichText::new(format!("• '{folder}' removida de {}", names.join(", ")))
                                .color(style::AMBER)
                                .size(12.0),
                        );
                    }
                    SkillSyncAction::NameCollision { a, b } => {
                        ui.label(
                            RichText::new(format!("• Possível duplicata: '{a}' e '{b}'"))
                                .color(style::AMBER)
                                .size(12.0),
                        );
                    }
                    SkillSyncAction::RecordOnly { .. } => {}
                }
            }
        });
    }

    fn skill_row(
        &mut self,
        ui: &mut Ui,
        lang: Language,
        entry: &crate::sources::skills::SkillEntry,
        busy: bool,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        style::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                let (logo_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(15.0), egui::Sense::hover());
                widgets::paint_logo(ui, entry.provider, logo_rect);
                ui.label(
                    RichText::new(&entry.name)
                        .strong()
                        .color(if entry.enabled {
                            style::TEXT_PRIMARY
                        } else {
                            style::TEXT_MUTED
                        })
                        .size(13.0),
                );
                let scope_text = match entry.scope {
                    SkillScope::Global => i18n::skills::scope_global(lang),
                    SkillScope::Project => i18n::skills::scope_project(lang),
                    SkillScope::Builtin => i18n::skills::scope_builtin(lang),
                };
                ui.label(
                    RichText::new(scope_text)
                        .color(style::TEXT_MUTED)
                        .size(11.0),
                );
                if !entry.enabled {
                    ui.label(
                        RichText::new(i18n::skills::disabled_badge(lang))
                            .color(style::AMBER)
                            .size(11.0),
                    );
                }
                if entry.readonly {
                    ui.label(
                        RichText::new(i18n::skills::readonly_badge(lang))
                            .color(style::TEXT_MUTED)
                            .size(11.0),
                    );
                }
                if !entry.extra_files.is_empty() {
                    ui.label(
                        RichText::new(i18n::skills::extra_files_badge(
                            lang,
                            entry.extra_files.len(),
                        ))
                        .color(style::TEXT_SECONDARY)
                        .size(11.0),
                    );
                }
            });

            if !entry.description.is_empty() {
                ui.label(
                    RichText::new(&entry.description)
                        .color(style::TEXT_SECONDARY)
                        .size(12.0),
                );
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if style::ghost_button(ui, i18n::skills::open_folder(lang)).clicked() {
                    let _ = crate::terminal::open_folder(&entry.path);
                }
                if !entry.readonly && entry.scope == SkillScope::Global {
                    if entry.enabled
                        && ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, i18n::skills::edit(lang))
                            })
                            .inner
                            .clicked()
                    {
                        let content = fs::read_to_string(&entry.skill_file).unwrap_or_default();
                        let is_legacy = entry
                            .skill_file
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| !n.eq_ignore_ascii_case("SKILL.md"));
                        self.skills.editor = Some(SkillEditorState {
                            is_new: false,
                            folder: entry.folder.clone(),
                            target: EditorTarget::Single(entry.provider),
                            content,
                            legacy_file: is_legacy.then(|| entry.skill_file.clone()),
                        });
                    }
                    if let Some(project_cwd) = &cwd {
                        let key = entry.name.to_ascii_lowercase();
                        let disabled_here = self
                            .config
                            .projects
                            .iter()
                            .find(|p| p.path == *project_cwd)
                            .is_some_and(|p| {
                                p.skills_disabled
                                    .iter()
                                    .any(|s| s.eq_ignore_ascii_case(&key))
                            });
                        let proj_label = if disabled_here {
                            i18n::skills::enable_in_project(lang)
                        } else {
                            i18n::skills::disable_in_project(lang)
                        };
                        if style::ghost_button(ui, proj_label).clicked()
                            && let Some(proj) = self
                                .config
                                .projects
                                .iter_mut()
                                .find(|p| p.path == *project_cwd)
                        {
                            if disabled_here {
                                proj.skills_disabled
                                    .retain(|s| !s.eq_ignore_ascii_case(&key));
                            } else {
                                proj.skills_disabled.push(entry.name.clone());
                            }
                            let _ = self.config.save();
                        }
                    }
                    let toggle_label = if entry.enabled {
                        i18n::skills::disable(lang)
                    } else {
                        i18n::skills::enable(lang)
                    };
                    if ui
                        .add_enabled_ui(!busy, |ui| style::secondary_button(ui, toggle_label))
                        .inner
                        .clicked()
                    {
                        self.skills.spawn_toggle(
                            entry.provider,
                            entry.folder.clone(),
                            entry.enabled,
                            cwd.clone(),
                            ctx,
                        );
                    }
                    if entry.enabled {
                        for other in [Provider::Claude, Provider::Antigravity, Provider::Codex] {
                            if other != entry.provider
                                && ui
                                    .add_enabled_ui(!busy, |ui| {
                                        style::secondary_button(
                                            ui,
                                            i18n::skills::copy_to(lang, other.label()),
                                        )
                                    })
                                    .inner
                                    .clicked()
                            {
                                self.skills.spawn_copy(
                                    entry.folder.clone(),
                                    entry.provider,
                                    other,
                                    cwd.clone(),
                                    ctx,
                                );
                            }
                        }
                    }

                    let confirming = self
                        .skills
                        .confirm_remove
                        .as_ref()
                        .is_some_and(|(p, f, _)| *p == entry.provider && f == &entry.folder);
                    if confirming {
                        if style::primary_button(ui, i18n::skills::confirm_remove(lang), !busy)
                            .clicked()
                        {
                            self.skills.confirm_remove = None;
                            self.skills.spawn_remove(
                                entry.provider,
                                entry.folder.clone(),
                                entry.enabled,
                                cwd.clone(),
                                ctx,
                            );
                        }
                        if style::ghost_button(ui, i18n::skills::cancel(lang)).clicked() {
                            self.skills.confirm_remove = None;
                        }
                    } else if style::ghost_button(ui, i18n::skills::remove(lang)).clicked() {
                        self.skills.confirm_remove =
                            Some((entry.provider, entry.folder.clone(), entry.enabled));
                    }
                }
            });
        });
    }
}
