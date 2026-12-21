//! Ponte privada: servidor MCP HTTP em `127.0.0.1` com uma credencial por sessão. Responde
//! sozinho ao que não tem estado (initialize, tools/list) e passa cada `tools/call` ao dono do
//! núcleo pela fila (`try_recv`), que responde pelo `Incoming`. O remetente vem da credencial,
//! nunca dos argumentos.
//!
//! Defesas: o corpo só é lido depois de conferir origem, `Host`, caminho e credencial (e com
//! teto pequeno); há um limite de conexões simultâneas; e uma chamada cujo prazo venceu é
//! abandonada de forma atômica, sem chance de o núcleo executá-la depois (efeito fantasma).

use std::collections::{HashMap, HashSet};
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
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
/// Teto do corpo: argumentos de ferramenta são texto; o hub aceita bem mais.
const MAX_BODY: usize = 4 * 1024 * 1024;
/// Conexões atendidas ao mesmo tempo; as demais recebem 503 na hora.
const MAX_CONNECTIONS: usize = 16;

/// Estados de uma chamada na fila: o núcleo a reivindica ou o prazo a abandona, nunca os dois.
const PENDING: u8 = 0;
const CLAIMED: u8 = 1;
const ABANDONED: u8 = 2;

/// Chamada de ferramenta de uma sessão autenticada, esperando resposta.
pub struct Incoming {
    pub session: SessionKey,
    pub call: Result<ToolCall, ToolError>,
    id: Value,
    reply: Sender<Value>,
    state: Arc<AtomicU8>,
}

impl Incoming {
    /// O núcleo fica com a chamada; falha se o prazo já a abandonou.
    fn claim(&self) -> bool {
        self.state
            .compare_exchange(PENDING, CLAIMED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn respond(self, result: Result<Value, ToolError>) {
        let _ = self.reply.send(mcp::call_response(&self.id, result));
    }
}

/// O que uma credencial libera: a sessão e as ferramentas que ela pode ver e chamar.
#[derive(Clone)]
struct Grant {
    session: SessionKey,
    tools: Vec<&'static str>,
}

struct Shared {
    port: u16,
    call_timeout: Duration,
    active: AtomicUsize,
    tokens: Mutex<HashMap<String, Grant>>,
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
        Self::start_with(CALL_TIMEOUT)
    }

    fn start_with(call_timeout: Duration) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = unbounded();
        let shared = Arc::new(Shared {
            port,
            call_timeout,
            active: AtomicUsize::new(0),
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

    /// Cria a credencial da sessão com todas as ferramentas.
    pub fn grant(&self, session: SessionKey) -> PrivateMcp {
        self.grant_tools(session, &mcp::TOOLS)
    }

    /// Cria a credencial da sessão liberando só estas ferramentas: as outras não aparecem na
    /// lista e a chamada delas é recusada.
    pub fn grant_tools(&self, session: SessionKey, tools: &[&'static str]) -> PrivateMcp {
        let token = uuid::Uuid::new_v4().simple().to_string();
        self.shared.tokens.lock().unwrap().insert(
            token.clone(),
            Grant {
                session,
                tools: tools.to_vec(),
            },
        );
        PrivateMcp {
            name: mcp::SERVER_NAME.into(),
            url: format!("http://127.0.0.1:{}{PATH}", self.port),
            headers: [("Authorization".to_string(), format!("Bearer {token}"))].into(),
            tools: tools.iter().map(|t| t.to_string()).collect(),
        }
    }

    /// Revoga as credenciais da sessão: as chamadas seguintes recebem 401.
    pub fn revoke(&self, session: SessionKey) {
        self.shared
            .tokens
            .lock()
            .unwrap()
            .retain(|_, g| g.session != session);
    }

    /// Próxima chamada ainda à espera; as que venceram o prazo saem da fila sem executar.
    pub fn try_recv(&self) -> Option<Incoming> {
        loop {
            let incoming = self.rx.try_recv().ok()?;
            if incoming.claim() {
                return Some(incoming);
            }
        }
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
        let Ok(mut stream) = stream else { continue };
        if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.active.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = http::write_response(&mut stream, 503, &[], b"");
            continue;
        }
        let conn = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("orquestracao-conexao".into())
            .spawn(move || {
                serve(&conn, stream);
                conn.active.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            shared.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

fn serve(shared: &Shared, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(mut w) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let Ok(mut req) = http::read_head(&mut reader) else {
        let _ = http::write_response(&mut w, 400, &[], b"");
        return;
    };
    // Página aberta no navegador não fala com a ponte: nenhuma `Origin` (nem "null", de
    // iframe isolado ou arquivo local) e só o `Host` da própria ponte (DNS rebinding).
    let port = shared.port;
    let host_ok = req.header("host").is_some_and(|h| {
        h.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
            || h.eq_ignore_ascii_case(&format!("localhost:{port}"))
    });
    if req.header("origin").is_some() || !host_ok {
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
    let grant = token.and_then(|t| shared.tokens.lock().unwrap().get(t).cloned());
    let Some(grant) = grant else {
        let _ = http::write_response(&mut w, 401, &[], b"");
        return;
    };
    match http::read_body_max(&mut reader, &req.headers, MAX_BODY) {
        Ok(body) => req.body = body,
        Err(_) => {
            let _ = http::write_response(&mut w, 413, &[], b"");
            return;
        }
    }
    match req.method.as_str() {
        "POST" => post(shared, &grant, &req.body, &mut w),
        "DELETE" => {
            let _ = http::write_response(&mut w, 200, &[], b"");
        }
        // Sem notificações do servidor: o transporte permite recusar o GET.
        _ => {
            let _ = http::write_response(&mut w, 405, &[("Allow", "POST, DELETE")], b"");
        }
    }
}

fn post(shared: &Shared, grant: &Grant, body: &[u8], w: &mut TcpStream) {
    let session = grant.session;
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
            Handled::Reply(mut v) => {
                // A lista mostra só as ferramentas desta credencial.
                if let Some(list) = v.pointer_mut("/result/tools").and_then(Value::as_array_mut) {
                    list.retain(|t| {
                        t.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| grant.tools.contains(&n))
                    });
                }
                out.push(v)
            }
            Handled::Call { id, call } => {
                let name = msg
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if grant.tools.contains(&name) {
                    out.push(dispatch(shared, session, id, call));
                } else {
                    let e = ToolError::Forbidden(format!("ferramenta não liberada: {name}"));
                    out.push(mcp::call_response(&id, Err(e)));
                }
            }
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
    let state = Arc::new(AtomicU8::new(PENDING));
    let incoming = Incoming {
        session,
        call,
        id: id.clone(),
        reply,
        state: Arc::clone(&state),
    };
    if shared.tx.send(incoming).is_err() {
        let e = ToolError::Unavailable("orquestração encerrada".into());
        return mcp::call_response(&id, Err(e));
    }
    if let Some(ctx) = shared.repaint.lock().unwrap().as_ref() {
        ctx.request_repaint();
    }
    let unavailable = |msg: &str| mcp::call_response(&id, Err(ToolError::Unavailable(msg.into())));
    if let Ok(value) = rx.recv_timeout(shared.call_timeout) {
        return value;
    }
    // Prazo vencido: abandona a chamada se o núcleo ainda não a pegou. Se já pegou, ela está
    // executando e a resposta vem em seguida (o atendimento é síncrono).
    if state
        .compare_exchange(PENDING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        return unavailable("o Prumo não respondeu a tempo; a chamada não foi executada");
    }
    rx.recv()
        .unwrap_or_else(|_| unavailable("orquestração encerrada"))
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

    /// Requisição crua (para cabeçalhos que o cliente de teste não deixa escolher).
    fn raw(mcp: &PrivateMcp, head: &str) -> u16 {
        use std::io::{Read, Write};
        let (host, _) = http::split_url(&mcp.url).unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(head.as_bytes()).unwrap();
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).unwrap();
        let line = String::from_utf8_lossy(&buf[..n]).to_string();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    }

    #[test]
    fn recusa_origin_null_e_host_alheio() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(1));
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        assert_eq!(post_json(&mcp, ping, &[("Origin", "null")]).status, 403);
        let auth = &mcp.headers["Authorization"];
        let head = format!(
            "POST /mcp HTTP/1.1\r\nHost: exemplo.com\r\nAuthorization: {auth}\r\nContent-Length: 0\r\n\r\n"
        );
        assert_eq!(raw(&mcp, &head), 403);
    }

    #[test]
    fn corpo_gigante_sem_credencial_e_recusado_sem_ler_o_corpo() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(1));
        let (host, _) = http::split_url(&mcp.url).unwrap();
        // Só o cabeçalho: se o servidor esperasse os 60 MiB, o teste ficaria parado.
        let head =
            format!("POST /mcp HTTP/1.1\r\nHost: {host}\r\nContent-Length: 62914560\r\n\r\n");
        assert_eq!(raw(&mcp, &head), 401);
        let auth = &mcp.headers["Authorization"];
        let head = format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: {auth}\r\nContent-Length: 62914560\r\n\r\n"
        );
        assert_eq!(raw(&mcp, &head), 413);
    }

    #[test]
    fn conexoes_alem_do_limite_recebem_503() {
        let bridge = Bridge::start().unwrap();
        let mcp = bridge.grant(SessionKey(1));
        let (host, _) = http::split_url(&mcp.url).unwrap();
        let idle: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| TcpStream::connect(host).unwrap())
            .collect();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while bridge.shared.active.load(Ordering::SeqCst) < MAX_CONNECTIONS
            && std::time::Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Sem enviar nada: a recusa não lê o pedido, e bytes pendentes no fechamento fazem o
        // Windows anular a conexão (erro 10053) antes de o cliente ler a resposta.
        assert_eq!(raw(&mcp, ""), 503);
        drop(idle);
    }

    #[test]
    fn chamada_vencida_nao_executa_depois() {
        let bridge = Bridge::start_with(Duration::from_millis(100)).unwrap();
        let mcp = bridge.grant(SessionKey(1));
        let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                           "params": { "name": "get_status", "arguments": { "task_id": "t1" } } });
        // O núcleo não atende a tempo (poll parado): a resposta é erro e a chamada some da fila.
        let r = post_json(&mcp, call, &[]);
        assert_eq!(body(&r)["result"]["isError"], true);
        assert!(
            bridge.try_recv().is_none(),
            "efeito fantasma depois do prazo"
        );
    }

    #[test]
    fn credencial_da_raiz_nao_ve_nem_chama_submit_result() {
        let bridge = Bridge::start().unwrap();
        let root = bridge.grant_tools(SessionKey(1), &mcp::ROOT_TOOLS);
        assert!(!root.tools.iter().any(|t| t == "submit_result"));
        let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let names: Vec<String> = body(&post_json(&root, list, &[]))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, mcp::ROOT_TOOLS);
        let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                           "params": { "name": "submit_result", "arguments": {} } });
        let r = body(&post_json(&root, call, &[]));
        assert_eq!(r["result"]["isError"], true);
        assert!(bridge.try_recv().is_none(), "não chega ao núcleo");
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
