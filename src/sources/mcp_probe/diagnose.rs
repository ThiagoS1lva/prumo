//! Preparação de variáveis de ambiente do comando e diagnóstico de falhas de rede/npm/IPv6.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use super::super::mcp::{McpServer, McpTransport};
use super::{Failure, Hint, Reason};
use crate::model::Provider;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const NPM_REGISTRY: &str = "registry.npmjs.org";
const NETWORK_ERRORS: [&str; 6] = [
    "ETIMEDOUT",
    "ENOTFOUND",
    "EAI_AGAIN",
    "ECONNRESET",
    "ENETUNREACH",
    "ECONNREFUSED",
];

/// A configuração pronta para testar, ou por que o Prumo não consegue reproduzi-la.
pub(super) fn prepare(
    server: &McpServer,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<McpTransport, String> {
    if let Some(field) = server.non_portable.iter().find(|f| **f != "env_vars") {
        return Err(format!("Usa `{field}`, que só o Codex resolve"));
    }
    if server.provider != Provider::Claude {
        return Ok(server.transport.clone());
    }
    // Só o Claude troca `${VAR}` na configuração.
    let text = |value: &str| expand(value, lookup);
    let map = |values: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>, String> {
        values
            .iter()
            .map(|(k, v)| Ok((k.clone(), text(v)?)))
            .collect()
    };
    Ok(match &server.transport {
        McpTransport::Stdio { command, args, env } => McpTransport::Stdio {
            command: text(command)?,
            args: args.iter().map(|a| text(a)).collect::<Result<_, _>>()?,
            env: map(env)?,
        },
        McpTransport::Http { url, headers } => McpTransport::Http {
            url: text(url)?,
            headers: map(headers)?,
        },
        McpTransport::Sse { url, headers } => McpTransport::Sse {
            url: text(url)?,
            headers: map(headers)?,
        },
    })
}

/// `${VAR}` e `${VAR:-padrão}`.
pub(super) fn expand(
    value: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        let Some(length) = rest[start + 2..].find('}') else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + length];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        let found = lookup(name)
            .or_else(|| default.map(str::to_string))
            .ok_or_else(|| format!("Usa `${{{name}}}`, que não está definida"))?;
        out.push_str(&rest[..start]);
        out.push_str(&found);
        rest = &rest[start + 2 + length + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// O comando baixa o servidor pelo `npm` (direto ou por `cmd /c`)?
pub(super) fn is_npm(command: &str, args: &[String]) -> bool {
    let named = |word: &str| {
        Path::new(word)
            .file_stem()
            .and_then(OsStr::to_str)
            .is_some_and(|stem| {
                ["npx", "npm", "pnpm", "yarn", "bunx"]
                    .iter()
                    .any(|n| stem.eq_ignore_ascii_case(n))
            })
    };
    if named(command) {
        return true;
    }
    let shell = Path::new(command)
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("cmd"));
    shell
        && args
            .iter()
            .find(|a| !a.starts_with('/'))
            .and_then(|a| a.split_whitespace().next())
            .is_some_and(named)
}

pub(super) fn registry_host(
    env: &BTreeMap<String, String>,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> String {
    env.get("npm_config_registry")
        .cloned()
        .or_else(|| lookup("npm_config_registry"))
        .as_deref()
        .and_then(|url| url.split_once("://"))
        .map(|(_, rest)| {
            rest.split(['/', ':'])
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| NPM_REGISTRY.into())
}

/// Se o host responde por cada família. `None`: sem endereço dela.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reach {
    pub ipv4: Option<bool>,
    pub ipv6: Option<bool>,
}

pub(super) fn reach(host: &str) -> Reach {
    let addresses: Vec<SocketAddr> = (host, 443)
        .to_socket_addrs()
        .map(Iterator::collect)
        .unwrap_or_default();
    let connects = |ipv4: bool| {
        addresses
            .iter()
            .find(|a| a.is_ipv4() == ipv4)
            .map(|a| TcpStream::connect_timeout(a, CONNECT_TIMEOUT).is_ok())
    };
    Reach {
        ipv4: connects(true),
        ipv6: connects(false),
    }
}

/// Aponta a rede quando o teste de um comando do `npm` falhou. O IPv6 só leva a culpa se o
/// IPv4 responde e o IPv6 não.
pub(super) fn diagnose(mut failure: Failure, host: &str, reach: impl Fn(&str) -> Reach) -> Failure {
    let network = failure
        .output
        .iter()
        .any(|line| NETWORK_ERRORS.iter().any(|code| line.contains(code)));
    let stalled = matches!(failure.reason, Reason::Timeout(_));
    if !network && !stalled {
        return failure;
    }
    let reach = reach(host);
    failure.hint = if reach.ipv4 == Some(true) && reach.ipv6 == Some(false) {
        Some(Hint::Ipv6Broken(host.to_string()))
    } else if network {
        Some(Hint::NpmUnreachable(host.to_string()))
    } else {
        None
    };
    failure
}
