//! Comandos CLI do Claude e do Antigravity e geração de configs por sessão/projeto.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Map, Value, json};

use super::super::{SourceError, probe};
use super::{CodexCli, McpScope, McpServer, McpStatus, McpTransport, parse_claude_mcp_list};
use crate::model::Provider;

/// Timeout padrão para comandos locais de CRUD (`add`, `remove`, `enable`, `disable`).
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
/// Timeout maior para `claude mcp list` (faz health-check nos servidores).
const HEALTH_TIMEOUT: Duration = Duration::from_secs(35);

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

pub(super) fn validate_server_name(name: &str) -> anyhow::Result<()> {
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

/// Conteúdo do `--mcp-config` de uma sessão: os servidores do Claude menos os desligados no
/// projeto, mais os privados da sessão (que vencem um nome repetido).
pub fn claude_session_config(
    servers: &[McpServer],
    disabled: &[String],
    private: &[(String, McpTransport)],
) -> Value {
    let mut val = build_claude_strict_config(servers, disabled);
    if let Some(map) = val["mcpServers"].as_object_mut() {
        for (name, transport) in private {
            map.insert(name.clone(), transport.to_claude_json());
        }
    }
    val
}

/// Grava o arquivo temporário `--mcp-config` para uma sessão do Claude. `private` são servidores
/// só desta sessão (a ponte da orquestração), acrescentados por último.
pub fn write_claude_session_mcp_config(
    session_id: &str,
    servers: &[McpServer],
    disabled: &[String],
    private: &[(String, McpTransport)],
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
    let val = claude_session_config(servers, disabled, private);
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
        Provider::Opencode => Err(super::opencode_unavailable()),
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
        Provider::Opencode => Err(super::opencode_unavailable()),
        Provider::Codex => CodexCli::discover(None)?.remove(name, cwd),
    }
}

// ---------------------------------------------------------------------------
// Codex: o `add` sobrescreve sem avisar, o `remove` de nome inexistente sai com código 0 e o
// `add` HTTP pode ficar preso no login. Por isso a configuração é lida antes e depois.
// ---------------------------------------------------------------------------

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

pub(super) fn add_or_restore(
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
