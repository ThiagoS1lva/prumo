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

mod cli;
mod codex;
mod discover;
mod node_direct;
pub mod opencode;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::i18n::Language;
use crate::model::Provider;

pub use cli::{
    add_server, agy_add_args, agy_remove_args, agy_toggle_args, build_acp_mcp_servers,
    check_claude_health, claude_add_json_args, claude_login, claude_logout, claude_remove_args,
    cleanup_claude_session_mcp_config, remove_server, replace_claude_server, session_mcp_dir,
    set_agy_enabled, write_claude_session_mcp_config,
};
pub use codex::{CodexAdd, CodexCli};
pub use discover::{
    CodexMcpConfig, agy_mcp_config_path, claude_json_path, codex_config_path, discover_agy_local,
    discover_all_local, discover_claude_local, parse_agy_mcp_config, parse_claude_local_configs,
    parse_claude_mcp_list, parse_claude_mcp_status_response, parse_import_json,
    read_codex_mcp_config,
};
pub use node_direct::{
    is_enabled as node_direct_enabled, ready_global_root as node_global_root, resolve_node_direct,
    session_servers as session_mcp_servers, set_enabled as set_node_direct_enabled,
};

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
        self.label_for(Language::PtBr)
    }

    pub fn label_for(self, lang: Language) -> &'static str {
        match self {
            Self::User => lang.t("Global", "Global"),
            Self::Local => lang.t("Local", "Local"),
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
        self.label_for(Language::PtBr)
    }

    pub fn label_for(&self, lang: Language) -> &'static str {
        match self {
            Self::Unknown => lang.t("Desconhecido", "Unknown"),
            Self::Enabled => lang.t("Ativo", "Enabled"),
            Self::Disabled => lang.t("Desativado", "Disabled"),
            Self::Connected => lang.t("Conectado", "Connected"),
            Self::Pending => lang.t("Conectando", "Connecting"),
            Self::PendingApproval => lang.t("Aguardando aprovação", "Pending approval"),
            Self::NeedsAuth => lang.t("Precisa autenticar", "Needs authentication"),
            Self::Error(_) => lang.t("Erro", "Error"),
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

/// Servidores do `mcp_status` que pedem um login que o Prumo consegue disparar. Os conectores
/// do claude.ai se autorizam no site, e avisar deles incomodaria em toda conversa.
pub fn needs_login(list: &[LiveMcpStatus]) -> Vec<String> {
    list.iter()
        .filter(|s| s.status == McpStatus::NeedsAuth && !s.name.starts_with("claude.ai "))
        .map(|s| s.name.clone())
        .collect()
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

/// Por que este transporte não pode ser cadastrado no provider.
pub fn unsupported_reason(transport: &McpTransport, target: Provider) -> Option<&'static str> {
    unsupported_reason_for(transport, target, Language::PtBr)
}

/// Por que este transporte não pode ser cadastrado no provider, no idioma pedido.
pub fn unsupported_reason_for(
    transport: &McpTransport,
    target: Provider,
    lang: Language,
) -> Option<&'static str> {
    match (transport, target) {
        (McpTransport::Sse { .. }, Provider::Opencode) => Some(lang.t(
            "O OpenCode não aceita o transporte `sse`",
            "OpenCode does not support the `sse` transport",
        )),
        (McpTransport::Sse { .. }, Provider::Antigravity) => Some(lang.t(
            "O Antigravity não aceita o transporte `sse`",
            "Antigravity does not support the `sse` transport",
        )),
        (McpTransport::Sse { .. }, Provider::Codex) => Some(lang.t(
            "O Codex não aceita o transporte `sse`",
            "Codex does not support the `sse` transport",
        )),
        (McpTransport::Http { headers, .. }, Provider::Codex) if !headers.is_empty() => {
            Some(lang.t(
                "O `codex mcp add` não aceita headers HTTP",
                "`codex mcp add` does not support HTTP headers",
            ))
        }
        _ => None,
    }
}

/// Por que o servidor não pode ser copiado para o provider.
pub fn copy_block_reason(server: &McpServer, target: Provider) -> Option<String> {
    copy_block_reason_for(server, target, Language::PtBr)
}

/// Por que o servidor não pode ser copiado para o provider, no idioma pedido.
pub fn copy_block_reason_for(
    server: &McpServer,
    target: Provider,
    lang: Language,
) -> Option<String> {
    if !server.non_portable.is_empty() {
        let fields = server.non_portable.join(", ");
        let owner = server.provider.label();
        return Some(match lang {
            Language::PtBr => format!("Usa campos que só o {owner} entende: {fields}"),
            Language::En => format!("Uses fields only {owner} understands: {fields}"),
        });
    }
    unsupported_reason_for(&server.transport, target, lang).map(str::to_string)
}

/// Por que o Prumo não edita este servidor: regravar pelo CLI perderia parte dele.
pub fn edit_block_reason(server: &McpServer) -> Option<&'static str> {
    edit_block_reason_for(server, Language::PtBr)
}

/// Por que o Prumo não edita este servidor, no idioma pedido.
pub fn edit_block_reason_for(server: &McpServer, lang: Language) -> Option<&'static str> {
    if server.provider == Provider::Opencode {
        (!server.non_portable.is_empty()).then(|| {
            lang.t(
                "Tem campos que o Prumo não grava. Edite o opencode.jsonc",
                "Contains fields that Prumo does not write. Edit opencode.jsonc",
            )
        })
    } else if server.provider != Provider::Codex {
        None
    } else if !server.enabled {
        Some(lang.t(
            "Desativado no Codex: regravar o reativaria. Edite o config.toml",
            "Disabled in Codex: saving would re-enable it. Edit config.toml",
        ))
    } else if !server.non_portable.is_empty()
        || unsupported_reason(&server.transport, Provider::Codex).is_some()
    {
        Some(lang.t(
            "Tem campos que o `codex mcp add` não grava. Edite o config.toml",
            "Contains fields that `codex mcp add` does not write. Edit config.toml",
        ))
    } else {
        None
    }
}

pub(crate) fn opencode_unavailable() -> crate::sources::SourceError {
    crate::sources::SourceError::new("MCPs do OpenCode indisponíveis")
}
