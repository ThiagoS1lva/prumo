//! Modelos locais versionados de equipes de orquestração.
//!
//! Uma execução congela a versão da equipe no início. Editar o modelo depois nunca amplia os
//! direitos de execuções ativas, e reutilizar em outro projeto exige resolver contas e caminhos
//! novamente.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::domain::AgentInfo;
use super::roles::{self, RoleArchetype};
use crate::model::Provider;

/// Capacidades exigidas por um papel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Capability {
    Coordinate,
    WriteFiles,
    RunTests,
    ReadOnly,
    Review,
    UiDesign,
}

/// Especificação de um papel dentro de uma equipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleSpec {
    pub id: String,
    pub name: String,
    /// Instruções extras, somadas ao prompt base do arquétipo.
    pub instructions: String,
    /// Arquétipo que define capacidades, delegação, sessão nova e alternativas (`None` só em
    /// papéis gravados antes dos arquétipos; `TeamRegistry::load_or_default` preenche).
    #[serde(default)]
    pub archetype: Option<RoleArchetype>,
    /// Destino preferido (`None` = usa o agente da conversa raiz).
    pub preferred: Option<Provider>,
    /// Modelo preferido para este papel (`None` = usa o modelo padrão do provider).
    #[serde(default)]
    pub preferred_model: Option<String>,
    /// Esforço/variante preferido para este papel (`None` = usa o padrão do provider).
    #[serde(default)]
    pub preferred_effort: Option<String>,
    /// Alternativas pré-autorizadas, em ordem de prioridade.
    #[serde(default)]
    pub fallbacks: Vec<Provider>,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// Permite que o executor deste papel delegue subtarefas (até `max_depth`).
    #[serde(default)]
    pub can_delegate: bool,
    /// Exige sessão nova sem histórico do implementador (ex.: revisão independente).
    #[serde(default)]
    pub fresh_session: bool,
}

/// Tetos configuráveis na equipe (combinados pelo menor valor com app, projeto e ancestral).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamLimits {
    pub max_concurrent_per_run: usize,
    pub max_concurrent_per_account: usize,
    pub max_depth: u8,
    pub max_tasks: usize,
    pub max_turns: usize,
    pub max_attempts_per_task: u8,
    pub active_budget_ms: u64,
}

impl Default for TeamLimits {
    fn default() -> Self {
        Self {
            max_concurrent_per_run: 4,
            max_concurrent_per_account: 2,
            max_depth: 2,
            max_tasks: 12,
            max_turns: 32,
            max_attempts_per_task: 2,
            active_budget_ms: 60 * 60 * 1000,
        }
    }
}

impl TeamLimits {
    /// Maior número de tarefas que o editor aceita numa equipe.
    pub const MAX_TASKS: usize = 48;
    /// Maior nível de delegação que o editor aceita numa equipe.
    pub const MAX_DEPTH: u8 = 4;

    /// Teto do app ao congelar uma equipe: cobre tudo que o editor permite, para que os limites
    /// escolhidos pelo usuário não sejam cortados em silêncio pelo padrão.
    pub fn app_ceiling() -> Self {
        Self {
            max_depth: Self::MAX_DEPTH,
            max_tasks: Self::MAX_TASKS,
            max_turns: 4 * Self::MAX_TASKS,
            ..Self::default()
        }
    }

    /// Aplica o menor teto campo a campo (nunca amplia direitos).
    pub fn intersect(&self, other: &Self) -> Self {
        Self {
            max_concurrent_per_run: self
                .max_concurrent_per_run
                .min(other.max_concurrent_per_run),
            max_concurrent_per_account: self
                .max_concurrent_per_account
                .min(other.max_concurrent_per_account),
            max_depth: self.max_depth.min(other.max_depth),
            max_tasks: self.max_tasks.min(other.max_tasks),
            max_turns: self.max_turns.min(other.max_turns),
            max_attempts_per_task: self.max_attempts_per_task.min(other.max_attempts_per_task),
            active_budget_ms: self.active_budget_ms.min(other.active_budget_ms),
        }
    }
}

/// Modelo local versionado de uma equipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamTemplate {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub roles: Vec<RoleSpec>,
    #[serde(default)]
    pub limits: TeamLimits,
    #[serde(default)]
    pub archived: bool,
}

/// Cópia congelada da equipe vinculada a uma execução específica.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenTeam {
    pub team_id: String,
    pub team_name: String,
    pub version: u32,
    pub project: PathBuf,
    pub roles: Vec<RoleSpec>,
    pub limits: TeamLimits,
}

/// Resultado da verificação de disponibilidade de uma equipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleAvailability {
    pub role_id: String,
    pub resolved: Option<Provider>,
    pub used_fallback: bool,
    pub reason: Option<String>,
}

impl TeamTemplate {
    /// Equipe padrão ilustrada na seção 4 do plano.
    pub fn development() -> Self {
        Self {
            id: "desenvolvimento".into(),
            name: "Desenvolvimento".into(),
            version: 1,
            roles: vec![
                RoleSpec::from_archetype(RoleArchetype::Coordination, "Coordenação", None),
                RoleSpec::from_archetype(
                    RoleArchetype::Implementation,
                    "Implementação",
                    Some(Provider::Codex),
                ),
                RoleSpec::from_archetype(
                    RoleArchetype::Interface,
                    "Interface",
                    Some(Provider::Antigravity),
                ),
                RoleSpec::from_archetype(
                    RoleArchetype::Testing,
                    "Testes",
                    Some(Provider::Opencode),
                ),
                RoleSpec::from_archetype(RoleArchetype::Review, "Revisão", Some(Provider::Claude)),
            ],
            limits: TeamLimits::default(),
            archived: false,
        }
    }

    /// Migra papéis antigos para arquétipos e garante a coordenação no topo da lista.
    fn normalize_roles(&mut self) {
        for role in &mut self.roles {
            role.normalize();
        }
        if !self.roles.iter().any(RoleSpec::is_coordination) {
            self.roles.insert(
                0,
                RoleSpec::from_archetype(RoleArchetype::Coordination, "Coordenação", None),
            );
        }
    }

    pub fn freeze(&self, project: &Path, ceiling: &TeamLimits) -> FrozenTeam {
        FrozenTeam {
            team_id: self.id.clone(),
            team_name: self.name.clone(),
            version: self.version,
            project: project.to_path_buf(),
            roles: self.roles.clone(),
            limits: self.limits.intersect(ceiling),
        }
    }

    pub fn check_availability(
        &self,
        root_provider: Provider,
        available: &[AgentInfo],
    ) -> Vec<RoleAvailability> {
        let has = |p: Provider| available.iter().any(|a| a.provider == p);
        self.roles
            .iter()
            .map(|role| {
                let target = role.preferred.unwrap_or(root_provider);
                let capable = |p: Provider| roles::missing_capability(role, p).is_none();
                if role.is_coordination()
                    || (capable(target) && (has(target) || role.preferred.is_none()))
                {
                    return RoleAvailability {
                        role_id: role.id.clone(),
                        resolved: Some(target),
                        used_fallback: false,
                        reason: None,
                    };
                }
                if let Some(&fb) = role.fallbacks.iter().find(|&&p| has(p) && capable(p)) {
                    return RoleAvailability {
                        role_id: role.id.clone(),
                        resolved: Some(fb),
                        used_fallback: true,
                        reason: Some(format!(
                            "{} indisponível; alternativa pré-autorizada: {}",
                            target.label(),
                            fb.label()
                        )),
                    };
                }
                RoleAvailability {
                    role_id: role.id.clone(),
                    resolved: None,
                    used_fallback: false,
                    reason: Some(match roles::missing_capability(role, target) {
                        Some(cap) => format!(
                            "{} sem a capacidade {cap:?} e alternativas indisponíveis",
                            target.label()
                        ),
                        None => format!("{} e alternativas indisponíveis", target.label()),
                    }),
                }
            })
            .collect()
    }
}

/// Catálogo local de equipes (criação, duplicação, edição versionada, padrão por projeto e arquivo).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TeamRegistry {
    pub teams: Vec<TeamTemplate>,
    #[serde(default)]
    pub project_defaults: BTreeMap<PathBuf, String>,
    /// Aviso da leitura: `teams.json` ilegível foi guardado à parte e as equipes padrão entraram.
    #[serde(skip)]
    pub load_warning: Option<String>,
}

impl TeamRegistry {
    pub fn with_defaults() -> Self {
        Self {
            teams: vec![TeamTemplate::development()],
            project_defaults: BTreeMap::new(),
            load_warning: None,
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::with_defaults();
        };
        let mut reg = match serde_json::from_str::<Self>(&raw) {
            Ok(reg) => reg,
            Err(e) => {
                // Nunca troca o arquivo do usuário pelo padrão em silêncio: a próxima gravação
                // apagaria as equipes. Guarda uma cópia e avisa.
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let backup = path.with_file_name(format!("teams.invalido-{stamp}.json"));
                let saved = std::fs::copy(path, &backup).is_ok();
                let mut reg = Self::with_defaults();
                reg.load_warning = Some(if saved {
                    format!(
                        "teams.json ilegível ({e}); cópia em {}. Equipes padrão em uso.",
                        backup.display()
                    )
                } else {
                    format!("teams.json ilegível ({e}); a cópia de segurança falhou.")
                });
                return reg;
            }
        };
        if reg.teams.is_empty() {
            reg.teams.push(TeamTemplate::development());
        }
        for team in &mut reg.teams {
            team.normalize_roles();
        }
        reg
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&TeamTemplate> {
        self.teams.iter().find(|t| t.id == id)
    }

    pub fn active_teams(&self) -> Vec<&TeamTemplate> {
        self.teams.iter().filter(|t| !t.archived).collect()
    }

    pub fn create(&mut self, mut team: TeamTemplate) -> anyhow::Result<()> {
        anyhow::ensure!(!team.id.trim().is_empty(), "id da equipe vazio");
        anyhow::ensure!(!team.name.trim().is_empty(), "nome da equipe vazio");
        roles::validate_roles(&team.roles)
            .map_err(|e| anyhow::anyhow!(e.message(crate::i18n::Language::PtBr)))?;
        anyhow::ensure!(
            self.get(&team.id).is_none(),
            "já existe uma equipe com id {}",
            team.id
        );
        team.version = team.version.max(1);
        self.teams.push(team);
        Ok(())
    }

    pub fn duplicate(&mut self, id: &str, new_id: String, new_name: String) -> anyhow::Result<()> {
        let mut copy = self
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("equipe não encontrada"))?
            .clone();
        copy.id = new_id;
        copy.name = new_name;
        copy.version = 1;
        copy.archived = false;
        self.create(copy)
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut TeamTemplate)) -> anyhow::Result<u32> {
        let team = self
            .teams
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| anyhow::anyhow!("equipe não encontrada"))?;
        f(team);
        team.version += 1;
        Ok(team.version)
    }

    pub fn set_archived(&mut self, id: &str, archived: bool) -> anyhow::Result<()> {
        let team = self
            .teams
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| anyhow::anyhow!("equipe não encontrada"))?;
        team.archived = archived;
        Ok(())
    }

    pub fn set_project_default(&mut self, project: PathBuf, team_id: &str) -> anyhow::Result<()> {
        let team = self
            .get(team_id)
            .ok_or_else(|| anyhow::anyhow!("equipe não encontrada"))?;
        anyhow::ensure!(!team.archived, "equipe arquivada não pode ser padrão");
        self.project_defaults.insert(project, team_id.to_string());
        Ok(())
    }

    pub fn default_for(&self, project: &Path) -> Option<&TeamTemplate> {
        self.project_defaults
            .get(project)
            .and_then(|id| self.get(id))
            .filter(|t| !t.archived)
            .or_else(|| self.teams.iter().find(|t| !t.archived))
    }
}

const ORCH_TAG: &str = "<prumo-orchestration>";
const UNTRUSTED_BANNER: &str = "[DADO NÃO CONFIÁVEL";

/// Remove o bloco interno de instruções de orquestração ao renderizar a bolha do usuário ou o
/// título de conversas. Vale também para títulos achatados numa linha pelo provider (sem as
/// quebras antes da tag), com `\r\n`, sem a tag de fechamento e para o formato antigo; numa
/// origem Issue/PR, sobra o título dela em vez do aviso de dado não confiável.
pub fn strip_coordinator_kickoff(text: &str) -> &str {
    let mut text = match text.find(ORCH_TAG) {
        Some(at) => text[..at].trim_end(),
        None => text,
    };
    if text.starts_with("[Modo Orquestração do Prumo")
        && let Some((_, after)) = text.split_once("Pedido do usuário:")
    {
        text = after.trim_start();
    }
    if text.starts_with(UNTRUSTED_BANNER)
        && let Some((_, after)) = text.split_once("Título: ")
    {
        let title = after.split(['\r', '\n']).next().unwrap_or(after).trim();
        if !title.is_empty() {
            return title;
        }
    }
    text
}

/// Limpa os títulos das conversas carregadas do histórico, num ponto só: sidebar, abas,
/// cabeçalho, dica, arraste e notificações leem daqui.
pub fn clean_thread_titles(threads: &mut [crate::model::Thread]) {
    for thread in threads {
        let clean = strip_coordinator_kickoff(&thread.title);
        if clean.len() != thread.title.len() {
            thread.title = clean.to_string();
        }
    }
}

/// Título de conversa ao vivo sem o bloco de orquestração.
pub fn clean_title(title: Option<&String>) -> Option<String> {
    title.map(|t| strip_coordinator_kickoff(t).to_string())
}

impl FrozenTeam {
    /// Papel de coordenação (o da conversa raiz).
    pub fn coordinator(&self) -> Option<&RoleSpec> {
        self.roles.iter().find(|r| r.is_coordination())
    }

    /// Monta o prompt inicial do coordenador mantendo o pedido do usuário no topo (para títulos
    /// limpos no histórico do CLI) e delimitando as instruções da equipe e da ponte MCP num bloco
    /// `<prumo-orchestration>` oculto na interface do Prumo.
    pub fn coordinator_kickoff(&self, available: &[AgentInfo], user_request: &str) -> String {
        self.coordinator_kickoff_with_memory(available, user_request, None)
    }

    /// Como `coordinator_kickoff`, com as decisões aprovadas do projeto (`memory::prompt_section`)
    /// dentro do bloco oculto.
    pub fn coordinator_kickoff_with_memory(
        &self,
        available: &[AgentInfo],
        user_request: &str,
        memory: Option<&str>,
    ) -> String {
        let mut lines = vec![
            user_request.trim().to_string(),
            String::new(),
            "<prumo-orchestration>".into(),
            format!(
                "[Modo Orquestração do Prumo · Equipe: {} (v{})]",
                self.team_name, self.version
            ),
            "Você é o COORDENADOR desta execução. Separe decisão de execução: planeje o trabalho, \
             delegue tarefas aos papéis da equipe usando a ferramenta `delegate_task` do servidor MCP \
             `prumo_orquestracao` e revise os resultados. NÃO edite arquivos do repositório diretamente \
             quando houver um papel executor disponível."
                .into(),
            "Regras da ponte MCP `prumo_orquestracao`:".into(),
            "- Use `list_agents` para confirmar destinos disponíveis e `delegate_task` (com `request_id` único, `target`, `role`, `objective` e `context`) para delegar. Declare em paths os arquivos ou diretórios relativos exclusivos de cada escritor. Sem caminhos, a tarefa é somente leitura. `role` deve ser exatamente o nome de um dos papéis executores abaixo.".into(),
            "- Após chamar `delegate_task`, ENCERRE ESTE TURNO imediatamente sem chamar `get_status` em laço; o Prumo entregará o retorno de cada tarefa numa próxima mensagem.".into(),
            "- Só peça esclarecimento ao usuário se faltar informação indispensável para definir o plano.".into(),
            String::new(),
            "Papéis configurados na equipe:".into(),
        ];

        for role in &self.roles {
            let target = role
                .preferred
                .map(|p| format!("target \"{}\"", p.slug()))
                .unwrap_or_else(|| "sessão raiz".into());
            let model = role
                .preferred_model
                .as_deref()
                .map(|m| format!(" · modelo {m}"))
                .unwrap_or_default();
            if role.is_coordination() {
                lines.push(format!(
                    "- {} (você, na conversa raiz) — {}",
                    role.name,
                    role.effective_instructions().replace('\n', " ")
                ));
                continue;
            }
            lines.push(format!(
                "- {} ({target}{model}) — {}",
                role.name,
                role.effective_instructions().replace('\n', " ")
            ));
        }

        let slugs: Vec<String> = available
            .iter()
            .map(|a| format!("\"{}\"", a.provider.slug()))
            .collect();
        if !slugs.is_empty() {
            lines.push(format!(
                "Destinos disponíveis para `target`: {}.",
                slugs.join(", ")
            ));
        }

        if let Some(memory) = memory.map(str::trim).filter(|m| !m.is_empty()) {
            lines.push(String::new());
            lines.push(memory.to_string());
        }
        lines.push("</prumo-orchestration>".into());
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_inicial_do_coordenador_inclui_papeis_e_e_ocultavel_na_ui() {
        let frozen = TeamTemplate::development().freeze(Path::new("."), &TeamLimits::default());
        let prompt = frozen.coordinator_kickoff(
            &[
                AgentInfo {
                    provider: Provider::Claude,
                    model: None,
                },
                AgentInfo {
                    provider: Provider::Codex,
                    model: None,
                },
            ],
            "Ativar modo claro no Prumo",
        );
        assert!(prompt.starts_with("Ativar modo claro no Prumo"));
        assert!(prompt.contains("prumo_orquestracao"));
        assert!(prompt.contains("delegate_task"));
        assert!(prompt.contains("Implementação"));
        assert!(!prompt.contains("maquete"));
        assert_eq!(
            strip_coordinator_kickoff(&prompt),
            "Ativar modo claro no Prumo"
        );
    }

    #[test]
    fn edicao_versiona_equipe_sem_alterar_snapshot_congelado() {
        let mut reg = TeamRegistry::with_defaults();
        let project = PathBuf::from(r"D:\projetos\exemplo");
        let frozen = reg
            .get("desenvolvimento")
            .unwrap()
            .freeze(&project, &TeamLimits::default());
        assert_eq!(frozen.version, 1);
        assert_eq!(frozen.limits.max_tasks, 12);

        let v2 = reg
            .edit("desenvolvimento", |t| {
                t.limits.max_tasks = 99;
            })
            .unwrap();
        assert_eq!(v2, 2);
        // Execução congelada mantém a versão 1 e o limite 12.
        assert_eq!(frozen.version, 1);
        assert_eq!(frozen.limits.max_tasks, 12);

        // Interseção com teto menor reduz, nunca amplia.
        let strict = TeamLimits {
            max_tasks: 4,
            max_depth: 1,
            ..TeamLimits::default()
        };
        let frozen2 = reg
            .get("desenvolvimento")
            .unwrap()
            .freeze(&project, &strict);
        assert_eq!(frozen2.limits.max_tasks, 4);
        assert_eq!(frozen2.limits.max_depth, 1);
    }

    #[test]
    fn duplicar_arquivar_padrao_e_disponibilidade() {
        let mut reg = TeamRegistry::with_defaults();
        reg.duplicate(
            "desenvolvimento",
            "revisao-rapida".into(),
            "Revisão rápida".into(),
        )
        .unwrap();
        let project = PathBuf::from(r"D:\projetos\a");
        reg.set_project_default(project.clone(), "revisao-rapida")
            .unwrap();
        assert_eq!(reg.default_for(&project).unwrap().id, "revisao-rapida");

        reg.set_archived("revisao-rapida", true).unwrap();
        assert_eq!(reg.default_for(&project).unwrap().id, "desenvolvimento");

        let avail = reg.get("desenvolvimento").unwrap().check_availability(
            Provider::Claude,
            &[AgentInfo {
                provider: Provider::Claude,
                model: None,
            }],
        );
        // Implementação prefere Codex mas cai no fallback Claude.
        let impl_role = avail.iter().find(|r| r.role_id == "implementacao").unwrap();
        assert_eq!(impl_role.resolved, Some(Provider::Claude));
        assert!(impl_role.used_fallback);
    }

    #[test]
    fn titulo_sem_bloco_de_orquestracao_em_todos_os_formatos() {
        let team = TeamTemplate::development().freeze(Path::new("."), &TeamLimits::default());
        let kickoff = team.coordinator_kickoff(&[], "Corrigir o login");
        assert_eq!(strip_coordinator_kickoff(&kickoff), "Corrigir o login");
        // Achatado numa linha pelo provider, e com CRLF.
        let flat = kickoff.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(strip_coordinator_kickoff(&flat), "Corrigir o login");
        let crlf = kickoff.replace('\n', "\r\n");
        assert_eq!(strip_coordinator_kickoff(&crlf), "Corrigir o login");
        // Texto normal (sem a tag) fica intacto.
        assert_eq!(
            strip_coordinator_kickoff("Olá, tudo bem?"),
            "Olá, tudo bem?"
        );
        // Formato antigo, também achatado.
        let old = "[Modo Orquestração do Prumo · Equipe: X] regras Pedido do usuário: Ajustar CI";
        assert_eq!(strip_coordinator_kickoff(old), "Ajustar CI");
        // Origem Issue: o título da issue, não o aviso.
        let issue = crate::orchestration::github_flow::untrusted_context(
            &crate::orchestration::github_flow::RunSource::Issue {
                repo: "local".into(),
                number: 7,
                title: "Erro ao salvar".into(),
                body: "corpo".into(),
                revision: "abc".into(),
                read_at_ms: 0,
            },
        );
        let kickoff = team.coordinator_kickoff(&[], &issue);
        assert_eq!(strip_coordinator_kickoff(&kickoff), "Erro ao salvar");

        let mut threads = vec![crate::model::Thread {
            provider: crate::model::Provider::Claude,
            account_id: None,
            id: "c1".into(),
            title: flat,
            cwd: std::env::temp_dir(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        }];
        clean_thread_titles(&mut threads);
        assert_eq!(threads[0].title, "Corrigir o login");
    }

    #[test]
    fn teams_json_ilegivel_vira_copia_e_aviso_sem_perder_o_arquivo() {
        let dir = std::env::temp_dir().join(format!("prumo-equipes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("teams.json");
        std::fs::write(&path, "{ \"teams\": [ cortado").unwrap();
        let reg = TeamRegistry::load_or_default(&path);
        assert!(!reg.teams.is_empty(), "equipes padrão em uso");
        let warning = reg.load_warning.expect("avisa");
        assert!(warning.contains("teams.invalido-"), "{warning}");
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("teams.invalido-")
            })
            .count();
        assert_eq!(backups, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
