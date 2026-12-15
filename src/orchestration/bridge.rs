//! Ponte privada: servidor MCP HTTP em `127.0.0.1` com uma credencial por sessão. Responde
//! sozinho ao que não tem estado (initialize, tools/list) e passa cada `tools/call` ao dono do
//! núcleo pela fila (`try_recv`), que responde pelo `Incoming`. O remetente vem da credencial,
//! nunca dos argumentos.

use std::collections::{HashMap, HashSet};
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use serde_json::Value;

use super::domain::{SessionKey, ToolError};
use super::mcp::{self, Handled, ToolCall};
use crate::chat::backend::PrivateMcp;
use crate::mcp_hub::http;

/// Quanto uma chamada espera o dono do núcleo responder antes de devolver `unavailable`.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const PATH: &str = "/mcp";

/// Chamada de ferramenta de uma sessão autenticada, esperando resposta.
pub struct Incoming {
    pub session: SessionKey,
    pub call: Result<ToolCall, ToolError>,
    id: Value,
    reply: Sender<Value>,
}

impl Incoming {
    pub fn respond(self, result: Result<Value, ToolError>) {
        let _ = self.reply.send(mcp::call_response(&self.id, result));
    }
}

struct Shared {
    tokens: Mutex<HashMap<String, SessionKey>>,
    tx: Sender<Incoming>,
    repaint: Mutex<Option<egui::Context>>,
    closed: AtomicBool,
    /// Sessões que já pediram a lista de ferramentas: o agente conectou com a credencial.
    listed: Mutex<HashSet<SessionKey>>,
}

pub struct Bridge {
    port: u16,
    shared: Arc<Shared>,
    rx: Receiver<Incoming>,
}

impl Bridge {
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared {
            tokens: Mutex::new(HashMap::new()),
            tx,
            repaint: Mutex::new(None),
            closed: AtomicBool::new(false),
            listed: Mutex::new(HashSet::new()),
        });
        let accept = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("orquestracao-ponte".into())
            .spawn(move || accept_loop(listener, accept))?;
        Ok(Self { port, shared, rx })
    }

    /// Acorda a interface quando chega uma chamada.
    pub fn set_repaint(&self, ctx: egui::Context) {
        *self.shared.repaint.lock().unwrap() = Some(ctx);
    }

    /// Cria a credencial da sessão e devolve o servidor privado para a configuração dela.
    pub fn grant(&self, session: SessionKey) -> PrivateMcp {
        let token = uuid::Uuid::new_v4().simple().to_string();
        self.shared
            .tokens
            .lock()
            .unwrap()
            .insert(token.clone(), session);
        PrivateMcp {
            name: mcp::SERVER_NAME.into(),
            url: format!("http://127.0.0.1:{}{PATH}", self.port),
            headers: [("Authorization".to_string(), format!("Bearer {token}"))].into(),
            tools: mcp::TOOLS.iter().map(|t| t.to_string()).collect(),
        }
    }

    /// Revoga as credenciais da sessão: as chamadas seguintes recebem 401.
    pub fn revoke(&self, session: SessionKey) {
        self.shared
            .tokens
            .lock()
            .unwrap()
            .retain(|_, s| *s != session);
    }

    pub fn try_recv(&self) -> Option<Incoming> {
        self.rx.try_recv().ok()
    }

    /// A sessão já conectou e listou as ferramentas da ponte.
    pub fn has_listed(&self, session: SessionKey) -> bool {
        self.shared.listed.lock().unwrap().contains(&session)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.tokens.lock().unwrap().clear();
        // Desbloqueia o `accept` para a thread sair.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("orquestracao-conexao".into())
            .spawn(move || serve(&shared, stream));
    }
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

fn serve(shared: &Shared, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(mut w) = stream.try_clone() else {
        return;
    };
    let Ok(req) = http::read_request(&mut BufReader::new(stream)) else {
        let _ = http::write_response(&mut w, 400, &[], b"");
        return;
    };
    // Página aberta no navegador não fala com a ponte (proteção contra DNS rebinding).
    if req.header("origin").is_some_and(|o| o != "null") {
        let _ = http::write_response(&mut w, 403, &[], b"");
        return;
    }
    if req.path.split('?').next() != Some(PATH) {
        let _ = http::write_response(&mut w, 404, &[], b"");
        return;
    }
    let token = req
        .header("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    let session = token.and_then(|t| shared.tokens.lock().unwrap().get(t).copied());
    let Some(session) = session else {
        let _ = http::write_response(&mut w, 401, &[], b"");
        return;
    };
    match req.method.as_str() {
        "POST" => post(shared, session, &req.body, &mut w),
        "DELETE" => {
            let _ = http::write_response(&mut w, 200, &[], b"");
        }
        // Sem notificações do servidor: o transporte permite recusar o GET.
        _ => {
            let _ = http::write_response(&mut w, 405, &[("Allow", "POST, DELETE")], b"");
        }
    }
}

fn post(shared: &Shared, session: SessionKey, body: &[u8], w: &mut TcpStream) {
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        let err =
            br#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"JSON invalido"}}"#;
        let _ = http::write_response(w, 400, &[JSON], err);
        return;
    };
    let batch = body.is_array();
    let msgs = match body {
        Value::Array(list) => list,
        one => vec![one],
    };
    let mut out = Vec::new();
    for msg in &msgs {
        if msg.get("method").and_then(Value::as_str) == Some("tools/list") {
            shared.listed.lock().unwrap().insert(session);
        }
        match mcp::handle(msg) {
            Handled::NoReply => {}
            Handled::Reply(v) => out.push(v),
            Handled::Call { id, call } => out.push(dispatch(shared, session, id, call)),
        }
    }
    if out.is_empty() {
        let _ = http::write_response(w, 202, &[], b"");
        return;
    }
    let value = if batch {
        Value::Array(out)
    } else {
        out.swap_remove(0)
    };
    let _ = http::write_response(w, 200, &[JSON], value.to_string().as_bytes());
}

/// Passa a chamada ao dono do núcleo e espera a resposta.
fn dispatch(
    shared: &Shared,
    session: SessionKey,
    id: Value,
    call: Result<ToolCall, ToolError>,
) -> Value {
    let (reply, rx) = crossbeam_channel::bounded(1);
    let incoming = Incoming {
        session,
        call,
        id: id.clone(),
        reply,
    };
    if shared.tx.send(incoming).is_err() {
        let e = ToolError::Unavailable("orquestração encerrada".into());
        return mcp::call_response(&id, Err(e));
    }
    if let Some(ctx) = shared.repaint.lock().unwrap().as_ref() {
        ctx.request_repaint();
    }
    rx.recv_timeout(CALL_TIMEOUT).unwrap_or_else(|_| {
        let e = ToolError::Unavailable("o Prumo não respondeu a tempo; tente de novo".into());
        mcp::call_response(&id, Err(e))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn post_json(mcp: &PrivateMcp, body: Value, extra: &[(&str, &str)]) -> http::Response {
        let auth = mcp.headers["Authorization"].clone();
        let mut headers: Vec<(&str, &str)> = vec![("Authorization", auth.as_str())];
        headers.extend_from_slice(extra);
        http::post(&mcp.url, body.to_string().as_bytes(), &headers).unwrap()
    }

    fn body(r: &http::Response) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    #[test]
    fn responde_initialize_e_lista_sem_passar_pelo_nucleo() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(1));
        assert_eq!(mcp.name, mcp::SERVER_NAME);
        let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let r = post_json(&mcp, init, &[]);
        assert_eq!(r.status, 200);
        assert_eq!(body(&r)["result"]["serverInfo"]["name"], mcp::SERVER_NAME);

        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(post_json(&mcp, note, &[]).status, 202);
        assert!(!bridge.has_listed(SessionKey(1)));
        let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        assert_eq!(post_json(&mcp, list, &[]).status, 200);
        assert!(bridge.has_listed(SessionKey(1)));
        assert!(!bridge.has_listed(SessionKey(2)));
        assert!(bridge.try_recv().is_none());
    }

    #[test]
    fn chamada_chega_ao_dono_com_a_sessao_da_credencial() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(5));
        let call = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                           "params": { "name": "get_status", "arguments": { "task_id": "t2" } } });
        let client = std::thread::spawn(move || post_json(&mcp, call, &[]));
        let incoming = loop {
            if let Some(i) = bridge.try_recv() {
                break i;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(incoming.session, SessionKey(5));
        assert_eq!(
            incoming.call,
            Ok(ToolCall::Status(super::super::domain::TaskId(2)))
        );
        incoming.respond(Ok(json!({ "state": "running" })));
        let r = client.join().unwrap();
        let v = body(&r);
        assert_eq!(v["id"], 9);
        assert_eq!(v["result"]["isError"], false);
    }

    #[test]
    fn recusa_sem_credencial_revogada_ou_de_navegador() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(1));
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        let anon = http::post(&mcp.url, ping.to_string().as_bytes(), &[]).unwrap();
        assert_eq!(anon.status, 401);
        let from_page = post_json(&mcp, ping.clone(), &[("Origin", "http://exemplo.com")]);
        assert_eq!(from_page.status, 403);
        assert_eq!(post_json(&mcp, ping.clone(), &[]).status, 200);

        bridge.revoke(SessionKey(1));
        assert_eq!(post_json(&mcp, ping, &[]).status, 401);
    }

    #[test]
    fn credenciais_de_sessoes_diferentes_nao_se_misturam() {
        let bridge = Bridge::start().unwrap();
        let a = bridge.grant(SessionKey(1));
        let b = bridge.grant(SessionKey(2));
        assert_ne!(a.headers, b.headers);
        bridge.revoke(SessionKey(1));
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        assert_eq!(post_json(&a, ping.clone(), &[]).status, 401);
        assert_eq!(post_json(&b, ping, &[]).status, 200);
    }
}
