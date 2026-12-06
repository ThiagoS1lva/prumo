//! Testa um servidor MCP pela configuração (`docs/mcp-conectar.md`): inicia o processo, ou chama
//! a URL pelo `curl`, faz `initialize` e `tools/list` e encerra. Não grava em nada.
//!
//! Tudo aqui bloqueia: rodar fora da thread da UI.

mod diagnose;
mod http;
mod stdio;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::mcp::{self, McpServer, McpTransport};

use diagnose::{diagnose, is_npm, prepare, reach, registry_host};
pub use http::probe_http;
pub use stdio::{initialize_message, probe_stdio, tools_message};

/// Cabe o primeiro download de um `npx`.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// Depois do `initialize`, quanto esperar pela lista de ferramentas.
pub(super) const TOOLS_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const TICK: Duration = Duration::from_millis(100);
pub(super) const PROTOCOL: &str = "2025-06-18";
/// Linhas da saída de erro guardadas para explicar a falha.
pub(super) const TAIL_LINES: usize = 40;
pub(super) const MAX_TOOL_PAGES: usize = 20;
/// Linhas do erro mostradas na página, e o tamanho de cada uma.
pub(super) const SHOWN_LINES: usize = 6;
pub(super) const SHOWN_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeResult {
    /// `None` quando conectou, mas a lista de ferramentas não veio.
    Connected {
        tools: Option<usize>,
    },
    Failed(Failure),
    /// O servidor HTTP respondeu 401 ou 403. O Prumo não usa o login do provider.
    NeedsLogin,
    /// Depende de algo que só o provider resolve.
    NotTested(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    /// Últimas linhas da saída de erro.
    pub output: Vec<String>,
    /// A causa provável, quando dá para apontar uma.
    pub hint: Option<Hint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    /// O `npm` não chegou ao registro deste host.
    NpmUnreachable(String),
    /// O host responde por IPv4 e não por IPv6.
    Ipv6Broken(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    NotFound(String),
    Spawn(String),
    Exited(Option<i32>),
    Timeout(Duration),
    /// Respondeu ao `initialize` com um erro.
    Refused(String),
    InvalidUrl,
    /// O `curl` não chegou ao servidor.
    Unreachable(String),
    Redirect(u16),
    Http(u16),
    /// Respondeu, mas não como um servidor MCP.
    NotMcp,
}

pub(super) fn failed(reason: Reason, output: Vec<String>) -> ProbeResult {
    ProbeResult::Failed(Failure {
        reason,
        output,
        hint: None,
    })
}

/// Testa um servidor como ele está configurado, com a falha explicada e sem segredos.
pub fn test_server(server: &McpServer, cwd: &Path, cancel: &AtomicBool) -> ProbeResult {
    let lookup = |name: &str| std::env::var(name).ok();
    let transport = match prepare(server, &lookup) {
        Ok(transport) => transport,
        Err(reason) => return ProbeResult::NotTested(reason),
    };
    let result = match &transport {
        McpTransport::Stdio { command, args, env } => {
            let mut env = env.clone();
            let npm = is_npm(command, args);
            // Sem isso o `npm` fica calado enquanto não alcança o registro.
            if npm
                && lookup("npm_config_loglevel").is_none()
                && !env.contains_key("npm_config_loglevel")
            {
                env.insert("npm_config_loglevel".into(), "http".into());
            }
            let result = probe_stdio(command, args, &env, cwd, TIMEOUT, cancel);
            match result {
                ProbeResult::Failed(failure) if npm => {
                    let host = registry_host(&env, &lookup);
                    ProbeResult::Failed(diagnose(failure, &host, reach))
                }
                other => other,
            }
        }
        McpTransport::Http { url, headers } => probe_http(url, headers, TIMEOUT, cancel),
        McpTransport::Sse { .. } => ProbeResult::NotTested("SSE ainda não é testado".into()),
    };
    match result {
        ProbeResult::Failed(mut failure) => {
            let secrets = secrets(&transport);
            failure.output = shown_output(&failure.output, &secrets);
            if let Reason::Refused(message) | Reason::Spawn(message) = &mut failure.reason {
                *message = mask_line(message, &secrets);
            }
            ProbeResult::Failed(failure)
        }
        other => other,
    }
}

/// Os valores que não podem aparecer na tela: `env`, headers e argumentos sensíveis.
pub(super) fn secrets(transport: &McpTransport) -> Vec<String> {
    let mut out = Vec::new();
    match transport {
        McpTransport::Stdio { args, env, .. } => {
            out.extend(env.values().cloned());
            let mut after_flag = false;
            for arg in args {
                if after_flag {
                    out.push(arg.clone());
                }
                after_flag = arg.starts_with('-')
                    && !arg.contains('=')
                    && mcp::is_sensitive_key(arg.trim_start_matches('-'));
                assigned_secrets(arg, &mut out);
            }
        }
        McpTransport::Http { url, headers } | McpTransport::Sse { url, headers } => {
            for value in headers.values() {
                out.push(value.clone());
                // "Bearer xyz": o erro pode repetir só a chave.
                out.extend(value.split_once(' ').map(|(_, token)| token.to_string()));
            }
            assigned_secrets(url, &mut out);
        }
    }
    out.retain(|v| v.len() >= 4 && !matches!(v.as_str(), "true" | "false" | "null"));
    // Os maiores primeiro, para um pedaço não sobrar depois de trocar outro.
    out.sort_by_key(|v| std::cmp::Reverse(v.len()));
    out.dedup();
    out
}

/// `--chave=X`, `CHAVE=X` e `?token=X` com nome sensível.
fn assigned_secrets(text: &str, out: &mut Vec<String>) {
    for part in text.split(['?', '&', ' ']) {
        if let Some((name, value)) = part.split_once('=')
            && mcp::is_sensitive_key(name.trim_start_matches('-'))
        {
            out.push(value.to_string());
        }
    }
}

fn mask_line(line: &str, secrets: &[String]) -> String {
    let mut line = line.to_string();
    for secret in secrets {
        line = line.replace(secret.as_str(), "••••");
    }
    mcp::mask_command(&line)
}

/// As últimas linhas, mascaradas antes de cortar.
pub(super) fn shown_output(output: &[String], secrets: &[String]) -> Vec<String> {
    let start = output.len().saturating_sub(SHOWN_LINES);
    output[start..]
        .iter()
        .map(|line| {
            let line = mask_line(line, secrets);
            match line.char_indices().nth(SHOWN_CHARS) {
                Some((end, _)) => format!("{}…", &line[..end]),
                None => line,
            }
        })
        .collect()
}

/// A falha em uma frase.
pub fn describe(failure: &Failure) -> String {
    match &failure.hint {
        Some(Hint::Ipv6Broken(host)) => {
            return format!(
                "O IPv6 desta máquina não alcança {host}, só o IPv4. O Node pode ficar esperando \
                 por ele."
            );
        }
        Some(Hint::NpmUnreachable(host)) => {
            return format!("O npm não alcançou {host}. Confira a rede ou o proxy.");
        }
        None => {}
    }
    match &failure.reason {
        Reason::NotFound(command) => format!("`{command}` não foi encontrado no PATH."),
        Reason::Spawn(message) => format!("Não foi possível iniciar: {message}"),
        Reason::Exited(Some(code)) => format!("Encerrou antes de responder (código {code})."),
        Reason::Exited(None) => "Encerrou antes de responder.".into(),
        Reason::Timeout(t) => format!("Não respondeu em {} s.", t.as_secs()),
        Reason::Refused(message) => format!("Recusou a conexão: {message}"),
        Reason::InvalidUrl => "A URL não é um endereço http ou https válido.".into(),
        Reason::Unreachable(why) => why.clone(),
        Reason::Redirect(status) => {
            format!("Redireciona para outro endereço (HTTP {status}). Atualize a URL.")
        }
        Reason::Http(status) => format!("O servidor respondeu com erro (HTTP {status})."),
        Reason::NotMcp => "Respondeu, mas não como um servidor MCP.".into(),
    }
}
