use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const EXPECTED_CWD: &str = "PRUMO_TEST_FAKE_CODEX_CWD";

pub(super) fn command(cwd: &Path) -> Command {
    let (_, test_name) = concat!(module_path!(), "::serve").split_once("::").unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", test_name, "--ignored", "--quiet", "--no-capture"])
        .env(EXPECTED_CWD, cwd);
    command
}

#[test]
#[ignore = "processo auxiliar executado pelo teste de integração JSON-RPC"]
fn serve() {
    let Some(cwd) = std::env::var_os(EXPECTED_CWD).map(PathBuf::from) else {
        return;
    };
    let mut stdout = io::stdout().lock();
    let mut send = |message: Value| {
        writeln!(stdout, "{message}").unwrap();
        stdout.flush().unwrap();
    };
    let mut reviewed = false;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &request["id"];
        if id.is_null() {
            continue;
        }
        let Some(method) = request["method"].as_str() else {
            assert_eq!(id, "server-1");
            assert_eq!(request["result"]["decision"], "decline");
            continue;
        };
        let params = &request["params"];
        let result = match method {
            "initialize" => json!({
                "userAgent": "fake-codex", "codexHome": "C:/fake/.codex",
                "platformFamily": "windows", "platformOs": "windows",
            }),
            "model/list" => json!({
                "data": [{"id": "visible", "hidden": false}, {"id": "hidden", "hidden": true}],
            }),
            "roundtrip" => {
                send(notification("server/notice", json!({"ok": true})));
                send(json!({
                    "jsonrpc": "2.0", "id": "server-1", "method": "item/permissions/requestApproval",
                    "params": {"itemId": "item-1"},
                }));
                json!({"method": method})
            }
            "skills/list" => {
                assert_eq!(params["cwds"], json!([cwd]));
                json!({"data": [{
                    "cwd": std::env::current_dir().unwrap(),
                    "skills": [
                        {"name": "revisar", "description": "Revisar", "path": cwd.join("projeto").join("SKILL.md"), "enabled": true},
                        {"name": "revisar", "description": "Revisar", "path": cwd.join("usuario").join("SKILL.md"), "enabled": true},
                        {"name": "desabilitada", "description": "Oculta", "path": cwd.join("oculta").join("SKILL.md"), "enabled": false},
                    ],
                }]})
            }
            "turn/start" => {
                let input = params["input"].as_array().unwrap();
                assert_eq!(input[0]["text"], "$revisar confira os testes");
                let skill = input.iter().find(|item| item["type"] == "skill").unwrap();
                assert_eq!(skill["name"], "revisar");
                assert_eq!(skill["path"], json!(cwd.join("usuario").join("SKILL.md")));
                let confirmation = cwd.join("confirmar-envio");
                let deadline = Instant::now() + Duration::from_secs(5);
                while !confirmation.exists() {
                    assert!(Instant::now() < deadline, "o teste não confirmou o envio");
                    std::thread::sleep(Duration::from_millis(10));
                }
                send(notification(
                    "item/completed",
                    json!({"threadId": "t1", "item": {"type": "agentMessage", "text": "Resposta da skill"}}),
                ));
                send(turn("turn/completed", "turn-skill", "completed"));
                json!({"turn": {"id": "turn-skill"}})
            }
            "thread/compact/start" | "review/start" => {
                assert_eq!(params["threadId"], "t1");
                if method == "review/start" {
                    assert_eq!(params["target"]["type"], "uncommittedChanges");
                    assert_eq!(params["delivery"], "inline");
                    if reviewed {
                        send(json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32602, "message": "Revisao indisponivel"},
                        }));
                        continue;
                    }
                    reviewed = true;
                    send(notification(
                        "item/completed",
                        json!({"threadId": "t1", "item": {"type": "exitedReviewMode", "review": "Resultado da revisao"}}),
                    ));
                }
                send(turn("turn/started", method, "inProgress"));
                send(turn("turn/completed", method, "completed"));
                json!({})
            }
            _ => panic!("método JSON-RPC inesperado: {method}"),
        };
        send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn turn(method: &str, id: &str, status: &str) -> Value {
    notification(
        method,
        json!({"threadId": "t1", "turn": {"id": id, "status": status}}),
    )
}
