//! Servidor MCP falso: o próprio binário de testes, chamado para rodar só o `serve`.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

const MODE: &str = "PRUMO_TEST_FAKE_MCP";
/// No modo `mudo`, onde gravar o PID de um processo neto.
pub(super) const PID_FILE: &str = "PRUMO_TEST_FAKE_MCP_PID";

pub(super) fn command(mode: &str) -> (String, Vec<String>, BTreeMap<String, String>) {
    let (_, test_name) = concat!(module_path!(), "::serve").split_once("::").unwrap();
    let args = ["--exact", test_name, "--ignored", "--quiet", "--no-capture"]
        .map(str::to_string)
        .to_vec();
    (
        std::env::current_exe().unwrap().display().to_string(),
        args,
        BTreeMap::from([(MODE.to_string(), mode.to_string())]),
    )
}

#[test]
#[ignore = "processo auxiliar dos testes de conexão"]
// O neto do modo `mudo` fica vivo de propósito, para o teste ver a árvore ser encerrada.
#[allow(clippy::zombie_processes)]
fn serve() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    if mode == "sai" {
        eprintln!("erro: faltou a chave");
        std::process::exit(3);
    }
    if mode == "mudo" {
        if let Ok(file) = std::env::var(PID_FILE) {
            let child = Command::new("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            std::fs::write(file, child.id().to_string()).unwrap();
        }
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let mut stdout = io::stdout().lock();
    let mut send = |message: Value| {
        writeln!(stdout, "\n{message}").unwrap();
        stdout.flush().unwrap();
    };
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = request["id"].clone();
        if id.is_null() {
            continue;
        }
        let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
        match request["method"].as_str().unwrap_or_default() {
            "initialize" if mode == "recusa" => send(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32602, "message": "versão não aceita"},
            })),
            "initialize" => {
                // Um aviso antes da resposta, como vários servidores mandam.
                send(json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}}));
                send(reply(
                    json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
                ));
            }
            "tools/list" if mode == "sem-lista" => send(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "sem ferramentas"},
            })),
            "tools/list" if request["params"]["cursor"].is_null() => send(reply(
                json!({"tools": [{"name": "a"}, {"name": "b"}], "nextCursor": "2"}),
            )),
            "tools/list" => send(reply(json!({"tools": [{"name": "c"}]}))),
            _ => {}
        }
    }
}
