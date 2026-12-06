//! Probe HTTP/SSE via `curl` para servidores MCP remotos.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, unbounded};
use serde_json::{Value, json};

use super::super::probe;
use super::stdio::Server;
use super::{
    MAX_TOOL_PAGES, PROTOCOL, ProbeResult, Reason, SHOWN_LINES, TICK, TIMEOUT, TOOLS_TIMEOUT,
    failed, initialize_message, tools_message,
};

const HTTP_CONNECT_SECONDS: u64 = 20;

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
pub(super) fn curl_option(name: &str, value: &str) -> Option<String> {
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
