//! Hub com um MCP falso em memória: uma instância para várias sessões, ids sem colisão,
//! encerramento sem sessões e volta ao MCP próprio quando o servidor não sobe.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::upstream::{Pipes, Spawner};
use super::*;

#[derive(Default, Clone)]
struct Counters {
    spawns: Arc<AtomicUsize>,
    inits: Arc<AtomicUsize>,
    kills: Arc<AtomicUsize>,
}

/// MCP falso: responde `initialize` e `tools/call` (`{"text", "delay_ms"}`) em threads, então
/// respostas saem fora de ordem.
struct Fake {
    counters: Counters,
    fail: bool,
    /// Atraso do `initialize` (um `npx` baixando o pacote).
    init_delay: Duration,
}

type SharedOut = Arc<Mutex<Option<std::io::PipeWriter>>>;

fn reply(out: &SharedOut, msg: Value) {
    if let Some(w) = out.lock().unwrap().as_mut() {
        let _ = writeln!(w, "{msg}");
        let _ = w.flush();
    }
}

impl Spawner for Fake {
    fn spawn(&self) -> std::io::Result<Pipes> {
        if self.fail {
            return Err(std::io::Error::other("comando inexistente"));
        }
        self.counters.spawns.fetch_add(1, Ordering::SeqCst);
        let (in_r, in_w) = std::io::pipe()?;
        let (out_r, out_w) = std::io::pipe()?;
        let out: SharedOut = Arc::new(Mutex::new(Some(out_w)));
        let inits = Arc::clone(&self.counters.inits);
        let init_delay = self.init_delay;
        let server_out = Arc::clone(&out);
        std::thread::spawn(move || {
            for line in BufReader::new(in_r).lines().map_while(Result::ok) {
                let msg: Value = serde_json::from_str(&line).unwrap();
                let id = msg["id"].clone();
                match msg["method"].as_str() {
                    Some("initialize") => {
                        std::thread::sleep(init_delay);
                        inits.fetch_add(1, Ordering::SeqCst);
                        reply(
                            &server_out,
                            json!({"jsonrpc":"2.0","id":id,"result":{
                                "protocolVersion": msg["params"]["protocolVersion"],
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "falso", "version": "1"}}}),
                        );
                    }
                    Some("tools/call") => {
                        let out = Arc::clone(&server_out);
                        std::thread::spawn(move || {
                            let args = &msg["params"]["arguments"];
                            let delay = args["delay_ms"].as_u64().unwrap_or(0);
                            std::thread::sleep(Duration::from_millis(delay));
                            reply(
                                &out,
                                json!({"jsonrpc":"2.0","id":id,"result":{
                                    "content":[{"type":"text","text": args["text"]}]}}),
                            );
                        });
                    }
                    _ => {}
                }
            }
        });
        let kills = Arc::clone(&self.counters.kills);
        Ok(Pipes {
            stdin: Box::new(in_w),
            stdout: Box::new(out_r),
            kill: Box::new(move || {
                kills.fetch_add(1, Ordering::SeqCst);
                out.lock().unwrap().take();
            }),
        })
    }
}

fn fake(counters: &Counters) -> Box<dyn Spawner> {
    Box::new(Fake {
        counters: counters.clone(),
        fail: false,
        init_delay: Duration::ZERO,
    })
}

fn rpc(url: &str, msg: Value, session: Option<&str>) -> (Value, Option<String>) {
    let headers: Vec<(&str, &str)> = session
        .map(|s| vec![("Mcp-Session-Id", s)])
        .unwrap_or_default();
    let resp = http::post(url, msg.to_string().as_bytes(), &headers).unwrap();
    assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
    let session = resp.header("mcp-session-id").map(str::to_string);
    (serde_json::from_slice(&resp.body).unwrap(), session)
}

fn init(url: &str) -> String {
    let (resp, session) = rpc(
        url,
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
        None,
    );
    assert_eq!(resp["result"]["serverInfo"]["name"], "falso");
    session.expect("initialize devolve Mcp-Session-Id")
}

fn call(url: &str, session: &str, text: &str, delay_ms: u64) -> Value {
    rpc(
        url,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"eco","arguments":{"text":text,"delay_ms":delay_ms}}}),
        Some(session),
    )
    .0
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "esperando {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn sessoes_compartilham_um_servidor_e_ids_iguais_nao_colidem() {
    let hub = Hub::start(Duration::from_secs(60)).unwrap();
    let counters = Counters::default();
    let a = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    let b = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    assert_eq!(a.url(), b.url());

    let workers: Vec<_> = [("A", 300), ("B", 0), ("C", 150)]
        .into_iter()
        .map(|(text, delay)| {
            let url = a.url().to_string();
            std::thread::spawn(move || {
                let session = init(&url);
                // Todas as sessões usam o id 1; a mais lenta responde por último.
                let resp = call(&url, &session, text, delay);
                assert_eq!(resp["id"], 1);
                resp["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
        })
        .collect();
    let got: Vec<String> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(got, ["A", "B", "C"]);
    assert_eq!(counters.spawns.load(Ordering::SeqCst), 1, "um processo só");
    assert_eq!(counters.inits.load(Ordering::SeqCst), 1, "um initialize só");
    assert_eq!(hub.running_count(), 1);
}

#[test]
fn sem_sessoes_o_servidor_encerra_depois_do_prazo() {
    let hub = Hub::start(Duration::from_millis(150)).unwrap();
    let counters = Counters::default();
    let lease = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    wait_until("o servidor subir", || hub.running_count() == 1);
    let other = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    drop(lease);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(hub.running_count(), 1, "ainda há uma sessão");
    drop(other);
    wait_until("o servidor encerrar", || hub.running_count() == 0);
    assert_eq!(counters.kills.load(Ordering::SeqCst), 1);
    // Sessão nova depois disso sobe outro processo.
    let _again = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    wait_until("o servidor subir de novo", || hub.running_count() == 1);
    assert_eq!(counters.spawns.load(Ordering::SeqCst), 2);
}

#[test]
fn servidor_que_nao_sobe_devolve_a_sessao_ao_mcp_proprio() {
    let hub = Hub::start(Duration::from_secs(60)).unwrap();
    let failing = || {
        Box::new(Fake {
            counters: Counters::default(),
            fail: true,
            init_delay: Duration::ZERO,
        }) as Box<dyn Spawner>
    };
    let first = hub.lease_with("k".into(), None, failing()).unwrap();
    // A primeira sessão recebe erro JSON-RPC (não trava); as seguintes nem usam o hub.
    let (resp, _) = rpc(
        first.url(),
        json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{}}),
        None,
    );
    assert_eq!(resp["id"], 7);
    assert!(
        resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("iniciar")
    );
    assert!(hub.lease_with("k".into(), None, failing()).is_none());
}

#[test]
fn pedir_instancia_nao_espera_o_servidor_subir() {
    let hub = Hub::start(Duration::from_secs(60)).unwrap();
    let counters = Counters::default();
    let slow = || {
        Box::new(Fake {
            counters: counters.clone(),
            fail: false,
            init_delay: Duration::from_secs(2),
        }) as Box<dyn Spawner>
    };
    let _first = hub.lease_with("k".into(), None, slow()).unwrap();
    wait_until("o servidor começar a subir", || {
        counters.spawns.load(Ordering::SeqCst) == 1
    });
    // A segunda conversa (thread da UI) não fica presa no `initialize` da primeira.
    let start = Instant::now();
    let _second = hub.lease_with("k".into(), None, slow()).unwrap();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "lease esperou {:?}",
        start.elapsed()
    );
    wait_until("o servidor subir", || {
        counters.inits.load(Ordering::SeqCst) == 1
    });
    assert_eq!(counters.spawns.load(Ordering::SeqCst), 1, "um processo só");
}

fn raw(hub_url: &str, request: &str) -> String {
    let (host, _) = http::split_url(hub_url).unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    // No Windows, um reset depois da resposta (conexão já fechada pelo hub) vira erro na
    // leitura mesmo com os dados recebidos, e o teste falhava às vezes com a máquina ocupada.
    // O `read_to_end` mantém o que chegou; as asserções conferem o conteúdo.
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn sse_token_e_origem() {
    let hub = Hub::start(Duration::from_secs(60)).unwrap();
    let counters = Counters::default();
    let lease = hub.lease_with("k".into(), None, fake(&counters)).unwrap();
    let (_, path) = http::split_url(lease.url()).unwrap();
    let body = r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{}}"#;
    let request = |path: &str, extra: &str| {
        format!(
            "POST {path} HTTP/1.1\r\nHost: x\r\nAccept: application/json, text/event-stream\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    let sse = raw(lease.url(), &request(path, ""));
    assert!(sse.starts_with("HTTP/1.1 200"), "{sse}");
    assert!(
        sse.contains("text/event-stream") && sse.contains("event: message\ndata: {"),
        "{sse}"
    );
    assert!(
        sse.to_ascii_lowercase().contains("mcp-session-id:"),
        "{sse}"
    );

    let wrong = path.replacen(&hub.token, "outro-token", 1);
    assert!(raw(lease.url(), &request(&wrong, "")).starts_with("HTTP/1.1 404"));
    let page = request(path, "Origin: http://exemplo.test\r\n");
    assert!(raw(lease.url(), &page).starts_with("HTTP/1.1 403"));
    let get = format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
    assert!(raw(lease.url(), &get).starts_with("HTTP/1.1 405"));
    // Notificação: 202 sem corpo.
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let resp = http::post(lease.url(), note.as_bytes(), &[]).unwrap();
    assert_eq!(resp.status, 202);
}

#[test]
fn chave_muda_com_config_e_pasta() {
    let env = BTreeMap::from([("CHAVE".to_string(), "a".to_string())]);
    let other_env = BTreeMap::from([("CHAVE".to_string(), "b".to_string())]);
    let args = vec!["-y".to_string(), "pkg-exemplo".to_string()];
    let key = |env: &BTreeMap<String, String>, cwd: &str| {
        instance_key("supabase app", "npx", &args, env, Some(Path::new(cwd)))
    };
    assert_eq!(
        key(&env, "C:/projeto-exemplo"),
        key(&env, "c:/PROJETO-EXEMPLO")
    );
    assert_ne!(
        key(&env, "C:/projeto-exemplo"),
        key(&other_env, "C:/projeto-exemplo")
    );
    assert_ne!(key(&env, "C:/projeto-exemplo"), key(&env, "C:/outro"));
    assert!(key(&env, "C:/x").starts_with("supabase_app-"));

    // Instância global ignora a pasta, mas ainda separa por config/env e não colide com por-projeto.
    let global_a = instance_key("supabase app", "npx", &args, &env, None);
    let global_b = instance_key("supabase app", "npx", &args, &other_env, None);
    assert_ne!(global_a, key(&env, "C:/projeto-exemplo"));
    assert_ne!(global_a, global_b);
    assert!(global_a.starts_with("supabase_app-"));
}

#[test]
fn expande_variaveis_como_o_claude() {
    let lookup = |name: &str| (name == "HOME_X").then(|| "C:/casa".to_string());
    assert_eq!(process::expand_vars("${HOME_X}/a", lookup), "C:/casa/a");
    assert_eq!(process::expand_vars("${NADA:-padrao}", lookup), "padrao");
    assert_eq!(process::expand_vars("${NADA}", lookup), "${NADA}");
    assert_eq!(process::expand_vars("sem ${ fim", lookup), "sem ${ fim");
}

#[test]
fn ponte_do_codex_troca_comando_e_args() {
    let args = sessions::bridge_args(
        "pkg-exemplo",
        Path::new(r"C:\Apps\prumo\prumo.exe"),
        "http://127.0.0.1:5/t/k",
    );
    // O Codex lê o valor do `-c` como TOML: confere o que ele vai entender.
    let value = |arg: &str, key: &str| {
        let (k, v) = arg.split_once('=').unwrap();
        assert_eq!(k, key);
        toml::from_str::<toml::Table>(&format!("v = {v}")).unwrap()["v"].clone()
    };
    assert_eq!(args[0], "-c");
    assert_eq!(args[2], "-c");
    assert_eq!(
        value(&args[1], "mcp_servers.pkg-exemplo.command").as_str(),
        Some(r"C:\Apps\prumo\prumo.exe")
    );
    let list = value(&args[3], "mcp_servers.pkg-exemplo.args");
    let list: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(list, ["--mcp-bridge", "http://127.0.0.1:5/t/k"]);
}

#[test]
fn liberar_a_pasta_encerra_o_servidor_sem_esperar_o_initialize() {
    let hub = Hub::start(Duration::from_secs(60)).unwrap();
    let counters = Counters::default();
    let slow = Box::new(Fake {
        counters: counters.clone(),
        fail: false,
        init_delay: Duration::from_secs(30),
    });
    let dir = std::path::PathBuf::from(r"C:\dados\pools\exec\s3");
    let lease = hub.lease_with("k".into(), Some(dir), slow).unwrap();
    wait_until("o servidor começar a subir", || {
        counters.spawns.load(Ordering::SeqCst) == 1
    });
    let start = Instant::now();
    hub.release_dir(Path::new(r"\\?\C:\Dados\pools\exec\s3\"));
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(counters.kills.load(Ordering::SeqCst), 1);
    // A instância saiu do mapa: a ponte de uma sessão antiga recebe 404 e nada sobe de novo.
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    assert_eq!(
        http::post(lease.url(), body.as_bytes(), &[])
            .unwrap()
            .status,
        404
    );
    assert_eq!(counters.spawns.load(Ordering::SeqCst), 1);
}

#[test]
fn pasta_liberada_compara_sem_prefixo_nem_caixa() {
    let dir = Path::new(r"C:\Dados\pools\s3");
    assert!(same_or_inside(Path::new(r"\\?\c:\dados\pools\s3"), dir));
    assert!(same_or_inside(Path::new("C:/dados/pools/s3/sub"), dir));
    assert!(!same_or_inside(Path::new(r"C:\dados\pools\s31"), dir));
}
