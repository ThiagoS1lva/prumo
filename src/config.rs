//! Configuração por máquina em `%APPDATA%\prumo\config.toml`. A geometria da janela fica com a
//! persistência do eframe.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::model::Provider;

mod store;
pub use store::LoadProblem;

/// Nível de exibição de chamadas de ferramentas na transcrição.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolNoise {
    /// Mostra todas as chamadas de ferramentas (padrão).
    #[default]
    ShowAll,
    /// Mostra enquanto executam e mantém visíveis só as que falharam.
    HideSuccessful,
    /// Oculta todas as chamadas de ferramentas (mantém avisos e aprovações).
    HideAll,
    /// Zen: mostra apenas as mensagens do usuário e a resposta final de cada turno.
    Zen,
}

impl ToolNoise {
    pub const ALL: [Self; 4] = [
        Self::ShowAll,
        Self::HideSuccessful,
        Self::HideAll,
        Self::Zen,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorktreeBinding {
    pub project: PathBuf,
    pub path: PathBuf,
    pub common: PathBuf,
    #[serde(default)]
    pub checkout: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Idioma da interface do Prumo (`pt-br` ou `en`).
    #[serde(default)]
    pub language: Language,
    #[serde(default = "default_refresh_minutes")]
    pub refresh_minutes: u64,
    /// Notificações do Windows quando uma janela passa do ritmo ou está quase no fim.
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// Minutos sem atividade até encerrar o processo de um chat parado.
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u64,
    /// Último provider escolhido para conversa nova (usado pelo Ctrl+N).
    #[serde(default = "default_provider")]
    pub last_provider: Provider,
    /// Modo de permissão de uma conversa nova do Claude (o último usado).
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    /// Modelo padrão do Claude; vazio usa o padrão do Claude Code.
    #[serde(default)]
    pub model: Option<String>,
    /// Esforço padrão do Claude; vazio usa o padrão do Claude Code.
    #[serde(default)]
    pub effort: Option<String>,
    /// Limite de contexto (em tokens) para avisar antes de enviar com o cache do Claude expirado.
    /// `0` desliga o aviso.
    #[serde(default = "default_cache_warn_tokens")]
    pub cache_warn_tokens: u64,
    /// Modo de permissão de uma conversa nova do Antigravity (o último usado).
    #[serde(default = "default_permission_mode")]
    pub agy_permission_mode: String,
    /// Modelo padrão do Antigravity; vazio usa o padrão do `agy`.
    #[serde(default)]
    pub agy_model: Option<String>,
    /// Esforço (`thought_level`) padrão do Antigravity; vazio usa o padrão do `agy`.
    #[serde(default)]
    pub agy_effort: Option<String>,
    /// Conta padrão do Antigravity para conversas novas (`None` = conta padrão do Windows).
    #[serde(default)]
    pub agy_default_account: Option<String>,
    /// Caminho opcional do executável Codex; vazio usa a busca padrão.
    #[serde(default)]
    pub codex_binary: Option<PathBuf>,
    /// Modo de permissão de uma conversa nova do Codex.
    #[serde(default = "default_permission_mode")]
    pub codex_permission_mode: String,
    /// Modelo padrão do Codex.
    #[serde(default)]
    pub codex_model: Option<String>,
    /// Esforço padrão do Codex.
    #[serde(default)]
    pub codex_effort: Option<String>,
    /// Executável e padrões opcionais do OpenCode. Ausência usa a descoberta e o catálogo do projeto.
    #[serde(default)]
    pub opencode_binary: Option<PathBuf>,
    #[serde(default)]
    pub opencode_model: Option<String>,
    #[serde(default)]
    pub opencode_agent: Option<String>,
    #[serde(default)]
    pub opencode_effort: Option<String>,
    /// Mostrar os blocos de raciocínio (thinking) na transcrição.
    #[serde(default = "default_true")]
    pub show_thinking: bool,
    /// Nível de ruído de chamadas de ferramentas na transcrição.
    #[serde(default)]
    pub tool_noise: ToolNoise,
    /// Projetos na ordem do arquivo (definida pelo usuário) em vez de por atividade recente.
    #[serde(default)]
    pub manual_project_order: bool,
    /// Ativa o Modo Orquestração (desligado por padrão durante a validação).
    #[serde(default)]
    pub orchestration_enabled: bool,
    #[serde(default)]
    pub worktree_pool: crate::orchestration::pool::Options,
    /// Pastas que não aparecem mais nas sugestões.
    #[serde(default)]
    pub ignored_suggestions: Vec<PathBuf>,
    /// Conversas fixadas no topo do projeto (chaves de `Thread::key`).
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Conversas arquivadas: somem da lista, mas continuam na busca.
    #[serde(default)]
    pub archived: Vec<String>,
    /// Conversas excluídas da lista do Prumo (chaves de `Thread::key`).
    #[serde(default)]
    pub deleted: Vec<String>,
    /// Modelos favoritados no seletor (`"claude:opus"`, `"antigravity:gemini-4-neon"`, ...).
    #[serde(default)]
    pub favorite_models: Vec<String>,
    /// Filtro do seletor de modelos (`PickerFilter::key`: `""`, `"favorites"`, `"claude"`, ...).
    #[serde(default)]
    pub model_picker_filter: String,
    /// Últimos modelos escolhidos (chaves de favorito), o mais recente primeiro.
    #[serde(default)]
    pub recent_models: Vec<String>,
    /// Integração com o GitHub via `gh` (PRs e CI). O Git local fica sempre ligado.
    #[serde(default = "default_true")]
    pub github_enabled: bool,
    /// Intervalo entre sondagens do GitHub com a janela em foco, em minutos.
    #[serde(default = "default_github_refresh_minutes")]
    pub github_refresh_minutes: u64,
    /// Claude: nas conversas, troca MCPs `npx` já instalados globalmente por `node <entrypoint>`
    /// (um `node.exe` a menos por MCP). Só vale na sessão; a config do usuário não muda.
    #[serde(default)]
    pub mcp_node_direct: bool,
    /// Claude e Codex: cada MCP stdio sobe uma vez por projeto e as conversas o compartilham
    /// pelo hub local (`mcp_hub`), em vez de uma cópia por conversa.
    #[serde(default = "default_true")]
    pub mcp_shared: bool,
    /// MCPs que continuam com uma instância por conversa mesmo com `mcp_shared` (têm estado
    /// próprio, como navegador ou terminal).
    #[serde(default)]
    pub mcp_exclusive: Vec<String>,
    /// MCPs que compartilham uma única instância global entre todos os projetos (não dependem da
    /// pasta, como wrappers de API remota ou docs).
    #[serde(default)]
    pub mcp_global: Vec<String>,
    /// Sidebar visível (aberta ou compacta).
    #[serde(default = "default_true")]
    pub sidebar_visible: bool,
    /// Sidebar na forma compacta (coluna de 56 px) em vez da aberta.
    #[serde(default)]
    pub sidebar_compact: bool,
    /// Largura da sidebar aberta, gravada quando o usuário arrasta a borda.
    #[serde(default)]
    pub sidebar_width: Option<f32>,
    /// Servidores MCP que o chat não avisa mais que pedem login.
    #[serde(default)]
    pub mcp_login_ignored: Vec<String>,
    #[serde(default, rename = "projeto")]
    pub projects: Vec<ProjectConfig>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub(crate) worktree_bindings: std::collections::HashMap<String, WorktreeBinding>,
    /// Contas extras isoladas do Antigravity (a conta padrão do Windows é implícita).
    #[serde(default, rename = "agy_conta")]
    pub agy_accounts: Vec<AgyAccountConfig>,
    /// Painéis de conversa abertos (só com dois ou mais). Fica por último: o TOML pede os
    /// valores simples antes das tabelas.
    #[serde(default, rename = "paineis")]
    pub panes: crate::app::panes::SavedPanes,
}

/// Conta extra isolada do Antigravity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyAccountConfig {
    /// Identificador estável (slug de pasta em `%LOCALAPPDATA%\prumo\agy-accounts\<id>`).
    pub id: String,
    /// Rótulo exibido na interface (ex.: "Trabalho").
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub path: PathBuf,
    #[serde(default)]
    pub collapsed: bool,
    /// Servidores MCP do Claude desabilitados só neste projeto (`--strict-mcp-config`).
    #[serde(default)]
    pub mcp_disabled: Vec<String>,
    /// Servidores MCP do Antigravity (desabilitados globalmente) injetados só neste projeto (ACP `mcpServers`).
    #[serde(default)]
    pub mcp_enabled: Vec<String>,
    /// Skills globais desabilitadas só neste projeto.
    #[serde(default)]
    pub skills_disabled: Vec<String>,
    /// Liga ou desliga a sondagem do GitHub só neste projeto (`None` herda `github_enabled`).
    #[serde(default)]
    pub github: Option<bool>,
    /// Conta padrão do Antigravity só neste projeto (`None` herda `agy_default_account`).
    #[serde(default)]
    pub agy_account: Option<String>,
}

fn default_refresh_minutes() -> u64 {
    5
}

fn default_github_refresh_minutes() -> u64 {
    2
}

fn default_idle_minutes() -> u64 {
    15
}

fn default_cache_warn_tokens() -> u64 {
    crate::chat::cache_ttl::DEFAULT_CACHE_WARN_TOKENS
}

fn default_permission_mode() -> String {
    "bypassPermissions".into()
}

fn default_provider() -> Provider {
    Provider::Claude
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: Language::default(),
            refresh_minutes: default_refresh_minutes(),
            notifications: true,
            idle_minutes: default_idle_minutes(),
            last_provider: default_provider(),
            permission_mode: default_permission_mode(),
            model: None,
            effort: None,
            cache_warn_tokens: default_cache_warn_tokens(),
            agy_permission_mode: default_permission_mode(),
            agy_model: None,
            agy_effort: None,
            agy_default_account: None,
            codex_binary: None,
            opencode_binary: None,
            opencode_model: None,
            opencode_agent: None,
            opencode_effort: None,
            codex_permission_mode: default_permission_mode(),
            codex_model: None,
            codex_effort: None,
            show_thinking: true,
            tool_noise: ToolNoise::ShowAll,
            manual_project_order: false,
            orchestration_enabled: false,
            worktree_pool: Default::default(),
            ignored_suggestions: Vec::new(),
            pinned: Vec::new(),
            archived: Vec::new(),
            deleted: Vec::new(),
            favorite_models: Vec::new(),
            model_picker_filter: String::new(),
            recent_models: Vec::new(),
            github_enabled: true,
            github_refresh_minutes: default_github_refresh_minutes(),
            mcp_node_direct: false,
            mcp_shared: true,
            mcp_exclusive: Vec::new(),
            mcp_global: Vec::new(),
            sidebar_visible: true,
            sidebar_compact: false,
            sidebar_width: None,
            mcp_login_ignored: Vec::new(),
            projects: Vec::new(),
            worktree_bindings: Default::default(),
            agy_accounts: Vec::new(),
            panes: Default::default(),
        }
    }
}

/// Pasta isolada para o build de debug (`PRUMO_DEV_DIR`): o `cargo run` com o Prumo instalado
/// aberto lia e regravava o mesmo `config.toml`. Com a variável, config e dados ficam em
/// `<PRUMO_DEV_DIR>\config` e `<PRUMO_DEV_DIR>\dados`. O release ignora a variável.
#[cfg(all(debug_assertions, not(test)))]
fn dev_dir(sub: &str) -> Option<PathBuf> {
    std::env::var_os("PRUMO_DEV_DIR")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join(sub))
}

#[cfg(all(not(debug_assertions), not(test)))]
fn dev_dir(_sub: &str) -> Option<PathBuf> {
    None
}

/// `%APPDATA%\prumo`.
pub fn config_dir() -> Option<PathBuf> {
    // Nos testes, nunca a pasta real: testes de UI que mexem na config a regravavam, e a lista
    // de projetos do usuário sumia a cada `cargo test`.
    #[cfg(test)]
    return Some(std::env::temp_dir().join("prumo-teste-config"));
    #[cfg(not(test))]
    dev_dir("config").or_else(|| directories::BaseDirs::new().map(|b| b.config_dir().join("prumo")))
}

/// `%LOCALAPPDATA%\prumo`.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(test)]
    return Some(std::env::temp_dir().join("prumo-teste-dados"));
    #[cfg(not(test))]
    dev_dir("dados")
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("prumo")))
}

/// `%LOCALAPPDATA%\prumo\sonda`: pasta onde rodam as sondagens de `/usage`. A sondagem do Claude
/// usa `--no-session-persistence`, mas a pasta continua ignorada na sidebar por segurança.
pub fn probe_dir() -> PathBuf {
    let dir = data_dir()
        .map(|dir| dir.join("sonda"))
        .unwrap_or_else(|| std::env::temp_dir().join("prumo-sonda"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

impl Config {
    /// Lê o `config.toml`. Com erro, aproveita o que der, guarda uma cópia do original e
    /// devolve o problema para avisar (veja `store`).
    pub fn load() -> (Self, Option<LoadProblem>) {
        let Some(path) = config_dir().map(|d| d.join("config.toml")) else {
            return (Self::default(), None);
        };
        let (config, problem) = store::load_from(&path);
        store::guard(problem.as_ref());
        (config, problem)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let dir =
            config_dir().ok_or_else(|| anyhow::anyhow!("pasta de configuração não encontrada"))?;
        store::save_to(self, &dir.join("config.toml"))
    }

    /// Move o projeto na posição `pos` (na ordem exibida `order`, com índices de `projects`)
    /// `delta` posições. Na primeira vez, congela a ordem exibida e liga a ordem manual.
    pub fn move_project(&mut self, order: &[usize], index: usize, delta: isize) {
        if !self.manual_project_order {
            let mut reordered: Vec<ProjectConfig> =
                order.iter().map(|&i| self.projects[i].clone()).collect();
            // Projetos fora da ordem exibida (não deveria acontecer) vão para o fim.
            for (i, p) in self.projects.iter().enumerate() {
                if !order.contains(&i) {
                    reordered.push(p.clone());
                }
            }
            self.projects = reordered;
            self.manual_project_order = true;
            let Some(pos) = order.iter().position(|&i| i == index) else {
                return;
            };
            self.swap_by(pos, delta);
        } else {
            self.swap_by(index, delta);
        }
    }

    fn swap_by(&mut self, pos: usize, delta: isize) {
        let target = pos as isize + delta;
        if target >= 0 && (target as usize) < self.projects.len() {
            self.projects.swap(pos, target as usize);
        }
    }

    /// Liga ou desliga a chave na lista (fixar/arquivar).
    pub fn toggle(list: &mut Vec<String>, key: &str) {
        if let Some(i) = list.iter().position(|k| k == key) {
            list.remove(i);
        } else {
            list.push(key.to_string());
        }
    }

    /// Põe o modelo no topo dos recentes do seletor, sem repetir, guardando até 8.
    pub fn remember_model(&mut self, key: String) {
        self.recent_models.retain(|k| *k != key);
        self.recent_models.insert(0, key);
        self.recent_models.truncate(8);
    }

    /// Adiciona um projeto, se ainda não existir. Devolve `true` se adicionou.
    pub fn add_project(&mut self, path: &Path) -> bool {
        let key = crate::projects::norm(path);
        if self
            .projects
            .iter()
            .any(|p| crate::projects::norm(&p.path) == key)
        {
            return false;
        }
        self.projects.push(ProjectConfig {
            path: path.to_path_buf(),
            collapsed: false,
            mcp_disabled: Vec::new(),
            mcp_enabled: Vec::new(),
            skills_disabled: Vec::new(),
            github: None,
            agy_account: None,
        });
        true
    }

    pub fn find_project(&self, cwd: &Path) -> Option<&ProjectConfig> {
        let key = crate::projects::norm(cwd);
        self.projects
            .iter()
            .find(|p| crate::projects::norm(&p.path) == key)
    }

    pub fn find_project_mut(&mut self, cwd: &Path) -> Option<&mut ProjectConfig> {
        let key = crate::projects::norm(cwd);
        self.projects
            .iter_mut()
            .find(|p| crate::projects::norm(&p.path) == key)
    }

    /// IDs das contas extras do Antigravity cadastradas.
    pub fn agy_account_ids(&self) -> Vec<String> {
        self.agy_accounts.iter().map(|a| a.id.clone()).collect()
    }

    /// Rótulo exibido para uma conta do Antigravity (`None` = conta padrão).
    pub fn agy_account_label(&self, account_id: Option<&str>) -> String {
        let Some(id) = account_id else {
            return self.language.t("Padrão", "Default").to_string();
        };
        self.agy_accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// Conta do Antigravity efetiva para uma nova conversa em `cwd` (projeto → global → padrão).
    pub fn effective_agy_account(&self, cwd: &Path) -> Option<String> {
        let candidate = self
            .find_project(cwd)
            .and_then(|p| p.agy_account.as_deref())
            .or(self.agy_default_account.as_deref())?;
        self.agy_accounts
            .iter()
            .any(|a| a.id == candidate)
            .then(|| candidate.to_string())
    }

    pub fn is_claude_mcp_disabled(&self, cwd: &Path, name: &str) -> bool {
        self.find_project(cwd)
            .is_some_and(|p| p.mcp_disabled.iter().any(|n| n == name))
    }

    pub fn is_agy_mcp_enabled_for_project(&self, cwd: &Path, name: &str) -> bool {
        self.find_project(cwd)
            .is_some_and(|p| p.mcp_enabled.iter().any(|n| n == name))
    }

    /// Alterna um servidor MCP do Claude neste projeto. Retorna `true` se ficou habilitado.
    pub fn toggle_project_claude_mcp(&mut self, cwd: &Path, name: &str) -> bool {
        if self.find_project(cwd).is_none() {
            self.add_project(cwd);
        }
        let Some(proj) = self.find_project_mut(cwd) else {
            return true;
        };
        if let Some(pos) = proj.mcp_disabled.iter().position(|n| n == name) {
            proj.mcp_disabled.remove(pos);
            true
        } else {
            proj.mcp_disabled.push(name.to_string());
            false
        }
    }

    /// Alterna um servidor MCP do Antigravity (desabilitado globalmente) para injeção só neste projeto.
    /// Retorna `true` se ficou habilitado no projeto.
    pub fn toggle_project_agy_mcp(&mut self, cwd: &Path, name: &str) -> bool {
        if self.find_project(cwd).is_none() {
            self.add_project(cwd);
        }
        let Some(proj) = self.find_project_mut(cwd) else {
            return false;
        };
        if let Some(pos) = proj.mcp_enabled.iter().position(|n| n == name) {
            proj.mcp_enabled.remove(pos);
            false
        } else {
            proj.mcp_enabled.push(name.to_string());
            true
        }
    }

    /// A sondagem do GitHub está ativa para este projeto?
    pub fn is_github_enabled_for(&self, cwd: &Path) -> bool {
        if !self.github_enabled {
            return false;
        }
        self.find_project(cwd)
            .and_then(|p| p.github)
            .unwrap_or(true)
    }

    /// Alterna a sondagem do GitHub só neste projeto. Retorna `true` se ficou ligada.
    pub fn toggle_project_github(&mut self, cwd: &Path) -> bool {
        if self.find_project(cwd).is_none() {
            self.add_project(cwd);
        }
        let next = !self
            .find_project(cwd)
            .and_then(|p| p.github)
            .unwrap_or(true);
        if let Some(proj) = self.find_project_mut(cwd) {
            proj.github = if next { None } else { Some(false) };
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta_pelo_toml() {
        let mut cfg = Config::default();
        assert!(cfg.add_project(Path::new(r"D:\Documents\GitHub\prumo")));
        assert!(!cfg.add_project(Path::new(r"d:/documents/github/prumo/")));
        cfg.projects[0].collapsed = true;
        Config::toggle(&mut cfg.pinned, "claude:a");
        Config::toggle(&mut cfg.archived, "antigravity:b");
        Config::toggle(&mut cfg.archived, "antigravity:c");
        cfg.codex_binary = Some(PathBuf::from(r"C:\Codex\codex.exe"));
        cfg.codex_permission_mode = "plan".into();
        cfg.codex_model = Some("gpt-6.2-sol".into());
        cfg.codex_effort = Some("low".into());
        cfg.opencode_binary = Some(PathBuf::from("D:/Apps/OpenCode/opencode.exe"));
        cfg.opencode_model = Some("local/modelo".into());
        cfg.opencode_agent = Some("plan".into());
        cfg.opencode_effort = Some("high".into());
        Config::toggle(&mut cfg.archived, "antigravity:b");
        assert_eq!(cfg.archived, ["antigravity:c"]);
        let texto = toml::to_string_pretty(&cfg).unwrap();
        let lido: Config = toml::from_str(&texto).unwrap();
        assert_eq!(lido, cfg);
    }

    #[test]
    fn mover_projeto_congela_a_ordem_exibida() {
        let mut cfg = Config::default();
        for p in ["a", "b", "c"] {
            cfg.add_project(Path::new(p));
        }
        // Exibidos por atividade como c, a, b; sobe o "b" (índice 1 no arquivo).
        cfg.move_project(&[2, 0, 1], 1, -1);
        assert!(cfg.manual_project_order);
        let nomes: Vec<_> = cfg
            .projects
            .iter()
            .map(|p| p.path.display().to_string())
            .collect();
        assert_eq!(nomes, ["c", "b", "a"]);
        // Já manual: índices do arquivo. Desce o "c" (0).
        cfg.move_project(&[0, 1, 2], 0, 1);
        let nomes: Vec<_> = cfg
            .projects
            .iter()
            .map(|p| p.path.display().to_string())
            .collect();
        assert_eq!(nomes, ["b", "c", "a"]);
        // Fora dos limites não faz nada.
        cfg.move_project(&[0, 1, 2], 0, -1);
        assert_eq!(cfg.projects[0].path, Path::new("b"));
    }

    #[test]
    fn arquivo_vazio_usa_padroes() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.last_provider, default_provider());
        assert!(cfg.opencode_binary.is_none());
        assert!(cfg.opencode_model.is_none());
        assert!(cfg.opencode_agent.is_none());
        assert!(cfg.opencode_effort.is_none());
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn compartilhamento_mcp_ligado_por_padrao_respeita_desativacao() {
        assert!(Config::default().mcp_shared);
        let sem_preferencia: Config = toml::from_str("refresh_minutes = 7\n").unwrap();
        assert!(sem_preferencia.mcp_shared);
        let desativado: Config = toml::from_str("mcp_shared = false\n").unwrap();
        assert!(!desativado.mcp_shared);
    }

    #[test]
    fn config_sem_estado_da_sidebar_usa_padroes() {
        let cfg: Config = toml::from_str("refresh_minutes = 7\n").unwrap();
        assert!(cfg.sidebar_visible);
        assert!(!cfg.sidebar_compact);
        assert_eq!(cfg.sidebar_width, None);
    }

    #[test]
    fn estado_da_sidebar_faz_ida_e_volta_no_toml() {
        let cfg = Config {
            sidebar_visible: false,
            sidebar_compact: true,
            sidebar_width: Some(312.5),
            ..Default::default()
        };
        let texto = toml::to_string_pretty(&cfg).unwrap();
        let lido: Config = toml::from_str(&texto).unwrap();
        assert!(!lido.sidebar_visible);
        assert!(lido.sidebar_compact);
        assert_eq!(lido.sidebar_width, Some(312.5));
        assert_eq!(lido, cfg);
    }

    #[test]
    fn overrides_mcp_por_projeto_persistem_no_toml() {
        let mut cfg = Config::default();
        let proj = Path::new(r"C:\Projetos\Atleto");
        assert!(!cfg.toggle_project_claude_mcp(proj, "supabase"));
        assert!(cfg.is_claude_mcp_disabled(Path::new("c:/projetos/atleto/"), "supabase"));
        assert!(cfg.toggle_project_agy_mcp(proj, "supabase-atleto"));
        assert!(cfg.is_agy_mcp_enabled_for_project(proj, "supabase-atleto"));

        let texto = toml::to_string_pretty(&cfg).unwrap();
        let lido: Config = toml::from_str(&texto).unwrap();
        assert_eq!(lido, cfg);

        assert!(cfg.toggle_project_claude_mcp(proj, "supabase"));
        assert!(!cfg.is_claude_mcp_disabled(proj, "supabase"));
        assert!(!cfg.toggle_project_agy_mcp(proj, "supabase-atleto"));
        assert!(!cfg.is_agy_mcp_enabled_for_project(proj, "supabase-atleto"));
    }
}

#[cfg(test)]
mod paineis_tests {
    use super::*;
    use crate::app::panes::{Dir, Layout, SavedPanes};

    fn com_dois_paineis() -> Config {
        let mut config = Config::default();
        config.projects.push(ProjectConfig {
            path: "C:/projeto-exemplo".into(),
            collapsed: false,
            mcp_disabled: Vec::new(),
            mcp_enabled: Vec::new(),
            skills_disabled: Vec::new(),
            github: None,
            agy_account: None,
        });
        config.panes = SavedPanes {
            focus: 1,
            layout: Some(Layout::Split {
                dir: Dir::Row,
                ratio: 0.25,
                a: Box::new(Layout::Leaf(0)),
                b: Box::new(Layout::Leaf(1)),
            }),
            panes: vec![
                crate::app::panes::SavedPane::new(Provider::Claude, "conversa-a"),
                crate::app::panes::SavedPane::new(Provider::Codex, "conversa-b"),
            ],
        };
        config
    }

    #[test]
    fn layout_dos_paineis_faz_ida_e_volta_no_toml() {
        let config = com_dois_paineis();
        let toml = toml::to_string_pretty(&config).expect("grava");
        assert!(toml.contains("[paineis]"), "{toml}");
        let volta: Config = toml::from_str(&toml).expect("lê");
        assert_eq!(volta.panes, config.panes);
        assert_eq!(volta.projects, config.projects);
    }

    #[test]
    fn config_antiga_sem_paineis_continua_lendo() {
        let antigo = "refresh_minutes = 7\n\n[[projeto]]\npath = \"C:/projeto-exemplo\"\n";
        let config: Config = toml::from_str(antigo).expect("lê");
        assert_eq!(config.refresh_minutes, 7);
        assert_eq!(config.panes, SavedPanes::default());
    }

    #[test]
    fn config_padrao_nao_escreve_paineis_vazios_demais() {
        let toml = toml::to_string_pretty(&Config::default()).expect("grava");
        assert!(!toml.contains("painel"), "{toml}");
        let volta: Config = toml::from_str(&toml).expect("lê");
        assert_eq!(volta.panes, SavedPanes::default());
    }
}
