//! Ações do editor de equipes sobre o `TeamRegistry`: criar, duplicar, arquivar, padrão do
//! projeto, testar e salvar. Salvar converte os rascunhos pelo arquétipo e recusa (com aviso no
//! formulário, que continua aberto) equipe sem coordenação, sem executor, com nome vazio ou
//! papel repetido.

use std::collections::BTreeSet;
use std::path::Path;

use crate::i18n::Language;
use crate::model::Provider;
use crate::orchestration::domain::AgentInfo;
use crate::orchestration::roles::{self, RoleArchetype};
use crate::orchestration::teams::{RoleSpec, TeamLimits, TeamRegistry, TeamTemplate};

use super::{DraftRole, TeamAction, TeamEditorState};

impl DraftRole {
    pub fn from_spec(role: &RoleSpec) -> Self {
        Self {
            id: role.id.clone(),
            name: role.name.clone(),
            archetype: role.archetype(),
            instructions: role.instructions.clone(),
            preferred: role.preferred,
            model: role.preferred_model.clone(),
            effort: role.preferred_effort.clone(),
        }
    }

    /// Papel gravado a partir do rascunho: o arquétipo define capacidades, delegação, sessão
    /// nova e alternativas; nome, destino, modelo, esforço e instruções vêm do rascunho.
    pub fn to_spec(&self) -> RoleSpec {
        let mut spec = RoleSpec::from_archetype(self.archetype, &self.name, self.preferred);
        if !self.id.trim().is_empty() {
            spec.id = self.id.clone();
        }
        spec.instructions = self.instructions.trim().to_string();
        if self.archetype != RoleArchetype::Coordination {
            spec.preferred_model = self.model.clone();
            spec.preferred_effort = self.effort.clone();
        }
        spec
    }
}

impl TeamEditorState {
    /// Abre o formulário sempre a partir da equipe gravada (nunca do rascunho de outra equipe).
    pub fn open(&mut self, team: &TeamTemplate) {
        self.editing_id = Some(team.id.clone());
        self.draft_name = team.name.clone();
        self.draft_max_tasks = team.limits.max_tasks;
        self.draft_max_depth = team.limits.max_depth;
        self.draft_roles = team.roles.iter().map(DraftRole::from_spec).collect();
        self.clear_new_role();
        self.feedback = None;
        self.feedback_error = None;
    }

    /// O rascunho difere da equipe aberta (ou há um papel digitado e não adicionado)?
    pub fn is_dirty(&self, teams: &[TeamTemplate]) -> bool {
        let Some(team) = self
            .editing_id
            .as_deref()
            .and_then(|id| teams.iter().find(|t| t.id == id))
        else {
            return false;
        };
        let roles: Vec<DraftRole> = team.roles.iter().map(DraftRole::from_spec).collect();
        self.draft_name != team.name
            || self.draft_max_tasks != team.limits.max_tasks
            || self.draft_max_depth != team.limits.max_depth
            || self.draft_roles != roles
            || !self.new_role_name.trim().is_empty()
    }

    /// Pede para abrir outra equipe (`target` vazio fecha): com alterações não salvas, espera a
    /// confirmação em `pending_switch` em vez de descartar o rascunho.
    pub fn request_switch(&mut self, teams: &[TeamTemplate], target: &str) {
        if self.is_dirty(teams) {
            self.pending_switch = Some(target.to_string());
        } else {
            self.switch_to(teams, target);
        }
    }

    /// Descarta o rascunho e faz a troca pendente.
    pub fn confirm_switch(&mut self, teams: &[TeamTemplate]) {
        if let Some(target) = self.pending_switch.take() {
            self.switch_to(teams, &target);
        }
    }

    fn switch_to(&mut self, teams: &[TeamTemplate], target: &str) {
        self.pending_switch = None;
        match teams.iter().find(|t| t.id == target) {
            Some(team) => self.open(team),
            None => self.close(),
        }
    }

    pub fn close(&mut self) {
        self.editing_id = None;
        self.draft_roles.clear();
        self.clear_new_role();
    }

    fn clear_new_role(&mut self) {
        self.new_role_name.clear();
        self.new_role_instructions.clear();
        self.new_role_archetype = RoleArchetype::Implementation;
        self.new_role_target = Some(Provider::Codex);
        self.new_role_model = None;
        self.new_role_effort = None;
    }

    /// Passa para a lista o papel digitado na linha "Novo papel" (com ou sem clique no "+").
    pub(super) fn commit_new_role(&mut self) {
        let name = self.new_role_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.draft_roles.push(DraftRole {
            id: String::new(),
            name,
            archetype: self.new_role_archetype,
            instructions: self.new_role_instructions.trim().to_string(),
            preferred: self.new_role_target,
            model: self.new_role_model.take(),
            effort: self.new_role_effort.take(),
        });
        self.clear_new_role();
    }
}

/// Papéis prontos para gravar (ids únicos), ou o motivo da recusa.
pub fn roles_from_drafts(drafts: &[DraftRole]) -> Result<Vec<RoleSpec>, roles::RolesError> {
    let mut specs: Vec<RoleSpec> = drafts.iter().map(DraftRole::to_spec).collect();
    roles::validate_roles(&specs)?;
    let mut ids = BTreeSet::new();
    for spec in &mut specs {
        let base = roles::role_key(&spec.id);
        let mut id = base.clone();
        let mut n = 2;
        while !ids.insert(id.clone()) {
            id = format!("{base}-{n}");
            n += 1;
        }
        spec.id = id;
    }
    Ok(specs)
}

fn unused_id(registry: &TeamRegistry, base: &str) -> String {
    let mut n = registry.teams.len() + 1;
    loop {
        let id = format!("{base}-{n}");
        if registry.get(&id).is_none() {
            return id;
        }
        n += 1;
    }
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
    lang: Language,
) {
    let mut dirty = false;
    for action in actions {
        match action {
            TeamAction::CreateNew => {
                let id = unused_id(registry, "equipe");
                let n = id.rsplit('-').next().unwrap_or("1").to_string();
                let team = TeamTemplate {
                    id: id.clone(),
                    name: format!("{} {n}", lang.t("Equipe", "Team")),
                    version: 1,
                    roles: vec![
                        RoleSpec::from_archetype(RoleArchetype::Coordination, "Coordenação", None),
                        RoleSpec::from_archetype(
                            RoleArchetype::Implementation,
                            "Implementação",
                            Some(Provider::Codex),
                        ),
                    ],
                    limits: TeamLimits::default(),
                    archived: false,
                };
                match registry.create(team.clone()) {
                    Ok(()) => {
                        editor.open(&team);
                        dirty = true;
                    }
                    Err(e) => editor.feedback_error = Some(e.to_string()),
                }
            }
            TeamAction::Duplicate(id) => {
                let new_id = unused_id(registry, &format!("{id}-copia"));
                let new_name = registry
                    .get(&id)
                    .map(|t| format!("{} ({})", t.name, lang.t("cópia", "copy")))
                    .unwrap_or_else(|| new_id.clone());
                match registry.duplicate(&id, new_id, new_name) {
                    Ok(()) => dirty = true,
                    Err(e) => editor.feedback_error = Some(e.to_string()),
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
                if name.trim().is_empty() {
                    editor.feedback_error = Some(
                        lang.t("A equipe precisa de nome.", "The team needs a name.")
                            .into(),
                    );
                    continue;
                }
                let roles = match roles_from_drafts(&roles) {
                    Ok(roles) => roles,
                    Err(e) => {
                        editor.feedback_error = Some(e.message(lang));
                        continue;
                    }
                };
                let saved = registry.edit(&id, |team| {
                    team.name = name.trim().to_string();
                    team.limits.max_tasks = max_tasks.clamp(1, TeamLimits::MAX_TASKS);
                    team.limits.max_depth = max_depth.clamp(1, TeamLimits::MAX_DEPTH);
                    team.roles = roles;
                });
                match saved {
                    Ok(_) => {
                        editor.close();
                        editor.feedback_error = None;
                        editor.feedback = Some(lang.t("Equipe salva.", "Team saved.").into());
                        dirty = true;
                    }
                    Err(e) => editor.feedback_error = Some(e.to_string()),
                }
            }
        }
    }
    if dirty
        && let Some(path) = teams_path
        && let Err(e) = registry.save(path)
    {
        editor.feedback = None;
        editor.feedback_error = Some(format!(
            "{} {e}",
            lang.t(
                "Não foi possível gravar as equipes:",
                "Could not save the teams:"
            )
        ));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::super::{ProviderModelCatalog, teams_editor};
    use super::*;
    use crate::chat::backend::SelectOption;

    fn temp_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("prumo_teams_{}.json", uuid::Uuid::new_v4()))
    }

    fn apply(reg: &mut TeamRegistry, ed: &mut TeamEditorState, path: &Path, a: TeamAction) {
        apply_team_actions(
            reg,
            Some(path),
            ed,
            vec![a],
            Provider::Claude,
            &[],
            Path::new("."),
            Language::PtBr,
        );
    }

    fn draw(teams: &[TeamTemplate], catalog: &ProviderModelCatalog, state: &mut TeamEditorState) {
        for lang in Language::ALL {
            let ctx = egui::Context::default();
            let mut actions = Vec::new();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(320.0, 500.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let width = ui.available_width();
                teams_editor(
                    ui,
                    teams,
                    Some("desenvolvimento"),
                    catalog,
                    state,
                    &mut actions,
                    lang,
                );
                assert!(
                    ui.min_rect().width() <= width + 1.0,
                    "{} > {}",
                    ui.min_rect().width(),
                    width
                );
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn editor_de_equipes_desenha_e_persiste_modelo_e_esforco_por_papel() {
        let mut catalog = ProviderModelCatalog {
            root_provider: Some(Provider::Claude),
            ..Default::default()
        };
        catalog.models.insert(
            Provider::Codex,
            vec![SelectOption {
                value: Some("gpt-5.3-codex".into()),
                label: "GPT-5.3 Codex".into(),
            }],
        );
        catalog.model_efforts.insert(
            (Provider::Codex, "gpt-5.3-codex".into()),
            vec![SelectOption {
                value: Some("high".into()),
                label: "High".into(),
            }],
        );
        let teams = vec![TeamTemplate::development()];
        let mut state = TeamEditorState::default();
        state.open(&teams[0]);
        draw(&teams, &catalog, &mut state);

        let mut reg = TeamRegistry::with_defaults();
        let mut ed = TeamEditorState::default();
        ed.open(reg.get("desenvolvimento").unwrap());
        let mut roles = ed.draft_roles.clone();
        let implementacao = roles.iter_mut().find(|r| r.id == "implementacao").unwrap();
        implementacao.model = Some("gpt-5.3-codex".into());
        implementacao.effort = Some("high".into());
        implementacao.instructions = "Focar em testes unitários.".into();
        let path = temp_path();
        apply(
            &mut reg,
            &mut ed,
            &path,
            TeamAction::SaveEdit {
                id: "desenvolvimento".into(),
                name: "Desenvolvimento".into(),
                max_tasks: 30,
                max_depth: 3,
                roles,
            },
        );
        let reloaded = TeamRegistry::load_or_default(&path);
        let _ = std::fs::remove_file(&path);
        let team = reloaded.get("desenvolvimento").unwrap();
        let role = team.roles.iter().find(|r| r.id == "implementacao").unwrap();
        assert_eq!(role.preferred_model.as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(role.preferred_effort.as_deref(), Some("high"));
        assert_eq!(role.instructions, "Focar em testes unitários.");
        assert_eq!(team.limits.max_tasks, 30);
        assert_eq!(ed.editing_id, None, "salvar com sucesso fecha o formulário");
    }

    #[test]
    fn nova_equipe_abre_rascunho_preenchido_e_salvar_preserva_coordenacao_e_limites() {
        let mut reg = TeamRegistry::with_defaults();
        // Rascunho sujo de outra equipe não pode vazar para a nova.
        let mut ed = TeamEditorState::default();
        ed.open(reg.get("desenvolvimento").unwrap());
        let path = temp_path();
        apply(&mut reg, &mut ed, &path, TeamAction::CreateNew);

        let id = ed
            .editing_id
            .clone()
            .expect("formulário aberto na equipe nova");
        assert_ne!(id, "desenvolvimento");
        assert_eq!(ed.draft_max_tasks, TeamLimits::default().max_tasks);
        assert_eq!(ed.draft_max_depth, TeamLimits::default().max_depth);
        assert_eq!(ed.draft_roles.len(), 2);
        assert_eq!(ed.draft_roles[0].archetype, RoleArchetype::Coordination);

        let action = TeamAction::SaveEdit {
            id: id.clone(),
            name: ed.draft_name.clone(),
            max_tasks: ed.draft_max_tasks,
            max_depth: ed.draft_max_depth,
            roles: ed.draft_roles.clone(),
        };
        apply(&mut reg, &mut ed, &path, action);
        let _ = std::fs::remove_file(&path);
        let team = reg.get(&id).unwrap();
        assert!(team.roles[0].is_coordination());
        assert_eq!(team.limits, TeamLimits::default());
    }

    #[test]
    fn salvar_recusa_equipe_sem_coordenacao_ou_com_papel_repetido_e_mantem_formulario() {
        let mut reg = TeamRegistry::with_defaults();
        let mut ed = TeamEditorState::default();
        ed.open(reg.get("desenvolvimento").unwrap());
        let path = temp_path();
        let sem_coord: Vec<DraftRole> = ed.draft_roles[1..].to_vec();
        apply(
            &mut reg,
            &mut ed,
            &path,
            TeamAction::SaveEdit {
                id: "desenvolvimento".into(),
                name: "Desenvolvimento".into(),
                max_tasks: 12,
                max_depth: 2,
                roles: sem_coord,
            },
        );
        assert!(
            ed.feedback_error
                .as_deref()
                .unwrap()
                .contains("Coordenação")
        );
        assert_eq!(ed.editing_id.as_deref(), Some("desenvolvimento"));
        assert_eq!(
            reg.get("desenvolvimento").unwrap().version,
            1,
            "nada gravado"
        );

        let mut repetido = ed.draft_roles.clone();
        repetido.push(DraftRole {
            name: "IMPLEMENTACAO".into(),
            id: String::new(),
            ..repetido[1].clone()
        });
        apply(
            &mut reg,
            &mut ed,
            &path,
            TeamAction::SaveEdit {
                id: "desenvolvimento".into(),
                name: "Desenvolvimento".into(),
                max_tasks: 12,
                max_depth: 2,
                roles: repetido,
            },
        );
        assert!(
            ed.feedback_error
                .as_deref()
                .unwrap()
                .contains("IMPLEMENTACAO")
        );
        assert!(!path.exists(), "recusa não grava teams.json");
    }

    #[test]
    fn papel_digitado_sem_clicar_no_mais_entra_ao_salvar_com_id_sem_acento() {
        let mut ed = TeamEditorState::default();
        ed.open(&TeamTemplate::development());
        ed.new_role_name = "Pesquisa Técnica".into();
        ed.new_role_archetype = RoleArchetype::Research;
        ed.commit_new_role();
        let roles = roles_from_drafts(&ed.draft_roles).unwrap();
        let novo = roles.last().unwrap();
        assert_eq!(novo.id, "pesquisa-tecnica");
        assert_eq!(novo.archetype, Some(RoleArchetype::Research));
        assert!(!novo.can_delegate);
        assert!(ed.new_role_name.is_empty());
    }

    #[test]
    fn trocar_de_equipe_com_rascunho_alterado_pede_confirmacao() {
        let mut teams = TeamRegistry::with_defaults().teams;
        let mut other = teams[0].clone();
        other.id = "outra".into();
        other.name = "Outra".into();
        teams.push(other);
        let mut ed = TeamEditorState::default();
        ed.request_switch(&teams, &teams[0].id);
        assert_eq!(ed.editing_id.as_deref(), Some(teams[0].id.as_str()));
        assert!(!ed.is_dirty(&teams));

        ed.draft_name.push_str(" editada");
        ed.request_switch(&teams, &teams[1].id);
        assert_eq!(
            ed.editing_id.as_deref(),
            Some(teams[0].id.as_str()),
            "não troca"
        );
        assert_eq!(ed.pending_switch.as_deref(), Some(teams[1].id.as_str()));

        ed.confirm_switch(&teams);
        assert_eq!(ed.editing_id.as_deref(), Some(teams[1].id.as_str()));
        assert!(ed.pending_switch.is_none() && !ed.is_dirty(&teams));

        ed.new_role_name = "Papel digitado".into();
        ed.request_switch(&teams, "");
        assert!(ed.pending_switch.is_some(), "fechar também confirma");
        ed.confirm_switch(&teams);
        assert!(ed.editing_id.is_none());
    }
}
