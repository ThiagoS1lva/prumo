//! Arquétipos de papel (modelo híbrido): o arquétipo escolhido define capacidades, delegação,
//! sessão nova, alternativas e o prompt base; nome e instruções extras continuam livres. Aqui
//! também ficam a chave normalizada dos papéis (sem acento nem caixa), a resolução do papel
//! pedido pelo coordenador e a validação de uma lista de papéis.

use serde::{Deserialize, Serialize};

use super::teams::{Capability, RoleSpec};
use crate::i18n::Language;
use crate::model::Provider;

/// Classe de um papel. Só `Coordination` fica com a conversa raiz; os outros são executores.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum RoleArchetype {
    Coordination,
    #[default]
    Implementation,
    Interface,
    Testing,
    Review,
    Research,
    Documentation,
}

impl RoleArchetype {
    pub const ALL: [Self; 7] = [
        Self::Coordination,
        Self::Implementation,
        Self::Interface,
        Self::Testing,
        Self::Review,
        Self::Research,
        Self::Documentation,
    ];

    /// Arquétipos que um papel executor pode usar (a coordenação é única e fixa).
    pub const EXECUTORS: [Self; 6] = [
        Self::Implementation,
        Self::Interface,
        Self::Testing,
        Self::Review,
        Self::Research,
        Self::Documentation,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Coordination => lang.t("Coordenação", "Coordination"),
            Self::Implementation => lang.t("Implementação", "Implementation"),
            Self::Interface => lang.t("Interface", "Interface"),
            Self::Testing => lang.t("Testes", "Testing"),
            Self::Review => lang.t("Revisão", "Review"),
            Self::Research => lang.t("Pesquisa", "Research"),
            Self::Documentation => lang.t("Documentação", "Documentation"),
        }
    }

    /// Nome sugerido para um papel novo deste arquétipo (dado gravado, em português).
    pub fn default_name(self) -> &'static str {
        self.label(Language::PtBr)
    }

    pub fn capabilities(self) -> Vec<Capability> {
        use Capability::*;
        match self {
            Self::Coordination => vec![Coordinate],
            Self::Implementation => vec![WriteFiles, RunTests],
            Self::Interface => vec![WriteFiles, UiDesign],
            Self::Testing => vec![ReadOnly, RunTests],
            Self::Review => vec![ReadOnly, Review],
            Self::Research => vec![ReadOnly],
            Self::Documentation => vec![WriteFiles],
        }
    }

    pub fn can_delegate(self) -> bool {
        matches!(self, Self::Coordination | Self::Implementation)
    }

    /// Revisão roda numa sessão sem o histórico de quem implementou.
    pub fn fresh_session(self) -> bool {
        matches!(self, Self::Review)
    }

    /// Alternativas pré-autorizadas, em ordem de prioridade.
    pub fn default_fallbacks(self) -> Vec<Provider> {
        use Provider::*;
        match self {
            Self::Coordination => vec![],
            Self::Implementation => vec![Codex, Claude],
            Self::Interface => vec![Antigravity, Claude],
            Self::Testing => vec![Opencode, Codex, Claude],
            Self::Review => vec![Claude, Codex],
            Self::Research => vec![Claude, Codex, Antigravity],
            Self::Documentation => vec![Claude, Codex],
        }
    }

    /// Instrução base enviada ao executor (e listada ao coordenador) para este arquétipo.
    pub fn base_prompt(self) -> &'static str {
        match self {
            Self::Coordination => {
                "Definir o plano, dividir tarefas entre os papéis, revisar retornos e decidir correções."
            }
            Self::Implementation => {
                "Implementar a parte autorizada seguindo os padrões do projeto e rodar testes locais."
            }
            Self::Interface => {
                "Implementar e ajustar a interface seguindo o sistema visual e as convenções do projeto, validando os estados."
            }
            Self::Testing => {
                "Criar e executar casos independentes a partir dos critérios de aceite."
            }
            Self::Review => {
                "Examinar o resultado combinado em sessão independente e registrar evidência por critério."
            }
            Self::Research => {
                "Pesquisar o código e a documentação e devolver fatos verificados com referências, sem editar arquivos."
            }
            Self::Documentation => {
                "Escrever ou atualizar a documentação seguindo o estilo do projeto, sem alterar código."
            }
        }
    }

    /// Arquétipo de um papel gravado antes dos arquétipos: pela chave conhecida e, senão, pelas
    /// capacidades.
    pub fn infer(role: &RoleSpec) -> Self {
        let known = [role_key(&role.id), role_key(&role.name)];
        for archetype in Self::ALL {
            let key = role_key(archetype.default_name());
            if known.contains(&key) {
                return archetype;
            }
        }
        let has = |c: Capability| role.capabilities.contains(&c);
        if has(Capability::Coordinate) {
            Self::Coordination
        } else if has(Capability::Review) {
            Self::Review
        } else if has(Capability::UiDesign) {
            Self::Interface
        } else if has(Capability::RunTests) && has(Capability::ReadOnly) {
            Self::Testing
        } else if has(Capability::ReadOnly) {
            Self::Research
        } else {
            Self::Implementation
        }
    }
}

impl RoleSpec {
    /// Papel novo de um arquétipo, com as regras dele já aplicadas.
    pub fn from_archetype(
        archetype: RoleArchetype,
        name: &str,
        preferred: Option<Provider>,
    ) -> Self {
        let mut role = Self {
            id: role_key(name),
            name: name.trim().to_string(),
            instructions: String::new(),
            archetype: None,
            preferred,
            preferred_model: None,
            preferred_effort: None,
            fallbacks: Vec::new(),
            capabilities: Vec::new(),
            can_delegate: false,
            fresh_session: false,
        };
        role.apply_archetype(archetype);
        role
    }

    /// Arquétipo do papel (inferido nos papéis antigos que não o gravaram).
    pub fn archetype(&self) -> RoleArchetype {
        self.archetype.unwrap_or_else(|| RoleArchetype::infer(self))
    }

    pub fn is_coordination(&self) -> bool {
        self.archetype() == RoleArchetype::Coordination
    }

    /// Aplica as regras do arquétipo: capacidades, delegação, sessão nova e alternativas.
    pub fn apply_archetype(&mut self, archetype: RoleArchetype) {
        self.archetype = Some(archetype);
        self.capabilities = archetype.capabilities();
        self.can_delegate = archetype.can_delegate();
        self.fresh_session = archetype.fresh_session();
        self.fallbacks = archetype
            .default_fallbacks()
            .into_iter()
            .filter(|p| Some(*p) != self.preferred)
            .collect();
    }

    /// Prompt base do arquétipo seguido das instruções extras do papel.
    pub fn effective_instructions(&self) -> String {
        let base = self.archetype().base_prompt();
        let extra = self.instructions.trim();
        if extra.is_empty() || extra == base {
            base.to_string()
        } else {
            format!("{base}\n{extra}")
        }
    }

    /// Migra um papel gravado antes dos arquétipos: grava o arquétipo inferido, alinha as regras
    /// a ele (mantendo alternativas já escolhidas) e descarta instruções iguais ao prompt base.
    pub(super) fn normalize(&mut self) {
        let archetype = self.archetype();
        let fallbacks = std::mem::take(&mut self.fallbacks);
        self.apply_archetype(archetype);
        if !fallbacks.is_empty() {
            self.fallbacks = fallbacks;
        }
        if self.instructions.trim() == archetype.base_prompt() {
            self.instructions.clear();
        }
        if self.id.trim().is_empty() {
            self.id = role_key(&self.name);
        }
        // A coordenação é a conversa raiz e usa sempre o modelo dela.
        if archetype == RoleArchetype::Coordination {
            self.preferred_model = None;
            self.preferred_effort = None;
        }
    }
}

/// Chave de comparação de papéis: minúsculas, sem acentos, com hífen no lugar de espaços e
/// pontuação. "IMPLEMENTAÇÃO", "implementacao" e "Implementação" dão a mesma chave.
pub fn role_key(text: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        let c = fold_accent(c);
        if c.is_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(c);
        } else {
            pending_dash = true;
        }
    }
    out
}

fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

/// Nomes dos papéis que podem receber tarefas, para mensagens de erro.
pub fn executor_names(roles: &[RoleSpec]) -> Vec<&str> {
    roles
        .iter()
        .filter(|r| !r.is_coordination())
        .map(|r| r.name.as_str())
        .collect()
}

/// Papel pedido num `delegate_task`, pela chave normalizada do id ou do nome. Papel vazio,
/// desconhecido ou de coordenação é recusado com a lista dos papéis válidos.
pub fn resolve_role<'a>(roles: &'a [RoleSpec], requested: &str) -> Result<&'a RoleSpec, String> {
    let valid = || executor_names(roles).join(", ");
    let key = role_key(requested);
    if key.is_empty() {
        return Err(format!("role é obrigatório; papéis válidos: {}", valid()));
    }
    let role = roles
        .iter()
        .find(|r| role_key(&r.id) == key || role_key(&r.name) == key)
        .ok_or_else(|| {
            format!(
                "papel desconhecido: {:?}; papéis válidos: {}",
                requested.trim(),
                valid()
            )
        })?;
    if role.is_coordination() {
        return Err(format!(
            "o papel {} é da conversa raiz e não recebe tarefas; papéis válidos: {}",
            role.name,
            valid()
        ));
    }
    Ok(role)
}

/// Problema que impede gravar uma lista de papéis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RolesError {
    NoCoordination,
    ManyCoordinations,
    NoExecutor,
    EmptyName,
    Duplicate(String),
}

impl RolesError {
    pub fn message(&self, lang: Language) -> String {
        match self {
            Self::NoCoordination => lang
                .t(
                    "A equipe precisa de um papel de Coordenação.",
                    "The team needs a Coordination role.",
                )
                .into(),
            Self::ManyCoordinations => lang
                .t(
                    "A equipe só pode ter um papel de Coordenação.",
                    "The team can have only one Coordination role.",
                )
                .into(),
            Self::NoExecutor => lang
                .t(
                    "A equipe precisa de pelo menos um papel executor.",
                    "The team needs at least one executor role.",
                )
                .into(),
            Self::EmptyName => lang
                .t("Todo papel precisa de nome.", "Every role needs a name.")
                .into(),
            Self::Duplicate(name) => {
                format!("{} {name}", lang.t("Papel repetido:", "Duplicate role:"))
            }
        }
    }
}

/// Confere uma lista de papéis: uma coordenação, ao menos um executor, nomes preenchidos e
/// sem repetição pela chave normalizada.
pub fn validate_roles(roles: &[RoleSpec]) -> Result<(), RolesError> {
    let coordinations = roles.iter().filter(|r| r.is_coordination()).count();
    if coordinations == 0 {
        return Err(RolesError::NoCoordination);
    }
    if coordinations > 1 {
        return Err(RolesError::ManyCoordinations);
    }
    if roles.len() == coordinations {
        return Err(RolesError::NoExecutor);
    }
    let mut seen = std::collections::BTreeSet::new();
    for role in roles {
        let key = role_key(&role.name);
        if key.is_empty() {
            return Err(RolesError::EmptyName);
        }
        if !seen.insert(key) {
            return Err(RolesError::Duplicate(role.name.trim().to_string()));
        }
    }
    Ok(())
}

/// Capacidades que cada provider cobre por padrão. O provider escolhido explicitamente como
/// preferido de um papel é tratado como capaz desse papel (a escolha do usuário autoriza).
pub fn provider_capabilities(provider: Provider) -> Vec<Capability> {
    use Capability::*;
    let mut caps = vec![Coordinate, ReadOnly, WriteFiles, RunTests, Review];
    if matches!(provider, Provider::Antigravity | Provider::Claude) {
        caps.push(UiDesign);
    }
    caps
}

/// Capacidade do papel que o provider não cobre, se houver.
pub fn missing_capability(role: &RoleSpec, provider: Provider) -> Option<Capability> {
    if role.preferred == Some(provider) {
        return None;
    }
    let caps = provider_capabilities(provider);
    role.capabilities
        .iter()
        .copied()
        .find(|c| !caps.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::teams::TeamTemplate;

    #[test]
    fn chave_de_papel_ignora_acento_caixa_e_pontuacao() {
        assert_eq!(role_key("IMPLEMENTAÇÃO"), "implementacao");
        assert_eq!(role_key("Implementação"), "implementacao");
        assert_eq!(role_key("  Revisão   de código! "), "revisao-de-codigo");
        assert_eq!(role_key(""), "");
    }

    #[test]
    fn resolve_papel_por_chave_e_recusa_vazio_desconhecido_e_coordenacao() {
        let roles = TeamTemplate::development().roles;
        assert_eq!(
            resolve_role(&roles, "IMPLEMENTACAO").unwrap().id,
            "implementacao"
        );
        assert_eq!(resolve_role(&roles, "revisão").unwrap().id, "revisao");

        let vazio = resolve_role(&roles, "  ").unwrap_err();
        assert!(vazio.contains("Implementação") && vazio.contains("Revisão"));
        let desconhecido = resolve_role(&roles, "Arquiteto").unwrap_err();
        assert!(desconhecido.contains("Arquiteto") && desconhecido.contains("Testes"));
        let coord = resolve_role(&roles, "Coordenação").unwrap_err();
        assert!(coord.contains("não recebe tarefas"));
        assert!(!coord.contains("Coordenação,"));
    }

    #[test]
    fn validacao_exige_coordenacao_unica_executor_e_nomes_distintos() {
        let base = TeamTemplate::development().roles;
        assert_eq!(validate_roles(&base), Ok(()));
        assert_eq!(validate_roles(&[]), Err(RolesError::NoCoordination));
        assert_eq!(
            validate_roles(&base[..1]),
            Err(RolesError::NoExecutor),
            "só a coordenação não basta"
        );
        let mut dup = base.clone();
        dup.push(RoleSpec::from_archetype(
            RoleArchetype::Testing,
            "TESTES",
            None,
        ));
        assert_eq!(
            validate_roles(&dup),
            Err(RolesError::Duplicate("TESTES".into()))
        );
        let mut two = base.clone();
        two.push(RoleSpec::from_archetype(
            RoleArchetype::Coordination,
            "Outra",
            None,
        ));
        assert_eq!(validate_roles(&two), Err(RolesError::ManyCoordinations));
        let mut empty = base;
        empty[1].name = "  ".into();
        assert_eq!(validate_roles(&empty), Err(RolesError::EmptyName));
    }

    #[test]
    fn coordenacao_gravada_com_modelo_passa_a_usar_o_da_conversa() {
        let mut coord = RoleSpec::from_archetype(RoleArchetype::Coordination, "Coordenação", None);
        coord.preferred_model = Some("modelo-de-outro-provider".into());
        coord.preferred_effort = Some("high".into());
        coord.normalize();
        assert_eq!(coord.preferred_model, None);
        assert_eq!(coord.preferred_effort, None);
        let mut exec =
            RoleSpec::from_archetype(RoleArchetype::Implementation, "Implementação", None);
        exec.preferred_model = Some("modelo-x".into());
        exec.normalize();
        assert_eq!(exec.preferred_model.as_deref(), Some("modelo-x"));
    }

    #[test]
    fn migracao_infere_arquetipo_e_aplica_regras_sem_perder_alternativas() {
        let mut legado = RoleSpec {
            id: "interface".into(),
            name: "Interface".into(),
            instructions: RoleArchetype::Interface.base_prompt().into(),
            archetype: None,
            preferred: Some(Provider::Codex),
            preferred_model: None,
            preferred_effort: None,
            fallbacks: vec![Provider::Claude],
            capabilities: vec![],
            can_delegate: true,
            fresh_session: false,
        };
        legado.normalize();
        assert_eq!(legado.archetype, Some(RoleArchetype::Interface));
        assert_eq!(legado.capabilities, RoleArchetype::Interface.capabilities());
        assert!(!legado.can_delegate);
        assert_eq!(legado.fallbacks, vec![Provider::Claude]);
        assert!(
            legado.instructions.is_empty(),
            "instrução igual à base some"
        );

        let mut custom = RoleSpec::from_archetype(RoleArchetype::Implementation, "Back", None);
        custom.archetype = None;
        custom.capabilities = vec![Capability::ReadOnly, Capability::Review];
        assert_eq!(custom.archetype(), RoleArchetype::Review);
    }

    #[test]
    fn instrucoes_efetivas_somam_base_e_extras_e_preferido_e_capaz() {
        let mut role = RoleSpec::from_archetype(RoleArchetype::Interface, "Telas", None);
        assert_eq!(
            role.effective_instructions(),
            RoleArchetype::Interface.base_prompt()
        );
        role.instructions = "Use o tema escuro.".into();
        assert!(
            role.effective_instructions()
                .ends_with("\nUse o tema escuro.")
        );

        assert_eq!(
            missing_capability(&role, Provider::Codex),
            Some(Capability::UiDesign)
        );
        role.preferred = Some(Provider::Codex);
        assert_eq!(missing_capability(&role, Provider::Codex), None);
    }
}
