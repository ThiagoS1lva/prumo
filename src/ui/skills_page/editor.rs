//! Editor inline de `SKILL.md` (criação e edição).

use eframe::egui::{self, RichText, TextEdit, Ui};

use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::ui::style;

use super::state::{EditorTarget, SkillEditorState};

pub enum EditorAction {
    None,
    Cancel,
    Save {
        is_new: bool,
        folder: String,
        target: EditorTarget,
        content: String,
        legacy_file: Option<std::path::PathBuf>,
    },
}

pub fn show_editor(ui: &mut Ui, lang: Language, ed: &mut SkillEditorState) -> EditorAction {
    let mut action = EditorAction::None;

    style::card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = if ed.is_new {
                i18n::skills::editor_new_title(lang)
            } else {
                i18n::skills::editor_edit_title(lang)
            };
            ui.label(
                RichText::new(title)
                    .strong()
                    .color(style::TEXT_PRIMARY)
                    .size(14.0),
            );
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::skills::folder_label(lang)).color(style::TEXT_SECONDARY));
            if ed.is_new {
                ui.add(
                    TextEdit::singleline(&mut ed.folder)
                        .desired_width(220.0)
                        .hint_text("minha-skill"),
                );
            } else {
                ui.label(
                    RichText::new(&ed.folder)
                        .strong()
                        .color(style::TEXT_PRIMARY),
                );
            }
        });

        if ed.is_new {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::skills::target_label(lang)).color(style::TEXT_SECONDARY),
                );
                for (opt, label) in [
                    (EditorTarget::All, i18n::skills::all_providers(lang)),
                    (EditorTarget::Single(Provider::Claude), "Claude"),
                    (EditorTarget::Single(Provider::Antigravity), "Antigravity"),
                    (EditorTarget::Single(Provider::Codex), "Codex"),
                ] {
                    let selected = ed.target == opt;
                    if ui.selectable_label(selected, label).clicked() {
                        ed.target = opt;
                    }
                }
            });
        }

        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("skill_editor_md")
            .max_height(240.0)
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut ed.content)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(12),
                );
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let can_save = !ed.folder.trim().is_empty() && !ed.content.trim().is_empty();
            if style::primary_button(ui, i18n::skills::save(lang), can_save).clicked() {
                action = EditorAction::Save {
                    is_new: ed.is_new,
                    folder: ed.folder.trim().to_string(),
                    target: ed.target,
                    content: ed.content.clone(),
                    legacy_file: ed.legacy_file.clone(),
                };
            }
            if style::ghost_button(ui, i18n::skills::cancel(lang)).clicked() {
                action = EditorAction::Cancel;
            }
        });
    });

    action
}

pub fn default_skill_template() -> String {
    "---\nname: nova-skill\ndescription: \"Descreva quando o agente deve usar esta skill.\"\n---\n\n# Instruções\n\n1. Passo 1\n".to_string()
}
