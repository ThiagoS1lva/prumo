//! HTTP/1.1 mínimo para o hub: só o que o transporte Streamable HTTP do MCP usa (POST com
//! JSON, uma requisição por conexão). Fala apenas com `127.0.0.1`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Teto do corpo: mensagens com imagem em base64 cabem com folga.
const MAX_BODY: usize = 64 * 1024 * 1024;
const MAX_HEAD_LINES: usize = 200;

pub(crate) struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn bad(msg: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, msg.to_string())
}

fn read_line(r: &mut impl BufRead) -> std::io::Result<String> {
    let mut line = String::new();
    r.by_ref().take(16 * 1024).read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn read_headers(r: &mut impl BufRead) -> std::io::Result<Vec<(String, String)>> {
    let mut headers = Vec::new();
    for _ in 0..MAX_HEAD_LINES {
        let line = read_line(r)?;
        if line.is_empty() {
            return Ok(headers);
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Err(bad("cabeçalhos demais"))
}

fn find<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Lê o corpo por `Content-Length` ou `Transfer-Encoding: chunked`.
fn read_body(r: &mut impl BufRead, headers: &[(String, String)]) -> std::io::Result<Vec<u8>> {
    read_body_max(r, headers, MAX_BODY)
}

/// Como `read_body`, com teto próprio (a ponte da orquestração aceita bem menos que o hub).
pub(crate) fn read_body_max(
    r: &mut impl BufRead,
    headers: &[(String, String)],
    max: usize,
) -> std::io::Result<Vec<u8>> {
    let chunked = find(headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        let mut body = Vec::new();
        loop {
            let size_line = read_line(r)?;
            let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| bad("chunk inválido"))?;
            if size == 0 {
                // Trailers até a linha vazia.
                while !read_line(r)?.is_empty() {}
                return Ok(body);
            }
            if body.len() + size > max {
                return Err(bad("corpo grande demais"));
            }
            let start = body.len();
            body.resize(start + size, 0);
            r.read_exact(&mut body[start..])?;
            read_line(r)?;
        }
    }
    let len: usize = match find(headers, "content-length") {
        Some(v) => v.parse().map_err(|_| bad("Content-Length inválido"))?,
        None => 0,
    };
    if len > max {
        return Err(bad("corpo grande demais"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(body)
}

pub(crate) fn read_request(r: &mut impl BufRead) -> std::io::Result<Request> {
    let mut req = read_head(r)?;
    req.body = read_body(r, &req.headers)?;
    Ok(req)
}

/// Só a linha de requisição e os cabeçalhos (corpo vazio): quem chama valida origem e
/// credencial antes de aceitar ler o corpo, com `read_body_max`.
pub(crate) fn read_head(r: &mut impl BufRead) -> std::io::Result<Request> {
    let first = read_line(r)?;
    let mut parts = first.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Err(bad("linha de requisição inválida"));
    };
    let (method, path) = (method.to_string(), path.to_string());
    let headers = read_headers(r)?;
    Ok(Request {
        method,
        path,
        headers,
        body: Vec::new(),
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Resposta completa com `Content-Length`; a conexão fecha em seguida.
pub(crate) fn write_response(
    w: &mut impl Write,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    w.write_all(head.as_bytes())?;
    w.write_all(body)?;
    w.flush()
}

/// Começo de uma resposta em `text/event-stream` (sem tamanho; termina ao fechar).
pub(crate) fn write_sse_head(w: &mut impl Write, headers: &[(&str, &str)]) -> std::io::Result<()> {
    let mut head = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n",
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes())?;
    w.flush()
}

/// Resposta de um cliente HTTP (`post`).
pub(crate) struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        find(&self.headers, name)
    }
}

/// `http://127.0.0.1:<porta>/<caminho>` → (`127.0.0.1:<porta>`, `/<caminho>`).
pub(crate) fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    let slash = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(slash);
    Some((host, if path.is_empty() { "/" } else { path }))
}

/// POST de JSON pedindo resposta em `application/json`. Sem prazo de leitura: uma ferramenta
/// pode demorar, e quem limita o tempo é o hub.
pub(crate) fn post(url: &str, body: &[u8], headers: &[(&str, &str)]) -> std::io::Result<Response> {
    let (host, path) = split_url(url).ok_or_else(|| bad("URL inválida"))?;
    let mut stream = TcpStream::connect(host)?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let mut r = BufReader::new(stream);
    let status_line = read_line(&mut r)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("resposta HTTP inválida"))?;
    let headers = read_headers(&mut r)?;
    let body = if find(&headers, "content-length").is_some()
        || find(&headers, "transfer-encoding").is_some()
    {
        read_body(&mut r, &headers)?
    } else {
        let mut all = Vec::new();
        r.read_to_end(&mut all)?;
        all
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}
