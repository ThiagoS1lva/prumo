//! Editor interativo de equipes na aba Equipes do painel lateral de Orquestração: criar,
//! duplicar, editar nome/papéis/arquétipos/destinos/modelos/esforços/limites, arquivar, definir
//! padrão do projeto e testar disponibilidade. A Coordenação é fixa: não troca de arquétipo nem
//! pode ser removida.

mod actions;

use std::collections::BTreeMap;

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

pub use actions::apply_team_actions;

use crate::chat::backend::SelectOption;
use crate::i18n::Language;
use crate::model::Provider;
use crate::orchestration::roles::RoleArchetype;
use crate::orchestration::teams::{RoleAvailability, TeamLimits, TeamTemplate};
use crate::ui::style;

/// Papel em edição no formulário de equipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRole {
    /// Vazio num papel novo (o id sai do nome, sem acentos, ao salvar).
    pub id: String,
    pub name: String,
    pub archetype: RoleArchetype,
    pub instructions: String,
    pub preferred: Option<Provider>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Catálogo de modelos e esforços disponíveis por provider para os seletores do editor.
#[derive(Debug, Clone, Default)]
pub struct ProviderModelCatalog {
    pub root_provider: Option<Provider>,
    pub models: BTreeMap<Provider, Vec<SelectOption>>,
    pub efforts: BTreeMap<Provider, Vec<SelectOption>>,
    /// Esforços específicos por `(provider, model_id)` (ex.: Codex e variantes do OpenCode).
    pub model_efforts: BTreeMap<(Provider, String), Vec<SelectOption>>,
}

impl ProviderModelCatalog {
    fn effective_provider(&self, target: Option<Provider>) -> Provider {
        target.or(self.root_provider).unwrap_or(Provider::Claude)
    }

    fn models_for(&self, target: Option<Provider>) -> &[SelectOption] {
        let p = self.effective_provider(target);
        self.models.get(&p).map(Vec::as_slice).unwrap_or(&[])
    }

    fn efforts_for(&self, target: Option<Provider>, model: Option<&str>) -> &[SelectOption] {
        let p = self.effective_provider(target);
        if let Some(m) = model
            && let Some(list) = self.model_efforts.get(&(p, m.to_string()))
            && !list.is_empty()
        {
            return list;
        }
        self.efforts.get(&p).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Estado efêmero do editor de equipes no painel lateral.
#[derive(Debug, Clone, Default)]
pub struct TeamEditorState {
    pub editing_id: Option<String>,
    pub draft_name: String,
    pub draft_max_tasks: usize,
    pub draft_max_depth: u8,
    pub draft_roles: Vec<DraftRole>,
    pub new_role_name: String,
    pub new_role_instructions: String,
    pub new_role_archetype: RoleArchetype,
    pub new_role_target: Option<Provider>,
    pub new_role_model: Option<String>,
    pub new_role_effort: Option<String>,
    pub availability: Option<(String, Vec<RoleAvailability>)>,
    pub feedback: Option<String>,
    /// Motivo da última recusa (salvar, criar, gravar o arquivo); o formulário continua aberto.
    pub feedback_error: Option<String>,
    /// Troca pedida com alterações não salvas: id da equipe a abrir, ou vazio para só fechar.
    pub pending_switch: Option<String>,
}

/// Ações emitidas pelo editor de equipes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamAction {
    CreateNew,
    Duplicate(String),
    ToggleArchive(String),
    SetProjectDefault(String),
    TestAvailability(String),
    SaveEdit {
        id: String,
        name: String,
        max_tasks: usize,
        max_depth: u8,
        roles: Vec<DraftRole>,
    },
}

const TARGET_CHOICES: [Option<Provider>; 5] = [
    None,
    Some(Provider::Claude),
    Some(Provider::Codex),
    Some(Provider::Antigravity),
    Some(Provider::Opencode),
];

fn target_label(target: Option<Provider>, lang: Language) -> &'static str {
    match target {
        None => lang.t("Raiz", "Root"),
        Some(p) => p.label(),
    }
}

fn option_label(options: &[SelectOption], current: Option<&str>, default_txt: &str) -> String {
    match current {
        None => default_txt.to_string(),
        Some(val) => options
            .iter()
            .find(|o| o.value.as_deref() == Some(val))
            .map(|o| o.label.clone())
            .unwrap_or_else(|| val.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn teams_editor(
    ui: &mut egui::Ui,
    teams: &[TeamTemplate],
    project_default_id: Option<&str>,
    catalog: &ProviderModelCatalog,
    state: &mut TeamEditorState,
    actions: &mut Vec<TeamAction>,
    lang: Language,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(
                RichText::new(lang.t("+ Nova equipe", "+ New team"))
                    .size(12.0)
                    .color(style::PRUMO),
            )
            .clicked()
        {
            actions.push(TeamAction::CreateNew);
        }
    });
    if let Some(msg) = &state.feedback_error {
        ui.label(RichText::new(msg).size(11.5).color(style::RED));
    } else if let Some(msg) = &state.feedback {
        ui.label(RichText::new(msg).size(11.5).color(style::GREEN));
    }
    if state.pending_switch.is_some() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(lang.t(
                    "Há alterações não salvas nesta equipe.",
                    "This team has unsaved changes.",
                ))
                .size(11.5)
                .color(style::AMBER),
            );
            if ui.small_button(lang.t("Descartar", "Discard")).clicked() {
                state.confirm_switch(teams);
            }
            if ui
                .small_button(lang.t("Continuar editando", "Keep editing"))
                .clicked()
            {
                state.pending_switch = None;
            }
        });
    }
    ui.add_space(6.0);

    for team in teams {
        let is_editing = state.editing_id.as_deref() == Some(team.id.as_str());
        let is_default = project_default_id == Some(team.id.as_str());
        let border = if is_editing {
            style::PRUMO
        } else {
            style::BORDER
        };
        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                let card_w = ui.available_width().max(120.0);
                ui.set_width(card_w);
                ui.set_max_width(card_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{} · v{}", team.name, team.version))
                            .size(12.5)
                            .strong()
                            .color(if team.archived {
                                style::TEXT_MUTED
                            } else {
                                style::TEXT_PRIMARY
                            }),
                    );
                    if is_default {
                        ui.label(
                            RichText::new(lang.t("padrão", "default"))
                                .size(11.0)
                                .color(style::PRUMO),
                        );
                    }
                    if team.archived {
                        ui.label(
                            RichText::new(lang.t("arquivada", "archived"))
                                .size(11.0)
                                .color(style::TEXT_MUTED),
                        );
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button(lang.t("Editar", "Edit")).clicked() {
                        let target = if is_editing { "" } else { team.id.as_str() };
                        state.request_switch(teams, target);
                    }
                    if ui.small_button(lang.t("Duplicar", "Duplicate")).clicked() {
                        actions.push(TeamAction::Duplicate(team.id.clone()));
                    }
                    if !team.archived
                        && !is_default
                        && ui.small_button(lang.t("Padrão", "Set default")).clicked()
                    {
                        actions.push(TeamAction::SetProjectDefault(team.id.clone()));
                    }
                    if ui.small_button(lang.t("Testar", "Test")).clicked() {
                        actions.push(TeamAction::TestAvailability(team.id.clone()));
                    }
                    let arch_label = if team.archived {
                        lang.t("Restaurar", "Restore")
                    } else {
                        lang.t("Arquivar", "Archive")
                    };
                    if ui.small_button(arch_label).clicked() {
                        actions.push(TeamAction::ToggleArchive(team.id.clone()));
                    }
                });

                if is_editing {
                    show_edit_form(ui, &team.id, catalog, state, actions, lang);
                } else {
                    ui.add_space(4.0);
                    for role in &team.roles {
                        let archetype = role.archetype().label(lang);
                        let name = if role.name.trim() == archetype {
                            role.name.clone()
                        } else {
                            format!("{} ({archetype})", role.name)
                        };
                        let target = if role.is_coordination() {
                            lang.t("conversa raiz", "root chat")
                        } else {
                            target_label(role.preferred, lang)
                        };
                        let mut summary = format!("{name} → {target}");
                        if let Some(m) = &role.preferred_model {
                            let label =
                                option_label(catalog.models_for(role.preferred), Some(m), m);
                            summary.push_str(&format!(" · {label}"));
                        }
                        if let Some(e) = &role.preferred_effort {
                            summary.push_str(&format!(" ({e})"));
                        }
                        ui.label(
                            RichText::new(summary)
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                        );
                    }
                    ui.label(
                        RichText::new(format!(
                            "max {} {} · {} ≤ {}",
                            team.limits.max_tasks,
                            lang.t("tarefas", "tasks"),
                            lang.t("nível", "depth"),
                            team.limits.max_depth
                        ))
                        .size(11.0)
                        .color(style::TEXT_MUTED),
                    );
                }

                if let Some((tested_id, rows)) = &state.availability
                    && tested_id == &team.id
                {
                    ui.add_space(4.0);
                    ui.separator();
                    for row in rows {
                        let (color, status) = match (row.resolved, row.used_fallback) {
                            (Some(p), false) => (style::GREEN, p.label().to_string()),
                            (Some(p), true) => (
                                style::AMBER,
                                format!("{} ({})", p.label(), lang.t("alternativa", "fallback")),
                            ),
                            (None, _) => (
                                style::RED,
                                row.reason.clone().unwrap_or_else(|| {
                                    lang.t("indisponível", "unavailable").into()
                                }),
                            ),
                        };
                        ui.label(
                            RichText::new(format!("{} → {status}", row.role_id))
                                .size(11.0)
                                .color(color),
                        );
                    }
                }
            });
        ui.add_space(6.0);
    }
}

fn show_model_effort_pickers(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    target: Option<Provider>,
    model: &mut Option<String>,
    effort: &mut Option<String>,
    catalog: &ProviderModelCatalog,
    lang: Language,
) {
    let models = catalog.models_for(target);
    let default_model_txt = lang.t("Modelo padrão", "Default model");
    let model_text = option_label(models, model.as_deref(), default_model_txt);

    ui.horizontal_wrapped(|ui| {
        let mut model_changed = false;
        egui::ComboBox::from_id_salt((&id_salt, "model"))
            .selected_text(RichText::new(model_text).size(11.0))
            .width(150.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(model.is_none(), default_model_txt)
                    .clicked()
                {
                    *model = None;
                    model_changed = true;
                }
                for opt in models {
                    let Some(val) = &opt.value else {
                        continue;
                    };
                    if ui
                        .selectable_label(model.as_deref() == Some(val.as_str()), &opt.label)
                        .clicked()
                    {
                        *model = Some(val.clone());
                        model_changed = true;
                    }
                }
            });
        if model_changed {
            *effort = None;
        }

        let efforts = catalog.efforts_for(target, model.as_deref());
        let non_default_efforts: Vec<&SelectOption> = efforts
            .iter()
            .filter(|o| o.value.as_deref().is_some_and(|v| v != "default"))
            .collect();
        if !non_default_efforts.is_empty() {
            let default_effort_txt = lang.t("Esforço padrão", "Default effort");
            let effort_text = option_label(efforts, effort.as_deref(), default_effort_txt);
            egui::ComboBox::from_id_salt((&id_salt, "effort"))
                .selected_text(RichText::new(effort_text).size(11.0))
                .width(105.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(effort.is_none(), default_effort_txt)
                        .clicked()
                    {
                        *effort = None;
                    }
                    for opt in non_default_efforts {
                        if let Some(val) = &opt.value
                            && ui
                                .selectable_label(
                                    effort.as_deref() == Some(val.as_str()),
                                    &opt.label,
                                )
                                .clicked()
                        {
                            *effort = Some(val.clone());
                        }
                    }
                });
        }
    });
}

fn archetype_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    archetype: &mut RoleArchetype,
    lang: Language,
) {
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(RichText::new(archetype.label(lang)).size(11.0))
        .width(104.0)
        .show_ui(ui, |ui| {
            for choice in RoleArchetype::EXECUTORS {
                ui.selectable_value(archetype, choice, choice.label(lang))
                    .on_hover_text(choice.base_prompt());
            }
        });
}

fn target_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    target: &mut Option<Provider>,
    lang: Language,
) {
    egui::ComboBox::from_id_salt(id_salt)
        .selected_text(target_label(*target, lang))
        .width(96.0)
        .show_ui(ui, |ui| {
            for choice in TARGET_CHOICES {
                ui.selectable_value(target, choice, target_label(choice, lang));
            }
        });
}

fn instructions_field(ui: &mut egui::Ui, text: &mut String, archetype: RoleArchetype) {
    ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(ui.available_width().max(120.0))
            .hint_text(archetype.base_prompt()),
    )
    .on_hover_text(archetype.base_prompt());
}

fn show_edit_form(
    ui: &mut egui::Ui,
    team_id: &str,
    catalog: &ProviderModelCatalog,
    state: &mut TeamEditorState,
    actions: &mut Vec<TeamAction>,
    lang: Language,
) {
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(lang.t("Nome:", "Name:")).size(11.5));
        ui.add(egui::TextEdit::singleline(&mut state.draft_name).desired_width(180.0));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(lang.t("Max tarefas:", "Max tasks:")).size(11.5));
        ui.add(egui::DragValue::new(&mut state.draft_max_tasks).range(1..=TeamLimits::MAX_TASKS));
        ui.label(RichText::new(lang.t("Nível:", "Depth:")).size(11.5));
        ui.add(egui::DragValue::new(&mut state.draft_max_depth).range(1..=TeamLimits::MAX_DEPTH));
    });
    ui.add_space(4.0);

    let mut remove_idx: Option<usize> = None;
    for (idx, role) in state.draft_roles.iter_mut().enumerate() {
        let prev_target = role.preferred;
        let is_coord = role.archetype == RoleArchetype::Coordination;
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut role.name).desired_width(110.0));
            if is_coord {
                // A coordenação é a conversa raiz: arquétipo e destino fixos, sem remoção.
                ui.label(
                    RichText::new(lang.t("Coordenação · raiz", "Coordination · root"))
                        .size(11.0)
                        .color(style::TEXT_MUTED),
                );
            } else {
                archetype_combo(
                    ui,
                    ("role_archetype", team_id, idx),
                    &mut role.archetype,
                    lang,
                );
                target_combo(ui, ("role_target", team_id, idx), &mut role.preferred, lang);
                if ui
                    .small_button(RichText::new("x").color(style::RED))
                    .on_hover_text(lang.t("Remover papel", "Remove role"))
                    .clicked()
                {
                    remove_idx = Some(idx);
                }
            }
        });
        if role.preferred != prev_target {
            role.model = None;
            role.effort = None;
        }
        if is_coord {
            ui.label(
                RichText::new(lang.t(
                    "Usa o modelo e o esforço da conversa.",
                    "Uses the chat's model and effort.",
                ))
                .size(11.0)
                .color(style::TEXT_MUTED),
            );
        } else {
            show_model_effort_pickers(
                ui,
                ("role_me", team_id, idx),
                role.preferred,
                &mut role.model,
                &mut role.effort,
                catalog,
                lang,
            );
        }
        instructions_field(ui, &mut role.instructions, role.archetype);
        ui.add_space(4.0);
    }
    if let Some(idx) = remove_idx {
        state.draft_roles.remove(idx);
    }

    let prev_new_target = state.new_role_target;
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.new_role_name)
                .desired_width(110.0)
                .hint_text(lang.t("Novo papel...", "New role...")),
        );
        archetype_combo(
            ui,
            ("new_role_archetype", team_id),
            &mut state.new_role_archetype,
            lang,
        );
        target_combo(
            ui,
            ("new_role_target", team_id),
            &mut state.new_role_target,
            lang,
        );
        if ui.small_button("+").clicked() {
            state.commit_new_role();
        }
    });
    if state.new_role_target != prev_new_target {
        state.new_role_model = None;
        state.new_role_effort = None;
    }
    show_model_effort_pickers(
        ui,
        ("new_role_me", team_id),
        state.new_role_target,
        &mut state.new_role_model,
        &mut state.new_role_effort,
        catalog,
        lang,
    );
    let new_archetype = state.new_role_archetype;
    instructions_field(ui, &mut state.new_role_instructions, new_archetype);

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(RichText::new(lang.t("Salvar", "Save")).color(style::PRUMO))
            .clicked()
        {
            // O papel digitado sem clicar em "+" entra junto, em vez de se perder.
            state.commit_new_role();
            actions.push(TeamAction::SaveEdit {
                id: team_id.to_string(),
                name: state.draft_name.trim().to_string(),
                max_tasks: state.draft_max_tasks,
                max_depth: state.draft_max_depth,
                roles: state.draft_roles.clone(),
            });
        }
        if ui.button(lang.t("Cancelar", "Cancel")).clicked() {
            state.close();
            state.feedback_error = None;
        }
    });
}
