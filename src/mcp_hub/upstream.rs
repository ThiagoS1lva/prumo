//! Um servidor MCP stdio compartilhado por várias sessões.
//!
//! O servidor só aceita um `initialize`: o hub faz o dele uma vez e responde o `initialize` de
//! cada sessão com o resultado guardado. Os pedidos ganham um id novo (sessões diferentes usam
//! os mesmos ids) e a resposta volta com o id original. Pedidos do servidor ao cliente (`roots`,
//! `sampling`) não são repassados: o hub não anuncia essas capacidades, e responde `ping`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Versão do protocolo pedida quando nenhuma sessão informou a sua.
const DEFAULT_PROTOCOL: &str = "2025-06-18";
/// Primeiro `initialize`: o `npx` pode baixar o pacote antes de responder.
const INIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Ferramentas podem demorar (build, consulta grande); quem chama tem o próprio prazo.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Depois de uma falha ao subir, novas sessões usam o MCP próprio por este tempo.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(5 * 60);

/// Canais do processo e como encerrá-lo.
pub(crate) struct Pipes {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub kill: Box<dyn FnOnce() + Send>,
}

/// Sobe o servidor (processo de verdade ou, nos testes, uma thread).
pub(crate) trait Spawner: Send + Sync {
    fn spawn(&self) -> std::io::Result<Pipes>;
}

struct Conn {
    writer: Mutex<Box<dyn Write + Send>>,
    pending: Mutex<HashMap<u64, crossbeam_channel::Sender<Value>>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    kill: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Conn {
    fn write(&self, msg: &Value) -> std::io::Result<()> {
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(line.as_bytes())?;
        w.flush()
    }

    /// Envia um pedido e devolve o id usado e o canal da resposta.
    fn send(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> std::io::Result<(u64, crossbeam_channel::Receiver<Value>)> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending.lock().unwrap().insert(id, tx);
        let mut msg = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if let Some(params) = params {
            msg["params"] = params;
        }
        if let Err(e) = self.write(&msg) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok((id, rx))
    }

    fn kill(&self) {
        self.alive.store(false, Ordering::Relaxed);
        self.pending.lock().unwrap().clear();
        if let Some(kill) = self.kill.lock().unwrap().take() {
            kill();
        }
    }
}

/// Lê o stdout do servidor: respostas vão para quem pediu; pedidos do servidor são respondidos.
fn read_loop(conn: Arc<Conn>, stdout: Box<dyn Read + Send>) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
            (Some(method), Some(id)) => {
                let reply = if method == "ping" {
                    json!({ "jsonrpc": "2.0", "id": id, "result": {} })
                } else {
                    json!({ "jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": "não suportado pelo hub do Prumo" } })
                };
                let _ = conn.write(&reply);
            }
            (None, Some(id)) => {
                if let Some(tx) = id
                    .as_u64()
                    .and_then(|id| conn.pending.lock().unwrap().remove(&id))
                {
                    let _ = tx.send(msg);
                }
            }
            // Notificações do servidor (progresso, logs, `list_changed`) não têm para onde ir.
            _ => {}
        }
    }
    conn.alive.store(false, Ordering::Relaxed);
    // Larga os remetentes: quem espera recebe erro em vez de aguardar o prazo inteiro.
    conn.pending.lock().unwrap().clear();
}

#[derive(Default)]
struct State {
    conn: Option<Arc<Conn>>,
    init: Option<Value>,
}

pub(crate) struct Upstream {
    spawner: Box<dyn Spawner>,
    state: Mutex<State>,
    failed_at: Mutex<Option<Instant>>,
    /// Encerrado de vez (reap ou pasta liberada): nenhum pedido sobe o servidor de novo.
    closed: AtomicBool,
    /// Processo subindo, fora do `state`: o `shutdown` o encerra sem esperar o `initialize`.
    starting: Mutex<Option<Arc<Conn>>>,
    /// `(sessão, id do cliente)` → id no servidor, para repassar `notifications/cancelled`.
    cancels: Mutex<HashMap<(String, String), u64>>,
}

fn rpc_error(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

impl Upstream {
    pub(crate) fn new(spawner: Box<dyn Spawner>) -> Self {
        Self {
            spawner,
            state: Mutex::new(State::default()),
            failed_at: Mutex::new(None),
            closed: AtomicBool::new(false),
            starting: Mutex::new(None),
            cancels: Mutex::new(HashMap::new()),
        }
    }

    /// Servidor vivo ou subindo agora. Não espera: `ensure` segura o estado durante o
    /// `initialize` (até `INIT_TIMEOUT`, com o `npx` baixando o pacote), e o hub pergunta isto
    /// da thread da UI ao abrir uma conversa. Estado ocupado conta como "subindo".
    pub(crate) fn is_running(&self) -> bool {
        let state = match self.state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::WouldBlock) => return true,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        state
            .conn
            .as_ref()
            .is_some_and(|c| c.alive.load(Ordering::Relaxed))
    }

    pub(crate) fn failed_recently(&self) -> bool {
        self.failed_at
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < FAILURE_COOLDOWN)
    }

    /// Sobe o servidor numa thread, para ele já estar pronto quando a sessão conectar.
    pub(crate) fn warm(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("mcp-hub-warm".into())
            .spawn(move || {
                let _ = this.ensure(None);
            });
    }

    /// Conexão viva e inicializada; sobe (ou sobe de novo) o servidor se preciso.
    fn ensure(&self, client_init: Option<&Value>) -> Result<(Arc<Conn>, Value), String> {
        let mut state = self.state.lock().unwrap();
        if let (Some(conn), Some(init)) = (&state.conn, &state.init)
            && conn.alive.load(Ordering::Relaxed)
        {
            return Ok((Arc::clone(conn), init.clone()));
        }
        if self.closed.load(Ordering::SeqCst) {
            return Err("servidor MCP encerrado pelo Prumo".into());
        }
        // Pedidos enfileirados atrás de uma falha não sobem o servidor de novo, um por um.
        if self.failed_recently() {
            return Err("o servidor MCP falhou ao iniciar há pouco".into());
        }
        if let Some(old) = state.conn.take() {
            old.kill();
        }
        state.init = None;
        match self.start(client_init) {
            Ok((conn, init)) => {
                *self.failed_at.lock().unwrap() = None;
                state.conn = Some(Arc::clone(&conn));
                state.init = Some(init.clone());
                Ok((conn, init))
            }
            Err(e) => {
                *self.failed_at.lock().unwrap() = Some(Instant::now());
                Err(e)
            }
        }
    }

    fn start(&self, client_init: Option<&Value>) -> Result<(Arc<Conn>, Value), String> {
        let pipes = self
            .spawner
            .spawn()
            .map_err(|e| format!("não foi possível iniciar o servidor MCP: {e}"))?;
        let conn = Arc::new(Conn {
            writer: Mutex::new(pipes.stdin),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            kill: Mutex::new(Some(pipes.kill)),
        });
        *self.starting.lock().unwrap() = Some(Arc::clone(&conn));
        if self.closed.load(Ordering::SeqCst) {
            self.starting.lock().unwrap().take();
            conn.kill();
            return Err("servidor MCP encerrado pelo Prumo".into());
        }
        {
            let conn = Arc::clone(&conn);
            let stdout = pipes.stdout;
            std::thread::Builder::new()
                .name("mcp-hub-stdout".into())
                .spawn(move || read_loop(conn, stdout))
                .map_err(|e| e.to_string())?;
        }
        let protocol = client_init
            .and_then(|p| p.get("protocolVersion"))
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_PROTOCOL);
        let params = json!({
            "protocolVersion": protocol,
            "capabilities": {},
            "clientInfo": { "name": "prumo-hub", "version": env!("CARGO_PKG_VERSION") },
        });
        let result = conn
            .send("initialize", Some(params))
            .map_err(|e| e.to_string())
            .and_then(|(_, rx)| {
                rx.recv_timeout(INIT_TIMEOUT)
                    .map_err(|_| "o servidor MCP não respondeu ao initialize".to_string())
            })
            .and_then(|resp| {
                if self.closed.load(Ordering::SeqCst) {
                    Err("servidor MCP encerrado pelo Prumo".to_string())
                } else {
                    Ok(resp)
                }
            })
            .and_then(|resp| match resp.get("result") {
                Some(result) => Ok(result.clone()),
                None => Err(format!("initialize recusado: {}", resp["error"])),
            });
        self.starting.lock().unwrap().take();
        match result {
            Ok(init) => {
                let _ =
                    conn.write(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
                Ok((conn, init))
            }
            Err(e) => {
                conn.kill();
                Err(e)
            }
        }
    }

    /// Trata uma mensagem JSON-RPC de uma sessão. `None` para notificações e respostas.
    pub(crate) fn handle(&self, msg: &Value, session: Option<&str>) -> Option<Value> {
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id");
        match (method, id) {
            (Some("initialize"), Some(id)) => Some(match self.ensure(msg.get("params")) {
                Ok((_, init)) => json!({ "jsonrpc": "2.0", "id": id, "result": init }),
                Err(e) => rpc_error(id, -32603, e),
            }),
            (Some("notifications/cancelled"), None) => {
                self.forward_cancel(msg, session);
                None
            }
            (Some(method), Some(id)) => Some(self.request(method, msg.get("params"), id, session)),
            // `notifications/initialized` e demais notificações: o hub já inicializou.
            _ => None,
        }
    }

    fn request(
        &self,
        method: &str,
        params: Option<&Value>,
        id: &Value,
        session: Option<&str>,
    ) -> Value {
        let conn = match self.ensure(None) {
            Ok((conn, _)) => conn,
            Err(e) => return rpc_error(id, -32603, e),
        };
        let (up_id, rx) = match conn.send(method, params.cloned()) {
            Ok(sent) => sent,
            Err(e) => return rpc_error(id, -32603, format!("servidor MCP indisponível: {e}")),
        };
        let cancel_key = session.map(|s| (s.to_string(), id.to_string()));
        if let Some(key) = &cancel_key {
            self.cancels.lock().unwrap().insert(key.clone(), up_id);
        }
        let result = rx.recv_timeout(REQUEST_TIMEOUT);
        if let Some(key) = &cancel_key {
            self.cancels.lock().unwrap().remove(key);
        }
        match result {
            Ok(mut resp) => {
                resp["id"] = id.clone();
                resp
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                conn.pending.lock().unwrap().remove(&up_id);
                rpc_error(id, -32603, "o servidor MCP não respondeu a tempo")
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                rpc_error(id, -32603, "o servidor MCP encerrou")
            }
        }
    }

    fn forward_cancel(&self, msg: &Value, session: Option<&str>) {
        let (Some(session), Some(request_id)) = (session, msg["params"].get("requestId")) else {
            return;
        };
        let key = (session.to_string(), request_id.to_string());
        let Some(up_id) = self.cancels.lock().unwrap().get(&key).copied() else {
            return;
        };
        let conn = self.state.lock().unwrap().conn.clone();
        if let Some(conn) = conn {
            let mut params = msg["params"].clone();
            params["requestId"] = json!(up_id);
            let _ = conn.write(&json!({
                "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params
            }));
        }
    }

    /// Esquece os pedidos de uma sessão encerrada (`DELETE`).
    pub(crate) fn end_session(&self, session: &str) {
        self.cancels
            .lock()
            .unwrap()
            .retain(|(s, _), _| s != session);
    }

    pub(crate) fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // Quem está no `initialize` segura o `state` por até `INIT_TIMEOUT`: encerra antes.
        let starting = self.starting.lock().unwrap().take();
        if let Some(conn) = starting {
            conn.kill();
        }
        let mut state = self.state.lock().unwrap();
        if let Some(conn) = state.conn.take() {
            conn.kill();
        }
        state.init = None;
    }
}
