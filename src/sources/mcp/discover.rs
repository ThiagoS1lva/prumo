//! Descoberta e parsing de configurações locais de MCPs (Claude, Antigravity e Codex).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Map, Value};

use crate::model::Provider;

use super::{LiveMcpStatus, McpScope, McpServer, McpStatus, McpTransport};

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

/// Descobre todos os MCPs configurados localmente (os quatro providers) sem abrir processos.
pub fn discover_all_local(cwd: Option<&Path>) -> Vec<McpServer> {
    let mut out = Vec::new();
    out.extend(discover_claude_local(cwd));
    out.extend(discover_agy_local());
    out.extend(discover_codex_local());
    out.extend(super::opencode::discover(
        super::opencode::global_dir().as_deref(),
        cwd,
    ));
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
