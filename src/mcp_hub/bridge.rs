//! `prumo.exe --mcp-bridge <url>`: MCP stdio de um lado, hub HTTP do outro.
//!
//! O Codex não deixa trocar um servidor stdio por URL só na sessão (o `-c` mescla com a config
//! e recusa `url` junto de `command`), mas aceita trocar `command` e `args`. A ponte ocupa esse
//! lugar: cada linha JSON-RPC do stdin vira um POST no hub, e a resposta volta pelo stdout.
//! É um processo nativo pequeno no lugar do `npx` + `node` de cada conversa.

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::http;

fn write_line(out: &Mutex<std::io::Stdout>, msg: &Value) {
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn forward(url: &str, line: &str, session: &Mutex<Option<String>>, out: &Mutex<std::io::Stdout>) {
    let msg: Option<Value> = serde_json::from_str(line).ok();
    let request_id = msg
        .as_ref()
        .filter(|m| m.get("method").is_some())
        .and_then(|m| m.get("id").cloned());
    let current = session.lock().unwrap().clone();
    let headers: Vec<(&str, &str)> = current
        .as_deref()
        .map(|s| vec![("Mcp-Session-Id", s)])
        .unwrap_or_default();
    let failure = match http::post(url, line.as_bytes(), &headers) {
        Ok(resp) if resp.status == 200 => {
            if let Some(s) = resp.header("mcp-session-id") {
                *session.lock().unwrap() = Some(s.to_string());
            }
            match serde_json::from_slice::<Value>(&resp.body) {
                Ok(Value::Array(list)) => {
                    list.iter().for_each(|m| write_line(out, m));
                    None
                }
                Ok(one) => {
                    write_line(out, &one);
                    None
                }
                Err(_) => Some("resposta inválida do hub".to_string()),
            }
        }
        Ok(resp) if resp.status == 202 => None,
        Ok(resp) => Some(format!("hub do Prumo respondeu HTTP {}", resp.status)),
        Err(e) => Some(format!("hub do Prumo indisponível: {e}")),
    };
    if let (Some(message), Some(id)) = (failure, request_id) {
        write_line(
            out,
            &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": message } }),
        );
    }
}

/// Roda a ponte até o stdin fechar. Devolve o código de saída.
pub fn run(url: Option<&str>) -> i32 {
    let Some(url) = url.filter(|u| http::split_url(u).is_some()) else {
        eprintln!("uso: prumo --mcp-bridge http://127.0.0.1:<porta>/<caminho>");
        return 2;
    };
    let url: Arc<str> = Arc::from(url);
    let session = Arc::new(Mutex::new(None::<String>));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let (url, session, out) = (Arc::clone(&url), Arc::clone(&session), Arc::clone(&out));
        // Uma thread por mensagem: uma ferramenta demorada não segura as outras.
        let _ = std::thread::Builder::new()
            .name("mcp-bridge".into())
            .spawn(move || forward(&url, &line, &session, &out));
    }
    0
}
