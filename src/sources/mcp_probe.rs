//! Testa um servidor MCP pela configuração (`docs/mcp-conectar.md`): inicia o processo, ou chama
//! a URL pelo `curl`, faz `initialize` e `tools/list` e encerra. Não grava em nada.
//!
//! Tudo aqui bloqueia: rodar fora da thread da UI.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use serde_json::{Value, json};

use super::mcp::{self, McpServer, McpTransport};
use super::probe;
use crate::model::Provider;

/// Cabe o primeiro download de um `npx`.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// Depois do `initialize`, quanto esperar pela lista de ferramentas.
const TOOLS_TIMEOUT: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(100);
const PROTOCOL: &str = "2025-06-18";
/// Linhas da saída de erro guardadas para explicar a falha.
const TAIL_LINES: usize = 40;
const MAX_TOOL_PAGES: usize = 20;
/// Linhas do erro mostradas na página, e o tamanho de cada uma.
const SHOWN_LINES: usize = 6;
const SHOWN_CHARS: usize = 200;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const HTTP_CONNECT_SECONDS: u64 = 20;
const NPM_REGISTRY: &str = "registry.npmjs.org";
const NETWORK_ERRORS: [&str; 6] = [
    "ETIMEDOUT",
    "ENOTFOUND",
    "EAI_AGAIN",
    "ECONNRESET",
    "ENETUNREACH",
    "ECONNREFUSED",
];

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

fn failed(reason: Reason, output: Vec<String>) -> ProbeResult {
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

/// Uma resposta do `curl`.
struct HttpReply {
    status: u16,
    session: Option<String>,
    /// A mensagem JSON-RPC com o `id` esperado.
    reply: Option<Value>,
    /// O começo do corpo, para explicar um erro.
    body: Vec<String>,
}

enum HttpError {
    Cancelled,
    Failed(ProbeResult),
}

fn curl_binary() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("curl.exe"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| "curl".into())
}

/// Uma opção do arquivo de configuração do `curl`. `None` se o valor tiver quebra de linha.
fn curl_option(name: &str, value: &str) -> Option<String> {
    if value.chars().any(char::is_control) {
        return None;
    }
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    Some(format!("{name} = \"{value}\"\n"))
}

/// Um POST. URL, headers e corpo vão pela entrada padrão, para nenhum segredo aparecer na lista
/// de processos. Não segue redirecionamento, que levaria os headers a outro endereço.
fn post(
    url: &str,
    headers: &BTreeMap<String, String>,
    session: Option<&str>,
    message: &Value,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<HttpReply, HttpError> {
    let fail = |reason, output| HttpError::Failed(failed(reason, output));
    let seconds = deadline
        .saturating_duration_since(Instant::now())
        .as_secs()
        .max(1);
    let mut options = vec![
        ("url", url.to_string()),
        ("data-raw", message.to_string()),
        ("header", "Content-Type: application/json".into()),
        (
            "header",
            "Accept: application/json, text/event-stream".into(),
        ),
        ("header", format!("MCP-Protocol-Version: {PROTOCOL}")),
        ("header", "Expect:".into()),
        ("proto", "=http,https".into()),
        ("connect-timeout", HTTP_CONNECT_SECONDS.to_string()),
        ("max-time", seconds.to_string()),
    ];
    options.extend(headers.iter().map(|(k, v)| ("header", format!("{k}: {v}"))));
    options.extend(session.map(|id| ("header", format!("Mcp-Session-Id: {id}"))));
    let mut config = String::from(
        "include
silent
show-error
no-buffer
globoff
suppress-connect-headers
",
    );
    for (name, value) in options {
        config.push_str(&curl_option(name, &value).ok_or_else(|| {
            fail(
                Reason::Spawn("a configuração tem quebra de linha".into()),
                Vec::new(),
            )
        })?);
    }

    let mut cmd = Command::new(curl_binary());
    // `-q` precisa vir primeiro: ignora o `.curlrc` do usuário.
    cmd.args(["-q", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(probe::CREATE_NO_WINDOW);
    }
    let mut curl = match cmd.spawn() {
        Ok(child) => Server(child),
        Err(e) => return Err(fail(Reason::Spawn(e.to_string()), Vec::new())),
    };
    if let Some(mut stdin) = curl.0.stdin.take() {
        let _ = stdin.write_all(config.as_bytes());
    }
    let (line_tx, lines) = unbounded();
    let stdout = curl.0.stdout.take().expect("stdout piped");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });

    let wanted = message["id"].as_u64();
    let mut out = HttpReply {
        status: 0,
        session: None,
        reply: None,
        body: Vec::new(),
    };
    let mut in_body = false;
    let mut json_body = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(HttpError::Cancelled);
        }
        // O `curl` tem o próprio prazo; a folga é para ele dizer que estourou.
        if Instant::now() > deadline + Duration::from_secs(5) {
            return Err(fail(Reason::Timeout(TIMEOUT), Vec::new()));
        }
        let line = match lines.recv_timeout(TICK) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if !in_body {
            if line.starts_with("HTTP/") {
                out.status = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if line.is_empty() {
                // Depois de um 1xx vêm os headers de verdade.
                in_body = out.status >= 200;
            } else if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("mcp-session-id")
            {
                out.session = Some(value.trim().to_string());
            }
            continue;
        }
        if out.body.len() < SHOWN_LINES && !line.is_empty() {
            out.body.push(line.clone());
        }
        let candidate = match line.strip_prefix("data:") {
            Some(data) => data.trim(),
            None => {
                json_body.push_str(&line);
                &json_body
            }
        };
        if let Some(id) = wanted
            && let Ok(value) = serde_json::from_str::<Value>(candidate)
            && value["id"] == id
        {
            // Uma resposta em SSE pode deixar a conexão aberta: não espera o fim.
            out.reply = Some(value);
            return Ok(out);
        }
    }

    let status = curl.0.wait().ok().and_then(|s| s.code());
    if status == Some(0) {
        return Ok(out);
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = curl.0.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
    }
    let why = match status {
        Some(6) => "Não foi possível resolver o endereço.",
        Some(7) => "Não foi possível conectar ao servidor.",
        Some(28) => "O servidor não respondeu a tempo.",
        Some(35 | 60) => "Falha no certificado ou na conexão segura.",
        _ => "A chamada ao servidor falhou.",
    };
    let output = stderr.lines().map(str::to_string).collect();
    Err(fail(Reason::Unreachable(why.into()), output))
}

/// Testa um servidor HTTP ("streamable HTTP").
pub fn probe_http(
    url: &str,
    headers: &BTreeMap<String, String>,
    timeout: Duration,
    cancel: &AtomicBool,
) -> ProbeResult {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return failed(Reason::InvalidUrl, Vec::new());
    }
    let deadline = Instant::now() + timeout;
    let first = match post(url, headers, None, &initialize_message(1), deadline, cancel) {
        Ok(reply) => reply,
        Err(HttpError::Cancelled) => return ProbeResult::Cancelled,
        Err(HttpError::Failed(result)) => return result,
    };
    match first.status {
        401 | 403 => return ProbeResult::NeedsLogin,
        300..=399 => return failed(Reason::Redirect(first.status), Vec::new()),
        200..=299 => {}
        status => return failed(Reason::Http(status), first.body),
    }
    let Some(reply) = first.reply else {
        return failed(Reason::NotMcp, first.body);
    };
    if let Some(error) = reply.get("error") {
        let message = error["message"].as_str().unwrap_or("erro sem mensagem");
        return failed(Reason::Refused(message.to_string()), Vec::new());
    }

    let session = first.session.as_deref();
    let deadline = deadline.min(Instant::now() + TOOLS_TIMEOUT);
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    if let Err(HttpError::Cancelled) = post(url, headers, session, &ready, deadline, cancel) {
        return ProbeResult::Cancelled;
    }
    let mut tools = 0;
    let mut cursor = None;
    for page in 0..MAX_TOOL_PAGES {
        let message = tools_message(2 + page as u64, cursor.as_deref());
        let reply = match post(url, headers, session, &message, deadline, cancel) {
            Ok(reply) => reply.reply,
            Err(HttpError::Cancelled) => return ProbeResult::Cancelled,
            Err(HttpError::Failed(_)) => None,
        };
        let Some(reply) = reply else {
            return ProbeResult::Connected { tools: None };
        };
        let Some(list) = reply["result"]["tools"].as_array() else {
            return ProbeResult::Connected { tools: None };
        };
        tools += list.len();
        cursor = reply["result"]["nextCursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    ProbeResult::Connected { tools: Some(tools) }
}

/// A configuração pronta para testar, ou por que o Prumo não consegue reproduzi-la.
fn prepare(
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
fn expand(value: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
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
fn is_npm(command: &str, args: &[String]) -> bool {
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

fn registry_host(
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

fn reach(host: &str) -> Reach {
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
fn diagnose(mut failure: Failure, host: &str, reach: impl Fn(&str) -> Reach) -> Failure {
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

/// Os valores que não podem aparecer na tela: `env`, headers e argumentos sensíveis.
fn secrets(transport: &McpTransport) -> Vec<String> {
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
fn shown_output(output: &[String], secrets: &[String]) -> Vec<String> {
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

/// Acha o executável como o Windows acharia: pelo `PATH` e pelas extensões. O
/// `Command::new("npx")` sozinho não encontra o `npx.cmd`.
pub fn resolve_command(command: &str, path: Option<&OsStr>, cwd: &Path) -> Option<PathBuf> {
    let candidates = |base: PathBuf| -> Option<PathBuf> {
        let executable = base.extension().is_some_and(|e| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|known| e.eq_ignore_ascii_case(known))
        });
        if (executable || !cfg!(windows)) && base.is_file() {
            return Some(base);
        }
        if !cfg!(windows) {
            return None;
        }
        // O `nodejs` tem um `npx` sem extensão, que é um script de shell: não serve aqui.
        ["com", "exe", "bat", "cmd"].iter().find_map(|extension| {
            let mut name = base.clone().into_os_string();
            name.push(".");
            name.push(extension);
            let candidate = PathBuf::from(name);
            candidate.is_file().then_some(candidate)
        })
    };
    if command.contains(['/', '\\']) {
        let given = Path::new(command);
        let full = if given.is_absolute() {
            given.to_path_buf()
        } else {
            cwd.join(given)
        };
        return candidates(full);
    }
    std::env::split_paths(path?).find_map(|dir| candidates(dir.join(command)))
}

/// Processo do servidor, encerrado com tudo o que abriu quando sai de escopo.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        probe::kill_tree(&mut self.0);
    }
}

enum Wait {
    Reply(Value),
    Exited,
    Timeout,
    Cancelled,
}

/// Espera a resposta com o `id`, pulando o que não for JSON-RPC.
fn wait_reply(lines: &Receiver<String>, id: u64, deadline: Instant, cancel: &AtomicBool) -> Wait {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Wait::Cancelled;
        }
        let now = Instant::now();
        if now >= deadline {
            return Wait::Timeout;
        }
        match lines.recv_timeout(TICK.min(deadline - now)) {
            Ok(line) => {
                if let Ok(value) = serde_json::from_str::<Value>(line.trim())
                    && value["id"] == id
                    && value.get("method").is_none()
                {
                    return Wait::Reply(value);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Wait::Exited,
        }
    }
}

pub fn initialize_message(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "prumo", "version": env!("CARGO_PKG_VERSION")},
        },
    })
}

fn send(stdin: &mut impl Write, message: &Value) -> std::io::Result<()> {
    writeln!(stdin, "{message}")?;
    stdin.flush()
}

/// Testa um servidor local (`stdio`).
pub fn probe_stdio(
    command: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> ProbeResult {
    let deadline = Instant::now() + timeout;
    let path = env
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value.into())
        .or_else(|| std::env::var_os("PATH"));
    let Some(binary) = resolve_command(command, path.as_deref(), cwd) else {
        return failed(Reason::NotFound(command.to_string()), Vec::new());
    };
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(probe::CREATE_NO_WINDOW);
    }
    let mut server = match cmd.spawn() {
        Ok(child) => Server(child),
        Err(e) => return failed(Reason::Spawn(e.to_string()), Vec::new()),
    };

    // As threads de leitura terminam quando o pipe fecha; ninguém espera por elas, porque um
    // neto vivo seguraria o pipe.
    let (line_tx, lines) = unbounded();
    let stdout = server.0.stdout.take().expect("stdout piped");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            if line_tx
                .send(String::from_utf8_lossy(&line).into_owned())
                .is_err()
            {
                break;
            }
        }
    });
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let (done_tx, stderr_done) = unbounded::<()>();
    let stderr = server.0.stderr.take().expect("stderr piped");
    let sink = tail.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            let mut tail = sink.lock().unwrap();
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        drop(done_tx);
    });
    let output = || -> Vec<String> { tail.lock().unwrap().iter().cloned().collect() };

    let mut stdin = server.0.stdin.take().expect("stdin piped");
    // Se o processo já saiu, a escrita falha e a espera abaixo vê o pipe fechado.
    let _ = send(&mut stdin, &initialize_message(1));
    let reply = match wait_reply(&lines, 1, deadline, cancel) {
        Wait::Reply(reply) => reply,
        Wait::Cancelled => return ProbeResult::Cancelled,
        Wait::Timeout => return failed(Reason::Timeout(timeout), output()),
        Wait::Exited => {
            // Dá um instante para o resto do erro e o código de saída chegarem.
            let _ = stderr_done.recv_timeout(Duration::from_secs(1));
            let code = (0..20).find_map(|_| match server.0.try_wait() {
                Ok(Some(status)) => Some(status.code()),
                _ => {
                    std::thread::sleep(TICK);
                    None
                }
            });
            return failed(Reason::Exited(code.flatten()), output());
        }
    };
    if let Some(error) = reply.get("error") {
        let message = error["message"].as_str().unwrap_or("erro sem mensagem");
        return failed(Reason::Refused(message.to_string()), output());
    }

    let _ = send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    let deadline = deadline.min(Instant::now() + TOOLS_TIMEOUT);
    let mut tools = 0;
    let mut cursor = None;
    for page in 0..MAX_TOOL_PAGES {
        let id = 2 + page as u64;
        let _ = send(&mut stdin, &tools_message(id, cursor.as_deref()));
        let reply = match wait_reply(&lines, id, deadline, cancel) {
            Wait::Reply(reply) => reply,
            Wait::Cancelled => return ProbeResult::Cancelled,
            Wait::Timeout | Wait::Exited => return ProbeResult::Connected { tools: None },
        };
        let Some(list) = reply["result"]["tools"].as_array() else {
            return ProbeResult::Connected { tools: None };
        };
        tools += list.len();
        cursor = reply["result"]["nextCursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    ProbeResult::Connected { tools: Some(tools) }
}

pub fn tools_message(id: u64, cursor: Option<&str>) -> Value {
    let params = cursor.map_or(json!({}), |c| json!({ "cursor": c }));
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params})
}

#[cfg(test)]
mod tests {
    use super::*;

    mod fake_mcp_http;
    mod fake_mcp_server;

    fn run(mode: &str, timeout: Duration, cancel: &AtomicBool) -> ProbeResult {
        let (command, args, env) = fake_mcp_server::command(mode);
        probe_stdio(
            &command,
            &args,
            &env,
            &std::env::temp_dir(),
            timeout,
            cancel,
        )
    }

    fn go(mode: &str) -> ProbeResult {
        run(mode, Duration::from_secs(20), &AtomicBool::new(false))
    }

    fn failure(result: ProbeResult) -> Failure {
        match result {
            ProbeResult::Failed(f) => f,
            other => panic!("devia falhar: {other:?}"),
        }
    }

    #[test]
    fn conecta_e_conta_as_ferramentas_de_todas_as_paginas() {
        assert_eq!(go("ok"), ProbeResult::Connected { tools: Some(3) });
    }

    #[test]
    fn conecta_sem_contagem_quando_nao_ha_lista() {
        assert_eq!(go("sem-lista"), ProbeResult::Connected { tools: None });
    }

    #[test]
    fn diz_que_encerrou_com_o_codigo_e_o_erro() {
        let f = failure(go("sai"));
        assert_eq!(f.reason, Reason::Exited(Some(3)));
        assert!(f.output.iter().any(|l| l.contains("faltou a chave")));
    }

    #[test]
    fn repassa_o_erro_do_initialize() {
        let f = failure(go("recusa"));
        assert_eq!(f.reason, Reason::Refused("versão não aceita".into()));
    }

    #[test]
    fn comando_inexistente() {
        let result = probe_stdio(
            "comando-que-nao-existe",
            &[],
            &BTreeMap::new(),
            &std::env::temp_dir(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert_eq!(
            failure(result).reason,
            Reason::NotFound("comando-que-nao-existe".into())
        );
    }

    #[test]
    fn prazo_estourado_encerra_a_arvore() {
        let pid_file =
            std::env::temp_dir().join(format!("prumo-mcp-neto-{}.pid", uuid::Uuid::new_v4()));
        let (command, args, mut env) = fake_mcp_server::command("mudo");
        env.insert(
            fake_mcp_server::PID_FILE.into(),
            pid_file.display().to_string(),
        );
        let timeout = Duration::from_secs(4);
        let result = probe_stdio(
            &command,
            &args,
            &env,
            &std::env::temp_dir(),
            timeout,
            &AtomicBool::new(false),
        );
        assert_eq!(failure(result).reason, Reason::Timeout(timeout));
        let pid = std::fs::read_to_string(&pid_file).expect("o falso gravou o PID do neto");
        let _ = std::fs::remove_file(&pid_file);
        #[cfg(windows)]
        {
            let out = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {}", pid.trim()), "/NH"])
                .output()
                .unwrap();
            let listed = String::from_utf8_lossy(&out.stdout);
            assert!(!listed.contains(pid.trim()), "o neto ficou vivo: {listed}");
        }
    }

    #[test]
    fn cancelar_para_a_espera() {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            flag.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(
            run("mudo", Duration::from_secs(60), &cancel),
            ProbeResult::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[cfg(windows)]
    #[test]
    fn acha_o_cmd_e_ignora_o_script_sem_extensao() {
        let dir = std::env::temp_dir().join(format!("prumo-resolve-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("npx"), "#!/bin/sh").unwrap();
        std::fs::write(dir.join("npx.cmd"), "@echo off").unwrap();
        let path = Some(dir.as_os_str());
        let found = resolve_command("npx", path, &dir).unwrap();
        assert!(found.to_string_lossy().ends_with("npx.cmd"));
        assert!(resolve_command("npx.cmd", path, &dir).is_some());
        assert!(resolve_command("outro", path, &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn stdio(args: &[&str], env: &[(&str, &str)]) -> McpTransport {
        McpTransport::Stdio {
            command: "npx".into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn server(provider: Provider, transport: McpTransport) -> McpServer {
        McpServer {
            name: "s".into(),
            provider,
            scope: mcp::McpScope::User,
            transport,
            enabled: true,
            status: mcp::McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        }
    }

    fn timeout_with(lines: &[&str]) -> Failure {
        Failure {
            reason: Reason::Timeout(TIMEOUT),
            output: lines.iter().map(|l| l.to_string()).collect(),
            hint: None,
        }
    }

    #[test]
    fn so_culpa_o_ipv6_quando_o_ipv4_responde_e_o_ipv6_nao() {
        let broken = |_: &str| Reach {
            ipv4: Some(true),
            ipv6: Some(false),
        };
        let healthy = |_: &str| Reach {
            ipv4: Some(true),
            ipv6: Some(true),
        };
        let offline = |_: &str| Reach {
            ipv4: Some(false),
            ipv6: None,
        };
        // Saída real (anonimizada) do `npm` sem alcançar o registro.
        let npm =
            "npm http fetch GET https://registry.npmjs.org/pacote attempt 1 failed with ETIMEDOUT";
        let host = || NPM_REGISTRY.to_string();
        assert_eq!(
            diagnose(timeout_with(&[]), NPM_REGISTRY, broken).hint,
            Some(Hint::Ipv6Broken(host()))
        );
        assert_eq!(
            diagnose(timeout_with(&[npm]), NPM_REGISTRY, healthy).hint,
            Some(Hint::NpmUnreachable(host()))
        );
        assert_eq!(
            diagnose(timeout_with(&[npm]), NPM_REGISTRY, offline).hint,
            Some(Hint::NpmUnreachable(host()))
        );
        assert_eq!(
            diagnose(timeout_with(&[]), NPM_REGISTRY, healthy).hint,
            None
        );
        // Quem encerrou por outro motivo não é problema de rede.
        let exited = Failure {
            reason: Reason::Exited(Some(1)),
            output: vec!["faltou a chave".into()],
            hint: None,
        };
        assert_eq!(diagnose(exited, NPM_REGISTRY, broken).hint, None);
    }

    #[test]
    fn reconhece_o_npm_direto_ou_pelo_cmd() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_npm("npx", &[]));
        assert!(is_npm("C:\\nodejs\\npx.cmd", &[]));
        assert!(is_npm("cmd", &args(&["/c", "npx", "-y", "x"])));
        assert!(is_npm("cmd.exe", &args(&["/c", "npx -y x"])));
        assert!(!is_npm("cmd", &args(&["/c", "node", "x.js"])));
        assert!(!is_npm("python", &args(&["npx"])));
        let registry = BTreeMap::from([(
            "npm_config_registry".to_string(),
            "https://npm.example.com:8443/api/".to_string(),
        )]);
        assert_eq!(registry_host(&registry, &|_| None), "npm.example.com");
        assert_eq!(registry_host(&BTreeMap::new(), &|_| None), NPM_REGISTRY);
    }

    #[test]
    fn nenhum_segredo_sai_na_mensagem() {
        let transport = stdio(
            &[
                "--access-token",
                "sbp_segredo_um",
                "--api-key=chave-dois",
                "--project-ref=projeto-exemplo",
            ],
            &[("SENHA", "valor-tres")],
        );
        let output = vec![
            "falhou com sbp_segredo_um e chave-dois".to_string(),
            "env valor-tres no projeto-exemplo".to_string(),
        ];
        let shown = shown_output(&output, &secrets(&transport)).join("\n");
        for secret in ["sbp_segredo_um", "chave-dois", "valor-tres"] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(shown.contains("projeto-exemplo"));

        let http = McpTransport::Http {
            url: "https://example.com/mcp?token=chave-na-url".into(),
            headers: BTreeMap::from([("Authorization".into(), "Bearer chave-no-header".into())]),
        };
        let line = mask_line("401 chave-no-header chave-na-url", &secrets(&http));
        assert_eq!(line, "401 •••• ••••");
    }

    #[test]
    fn expande_variaveis_so_no_claude_e_recusa_o_que_nao_da_para_reproduzir() {
        let lookup = |name: &str| (name == "CHAVE").then(|| "abc".to_string());
        let transport = stdio(&["${CHAVE}", "${OUTRA:-padrao}"], &[]);
        let claude = prepare(&server(Provider::Claude, transport.clone()), &lookup).unwrap();
        assert_eq!(claude, stdio(&["abc", "padrao"], &[]));
        let codex = prepare(&server(Provider::Codex, transport.clone()), &lookup).unwrap();
        assert_eq!(codex, transport);
        let missing = server(Provider::Claude, stdio(&["${NADA}"], &[]));
        assert!(prepare(&missing, &lookup).unwrap_err().contains("NADA"));
        let mut codex_only = server(Provider::Codex, transport);
        codex_only.non_portable = vec!["env_vars"];
        assert!(prepare(&codex_only, &lookup).is_ok());
        codex_only.non_portable = vec!["env_vars", "cwd"];
        assert!(prepare(&codex_only, &lookup).unwrap_err().contains("cwd"));
    }

    fn http(mode: &'static str) -> ProbeResult {
        let url = fake_mcp_http::start(mode);
        let headers = BTreeMap::from([(
            "Authorization".to_string(),
            "Bearer chave-de-teste".to_string(),
        )]);
        probe_http(
            &url,
            &headers,
            Duration::from_secs(20),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn http_conecta_com_headers_sessao_e_sse_aberto() {
        let started = Instant::now();
        assert_eq!(http("ok"), ProbeResult::Connected { tools: Some(2) });
        // O falso deixa o SSE aberto: não se espera o fim da conexão.
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn http_explica_login_erro_redirecionamento_e_pagina_comum() {
        assert_eq!(http("login"), ProbeResult::NeedsLogin);
        let error = failure(http("erro"));
        assert_eq!(error.reason, Reason::Http(500));
        assert!(error.output.iter().any(|l| l.contains("quebrou")));
        assert_eq!(failure(http("redireciona")).reason, Reason::Redirect(302));
        assert_eq!(failure(http("pagina")).reason, Reason::NotMcp);
    }

    #[test]
    fn http_recusa_url_estranha_e_valor_com_quebra_de_linha() {
        let go = |url: &str, headers: &BTreeMap<String, String>| {
            failure(probe_http(
                url,
                headers,
                Duration::from_secs(5),
                &AtomicBool::new(false),
            ))
            .reason
        };
        let none = BTreeMap::new();
        assert_eq!(go("file:///c:/windows/win.ini", &none), Reason::InvalidUrl);
        let injected = BTreeMap::from([("X".to_string(), "a\nurl = \"b\"".to_string())]);
        assert!(matches!(
            go("http://127.0.0.1:1", &injected),
            Reason::Spawn(_)
        ));
        assert_eq!(
            curl_option("header", "a\\b\"c").unwrap(),
            "header = \"a\\\\b\\\"c\"\n"
        );
        assert!(matches!(
            go("http://127.0.0.1:1", &none),
            Reason::Unreachable(_)
        ));
    }

    /// `cargo test http_real -- --ignored --nocapture`: um servidor público, sem chave.
    #[test]
    #[ignore = "usa a rede"]
    fn http_real() {
        let result = probe_http(
            "https://mcp.context7.com/mcp",
            &BTreeMap::new(),
            Duration::from_secs(60),
            &AtomicBool::new(false),
        );
        println!("{result:#?}");
    }

    /// `cargo test rede_real -- --ignored --nocapture`: o que esta máquina alcança.
    #[test]
    #[ignore = "usa a rede"]
    fn rede_real() {
        println!("{NPM_REGISTRY}: {:?}", reach(NPM_REGISTRY));
    }

    /// `cargo test npx_real -- --ignored --nocapture`: usa a rede e o `npm` desta máquina.
    #[test]
    #[ignore = "baixa um pacote pelo npx"]
    fn npx_real() {
        let target = server(
            Provider::Codex,
            stdio(&["-y", "@upstash/context7-mcp"], &[]),
        );
        let result = test_server(&target, &std::env::temp_dir(), &AtomicBool::new(false));
        if let ProbeResult::Failed(failure) = &result {
            println!("{}", describe(failure));
        }
        println!("{result:#?}");
    }
}
