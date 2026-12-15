//! Editor interativo de equipes na aba Equipes do painel lateral de Orquestração: criar,
//! duplicar, editar nome/papéis/destinos/limites, arquivar, definir padrão do projeto e testar
//! disponibilidade.

use std::path::Path;

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

use crate::i18n::Language;
use crate::model::Provider;
use crate::orchestration::domain::AgentInfo;
use crate::orchestration::teams::{
    RoleAvailability, RoleSpec, TeamLimits, TeamRegistry, TeamTemplate,
};
use crate::ui::style;

/// Estado efêmero do editor de equipes no painel lateral.
#[derive(Debug, Clone, Default)]
pub struct TeamEditorState {
    pub editing_id: Option<String>,
    pub draft_name: String,
    pub draft_max_tasks: usize,
    pub draft_max_depth: u8,
    pub draft_roles: Vec<(String, String, Option<Provider>)>,
    pub new_role_name: String,
    pub new_role_target: Option<Provider>,
    pub availability: Option<(String, Vec<RoleAvailability>)>,
    pub feedback: Option<String>,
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
        roles: Vec<(String, String, Option<Provider>)>,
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

pub fn teams_editor(
    ui: &mut egui::Ui,
    teams: &[TeamTemplate],
    project_default_id: Option<&str>,
    state: &mut TeamEditorState,
    actions: &mut Vec<TeamAction>,
    lang: Language,
) {
    ui.horizontal(|ui| {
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
    if let Some(msg) = &state.feedback {
        ui.label(RichText::new(msg).size(11.5).color(style::GREEN));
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
                        if is_editing {
                            state.editing_id = None;
                        } else {
                            state.editing_id = Some(team.id.clone());
                            state.draft_name = team.name.clone();
                            state.draft_max_tasks = team.limits.max_tasks;
                            state.draft_max_depth = team.limits.max_depth;
                            state.draft_roles = team
                                .roles
                                .iter()
                                .map(|r| (r.id.clone(), r.name.clone(), r.preferred))
                                .collect();
                            state.new_role_name.clear();
                            state.new_role_target = Some(Provider::Codex);
                        }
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
                    show_edit_form(ui, &team.id, state, actions, lang);
                } else {
                    ui.add_space(4.0);
                    for role in &team.roles {
                        ui.label(
                            RichText::new(format!(
                                "{} → {}",
                                role.name,
                                target_label(role.preferred, lang)
                            ))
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

fn show_edit_form(
    ui: &mut egui::Ui,
    team_id: &str,
    state: &mut TeamEditorState,
    actions: &mut Vec<TeamAction>,
    lang: Language,
) {
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(lang.t("Nome:", "Name:")).size(11.5));
        ui.text_edit_singleline(&mut state.draft_name);
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(lang.t("Max tarefas:", "Max tasks:")).size(11.5));
        ui.add(egui::DragValue::new(&mut state.draft_max_tasks).range(1..=48));
        ui.label(RichText::new(lang.t("Nível:", "Depth:")).size(11.5));
        ui.add(egui::DragValue::new(&mut state.draft_max_depth).range(1..=4));
    });
    ui.add_space(4.0);

    let mut remove_idx: Option<usize> = None;
    for (idx, (_, role_name, target)) in state.draft_roles.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(role_name).desired_width(110.0));
            egui::ComboBox::from_id_salt(("role_target", team_id, idx))
                .selected_text(target_label(*target, lang))
                .width(100.0)
                .show_ui(ui, |ui| {
                    for choice in TARGET_CHOICES {
                        ui.selectable_value(target, choice, target_label(choice, lang));
                    }
                });
            if ui
                .small_button(RichText::new("x").color(style::RED))
                .clicked()
            {
                remove_idx = Some(idx);
            }
        });
    }
    if let Some(idx) = remove_idx {
        state.draft_roles.remove(idx);
    }

    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.new_role_name)
                .desired_width(110.0)
                .hint_text(lang.t("Novo papel...", "New role...")),
        );
        egui::ComboBox::from_id_salt(("new_role_target", team_id))
            .selected_text(target_label(state.new_role_target, lang))
            .width(100.0)
            .show_ui(ui, |ui| {
                for choice in TARGET_CHOICES {
                    ui.selectable_value(
                        &mut state.new_role_target,
                        choice,
                        target_label(choice, lang),
                    );
                }
            });
        if ui.small_button("+").clicked() && !state.new_role_name.trim().is_empty() {
            let name = state.new_role_name.trim().to_string();
            let id = name.to_lowercase().replace(' ', "-");
            state.draft_roles.push((id, name, state.new_role_target));
            state.new_role_name.clear();
        }
    });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new(lang.t("Salvar", "Save")).color(style::PRUMO))
            .clicked()
        {
            actions.push(TeamAction::SaveEdit {
                id: team_id.to_string(),
                name: state.draft_name.trim().to_string(),
                max_tasks: state.draft_max_tasks.max(1),
                max_depth: state.draft_max_depth.max(1),
                roles: state.draft_roles.clone(),
            });
            state.editing_id = None;
        }
        if ui.button(lang.t("Cancelar", "Cancel")).clicked() {
            state.editing_id = None;
        }
    });
}

/// Aplica as ações do editor sobre o `TeamRegistry` e persiste em `teams.json`.
#[allow(clippy::too_many_arguments)]
pub fn apply_team_actions(
    registry: &mut TeamRegistry,
    teams_path: Option<&Path>,
    editor: &mut TeamEditorState,
    actions: Vec<TeamAction>,
    root_provider: Provider,
    available: &[AgentInfo],
    cwd: &Path,
) {
    let mut dirty = false;
    for action in actions {
        match action {
            TeamAction::CreateNew => {
                let n = registry.teams.len() + 1;
                let id = format!("equipe-{n}");
                let team = TeamTemplate {
                    id: id.clone(),
                    name: format!("Equipe {n}"),
                    version: 1,
                    roles: vec![RoleSpec {
                        id: "coordenacao".into(),
                        name: "Coordenação".into(),
                        instructions: String::new(),
                        preferred: None,
                        fallbacks: vec![],
                        capabilities: vec![],
                        can_delegate: true,
                        fresh_session: false,
                    }],
                    limits: TeamLimits::default(),
                    archived: false,
                };
                if registry.create(team).is_ok() {
                    editor.editing_id = Some(id);
                    dirty = true;
                }
            }
            TeamAction::Duplicate(id) => {
                let n = registry.teams.len() + 1;
                let new_id = format!("{id}-copia-{n}");
                let new_name = registry
                    .get(&id)
                    .map(|t| format!("{} (cópia)", t.name))
                    .unwrap_or_else(|| format!("Equipe {n}"));
                if registry.duplicate(&id, new_id, new_name).is_ok() {
                    dirty = true;
                }
            }
            TeamAction::ToggleArchive(id) => {
                if let Some(arch) = registry.get(&id).map(|t| !t.archived)
                    && registry.set_archived(&id, arch).is_ok()
                {
                    dirty = true;
                }
            }
            TeamAction::SetProjectDefault(id) => {
                if registry.set_project_default(cwd.to_path_buf(), &id).is_ok() {
                    dirty = true;
                }
            }
            TeamAction::TestAvailability(id) => {
                if let Some(team) = registry.get(&id) {
                    let rows = team.check_availability(root_provider, available);
                    editor.availability = Some((id, rows));
                }
            }
            TeamAction::SaveEdit {
                id,
                name,
                max_tasks,
                max_depth,
                roles,
            } => {
                if registry
                    .edit(&id, |team| {
                        if !name.is_empty() {
                            team.name = name;
                        }
                        team.limits.max_tasks = max_tasks;
                        team.limits.max_depth = max_depth;
                        team.roles = roles
                            .into_iter()
                            .map(|(rid, rname, preferred)| {
                                let existing = team.roles.iter().find(|r| r.id == rid);
                                RoleSpec {
                                    id: rid,
                                    name: rname,
                                    instructions: existing
                                        .map(|r| r.instructions.clone())
                                        .unwrap_or_default(),
                                    preferred,
                                    fallbacks: existing
                                        .map(|r| r.fallbacks.clone())
                                        .unwrap_or_default(),
                                    capabilities: existing
                                        .map(|r| r.capabilities.clone())
                                        .unwrap_or_default(),
                                    can_delegate: existing.is_some_and(|r| r.can_delegate),
                                    fresh_session: existing.is_some_and(|r| r.fresh_session),
                                }
                            })
                            .collect();
                    })
                    .is_ok()
                {
                    editor.feedback = Some("Equipe salva.".into());
                    dirty = true;
                }
            }
        }
    }
    if dirty && let Some(path) = teams_path {
        let _ = registry.save(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_de_equipes_desenha_nos_dois_idiomas_sem_panico() {
        for lang in Language::ALL {
            let ctx = egui::Context::default();
            let teams = vec![TeamTemplate::development()];
            let mut state = TeamEditorState {
                editing_id: Some("desenvolvimento".into()),
                draft_name: "Desenvolvimento".into(),
                draft_max_tasks: 12,
                draft_max_depth: 2,
                draft_roles: vec![("impl".into(), "Implementação".into(), Some(Provider::Codex))],
                ..Default::default()
            };
            let mut actions = Vec::new();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(360.0, 500.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                teams_editor(
                    ui,
                    &teams,
                    Some("desenvolvimento"),
                    &mut state,
                    &mut actions,
                    lang,
                );
            });
            out.textures_delta.clear();
        }
    }
}
