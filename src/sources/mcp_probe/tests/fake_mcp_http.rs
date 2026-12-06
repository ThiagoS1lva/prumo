//! Servidor MCP falso por HTTP, numa porta local.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use serde_json::{Value, json};

/// Devolve a URL. A thread vive até o fim dos testes.
pub(super) fn start(mode: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, mode));
        }
    });
    url
}

fn answer(mut stream: TcpStream, mode: &str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        let line = line.trim().to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        headers.push(line);
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let id = request["id"].clone();
    let has = |wanted: &str| headers.iter().any(|h| h == wanted);
    let mut send = |status: &str, extra: &str, content: &str| {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{content}",
            content.len()
        );
    };
    match mode {
        "login" => return send("401 Unauthorized", "", ""),
        "erro" => return send("500 Internal Server Error", "", "o servidor quebrou"),
        "redireciona" => return send("302 Found", "Location: http://example.com/\r\n", ""),
        "pagina" => return send("200 OK", "", "<html>ola</html>"),
        _ => {}
    }
    if !has("authorization: bearer chave-de-teste") {
        return send("403 Forbidden", "", "");
    }
    let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
    match request["method"].as_str().unwrap_or_default() {
        "initialize" => send(
            "200 OK",
            "Content-Type: application/json\r\nMcp-Session-Id: sessao-1\r\n",
            &reply(json!({"protocolVersion": "2025-06-18", "capabilities": {}})),
        ),
        _ if !has("mcp-session-id: sessao-1") => send("400 Bad Request", "", "sem sessão"),
        "tools/list" => {
            let data = reply(json!({"tools": [{"name": "a"}, {"name": "b"}]}));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: message\ndata: {data}\n\n"
            );
            let _ = stream.flush();
            std::thread::sleep(Duration::from_secs(30));
        }
        _ => send("202 Accepted", "", ""),
    }
}
