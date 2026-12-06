//! Descoberta, gerenciamento via CLI oficial e utilitários de servidores MCP
//! (Claude Code, Antigravity e Codex).
//!
//! Princípios (`docs/mcp.md` e `CLAUDE.md`):
//! - Leitura local sempre em modo somente-leitura (`~/.claude.json`, `<cwd>/.mcp.json`,
//!   `~/.gemini/config/mcp_config.json`, `~/.codex/config.toml` e cache de ferramentas em `~/.gemini/antigravity-cli/mcp/`).
//! - Mutações delegadas aos CLIs oficiais (`claude mcp`, `agy mcp` e `codex mcp`) com
//!   `std::process::Command` e argumentos literais, nunca passando por shell.
//! - Nunca lê nem toca em tokens OAuth dos providers.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{SourceError, codex_bin, probe};
use crate::model::Provider;

/// Timeout padrão para comandos locais de CRUD (`add`, `remove`, `enable`, `disable`).
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
/// Timeout maior para `claude mcp list` (faz health-check nos servidores) e `login`.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(35);
/// Prazo do `add` HTTP no Codex, que com OAuth abre o navegador e espera o login.
const CODEX_LOGIN_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
    Sse {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

impl McpTransport {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
            Self::Sse { .. } => "sse",
        }
    }

    /// Resumo curto para exibir na lista (comando + args ou URL).
    pub fn summary(&self) -> String {
        match self {
            Self::Stdio { command, args, .. } => {
                if args.is_empty() {
                    command.clone()
                } else {
                    format!("{command} {}", args.join(" "))
                }
            }
            Self::Http { url, .. } | Self::Sse { url, .. } => url.clone(),
        }
    }

    /// Converte para o objeto JSON padrão aceito por `claude mcp add-json` e `--mcp-config`.
    pub fn to_claude_json(&self) -> Value {
        match self {
            Self::Stdio { command, args, env } => {
                let mut obj = Map::new();
                obj.insert("type".into(), json!("stdio"));
                obj.insert("command".into(), json!(command));
                if !args.is_empty() {
                    obj.insert("args".into(), json!(args));
                }
                if !env.is_empty() {
                    obj.insert("env".into(), json!(env));
                }
                Value::Object(obj)
            }
            Self::Http { url, headers } => {
                let mut obj = Map::new();
                obj.insert("type".into(), json!("http"));
                obj.insert("url".into(), json!(url));
                if !headers.is_empty() {
                    obj.insert("headers".into(), json!(headers));
                }
                Value::Object(obj)
            }
            Self::Sse { url, headers } => {
                let mut obj = Map::new();
                obj.insert("type".into(), json!("sse"));
                obj.insert("url".into(), json!(url));
                if !headers.is_empty() {
                    obj.insert("headers".into(), json!(headers));
                }
                Value::Object(obj)
            }
        }
    }

    /// Converte para o formato `mcpServers[]` do protocolo ACP (`session/new` e `session/load`).
    /// Validado na Fase 0 (`tests/fixtures/mcp/acp-mcp.ndjson`): `env` é array de `{name, value}`.
    pub fn to_acp_json(&self, name: &str) -> Option<Value> {
        match self {
            Self::Stdio { command, args, env } => {
                let env_list: Vec<Value> = env
                    .iter()
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                Some(json!({
                    "name": name,
                    "command": command,
                    "args": args,
                    "env": env_list,
                }))
            }
            Self::Http { url, headers } => {
                let header_list: Vec<Value> = headers
                    .iter()
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                Some(json!({
                    "type": "http",
                    "name": name,
                    "url": url,
                    "headers": header_list,
                }))
            }
            // `agy` não documenta SSE; evita enviar formato incompatível.
            Self::Sse { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum McpScope {
    /// Global do usuário (`~/.claude.json` raiz ou `~/.gemini/config/mcp_config.json`).
    User,
    /// Específico do projeto, não versionado (`~/.claude.json` → `projects[cwd].mcpServers`).
    Local,
    /// Compartilhado no repositório (`<cwd>/.mcp.json`).
    Project,
}

impl McpScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "Global",
            Self::Local => "Local",
            Self::Project => ".mcp.json",
        }
    }

    pub fn claude_flag(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Local => "local",
            Self::Project => "project",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpStatus {
    Unknown,
    Enabled,
    Disabled,
    Connected,
    Pending,
    PendingApproval,
    NeedsAuth,
    Error(String),
}

impl McpStatus {
    pub fn label(&self) -> &str {
        match self {
            Self::Unknown => "Desconhecido",
            Self::Enabled => "Ativo",
            Self::Disabled => "Desativado",
            Self::Connected => "Conectado",
            Self::Pending => "Conectando",
            Self::PendingApproval => "Aguardando aprovação",
            Self::NeedsAuth => "Precisa autenticar",
            Self::Error(_) => "Erro",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub provider: Provider,
    pub scope: McpScope,
    pub transport: McpTransport,
    pub enabled: bool,
    pub status: McpStatus,
    /// Ferramentas conhecidas/em cache (ex.: `~/.gemini/antigravity-cli/mcp/<nome>/*.json`).
    pub tools: Vec<String>,
    /// Campos da configuração que só o provider de origem entende (hoje, só no Codex): com
    /// algum aqui, o servidor não pode ser copiado para os outros sem perder o sentido.
    pub non_portable: Vec<&'static str>,
}

/// Status ao vivo devolvido pelo `control_response` de `mcp_status` do Claude (`stream-json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveMcpStatus {
    pub name: String,
    pub status: McpStatus,
    pub transport: Option<String>,
    pub scope: Option<String>,
    pub url_host: Option<String>,
}

// ---------------------------------------------------------------------------
// Segredos e formatação
// ---------------------------------------------------------------------------

/// Detecta chaves de `env` ou `headers` que provavelmente guardam segredos.
pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "token",
        "key",
        "secret",
        "auth",
        "pass",
        "bearer",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Mascara os segredos de um comando ou URL para mostrar na lista: o valor depois de uma flag
/// sensível (`--api-key X`), o de `--flag=X`/`CHAVE=X` com nome sensível, e parâmetros de
/// query sensíveis (`?token=X`). O resto fica igual.
pub fn mask_command(summary: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for word in summary.split(' ') {
        if mask_next && !word.is_empty() {
            out.push(mask_secret(word));
            mask_next = false;
            continue;
        }
        if let Some((name, value)) = word.split_once('=')
            && !value.is_empty()
        {
            // `--api-key=X`, `TOKEN=X` ou `https://h/p?token=X&a=b`.
            if let Some((base, query)) = word.split_once('?') {
                let params: Vec<String> = query
                    .split('&')
                    .map(|kv| match kv.split_once('=') {
                        Some((k, v)) if is_sensitive_key(k) => format!("{k}={}", mask_secret(v)),
                        _ => kv.to_string(),
                    })
                    .collect();
                out.push(format!("{base}?{}", params.join("&")));
            } else if is_sensitive_key(name.trim_start_matches('-')) {
                out.push(format!("{name}={}", mask_secret(value)));
            } else {
                out.push(word.to_string());
            }
            continue;
        }
        mask_next = word.starts_with('-') && is_sensitive_key(word.trim_start_matches('-'));
        out.push(word.to_string());
    }
    out.join(" ")
}

/// Mascara um valor sensível para exibição na UI (nunca expõe o segredo inteiro por padrão).
pub fn mask_secret(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••{tail}")
}

/// Reconhece chamadas de ferramentas MCP (Claude e Antigravity) e devolve `(servidor, ferramenta)`.
///
/// Padrões suportados:
/// - Claude: `mcp__<servidor>__<ferramenta>`
/// - ACP direto (validado na Fase 0): `mcp_<servidor>_<ferramenta>`
/// - ACP lazy: `call_mcp_tool` com `args.ServerName` e `args.ToolName`
/// - ACP recursos: `list_resources` / `read_resource` com `args.ServerName`
pub fn format_mcp_tool_name(name: &str, args: Option<&Value>) -> Option<(String, String)> {
    if let Some(rest) = name.strip_prefix("mcp__") {
        if let Some((server, tool)) = rest.rsplit_once("__")
            && !server.is_empty()
            && !tool.is_empty()
        {
            return Some((server.to_string(), tool.to_string()));
        }
        return None;
    }
    if let Some(rest) = name.strip_prefix("mcp_")
        && !rest.starts_with('_')
        && let Some((server, tool)) = rest.split_once('_')
        && !server.is_empty()
        && !tool.is_empty()
    {
        return Some((server.to_string(), tool.to_string()));
    }
    let obj = args.and_then(Value::as_object)?;
    match name {
        "call_mcp_tool" => {
            let server = obj.get("ServerName").and_then(Value::as_str)?;
            let tool = obj.get("ToolName").and_then(Value::as_str)?;
            if !server.is_empty() && !tool.is_empty() {
                return Some((server.to_string(), tool.to_string()));
            }
        }
        "list_resources" | "read_resource" => {
            let server = obj.get("ServerName").and_then(Value::as_str)?;
            if !server.is_empty() {
                return Some((server.to_string(), name.to_string()));
            }
        }
        _ => {}
    }
    None
}

// ---------------------------------------------------------------------------
// Descoberta local (somente leitura)
// ---------------------------------------------------------------------------

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

/// Caminho do `~/.claude.json` (respeitando `CLAUDE_CONFIG_DIR` se lá existir `.claude.json`).
pub fn claude_json_path() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR") {
        let p = PathBuf::from(custom).join(".claude.json");
        if p.exists() {
            return Some(p);
        }
    }
    home_dir().map(|h| h.join(".claude.json"))
}

/// Caminho do `~/.gemini/config/mcp_config.json`.
pub fn agy_mcp_config_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".gemini").join("config").join("mcp_config.json"))
}

/// Caminho do `config.toml` do Codex (respeitando `CODEX_HOME`).
pub fn codex_config_path() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".codex")))
        .map(|dir| dir.join("config.toml"))
}

/// Pastas onde o Antigravity guarda o cache de schemas das ferramentas de cada MCP.
fn agy_mcp_cache_dirs() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    vec![
        home.join(".gemini").join("antigravity-cli").join("mcp"),
        home.join(".gemini").join("antigravity").join("mcp"),
    ]
}

/// Descobre todos os MCPs configurados localmente (os três providers) sem abrir processos.
pub fn discover_all_local(cwd: Option<&Path>) -> Vec<McpServer> {
    let mut out = Vec::new();
    out.extend(discover_claude_local(cwd));
    out.extend(discover_agy_local());
    out.extend(discover_codex_local());
    out.sort_by(|a, b| {
        let rank = |p: Provider| Provider::ALL.iter().position(|x| *x == p);
        rank(a.provider).cmp(&rank(b.provider)).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    out
}

/// Lê servidores MCP do Claude em modo somente-leitura (`~/.claude.json` e `<cwd>/.mcp.json`).
pub fn discover_claude_local(cwd: Option<&Path>) -> Vec<McpServer> {
    let claude_json = claude_json_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let project_mcp_json = cwd
        .map(|d| d.join(".mcp.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());

    parse_claude_local_configs(claude_json.as_ref(), project_mcp_json.as_ref(), cwd)
}

/// Função pura para interpretar `~/.claude.json` e `<cwd>/.mcp.json` (facilita testes).
pub fn parse_claude_local_configs(
    claude_json: Option<&Value>,
    project_mcp_json: Option<&Value>,
    cwd: Option<&Path>,
) -> Vec<McpServer> {
    let mut out = Vec::new();
    let mut enabled_mcpjson: HashSet<String> = HashSet::new();
    let mut disabled_mcpjson: HashSet<String> = HashSet::new();

    if let Some(root) = claude_json {
        // Escopo global (`user`).
        if let Some(servers) = root.get("mcpServers").and_then(Value::as_object) {
            for (name, cfg) in servers {
                if let Some((transport, enabled)) = parse_server_entry(cfg) {
                    out.push(McpServer {
                        name: name.clone(),
                        provider: Provider::Claude,
                        scope: McpScope::User,
                        transport,
                        enabled,
                        status: if enabled {
                            McpStatus::Enabled
                        } else {
                            McpStatus::Disabled
                        },
                        tools: Vec::new(),
                        non_portable: Vec::new(),
                    });
                }
            }
        }

        // Escopo local do projeto (`projects[cwd]`).
        if let Some(dir) = cwd
            && let Some(projects) = root.get("projects").and_then(Value::as_object)
            && let Some(proj) = find_claude_project_entry(projects, dir)
        {
            if let Some(arr) = proj.get("enabledMcpjsonServers").and_then(Value::as_array) {
                for v in arr.iter().filter_map(Value::as_str) {
                    enabled_mcpjson.insert(v.to_string());
                }
            }
            if let Some(arr) = proj.get("disabledMcpjsonServers").and_then(Value::as_array) {
                for v in arr.iter().filter_map(Value::as_str) {
                    disabled_mcpjson.insert(v.to_string());
                }
            }
            if let Some(servers) = proj.get("mcpServers").and_then(Value::as_object) {
                for (name, cfg) in servers {
                    if let Some((transport, enabled)) = parse_server_entry(cfg) {
                        out.push(McpServer {
                            name: name.clone(),
                            provider: Provider::Claude,
                            scope: McpScope::Local,
                            transport,
                            enabled,
                            status: if enabled {
                                McpStatus::Enabled
                            } else {
                                McpStatus::Disabled
                            },
                            tools: Vec::new(),
                            non_portable: Vec::new(),
                        });
                    }
                }
            }
        }
    }

    // Escopo compartilhado do repositório (`<cwd>/.mcp.json`).
    if let Some(proj_json) = project_mcp_json {
        let map = proj_json
            .get("mcpServers")
            .and_then(Value::as_object)
            .or_else(|| proj_json.as_object());
        if let Some(servers) = map {
            for (name, cfg) in servers {
                if let Some((transport, _)) = parse_server_entry(cfg) {
                    let (enabled, status) = if disabled_mcpjson.contains(name) {
                        (false, McpStatus::Disabled)
                    } else if enabled_mcpjson.contains(name) {
                        (true, McpStatus::Enabled)
                    } else {
                        (false, McpStatus::PendingApproval)
                    };
                    out.push(McpServer {
                        name: name.clone(),
                        provider: Provider::Claude,
                        scope: McpScope::Project,
                        transport,
                        enabled,
                        status,
                        tools: Vec::new(),
                        non_portable: Vec::new(),
                    });
                }
            }
        }
    }

    out
}

fn find_claude_project_entry<'a>(
    projects: &'a Map<String, Value>,
    cwd: &Path,
) -> Option<&'a Value> {
    let target = norm_path_key(cwd);
    projects
        .iter()
        .find(|(k, _)| norm_path_key(Path::new(k)) == target)
        .map(|(_, v)| v)
}

fn norm_path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let trimmed = s.trim_end_matches('\\');
    trimmed.to_ascii_lowercase()
}

/// Lê servidores MCP do Antigravity em modo somente-leitura (`~/.gemini/config/mcp_config.json`)
/// e enriquece com o cache de ferramentas em `~/.gemini/antigravity-cli/mcp/<nome>/*.json`.
pub fn discover_agy_local() -> Vec<McpServer> {
    let Some(path) = agy_mcp_config_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let cache_dirs = agy_mcp_cache_dirs();
    let mut servers = parse_agy_mcp_config(&val);
    for s in &mut servers {
        s.tools = read_agy_cached_tools(&cache_dirs, &s.name);
    }
    servers
}

/// Interpreta `~/.gemini/config/mcp_config.json`.
pub fn parse_agy_mcp_config(root: &Value) -> Vec<McpServer> {
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, cfg) in servers {
        if let Some((transport, enabled)) = parse_server_entry(cfg) {
            out.push(McpServer {
                name: name.clone(),
                provider: Provider::Antigravity,
                scope: McpScope::User,
                transport,
                enabled,
                status: if enabled {
                    McpStatus::Enabled
                } else {
                    McpStatus::Disabled
                },
                tools: Vec::new(),
                non_portable: Vec::new(),
            });
        }
    }
    out
}

/// MCPs do Codex para a UI: sem arquivo ou com arquivo inválido, nenhum.
pub fn discover_codex_local() -> Vec<McpServer> {
    codex_config_path()
        .and_then(|path| read_codex_mcp_config(&path).ok())
        .map(|config| config.servers)
        .unwrap_or_default()
}

/// Por que este transporte não pode ser cadastrado no provider.
pub fn unsupported_reason(transport: &McpTransport, target: Provider) -> Option<&'static str> {
    match (transport, target) {
        (McpTransport::Sse { .. }, Provider::Antigravity) => {
            Some("O Antigravity não aceita o transporte `sse`")
        }
        (McpTransport::Sse { .. }, Provider::Codex) => {
            Some("O Codex não aceita o transporte `sse`")
        }
        (McpTransport::Http { headers, .. }, Provider::Codex) if !headers.is_empty() => {
            Some("O `codex mcp add` não aceita headers HTTP")
        }
        _ => None,
    }
}

/// Por que o servidor não pode ser copiado para o provider.
pub fn copy_block_reason(server: &McpServer, target: Provider) -> Option<String> {
    if !server.non_portable.is_empty() {
        return Some(format!(
            "Usa campos que só o Codex entende: {}",
            server.non_portable.join(", ")
        ));
    }
    unsupported_reason(&server.transport, target).map(str::to_string)
}

/// Por que o Prumo não edita este servidor: regravar pelo CLI perderia parte dele.
pub fn edit_block_reason(server: &McpServer) -> Option<&'static str> {
    if server.provider != Provider::Codex {
        None
    } else if !server.enabled {
        Some("Desativado no Codex: regravar o reativaria. Edite o config.toml")
    } else if !server.non_portable.is_empty()
        || unsupported_reason(&server.transport, Provider::Codex).is_some()
    {
        Some("Tem campos que o `codex mcp add` não grava. Edite o config.toml")
    } else {
        None
    }
}

/// MCPs do `config.toml` do Codex.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexMcpConfig {
    pub servers: Vec<McpServer>,
    /// Nomes presentes no arquivo, mas sem `command` nem `url`. Existem para o Codex: não
    /// podem ser tratados como removidos nem sobrescritos.
    pub unreadable: Vec<String>,
}

/// Lê os MCPs do Codex em modo somente-leitura. Arquivo ausente ou inválido é erro, e não uma
/// lista vazia, para a sincronização não confundir falha de leitura com remoção.
pub fn read_codex_mcp_config(path: &Path) -> anyhow::Result<CodexMcpConfig> {
    let text = std::fs::read_to_string(path).with_context(|| format!("ler {}", path.display()))?;
    parse_codex_config(&text)
}

/// Interpreta a tabela `[mcp_servers.<nome>]` do `config.toml` do Codex.
pub fn parse_codex_config(text: &str) -> anyhow::Result<CodexMcpConfig> {
    // Sem repassar o erro do parser: ele cita o trecho do arquivo, que pode ter segredos.
    let root: Value =
        toml::from_str(text).map_err(|_| anyhow::anyhow!("config.toml do Codex inválido"))?;
    let mut out = CodexMcpConfig::default();
    let Some(section) = root.get("mcp_servers") else {
        return Ok(out);
    };
    let Some(servers) = section.as_object() else {
        bail!("`mcp_servers` do Codex não é uma tabela");
    };
    for (name, cfg) in servers {
        let Some((mut transport, enabled)) = parse_server_entry(cfg) else {
            out.unreadable.push(name.clone());
            continue;
        };
        if let McpTransport::Http { headers, .. } = &mut transport {
            *headers = parse_string_map(cfg.get("http_headers"));
        }
        out.servers.push(McpServer {
            name: name.clone(),
            provider: Provider::Codex,
            scope: McpScope::User,
            transport,
            enabled,
            status: if enabled {
                McpStatus::Enabled
            } else {
                McpStatus::Disabled
            },
            tools: Vec::new(),
            non_portable: codex_only_fields(cfg),
        });
    }
    Ok(out)
}

/// Campos do Codex que mudam como o servidor sobe e não existem nos outros providers. Prazos e
/// filtros de ferramentas ficam de fora: são preferências, o servidor funciona sem eles.
fn codex_only_fields(cfg: &Value) -> Vec<&'static str> {
    [
        "bearer_token_env_var",
        "cwd",
        "env_http_headers",
        "env_vars",
        "http_headers_helper",
    ]
    .into_iter()
    .filter(|key| match cfg.get(*key) {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    })
    .collect()
}

fn read_agy_cached_tools(cache_dirs: &[PathBuf], server_name: &str) -> Vec<String> {
    for base in cache_dirs {
        let dir = base.join(server_name);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut tools: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|ext| ext.to_str()) == Some("json") {
                    p.file_stem().and_then(|s| s.to_str()).map(str::to_string)
                } else {
                    None
                }
            })
            .collect();
        if !tools.is_empty() {
            tools.sort();
            return tools;
        }
    }
    Vec::new()
}

/// Interpreta um objeto individual de configuração de servidor MCP (`stdio`, `http` ou `sse`).
/// Devolve `(McpTransport, enabled)`.
pub fn parse_server_entry(v: &Value) -> Option<(McpTransport, bool)> {
    let obj = v.as_object()?;
    let disabled = obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || obj.get("enabled").and_then(Value::as_bool) == Some(false);
    let enabled = !disabled;

    let explicit_type = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);

    if let Some(url) = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let headers = parse_string_map(obj.get("headers"));
        let transport = if explicit_type.as_deref() == Some("sse") {
            McpTransport::Sse {
                url: url.to_string(),
                headers,
            }
        } else {
            McpTransport::Http {
                url: url.to_string(),
                headers,
            }
        };
        return Some((transport, enabled));
    }

    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?
        .to_string();
    let args = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let env = parse_string_map(obj.get("env"));

    Some((McpTransport::Stdio { command, args, env }, enabled))
}

fn parse_string_map(v: Option<&Value>) -> BTreeMap<String, String> {
    let Some(obj) = v.and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => return None,
            };
            Some((k.clone(), s))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Importador de JSON ("Colar JSON" no modal)
// ---------------------------------------------------------------------------

/// Interpreta um JSON colado pelo usuário no formulário de importação.
///
/// Aceita:
/// 1. `{"mcpServers": { "nome": { ... }, ... }}`
/// 2. Objeto único de servidor: `{"command": "...", "args": [...]}` ou `{"url": "..."}`
/// 3. Mapa nome -> servidor: `{"supabase": {"url": "..."}}`
pub fn parse_import_json(text: &str) -> anyhow::Result<Vec<(Option<String>, McpTransport)>> {
    let val: Value = serde_json::from_str(text.trim()).context("JSON inválido")?;
    let Some(obj) = val.as_object() else {
        bail!("O JSON precisa ser um objeto");
    };

    // Caso 1: formato completo `{"mcpServers": { ... }}`.
    if let Some(servers) = obj.get("mcpServers").and_then(Value::as_object) {
        let mut out = Vec::new();
        for (name, entry) in servers {
            let Some((transport, _)) = parse_server_entry(entry) else {
                bail!("Servidor `{name}` sem `command` ou `url` válido");
            };
            out.push((Some(name.clone()), transport));
        }
        if out.is_empty() {
            bail!("Nenhum servidor encontrado em `mcpServers`");
        }
        return Ok(out);
    }

    // Caso 2: objeto único de servidor (`command` ou `url` na raiz).
    if let Some((transport, _)) = parse_server_entry(&val) {
        return Ok(vec![(None, transport)]);
    }

    // Caso 3: mapa direto `{"nome": {"command": ...}}`.
    let mut out = Vec::new();
    for (name, entry) in obj {
        if let Some((transport, _)) = parse_server_entry(entry) {
            out.push((Some(name.clone()), transport));
        }
    }
    if out.is_empty() {
        bail!("Não encontrei `command`, `url` nem `mcpServers` no JSON");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Parsers de saída de CLIs e protocolo ao vivo
// ---------------------------------------------------------------------------

/// Interpreta a resposta do `control_request` `{"subtype": "mcp_status"}` do Claude (`stream-json`).
pub fn parse_claude_mcp_status_response(response: &Value) -> Vec<LiveMcpStatus> {
    let Some(arr) = response.get("mcpServers").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let raw_status = item.get("status").and_then(Value::as_str).unwrap_or("");
            let error_msg = item
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("falha na conexão");
            let status = match raw_status {
                "connected" => McpStatus::Connected,
                "pending" => McpStatus::Pending,
                "disabled" => McpStatus::Disabled,
                "needs-auth" | "needs_auth" => McpStatus::NeedsAuth,
                "failed" | "error" => McpStatus::Error(error_msg.to_string()),
                _ => McpStatus::Unknown,
            };
            Some(LiveMcpStatus {
                name,
                status,
                transport: item
                    .get("transport")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                scope: item
                    .get("scope")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                url_host: item
                    .get("urlHost")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

/// Interpreta a saída textual de `agy mcp list` (`NAME  TYPE  STATUS  COMMAND/URL`).
pub fn parse_agy_mcp_list(text: &str) -> Vec<McpServer> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("NAME") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(kind) = parts.next() else { continue };
        let Some(status_raw) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            continue;
        }
        let enabled = status_raw.eq_ignore_ascii_case("enabled");
        let transport = if kind.eq_ignore_ascii_case("http") {
            McpTransport::Http {
                url: rest.join(" "),
                headers: BTreeMap::new(),
            }
        } else {
            McpTransport::Stdio {
                command: rest[0].to_string(),
                args: rest[1..].iter().map(|s| (*s).to_string()).collect(),
                env: BTreeMap::new(),
            }
        };
        out.push(McpServer {
            name: name.to_string(),
            provider: Provider::Antigravity,
            scope: McpScope::User,
            transport,
            enabled,
            status: if enabled {
                McpStatus::Enabled
            } else {
                McpStatus::Disabled
            },
            tools: Vec::new(),
            non_portable: Vec::new(),
        });
    }
    out
}

/// Interpreta a saída de health-check de `claude mcp list`.
/// Exemplos típicos:
/// - `supabase: https://mcp.supabase.com/mcp (HTTP) - ✓ Connected`
/// - `meu-srv: npx ... - ✗ Failed to connect`
/// - `proj-srv: ... - ⏸ Pending approval`
pub fn parse_claude_mcp_list(text: &str) -> Vec<(String, McpStatus)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Checking ")
            || trimmed.starts_with("No MCP servers")
        {
            continue;
        }
        let Some((name_part, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let name = name_part.trim();
        if name.is_empty() || name.contains(' ') {
            continue;
        }
        let lower = rest.to_ascii_lowercase();
        let status = if lower.contains("connected") && !lower.contains("failed") {
            McpStatus::Connected
        } else if lower.contains("pending approval") {
            McpStatus::PendingApproval
        } else if lower.contains("needs authentication")
            || lower.contains("needs auth")
            || lower.contains("not authenticated")
        {
            McpStatus::NeedsAuth
        } else if lower.contains("disabled") {
            McpStatus::Disabled
        } else if lower.contains("failed") || lower.contains("error") {
            let reason = rest
                .rsplit_once(" - ")
                .map(|(_, r)| r.trim().to_string())
                .unwrap_or_else(|| "Falha ao conectar".into());
            McpStatus::Error(reason)
        } else {
            McpStatus::Unknown
        };
        out.push((name.to_string(), status));
    }
    out
}

// ---------------------------------------------------------------------------
// Geradores de argumentos para os CLIs oficiais
// ---------------------------------------------------------------------------

/// Monta os argumentos de `claude mcp add-json`.
pub fn claude_add_json_args(
    name: &str,
    scope: McpScope,
    transport: &McpTransport,
) -> anyhow::Result<Vec<String>> {
    validate_server_name(name)?;
    let json_str = serde_json::to_string(&transport.to_claude_json())?;
    Ok(vec![
        "mcp".into(),
        "add-json".into(),
        "-s".into(),
        scope.claude_flag().into(),
        name.into(),
        json_str,
    ])
}

/// Monta os argumentos de `claude mcp remove`.
pub fn claude_remove_args(name: &str, scope: McpScope) -> Vec<String> {
    vec![
        "mcp".into(),
        "remove".into(),
        "-s".into(),
        scope.claude_flag().into(),
        name.into(),
    ]
}

/// Monta os argumentos de `agy mcp add`.
/// Regra do CLI do `agy`: flags (`-t`, `-e`, `-H`) precisam vir ANTES de `<name>`.
pub fn agy_add_args(name: &str, transport: &McpTransport) -> anyhow::Result<Vec<String>> {
    validate_server_name(name)?;
    let mut args = vec!["mcp".to_string(), "add".to_string()];
    match transport {
        McpTransport::Stdio {
            command,
            args: cmd_args,
            env,
        } => {
            if command.trim().is_empty() {
                bail!("Informe o comando do servidor stdio");
            }
            args.push("-t".into());
            args.push("stdio".into());
            for (k, v) in env {
                args.push("-e".into());
                args.push(format!("{k}={v}"));
            }
            args.push(name.into());
            if command.starts_with('-') || cmd_args.iter().any(|a| a.starts_with('-')) {
                args.push("--".into());
            }
            args.push(command.clone());
            args.extend(cmd_args.iter().cloned());
        }
        McpTransport::Http { url, headers } => {
            if url.trim().is_empty() {
                bail!("Informe a URL do servidor HTTP");
            }
            args.push("-t".into());
            args.push("http".into());
            for (k, v) in headers {
                args.push("-H".into());
                args.push(format!("{k}: {v}"));
            }
            args.push(name.into());
            args.push(url.clone());
        }
        McpTransport::Sse { .. } => {
            bail!(
                "O Antigravity (`agy mcp add`) aceita apenas transportes `stdio` e `http`. \
                 Altere o transporte para `http` para cadastrar no Antigravity."
            );
        }
    }
    Ok(args)
}

pub fn agy_remove_args(name: &str) -> Vec<String> {
    vec!["mcp".into(), "remove".into(), name.into()]
}

pub fn agy_toggle_args(name: &str, enabled: bool) -> Vec<String> {
    vec![
        "mcp".into(),
        if enabled { "enable" } else { "disable" }.into(),
        name.into(),
    ]
}

fn validate_server_name(name: &str) -> anyhow::Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("Informe um nome para o servidor MCP");
    }
    if trimmed.chars().any(char::is_whitespace) {
        bail!("O nome do servidor MCP não pode conter espaços");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Controle por projeto / sessão (Claude `--strict-mcp-config` e ACP `mcpServers`)
// ---------------------------------------------------------------------------

/// Monta o JSON `{"mcpServers": {...}}` para passar via `--strict-mcp-config --mcp-config <arquivo>`
/// no Claude, filtrando os servidores listados em `disabled`.
pub fn build_claude_strict_config(servers: &[McpServer], disabled: &[String]) -> Value {
    let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
    let mut map = Map::new();
    for s in servers {
        if s.provider != Provider::Claude || !s.enabled {
            continue;
        }
        if disabled_set.contains(s.name.as_str()) {
            continue;
        }
        // Escopos mais específicos (Local/Project) podem sobrescrever User se tiverem o mesmo nome.
        map.insert(s.name.clone(), s.transport.to_claude_json());
    }
    json!({ "mcpServers": Value::Object(map) })
}

/// Pasta temporária para arquivos `--mcp-config` por sessão (`%LOCALAPPDATA%\prumo\mcp`).
pub fn session_mcp_dir() -> PathBuf {
    let dir = directories::BaseDirs::new()
        .map(|b| b.data_local_dir().join("prumo").join("mcp"))
        .unwrap_or_else(|| std::env::temp_dir().join("prumo-mcp"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Grava o arquivo temporário `--mcp-config` para uma sessão do Claude.
pub fn write_claude_session_mcp_config(
    session_id: &str,
    servers: &[McpServer],
    disabled: &[String],
) -> anyhow::Result<PathBuf> {
    let safe_id: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = session_mcp_dir().join(format!("claude-{safe_id}.json"));
    let val = build_claude_strict_config(servers, disabled);
    std::fs::write(&path, serde_json::to_vec_pretty(&val)?)
        .with_context(|| format!("gravar {}", path.display()))?;
    Ok(path)
}

/// Remove o arquivo temporário `--mcp-config` ao encerrar a sessão.
pub fn cleanup_claude_session_mcp_config(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Monta o array `mcpServers` do `session/new` / `session/load` do `agy acp` para servidores
/// do Antigravity que estão desabilitados globalmente mas habilitados apenas neste projeto.
pub fn build_acp_mcp_servers(servers: &[McpServer], enabled_for_project: &[String]) -> Vec<Value> {
    let want: HashSet<&str> = enabled_for_project.iter().map(String::as_str).collect();
    servers
        .iter()
        .filter(|s| {
            s.provider == Provider::Antigravity && !s.enabled && want.contains(s.name.as_str())
        })
        .filter_map(|s| s.transport.to_acp_json(&s.name))
        .collect()
}

// ---------------------------------------------------------------------------
// Operações via CLI (rodar sempre fora da thread da UI!)
// ---------------------------------------------------------------------------

fn run_cli(
    binary: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<String, SourceError> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    probe::run(binary, &refs, cwd, timeout)
}

pub fn add_server(
    provider: Provider,
    name: &str,
    scope: McpScope,
    transport: &McpTransport,
    cwd: &Path,
) -> Result<(), SourceError> {
    match provider {
        Provider::Claude => {
            let args = claude_add_json_args(name, scope, transport)
                .map_err(|e| SourceError::new(e.to_string()))?;
            run_cli("claude", &args, cwd, CLI_TIMEOUT)?;
            Ok(())
        }
        Provider::Antigravity => {
            let args =
                agy_add_args(name, transport).map_err(|e| SourceError::new(e.to_string()))?;
            run_cli("agy", &args, cwd, CLI_TIMEOUT)?;
            Ok(())
        }
        Provider::Codex => CodexCli::discover(None)?
            .add(name, transport, cwd)
            .map(|_| ()),
    }
}

pub fn remove_server(
    provider: Provider,
    name: &str,
    scope: McpScope,
    cwd: &Path,
) -> Result<(), SourceError> {
    match provider {
        Provider::Claude => {
            let args = claude_remove_args(name, scope);
            run_cli("claude", &args, cwd, CLI_TIMEOUT)?;
            Ok(())
        }
        Provider::Antigravity => {
            let args = agy_remove_args(name);
            run_cli("agy", &args, cwd, CLI_TIMEOUT)?;
            Ok(())
        }
        Provider::Codex => CodexCli::discover(None)?.remove(name, cwd),
    }
}

// ---------------------------------------------------------------------------
// Codex: o `add` sobrescreve sem avisar, o `remove` de nome inexistente sai com código 0 e o
// `add` HTTP pode ficar preso no login. Por isso a configuração é lida antes e depois.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexAdd {
    Added,
    /// Gravado, mas o login OAuth não terminou.
    LoginPending,
}

/// O `codex` e o `config.toml` que ele vai alterar.
#[derive(Debug, Clone)]
pub struct CodexCli {
    pub binary: PathBuf,
    pub config: PathBuf,
}

impl CodexCli {
    /// `configured` é o `codex_binary` do `config.toml` do Prumo.
    pub fn discover(configured: Option<&Path>) -> Result<Self, SourceError> {
        let binary = codex_bin::find(configured)
            .ok_or_else(|| SourceError::new("`codex` não encontrado"))?;
        let config =
            codex_config_path().ok_or_else(|| SourceError::new("Pasta do Codex não encontrada"))?;
        Ok(Self { binary, config })
    }

    /// Adiciona um servidor, recusando nome que já existe.
    pub fn add(
        &self,
        name: &str,
        transport: &McpTransport,
        cwd: &Path,
    ) -> Result<CodexAdd, SourceError> {
        let (timeout, on_timeout) = match transport {
            McpTransport::Stdio { .. } => (CLI_TIMEOUT, probe::OnTimeout::KillTree),
            _ => (CODEX_LOGIN_TIMEOUT, probe::OnTimeout::KillProcess),
        };
        codex_add(&self.config, name, transport, false, |args| {
            self.run(args, cwd, timeout, on_timeout)
        })
    }

    /// Regrava um servidor que já existe (o `add` do Codex sobrescreve). Só para edição pedida
    /// pelo usuário; prazos e filtros de ferramentas definidos à mão se perdem.
    pub fn replace(
        &self,
        name: &str,
        transport: &McpTransport,
        cwd: &Path,
    ) -> Result<CodexAdd, SourceError> {
        let (timeout, on_timeout) = match transport {
            McpTransport::Stdio { .. } => (CLI_TIMEOUT, probe::OnTimeout::KillTree),
            _ => (CODEX_LOGIN_TIMEOUT, probe::OnTimeout::KillProcess),
        };
        codex_add(&self.config, name, transport, true, |args| {
            self.run(args, cwd, timeout, on_timeout)
        })
    }

    pub fn remove(&self, name: &str, cwd: &Path) -> Result<(), SourceError> {
        codex_remove(&self.config, name, |args| {
            self.run(args, cwd, CLI_TIMEOUT, probe::OnTimeout::KillTree)
        })
    }

    /// `codex mcp login`, que abre o navegador e espera o login terminar. Só com clique do
    /// usuário. No prazo, encerra o `codex` e deixa o navegador em paz.
    pub fn login(&self, name: &str, cwd: &Path) -> Result<(), SourceError> {
        codex_login(name, |args| {
            if args[1] == "login" {
                self.run(
                    args,
                    cwd,
                    CODEX_LOGIN_TIMEOUT,
                    probe::OnTimeout::KillProcess,
                )
            } else {
                self.run(args, cwd, CLI_TIMEOUT, probe::OnTimeout::KillTree)
            }
        })
    }

    fn run(
        &self,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
        on_timeout: probe::OnTimeout,
    ) -> Result<probe::ProbeOutput, probe::SpawnError> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        // `CODEX_HOME` explícito: o CLI altera o mesmo arquivo que o Prumo relê.
        let envs: Vec<(&str, &std::ffi::OsStr)> = self
            .config
            .parent()
            .map(|dir| ("CODEX_HOME", dir.as_os_str()))
            .into_iter()
            .collect();
        let binary = self.binary.to_string_lossy();
        probe::run_with(&binary, &refs, cwd, &envs, timeout, on_timeout)
    }
}

/// Monta os argumentos de `codex mcp add`.
pub fn codex_add_args(name: &str, transport: &McpTransport) -> anyhow::Result<Vec<String>> {
    validate_codex_name(name)?;
    let mut args = vec!["mcp".to_string(), "add".to_string(), name.to_string()];
    match transport {
        McpTransport::Stdio {
            command,
            args: cmd_args,
            env,
        } => {
            if command.trim().is_empty() {
                bail!("Informe o comando do servidor stdio");
            }
            for (k, v) in env {
                if k.is_empty() || k.contains('=') {
                    bail!("Variável de ambiente com nome inválido");
                }
                args.push("--env".into());
                args.push(format!("{k}={v}"));
            }
            args.push("--".into());
            args.push(command.clone());
            args.extend(cmd_args.iter().cloned());
        }
        McpTransport::Http { url, headers } => {
            if url.trim().is_empty() {
                bail!("Informe a URL do servidor HTTP");
            }
            if !headers.is_empty() {
                bail!("O Codex (`codex mcp add`) não aceita headers HTTP");
            }
            args.push("--url".into());
            args.push(url.clone());
        }
        McpTransport::Sse { .. } => bail!("O Codex não aceita o transporte `sse`"),
    }
    Ok(args)
}

/// Mesma regra de nomes do CLI do Codex.
fn validate_codex_name(name: &str) -> anyhow::Result<()> {
    validate_server_name(name)?;
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_:@/.".contains(c);
    if name.starts_with('-') || !name.chars().all(ok) {
        bail!("No Codex, o nome usa letras sem acento, números e `- _ : @ / .`");
    }
    Ok(())
}

/// Configuração atual, com arquivo ausente valendo como vazia (o `add` o cria). Um arquivo
/// inválido é erro: sem saber o que existe, não dá para escrever.
fn codex_current(config: &Path) -> Result<CodexMcpConfig, SourceError> {
    if !config.exists() {
        return Ok(CodexMcpConfig::default());
    }
    read_codex_mcp_config(config).map_err(|e| SourceError::new(e.to_string()))
}

fn codex_has(config: &CodexMcpConfig, name: &str) -> bool {
    config.servers.iter().any(|s| s.name == name) || config.unreadable.iter().any(|n| n == name)
}

/// Erro de um `codex mcp` que não fez o que devia. A saída vai só para o detalhe.
fn codex_failure(message: &str, run: Result<probe::ProbeOutput, probe::SpawnError>) -> SourceError {
    match run {
        Ok(out) if !out.stderr.trim().is_empty() => SourceError::with_raw(message, out.stderr),
        Ok(out) => SourceError::with_raw(message, out.stdout),
        Err(e) => e.into_source_error("codex"),
    }
}

fn codex_add(
    config: &Path,
    name: &str,
    transport: &McpTransport,
    overwrite: bool,
    run: impl FnOnce(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<CodexAdd, SourceError> {
    let args = codex_add_args(name, transport).map_err(|e| SourceError::new(e.to_string()))?;
    if codex_has(&codex_current(config)?, name) && !overwrite {
        return Err(SourceError::new(format!(
            "O Codex já tem um servidor `{name}`"
        )));
    }
    let result = run(&args);
    let written = codex_current(config)?
        .servers
        .iter()
        .any(|s| s.name == name && s.transport == *transport);
    if !written {
        return Err(codex_failure("O Codex não gravou o servidor", result));
    }
    match result {
        Ok(out) if out.success => Ok(CodexAdd::Added),
        _ if matches!(transport, McpTransport::Http { .. }) => Ok(CodexAdd::LoginPending),
        _ => Ok(CodexAdd::Added),
    }
}

/// O `auth_status` de um servidor na saída de `codex mcp list --json`.
fn codex_auth_status(list: &str, name: &str) -> Option<String> {
    let value: Value = serde_json::from_str(list).ok()?;
    value
        .as_array()?
        .iter()
        .find(|server| server["name"] == name)?["auth_status"]
        .as_str()
        .map(str::to_string)
}

/// Roda o login e confere pelo `auth_status`: o código de saída não basta.
fn codex_login(
    name: &str,
    mut run: impl FnMut(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<(), SourceError> {
    validate_codex_name(name).map_err(|e| SourceError::new(e.to_string()))?;
    let login = run(&["mcp".into(), "login".into(), name.into()]);
    let listed = run(&["mcp".into(), "list".into(), "--json".into()]);
    let status = listed
        .as_ref()
        .ok()
        .and_then(|out| codex_auth_status(&out.stdout, name));
    let succeeded = login.as_ref().is_ok_and(|out| out.success);
    match status.as_deref() {
        // Sem login, mesmo que o comando tenha saído com código 0.
        Some("not_logged_in") => Err(codex_failure("O login no Codex não foi concluído", login)),
        // Já logado: vale mesmo se o `codex` foi encerrado no prazo, depois do login.
        Some(status) if !matches!(status, "unknown" | "unsupported") => Ok(()),
        // Sem como saber pelo status: vale o código de saída.
        _ if succeeded => Ok(()),
        _ => Err(codex_failure("O login no Codex não foi concluído", login)),
    }
}

fn codex_remove(
    config: &Path,
    name: &str,
    run: impl FnOnce(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<(), SourceError> {
    validate_codex_name(name).map_err(|e| SourceError::new(e.to_string()))?;
    if !codex_has(&codex_current(config)?, name) {
        return Err(SourceError::new(format!(
            "O Codex não tem um servidor `{name}`"
        )));
    }
    let result = run(&["mcp".into(), "remove".into(), name.into()]);
    if codex_has(&codex_current(config)?, name) {
        return Err(codex_failure("O Codex não removeu o servidor", result));
    }
    Ok(())
}

/// Edita um servidor do Claude sem trocar nome nem escopo. O `add-json` recusa nome existente,
/// então é remover e adicionar, devolvendo o anterior se o novo não entrar.
pub fn replace_claude_server(
    name: &str,
    scope: McpScope,
    new: &McpTransport,
    old: &McpTransport,
    cwd: &Path,
) -> Result<(), SourceError> {
    claude_add_json_args(name, scope, new).map_err(|e| SourceError::new(e.to_string()))?;
    remove_server(Provider::Claude, name, scope, cwd)?;
    add_or_restore(new, old, |transport| {
        add_server(Provider::Claude, name, scope, transport, cwd)
    })
}

fn add_or_restore(
    new: &McpTransport,
    old: &McpTransport,
    mut add: impl FnMut(&McpTransport) -> Result<(), SourceError>,
) -> Result<(), SourceError> {
    let Err(mut error) = add(new) else {
        return Ok(());
    };
    error.message = match add(old) {
        Ok(()) => format!("{} (o servidor anterior foi mantido)", error.message),
        Err(_) => format!("{} (e o anterior não pôde ser restaurado)", error.message),
    };
    Err(error)
}

pub fn set_agy_enabled(name: &str, enabled: bool, cwd: &Path) -> Result<(), SourceError> {
    let args = agy_toggle_args(name, enabled);
    run_cli("agy", &args, cwd, CLI_TIMEOUT)?;
    Ok(())
}

pub fn check_claude_health(cwd: &Path) -> Result<Vec<(String, McpStatus)>, SourceError> {
    let out = probe::run("claude", &["mcp", "list"], cwd, HEALTH_TIMEOUT)?;
    Ok(parse_claude_mcp_list(&out))
}

pub fn claude_login(name: &str, cwd: &Path) -> Result<String, SourceError> {
    probe::run(
        "claude",
        &["mcp", "login", name],
        cwd,
        Duration::from_secs(120),
    )
}

pub fn claude_logout(name: &str, cwd: &Path) -> Result<(), SourceError> {
    probe::run("claude", &["mcp", "logout", name], cwd, CLI_TIMEOUT)?;
    Ok(())
}

pub fn claude_reset_project_choices(cwd: &Path) -> Result<(), SourceError> {
    probe::run(
        "claude",
        &["mcp", "reset-project-choices"],
        cwd,
        CLI_TIMEOUT,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Testes unitários (com as fixtures reais anonimizadas da Fase 0)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[test]
    fn mascara_segredos_no_comando() {
        assert_eq!(
            mask_command("npx -y @upstash/context7-mcp --api-key ctx7sk-abcdefghij1234"),
            "npx -y @upstash/context7-mcp --api-key ••••1234"
        );
        assert_eq!(
            mask_command("node srv.js --token=abcdefghijkl9999 --port=3000"),
            "node srv.js --token=••••9999 --port=3000"
        );
        assert_eq!(
            mask_command("https://mcp.exemplo.com/sse?apiKey=segredo123456&x=1"),
            "https://mcp.exemplo.com/sse?apiKey=••••3456&x=1"
        );
        assert_eq!(
            mask_command("uvx servidor --verbose"),
            "uvx servidor --verbose"
        );
    }

    use super::*;

    #[test]
    fn parse_fixture_claude_mcp_status() {
        let raw = include_str!("../../tests/fixtures/mcp/claude-mcp-status.json");
        let root: Value = serde_json::from_str(raw).unwrap();

        let default_list = parse_claude_mcp_status_response(&root["default"]["response"]);
        assert_eq!(default_list.len(), 1);
        assert_eq!(default_list[0].name, "supabase");
        assert_eq!(default_list[0].status, McpStatus::Pending);
        assert_eq!(default_list[0].transport.as_deref(), Some("http"));
        assert_eq!(default_list[0].scope.as_deref(), Some("user"));
        assert_eq!(
            default_list[0].url_host.as_deref(),
            Some("mcp.supabase.com")
        );

        let empty_list = parse_claude_mcp_status_response(&root["strict_empty"]["response"]);
        assert!(empty_list.is_empty());
    }

    #[test]
    fn parse_fixture_agy_mcp_list() {
        let raw = include_str!("../../tests/fixtures/mcp/agy-mcp-list.txt");
        let list = parse_agy_mcp_list(raw);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "supabase");
        assert_eq!(list[0].provider, Provider::Antigravity);
        assert!(list[0].enabled);
        assert_eq!(
            list[0].transport,
            McpTransport::Stdio {
                command: "npx.cmd".into(),
                args: vec![
                    "-y".into(),
                    "@supabase/mcp-server-supabase@latest".into(),
                    "--project-ref".into(),
                    "projeto-exemplo-1".into(),
                ],
                env: BTreeMap::new(),
            }
        );
        assert_eq!(list[1].name, "supabase-app");
    }

    #[test]
    fn monta_args_do_codex_add_e_recusa_o_que_ele_nao_aceita() {
        let stdio = McpTransport::Stdio {
            command: "cmd".into(),
            args: vec!["/c".into(), "--flag".into()],
            env: BTreeMap::from([("CHAVE".into(), "valor".into())]),
        };
        assert_eq!(
            codex_add_args("meu.srv", &stdio).unwrap(),
            [
                "mcp",
                "add",
                "meu.srv",
                "--env",
                "CHAVE=valor",
                "--",
                "cmd",
                "/c",
                "--flag"
            ]
        );
        for name in ["", "com espaço", "acentuação", "-flag"] {
            assert!(codex_add_args(name, &stdio).is_err(), "{name}");
        }
        let http = |headers| McpTransport::Http {
            url: "https://example.com/mcp".into(),
            headers,
        };
        assert_eq!(
            codex_add_args("h", &http(BTreeMap::new())).unwrap(),
            ["mcp", "add", "h", "--url", "https://example.com/mcp"]
        );
        let with_header = http(BTreeMap::from([("X".into(), "1".into())]));
        assert!(codex_add_args("h", &with_header).is_err());
        let sse = McpTransport::Sse {
            url: "https://example.com/sse".into(),
            headers: BTreeMap::new(),
        };
        assert!(codex_add_args("s", &sse).is_err());
    }

    /// `config.toml` descartável.
    struct TempConfig(PathBuf);

    impl TempConfig {
        fn new(tag: &str, text: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("prumo-codex-mcp-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(&path, text).unwrap();
            Self(path)
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn exited(success: bool) -> Result<probe::ProbeOutput, probe::SpawnError> {
        Ok(probe::ProbeOutput {
            code: Some(i32::from(!success)),
            success,
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn listed(status: &str) -> Result<probe::ProbeOutput, probe::SpawnError> {
        Ok(probe::ProbeOutput {
            code: Some(0),
            success: true,
            stdout: format!(
                r#"[{{"name": "outro", "auth_status": "unsupported"}},
                    {{"name": "remoto", "auth_status": "{status}"}}]"#
            ),
            stderr: String::new(),
        })
    }

    #[test]
    fn login_do_codex_so_vale_se_o_status_deixa_de_ser_not_logged_in() {
        let run = |login_ok: bool, status: &'static str| {
            codex_login("remoto", move |args| {
                if args[1] == "login" {
                    exited(login_ok)
                } else {
                    listed(status)
                }
            })
        };
        assert!(run(true, "o_auth").is_ok());
        assert!(run(true, "not_logged_in").is_err());
        // O navegador pode ter sido fechado antes do fim: o status é quem decide.
        assert!(run(false, "o_auth").is_ok());
        assert!(run(false, "not_logged_in").is_err());
        assert!(run(false, "unknown").is_err());
        assert_eq!(
            codex_auth_status(&listed("o_auth").unwrap().stdout, "remoto").as_deref(),
            Some("o_auth")
        );
        assert_eq!(codex_auth_status("não é json", "remoto"), None);
        assert_eq!(codex_auth_status("[]", "remoto"), None);
        let invalid = codex_login("-x", |_| panic!("não devia rodar"));
        assert!(invalid.is_err());
    }

    #[test]
    fn codex_nao_escreve_sobre_nome_existente_nem_remove_o_que_nao_existe() {
        let config = TempConfig::new(
            "recusa",
            "[mcp_servers.a]\ncommand = \"cmd\"\n[mcp_servers.b]\nenabled = false",
        );
        let stdio = McpTransport::Stdio {
            command: "outro".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        };
        for name in ["a", "b"] {
            assert!(
                codex_add(&config.0, name, &stdio, false, |_| panic!(
                    "não devia rodar"
                ))
                .is_err()
            );
        }
        assert!(codex_remove(&config.0, "c", |_| panic!("não devia rodar")).is_err());

        std::fs::write(&config.0, "isto não é toml").unwrap();
        assert!(codex_add(&config.0, "c", &stdio, false, |_| panic!("não devia rodar")).is_err());
    }

    #[test]
    fn codex_confirma_o_resultado_pela_releitura() {
        let config = TempConfig::new("releitura", "");
        let stdio = McpTransport::Stdio {
            command: "cmd".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        };
        let http = McpTransport::Http {
            url: "https://example.com/mcp".into(),
            headers: BTreeMap::new(),
        };
        // Código 0 sem gravar é falha.
        assert!(codex_add(&config.0, "a", &stdio, false, |_| exited(true)).is_err());
        assert!(codex_remove_after_noop(&config.0).is_err());

        // Gravado e preso no login: fica pendente, não é erro.
        let pending = codex_add(&config.0, "h", &http, false, |_| {
            std::fs::write(
                &config.0,
                "[mcp_servers.h]\nurl = \"https://example.com/mcp\"",
            )
            .unwrap();
            Err(probe::SpawnError::Timeout(CODEX_LOGIN_TIMEOUT))
        });
        assert_eq!(pending.unwrap(), CodexAdd::LoginPending);
    }

    /// `remove` que sai com código 0 e deixa o servidor lá.
    fn codex_remove_after_noop(config: &Path) -> Result<(), SourceError> {
        std::fs::write(config, "[mcp_servers.x]\ncommand = \"cmd\"").unwrap();
        let result = codex_remove(config, "x", |_| exited(true));
        std::fs::write(config, "").unwrap();
        result
    }

    /// Ciclo com o `codex` instalado, numa pasta temporária:
    /// `cargo test codex_cli_isolado -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn codex_cli_isolado() {
        let temp = TempConfig::new("cli", "");
        let cli = CodexCli {
            binary: codex_bin::find(None).expect("codex instalado"),
            config: temp.0.clone(),
        };
        let cwd = temp.0.parent().unwrap();
        let stdio = McpTransport::Stdio {
            command: "cmd".into(),
            args: vec!["/c".into(), "echo".into(), "com espaço".into()],
            env: BTreeMap::from([("CHAVE".into(), "a=b c".into())]),
        };
        assert_eq!(cli.add("teste", &stdio, cwd).unwrap(), CodexAdd::Added);
        assert_eq!(
            read_codex_mcp_config(&temp.0).unwrap().servers[0].transport,
            stdio
        );
        assert!(cli.add("teste", &stdio, cwd).is_err());
        cli.remove("teste", cwd).unwrap();
        assert!(read_codex_mcp_config(&temp.0).unwrap().servers.is_empty());
        assert!(cli.remove("teste", cwd).is_err());
    }

    #[test]
    fn edicao_no_claude_devolve_o_anterior_quando_o_novo_nao_entra() {
        let server = |command: &str| McpTransport::Stdio {
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        };
        let (new, old) = (server("novo"), server("antigo"));
        let mut added = Vec::new();
        let result = add_or_restore(&new, &old, |t| {
            added.push(t.clone());
            if *t == new {
                Err(SourceError::new("recusado"))
            } else {
                Ok(())
            }
        });
        assert!(result.unwrap_err().message.contains("anterior foi mantido"));
        assert_eq!(added, [new.clone(), old.clone()]);
        assert!(add_or_restore(&new, &old, |_| Ok(())).is_ok());
    }

    #[test]
    fn diz_o_que_nao_da_para_copiar_nem_editar() {
        let raw = include_str!("../../tests/fixtures/mcp/sync-codex-config.toml");
        let config = parse_codex_config(raw).unwrap();
        let get = |name: &str| config.servers.iter().find(|s| s.name == name).unwrap();
        let ok = get("teste-stdio");
        assert!(
            Provider::ALL
                .iter()
                .all(|p| copy_block_reason(ok, *p).is_none())
        );
        assert!(edit_block_reason(ok).is_none());
        assert!(copy_block_reason(get("intocado"), Provider::Claude).is_some());
        assert!(edit_block_reason(get("intocado")).is_some());
        assert!(edit_block_reason(get("desligado")).is_some());

        let sse = McpTransport::Sse {
            url: "https://example.com/sse".into(),
            headers: BTreeMap::new(),
        };
        assert!(unsupported_reason(&sse, Provider::Claude).is_none());
        assert!(unsupported_reason(&sse, Provider::Antigravity).is_some());
        let header = McpTransport::Http {
            url: "https://example.com/mcp".into(),
            headers: BTreeMap::from([("X".into(), "1".into())]),
        };
        assert!(unsupported_reason(&header, Provider::Antigravity).is_none());
        assert!(unsupported_reason(&header, Provider::Codex).is_some());
    }

    #[test]
    fn le_fixture_do_config_do_codex() {
        let raw = include_str!("../../tests/fixtures/mcp/sync-codex-config.toml");
        let config = parse_codex_config(raw).unwrap();
        assert!(config.unreadable.is_empty());
        let get = |name: &str| config.servers.iter().find(|s| s.name == name).unwrap();
        assert_eq!(config.servers.len(), 5);
        assert!(config.servers.iter().all(|s| s.provider == Provider::Codex));

        let stdio = get("teste-stdio");
        assert_eq!(
            stdio.transport,
            McpTransport::Stdio {
                command: "cmd".into(),
                args: vec!["/c".into(), "echo".into(), "um".into()],
                env: BTreeMap::from([("CHAVE".into(), "valor".into())]),
            }
        );
        assert!(stdio.enabled && stdio.non_portable.is_empty());

        // Prazos próprios não impedem a cópia; `env_vars` impede.
        assert_eq!(get("intocado").non_portable, ["env_vars"]);
        let off = get("desligado");
        assert!(!off.enabled && off.non_portable.is_empty());
        assert_eq!(off.status, McpStatus::Disabled);

        let http = get("com-header");
        assert_eq!(
            http.transport,
            McpTransport::Http {
                url: "https://example.com/mcp".into(),
                headers: BTreeMap::from([("X-Teste".into(), "abc".into())]),
            }
        );
        assert_eq!(http.non_portable, ["bearer_token_env_var"]);
    }

    #[test]
    fn config_do_codex_separa_falha_de_leitura_de_lista_vazia() {
        assert_eq!(
            parse_codex_config("model = \"x\"").unwrap(),
            CodexMcpConfig::default()
        );
        let parcial = parse_codex_config("[mcp_servers.so-ligado]\nenabled = false").unwrap();
        assert!(parcial.servers.is_empty());
        assert_eq!(parcial.unreadable, ["so-ligado"]);

        let erro =
            parse_codex_config("[mcp_servers.a]\nenv = { TOKEN = \"segredo-abc").unwrap_err();
        assert!(!format!("{erro:#}").contains("segredo-abc"));
        assert!(parse_codex_config("mcp_servers = 1").is_err());
        assert!(read_codex_mcp_config(Path::new("nao-existe/config.toml")).is_err());
    }

    /// Confere o leitor com o `config.toml` desta máquina, sem mostrar valores:
    /// `cargo test codex_mcp_real -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn codex_mcp_real() {
        let config = read_codex_mcp_config(&codex_config_path().unwrap()).unwrap();
        for s in &config.servers {
            println!(
                "{} | {} | ativo: {} | só do Codex: {:?}",
                s.name,
                s.transport.kind_label(),
                s.enabled,
                s.non_portable
            );
        }
        println!("sem command/url: {:?}", config.unreadable);
    }

    #[test]
    fn parse_fixture_agy_mcp_config() {
        let raw = include_str!("../../tests/fixtures/mcp/agy-mcp-config.json");
        let val: Value = serde_json::from_str(raw).unwrap();
        let list = parse_agy_mcp_config(&val);
        assert_eq!(list.len(), 2);
        let supa = list.iter().find(|s| s.name == "supabase").unwrap();
        assert!(supa.enabled);
        match &supa.transport {
            McpTransport::Stdio { command, args, env } => {
                assert_eq!(command, "npx.cmd");
                assert_eq!(args.len(), 4);
                assert_eq!(
                    env.get("SUPABASE_ACCESS_TOKEN").map(String::as_str),
                    Some("token-exemplo")
                );
            }
            other => panic!("esperava stdio, veio {other:?}"),
        }
    }

    #[test]
    fn descobre_escopos_claude_local_e_mcpjson() {
        let claude_json = json!({
            "mcpServers": {
                "global-http": { "type": "http", "url": "https://example.com/mcp" }
            },
            "projects": {
                "C:\\Projetos\\MeuApp": {
                    "mcpServers": {
                        "local-stdio": { "command": "node", "args": ["server.js"] }
                    },
                    "enabledMcpjsonServers": ["aprovado"],
                    "disabledMcpjsonServers": ["desligado"]
                }
            }
        });
        let proj_mcp = json!({
            "mcpServers": {
                "aprovado": { "command": "npx", "args": ["-y", "srv-a"] },
                "desligado": { "command": "npx", "args": ["-y", "srv-b"] },
                "novo": { "command": "npx", "args": ["-y", "srv-c"] }
            }
        });
        // Case-insensitive + barra invertida vs barra normal no Windows.
        let list = parse_claude_local_configs(
            Some(&claude_json),
            Some(&proj_mcp),
            Some(Path::new("c:/projetos/meuapp/")),
        );
        assert_eq!(list.len(), 5);
        let find = |n: &str| list.iter().find(|s| s.name == n).unwrap();
        assert_eq!(find("global-http").scope, McpScope::User);
        assert_eq!(find("local-stdio").scope, McpScope::Local);
        assert_eq!(find("aprovado").status, McpStatus::Enabled);
        assert!(find("aprovado").enabled);
        assert_eq!(find("desligado").status, McpStatus::Disabled);
        assert!(!find("desligado").enabled);
        assert_eq!(find("novo").status, McpStatus::PendingApproval);
        assert!(!find("novo").enabled);
    }

    #[test]
    fn importa_json_em_tres_formatos() {
        // 1. Envelope mcpServers
        let r1 = parse_import_json(
            r#"{"mcpServers":{"supa":{"command":"npx","args":["-y","pkg"],"env":{"TOKEN":"123"}}}}"#,
        )
        .unwrap();
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].0.as_deref(), Some("supa"));

        // 2. Objeto único
        let r2 = parse_import_json(r#"{"type":"http","url":"https://mcp.exemplo.dev"}"#).unwrap();
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].0, None);
        assert_eq!(r2[0].1.kind_label(), "http");

        // 3. Mapa direto nome -> servidor
        let r3 = parse_import_json(r#"{"sentry":{"url":"https://mcp.sentry.dev/mcp"}}"#).unwrap();
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0].0.as_deref(), Some("sentry"));
    }

    #[test]
    fn mascara_segredos_corretamente() {
        assert!(is_sensitive_key("SUPABASE_ACCESS_TOKEN"));
        assert!(is_sensitive_key("Authorization"));
        assert!(is_sensitive_key("X-Api-Key"));
        assert!(!is_sensitive_key("NODE_ENV"));

        assert_eq!(mask_secret(""), "");
        assert_eq!(mask_secret("curto"), "••••");
        assert_eq!(mask_secret("sbp_1234567890abcd"), "••••abcd");
    }

    #[test]
    fn formata_nomes_de_ferramentas_mcp_claude_e_acp() {
        assert_eq!(
            format_mcp_tool_name("mcp__supabase__execute_sql", None),
            Some(("supabase".into(), "execute_sql".into()))
        );
        // Captura real da Fase 0 (`tests/fixtures/mcp/acp-mcp.ndjson`).
        assert_eq!(
            format_mcp_tool_name("mcp_prumo-teste_ping", None),
            Some(("prumo-teste".into(), "ping".into()))
        );
        let lazy_args = json!({ "ServerName": "supabase", "ToolName": "list_tables" });
        assert_eq!(
            format_mcp_tool_name("call_mcp_tool", Some(&lazy_args)),
            Some(("supabase".into(), "list_tables".into()))
        );
        assert_eq!(format_mcp_tool_name("Bash", None), None);
    }

    #[test]
    fn monta_args_cli_claude_e_agy() {
        let mut env = BTreeMap::new();
        env.insert("API_KEY".into(), "segredo".into());
        let stdio = McpTransport::Stdio {
            command: "npx.cmd".into(),
            args: vec!["-y".into(), "@pkg/mcp".into()],
            env,
        };
        let agy = agy_add_args("meu-mcp", &stdio).unwrap();
        // Flags do agy precisam vir antes de <name>, e `--` antes do comando quando há `-y`.
        assert_eq!(
            agy,
            vec![
                "mcp",
                "add",
                "-t",
                "stdio",
                "-e",
                "API_KEY=segredo",
                "meu-mcp",
                "--",
                "npx.cmd",
                "-y",
                "@pkg/mcp"
            ]
        );

        let sse = McpTransport::Sse {
            url: "https://ex.com/sse".into(),
            headers: BTreeMap::new(),
        };
        assert!(agy_add_args("srv", &sse).is_err());

        let claude = claude_add_json_args("srv", McpScope::Project, &sse).unwrap();
        assert_eq!(claude[..5], ["mcp", "add-json", "-s", "project", "srv"]);
        let parsed: Value = serde_json::from_str(&claude[5]).unwrap();
        assert_eq!(parsed["type"], "sse");
    }

    #[test]
    fn gera_configs_por_projeto_claude_e_acp() {
        let mut env = BTreeMap::new();
        env.insert("TOKEN".into(), "abc".into());
        let servers = vec![
            McpServer {
                name: "supa".into(),
                provider: Provider::Claude,
                scope: McpScope::User,
                transport: McpTransport::Http {
                    url: "https://mcp.supabase.com/mcp".into(),
                    headers: BTreeMap::new(),
                },
                enabled: true,
                status: McpStatus::Enabled,
                tools: Vec::new(),
                non_portable: Vec::new(),
            },
            McpServer {
                name: "outro".into(),
                provider: Provider::Claude,
                scope: McpScope::User,
                transport: McpTransport::Http {
                    url: "https://outro.dev/mcp".into(),
                    headers: BTreeMap::new(),
                },
                enabled: true,
                status: McpStatus::Enabled,
                tools: Vec::new(),
                non_portable: Vec::new(),
            },
            McpServer {
                name: "supa-app".into(),
                provider: Provider::Antigravity,
                scope: McpScope::User,
                transport: McpTransport::Stdio {
                    command: "npx.cmd".into(),
                    args: vec!["-y".into(), "srv".into()],
                    env,
                },
                enabled: false,
                status: McpStatus::Disabled,
                tools: Vec::new(),
                non_portable: Vec::new(),
            },
        ];

        // Claude: exclui `outro`.
        let claude_cfg = build_claude_strict_config(&servers, &["outro".into()]);
        let map = claude_cfg["mcpServers"].as_object().unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("supa"));

        // ACP: injeta `supa-app` (desabilitado globalmente, mas pedido no projeto).
        let acp_list = build_acp_mcp_servers(&servers, &["supa-app".into()]);
        assert_eq!(acp_list.len(), 1);
        assert_eq!(acp_list[0]["name"], "supa-app");
        assert_eq!(acp_list[0]["env"][0]["name"], "TOKEN");
        assert_eq!(acp_list[0]["env"][0]["value"], "abc");
    }

    #[test]
    fn parse_saida_claude_mcp_list() {
        let sample = "\
Checking MCP server health...

supabase: https://mcp.supabase.com/mcp (HTTP) - ✓ Connected
local-srv: node srv.js - ✗ Failed to connect
proj-srv: npx srv - ⏸ Pending approval
oauth-srv: https://api.dev/mcp - Needs authentication
";
        let res = parse_claude_mcp_list(sample);
        assert_eq!(res.len(), 4);
        assert_eq!(res[0], ("supabase".into(), McpStatus::Connected));
        assert!(matches!(res[1].1, McpStatus::Error(_)));
        assert_eq!(res[2], ("proj-srv".into(), McpStatus::PendingApproval));
        assert_eq!(res[3], ("oauth-srv".into(), McpStatus::NeedsAuth));
    }
}
