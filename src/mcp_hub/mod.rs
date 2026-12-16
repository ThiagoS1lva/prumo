//! Hub de MCPs: sobe cada servidor MCP stdio uma vez por projeto e o compartilha entre as
//! conversas por HTTP local (`docs/mcp-hub.md`).
//!
//! Sem o hub cada conversa do Claude e do Codex abre a própria cópia de cada MCP (um MCP por
//! `npx` são dois `node.exe`). Com ele as sessões recebem `http://127.0.0.1:<porta>/<token>/<chave>`
//! no lugar do comando: o Claude pelo `--mcp-config`, o Codex pela ponte `prumo.exe --mcp-bridge`.
//! A chave sai da própria config (comando, args, env e pasta), então nada aqui conhece pacote
//! nenhum: MCP novo entra sozinho, e o usuário marca como "instância própria" os que têm estado.

mod bridge;
/// Também usado pela ponte da orquestração (`orchestration::bridge`).
pub(crate) mod http;
mod process;
mod sessions;
#[cfg(test)]
mod tests;
mod upstream;

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;

pub use bridge::run as run_bridge;
pub use sessions::codex_overrides;
use upstream::{Spawner, Upstream};

/// Sem nenhuma conversa usando, o servidor fica de pé por este tempo (conversa reaberta logo
/// depois reaproveita).
const IDLE_GRACE: Duration = Duration::from_secs(60);
/// Intervalo dos comentários SSE que mantêm viva a resposta de uma ferramenta demorada.
const KEEPALIVE: Duration = Duration::from_secs(20);

static ENABLED: AtomicBool = AtomicBool::new(false);
static EXCLUSIVE: RwLock<Vec<String>> = RwLock::new(Vec::new());
static GLOBAL_SERVERS: RwLock<Vec<String>> = RwLock::new(Vec::new());
static GLOBAL: OnceLock<Option<Arc<Hub>>> = OnceLock::new();

/// Liga ou desliga o compartilhamento (opção das configurações). Vale para sessões novas.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// MCPs que continuam com uma instância por conversa (têm estado: navegador, terminal).
pub fn set_exclusive(names: Vec<String>) {
    *EXCLUSIVE.write().unwrap_or_else(|e| e.into_inner()) = names;
}

fn is_exclusive(name: &str) -> bool {
    EXCLUSIVE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|n| n == name)
}

/// MCPs que compartilham uma única instância entre todos os projetos (não dependem da pasta).
pub fn set_global(names: Vec<String>) {
    *GLOBAL_SERVERS.write().unwrap_or_else(|e| e.into_inner()) = names;
}

fn is_global(name: &str) -> bool {
    GLOBAL_SERVERS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|n| n == name)
}

fn global() -> Option<Arc<Hub>> {
    GLOBAL.get_or_init(|| Hub::start(IDLE_GRACE).ok()).clone()
}

/// Pede a instância compartilhada de um MCP stdio para a pasta `cwd`. `None` quando o hub está
/// desligado, o MCP é exclusivo, não é stdio ou falhou ao subir há pouco: a sessão usa o próprio.
pub fn lease(
    name: &str,
    transport: &crate::sources::mcp::McpTransport,
    cwd: &Path,
) -> Option<Lease> {
    let crate::sources::mcp::McpTransport::Stdio { command, args, env } = transport else {
        return None;
    };
    if !is_enabled() || is_exclusive(name) {
        return None;
    }
    let global_mode = is_global(name);
    let key = instance_key(name, command, args, env, (!global_mode).then_some(cwd));
    // Instância global roda fora de uma pasta de projeto específica para não travar worktrees.
    let spawn_cwd = if global_mode {
        directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .unwrap_or_else(|| cwd.to_path_buf())
    } else {
        cwd.to_path_buf()
    };
    let dir = (!global_mode).then(|| spawn_cwd.clone());
    let spawner = process::ProcessSpawner {
        command: command.clone(),
        args: args.clone(),
        env: env.clone(),
        cwd: spawn_cwd,
    };
    global()?.lease_with(key, dir, Box::new(spawner))
}

/// Encerra já as instâncias que rodam dentro de `dir` (worktree da orquestração prestes a ser
/// movida ou removida). No Windows um processo com a pasta como diretório atual trava o
/// `git worktree move`; esperar o `IDLE_GRACE` não basta.
pub fn release_dir(dir: &Path) {
    if let Some(Some(hub)) = GLOBAL.get() {
        hub.release_dir(dir);
    }
}

fn same_or_inside(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
        s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s)
    };
    let (path, dir) = (norm(path), norm(dir));
    let dir = dir.trim_end_matches('\\');
    path == dir || path.starts_with(&format!("{dir}\\"))
}

/// Chave estável dentro do processo: o nome só ajuda a ler a URL; quem decide é a config.
/// `cwd: None` indica instância global (compartilhada entre todos os projetos).
fn instance_key(
    name: &str,
    command: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    command.hash(&mut h);
    args.hash(&mut h);
    env.hash(&mut h);
    match cwd {
        Some(dir) => dir.to_string_lossy().to_lowercase().hash(&mut h),
        None => "@global".hash(&mut h),
    }
    let label: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("{label}-{:016x}", h.finish())
}

struct Instance {
    upstream: Arc<Upstream>,
    /// Pasta em que o processo roda (`None` na instância global).
    dir: Option<std::path::PathBuf>,
    leases: AtomicUsize,
    idle_since: Mutex<Option<Instant>>,
}

pub(crate) struct Hub {
    port: u16,
    token: String,
    instances: Mutex<HashMap<String, Arc<Instance>>>,
    idle_grace: Duration,
}

/// Uma sessão usando uma instância. Ao largar, a instância pode ser encerrada.
pub struct Lease {
    hub: Arc<Hub>,
    key: String,
    url: String,
}

impl Lease {
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.hub.release(&self.key);
    }
}

impl Hub {
    pub(crate) fn start(idle_grace: Duration) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let hub = Arc::new(Self {
            port: listener.local_addr()?.port(),
            token: uuid::Uuid::new_v4().simple().to_string(),
            instances: Mutex::new(HashMap::new()),
            idle_grace,
        });
        let weak = Arc::downgrade(&hub);
        std::thread::Builder::new()
            .name("mcp-hub-accept".into())
            .spawn(move || accept_loop(listener, weak.clone()))?;
        let weak = Arc::downgrade(&hub);
        std::thread::Builder::new()
            .name("mcp-hub-reaper".into())
            .spawn(move || reap_loop(weak, idle_grace))?;
        Ok(hub)
    }

    pub(crate) fn lease_with(
        self: &Arc<Self>,
        key: String,
        dir: Option<std::path::PathBuf>,
        spawner: Box<dyn Spawner>,
    ) -> Option<Lease> {
        // A contagem sobe com o mapa travado: senão o `reap` podia remover a instância entre a
        // busca e o incremento, e a sessão ficava com uma URL que dá 404.
        let inst = {
            let mut map = self.instances.lock().unwrap();
            let inst = Arc::clone(map.entry(key.clone()).or_insert_with(|| {
                Arc::new(Instance {
                    upstream: Arc::new(Upstream::new(spawner)),
                    dir,
                    leases: AtomicUsize::new(0),
                    idle_since: Mutex::new(None),
                })
            }));
            if inst.upstream.failed_recently() {
                return None;
            }
            inst.leases.fetch_add(1, Ordering::SeqCst);
            *inst.idle_since.lock().unwrap() = None;
            inst
        };
        // Não bloqueia: chamado da thread da UI enquanto outro servidor pode estar subindo.
        if !inst.upstream.is_running() {
            inst.upstream.warm();
        }
        Some(Lease {
            hub: Arc::clone(self),
            url: format!("http://127.0.0.1:{}/{}/{}", self.port, self.token, key),
            key,
        })
    }

    fn release(&self, key: &str) {
        let map = self.instances.lock().unwrap();
        if let Some(inst) = map.get(key)
            && inst.leases.fetch_sub(1, Ordering::SeqCst) == 1
        {
            *inst.idle_since.lock().unwrap() = Some(Instant::now());
        }
    }

    fn release_dir(&self, dir: &Path) {
        let gone: Vec<Arc<Instance>> = {
            let mut map = self.instances.lock().unwrap();
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, inst)| inst.dir.as_deref().is_some_and(|d| same_or_inside(d, dir)))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        for inst in gone {
            inst.upstream.shutdown();
        }
    }

    /// Encerra as instâncias sem sessão há mais de `idle_grace`.
    fn reap(&self) {
        let idle: Vec<Arc<Instance>> = {
            let mut map = self.instances.lock().unwrap();
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, inst)| {
                    inst.leases.load(Ordering::SeqCst) == 0
                        && inst
                            .idle_since
                            .lock()
                            .unwrap()
                            .is_some_and(|at| at.elapsed() >= self.idle_grace)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        for inst in idle {
            inst.upstream.shutdown();
        }
    }

    /// Quantos servidores estão rodando.
    #[cfg(test)]
    pub(crate) fn running_count(&self) -> usize {
        let map = self.instances.lock().unwrap();
        map.values().filter(|i| i.upstream.is_running()).count()
    }

    fn upstream_for(&self, path: &str) -> Option<Arc<Upstream>> {
        let mut parts = path.trim_start_matches('/').splitn(2, '/');
        let (token, key) = (parts.next()?, parts.next()?);
        if token != self.token {
            return None;
        }
        let key = key.split('?').next().unwrap_or(key);
        let map = self.instances.lock().unwrap();
        map.get(key).map(|inst| Arc::clone(&inst.upstream))
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        for inst in self.instances.lock().unwrap().values() {
            inst.upstream.shutdown();
        }
    }
}

fn accept_loop(listener: TcpListener, hub: Weak<Hub>) {
    for stream in listener.incoming() {
        let Some(hub) = hub.upgrade() else { return };
        let Ok(stream) = stream else { continue };
        let _ = std::thread::Builder::new()
            .name("mcp-hub-conn".into())
            .spawn(move || serve(&hub, stream));
    }
}

fn reap_loop(hub: Weak<Hub>, grace: Duration) {
    let tick = (grace / 4).clamp(Duration::from_millis(50), Duration::from_secs(15));
    loop {
        std::thread::sleep(tick);
        match hub.upgrade() {
            Some(hub) => hub.reap(),
            None => return,
        }
    }
}

const JSON: (&str, &str) = ("Content-Type", "application/json");

fn serve(hub: &Hub, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let req = match http::read_request(&mut BufReader::new(stream)) {
        Ok(req) => req,
        Err(_) => {
            let _ = http::write_response(&mut writer, 400, &[], b"");
            return;
        }
    };
    // Página aberta no navegador não fala com o hub (proteção contra DNS rebinding).
    if req.header("origin").is_some_and(|o| o != "null") {
        let _ = http::write_response(&mut writer, 403, &[], b"");
        return;
    }
    let Some(upstream) = hub.upstream_for(&req.path) else {
        let _ = http::write_response(&mut writer, 404, &[], b"");
        return;
    };
    let session = req.header("mcp-session-id").map(str::to_string);
    match req.method.as_str() {
        "POST" => post(&upstream, &req, session, &mut writer),
        "DELETE" => {
            if let Some(s) = &session {
                upstream.end_session(s);
            }
            let _ = http::write_response(&mut writer, 200, &[], b"");
        }
        // Sem fluxo de notificações do servidor: o transporte permite recusar o GET.
        _ => {
            let _ = http::write_response(&mut writer, 405, &[("Allow", "POST, DELETE")], b"");
        }
    }
}

fn post(upstream: &Arc<Upstream>, req: &http::Request, session: Option<String>, w: &mut TcpStream) {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        let err =
            br#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"JSON invalido"}}"#;
        let _ = http::write_response(w, 400, &[JSON], err);
        return;
    };
    let batch = body.is_array();
    let msgs: Vec<Value> = match body {
        Value::Array(list) => list,
        one => vec![one],
    };
    let is_init = msgs
        .iter()
        .any(|m| m.get("method").and_then(Value::as_str) == Some("initialize"));
    let session = if is_init {
        Some(uuid::Uuid::new_v4().to_string())
    } else {
        session
    };
    let has_request = msgs
        .iter()
        .any(|m| m.get("method").is_some() && m.get("id").is_some());
    if !has_request {
        for m in &msgs {
            upstream.handle(m, session.as_deref());
        }
        let _ = http::write_response(w, 202, &[], b"");
        return;
    }
    let mut extra: Vec<(&str, &str)> = Vec::new();
    if is_init && let Some(s) = &session {
        extra.push(("Mcp-Session-Id", s));
    }
    // Responde numa thread para poder mandar keepalive enquanto a ferramenta roda.
    let (tx, rx) = crossbeam_channel::bounded(1);
    {
        let upstream = Arc::clone(upstream);
        let session = session.clone();
        std::thread::spawn(move || {
            let out: Vec<Value> = msgs
                .iter()
                .filter_map(|m| upstream.handle(m, session.as_deref()))
                .collect();
            let _ = tx.send(out);
        });
    }
    let sse = req
        .header("accept")
        .is_some_and(|a| a.contains("text/event-stream"));
    if sse {
        if http::write_sse_head(w, &extra).is_err() {
            return;
        }
        let out = loop {
            match rx.recv_timeout(KEEPALIVE) {
                Ok(out) => break out,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if w.write_all(b": keepalive\n\n")
                        .and_then(|_| w.flush())
                        .is_err()
                    {
                        return;
                    }
                }
                Err(_) => return,
            }
        };
        for msg in out {
            let _ = write!(w, "event: message\ndata: {msg}\n\n");
        }
        let _ = w.flush();
    } else {
        let Ok(out) = rx.recv() else { return };
        let value = if batch {
            Value::Array(out)
        } else {
            out.into_iter().next().unwrap_or(Value::Null)
        };
        extra.push(JSON);
        let _ = http::write_response(w, 200, &extra, value.to_string().as_bytes());
    }
}
