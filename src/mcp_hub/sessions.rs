//! Como cada agente recebe as instâncias compartilhadas.

use std::path::Path;

use super::{Lease, is_enabled, lease};
use crate::sources::mcp::{self, McpServer, McpTransport};

/// O Codex usa o nome como chave TOML com pontos (`mcp_servers.<nome>.command`).
fn valid_codex_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `-c` que trocam o comando de um MCP do Codex pela ponte para `url`.
pub(crate) fn bridge_args(name: &str, exe: &Path, url: &str) -> [String; 4] {
    let exe = toml::Value::String(exe.to_string_lossy().into_owned());
    let args = toml::Value::Array(vec![
        toml::Value::String("--mcp-bridge".into()),
        toml::Value::String(url.into()),
    ]);
    [
        "-c".into(),
        format!("mcp_servers.{name}.command={exe}"),
        "-c".into(),
        format!("mcp_servers.{name}.args={args}"),
    ]
}

/// Servidores do Codex que podem ir para o hub: stdio, ligados e com nome simples.
pub(crate) fn codex_candidates(servers: &[McpServer]) -> impl Iterator<Item = &McpServer> {
    servers.iter().filter(|s| {
        s.enabled && matches!(s.transport, McpTransport::Stdio { .. }) && valid_codex_name(&s.name)
    })
}

/// Argumentos extras do `codex app-server` de uma conversa e as instâncias que ela segura.
/// Vazio com o hub desligado ou sem config legível: a conversa sobe os MCPs como antes.
pub fn codex_overrides(cwd: &Path) -> (Vec<String>, Vec<Lease>) {
    let mut args = Vec::new();
    let mut leases = Vec::new();
    if !is_enabled() {
        return (args, leases);
    }
    let (Ok(exe), Some(path)) = (std::env::current_exe(), mcp::codex_config_path()) else {
        return (args, leases);
    };
    let Ok(config) = mcp::read_codex_mcp_config(&path) else {
        return (args, leases);
    };
    for server in codex_candidates(&config.servers) {
        if let Some(l) = lease(&server.name, &server.transport, cwd) {
            args.extend(bridge_args(&server.name, &exe, l.url()));
            leases.push(l);
        }
    }
    (args, leases)
}
