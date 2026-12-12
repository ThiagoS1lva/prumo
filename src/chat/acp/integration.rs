//! Servidor ACP simulado em outro processo, sem CLI instalado ou chamadas de modelo.
use super::*;
use crate::chat::backend::SessionConfig;
use std::io::{self, BufRead, Write};
use std::process::Command;
use std::time::Duration;

const SCENARIO: &str = "PRUMO_TEST_ACP_SCENARIO";

fn command(scenario: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "chat::acp::integration::servidor_acp",
        "--nocapture",
    ])
    .env(SCENARIO, scenario);
    cmd
}

fn reply(id: &Value, result: Value) {
    println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
    io::stdout().flush().unwrap();
}

#[test]
fn servidor_acp() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    println!();
    let mut turn = Value::Null;
    let mut options = Vec::new();
    for line in io::stdin().lock().lines() {
        let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &req["id"];
        let params = &req["params"];
        match req["method"].as_str().unwrap() {
            "initialize" => {
                let caps = &params["clientCapabilities"];
                if scenario == "agy" {
                    assert_eq!(params, &acp_protocol::initialize_params());
                    reply(
                        id,
                        json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
                    );
                    continue;
                }
                assert_eq!(caps["auth"]["terminal"], true);
                assert!(caps["elicitation"]["form"].is_object());
                assert!(caps["session"]["compaction"].is_object());
                reply(
                    id,
                    json!({"protocolVersion":1,"agentCapabilities":{
                        "loadSession":true,"promptCapabilities":{"image":true,"embeddedContext":true},
                        "sessionCapabilities":{"list":{},"resume":{}}
                    }}),
                );
            }
            "session/list" => {
                assert_eq!(scenario, "list");
                assert_eq!(params["cursor"], "p2");
                reply(
                    id,
                    json!({"sessions":[{"sessionId":"sessao-teste"}],"nextCursor":"p3"}),
                );
                return;
            }
            method @ ("session/new" | "session/load" | "session/resume") => {
                if scenario == "agy" {
                    assert_eq!(method, "session/load");
                    reply(id, json!({}));
                    continue;
                }
                assert_eq!(method, format!("session/{scenario}"));
                assert!(std::path::Path::new(params["cwd"].as_str().unwrap()).is_absolute());
                assert_eq!(params["mcpServers"], json!([]));
                if scenario == "new" {
                    assert!(params.get("sessionId").is_none());
                } else {
                    assert_eq!(params["sessionId"], "sessao-teste");
                }
                if scenario == "load" {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sessao-teste","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"replay"}}}})
                    );
                }
                reply(
                    id,
                    serde_json::from_str(include_str!(
                        "../../../tests/fixtures/opencode/abertura-simulada.json"
                    ))
                    .unwrap(),
                );
            }
            "session/set_config_option" => {
                options.push((params["configId"].clone(), params["value"].clone()));
                reply(id, json!({}));
            }
            "session/set_mode" => {
                if scenario == "agy" {
                    assert_eq!(params["modeId"], "accept-edits");
                    assert_eq!(options[0], (json!("thought_level"), json!("high")));
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sessao-teste","update":{"sessionUpdate":"current_mode_update","currentModeId":"accept-edits"}}})
                    );
                    return;
                }
                assert_eq!(params["modeId"], "revisor");
                options.push((json!("mode"), params["modeId"].clone()));
                reply(id, json!({}));
            }
            "session/prompt" => {
                assert_eq!(
                    options,
                    vec![
                        (json!("model"), json!("local/exemplo")),
                        (json!("effort"), json!("high")),
                        (json!("mode"), json!("revisor"))
                    ]
                );
                assert_eq!(params["sessionId"], "sessao-teste");
                let blocks = &params["prompt"];
                assert_eq!(blocks[0]["type"], "image");
                assert_eq!(blocks[1]["text"], "pergunta");
                assert_eq!(blocks[2]["resource"]["text"], "contexto");
                turn = id.clone();
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sessao-teste","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"respondendo"}}}})
                );
                io::stdout().flush().unwrap();
            }
            "session/cancel" => {
                assert!(id.is_null());
                assert_eq!(params["sessionId"], "sessao-teste");
                assert!(!turn.is_null());
                reply(&turn, json!({"stopReason":"cancelled"}));
                return;
            }
            other => panic!("Método inesperado: {other}"),
        }
    }
}

fn cfg(new: bool) -> SessionConfig {
    SessionConfig {
        cwd: std::env::temp_dir(),
        session_id: "sessao-teste".into(),
        is_new: new,
        model: Some("local/exemplo".into()),
        effort: Some("high".into()),
        mode: "revisor".into(),
        mcp_disabled: vec![],
        mcp_enabled: vec!["nao-injetar".into()],
        agy_account: Some("nao-usar".into()),
        skill: None,
    }
}

fn backend(new: bool) -> AcpBackend {
    let binary = std::env::current_exe().unwrap();
    crate::chat::opencode::backend(Some(&binary), &cfg(new)).unwrap()
}

fn wait_for(b: &mut AcpBackend, done: impl Fn(&BackendEvent) -> bool) -> Vec<BackendEvent> {
    let start = Instant::now();
    let mut events = Vec::new();
    loop {
        for event in b.poll() {
            if let BackendEvent::Exited(stderr) = &event {
                panic!("Servidor encerrou: {stderr}");
            }
            if let BackendEvent::TurnDone {
                failed: true,
                error,
            } = &event
            {
                panic!("{error:?}");
            }
            let ready = done(&event);
            events.push(event);
            if ready {
                return events;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Sem resposta do servidor"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn novo_turno_com_anexos_e_cancelamento() {
    let mut b = backend(true);
    let ctx = egui::Context::default();
    assert_eq!(b.provider(), Provider::Opencode);
    assert_eq!(b.available_models().len(), 1);
    b.start_process(command("new"), &ctx).unwrap();
    b.set_resources(vec![acp_protocol::TextResource {
        uri: "file:///exemplo.txt".into(),
        mime: "text/plain".into(),
        text: "contexto".into(),
    }])
    .unwrap();
    b.send_turn("pergunta", &[tests::png_minimo()], &cfg(true), &ctx)
        .unwrap();
    assert!(b.send_turn("duplicada", &[], &cfg(true), &ctx).is_err());
    let events = wait_for(
        &mut b,
        |e| matches!(e, BackendEvent::StreamingDelta(t) if t=="respondendo"),
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e,BackendEvent::SessionId(id) if id=="sessao-teste"))
    );
    assert_eq!(b.available_models()[1].label, "Exemplo");
    assert_eq!(b.available_efforts()[1].label, "Alto");
    assert_eq!(b.agents[1].0, "revisor");
    assert!(b.profile.databases().is_none());
    assert!(b.mcp_enabled.is_empty());
    b.interrupt();
    wait_for(&mut b, |e| {
        matches!(e, BackendEvent::TurnDone { failed: false, .. })
    });
    assert!(b.prompt_id.is_none());
}

#[test]
fn load_reproduz_e_resume_preserva_historico() {
    for scenario in ["load", "resume"] {
        let mut b = backend(false);
        let items = vec![Item::User {
            text: "local".into(),
            images: vec![],
        }];
        b = if scenario == "resume" {
            b.resume_with_history(items)
        } else {
            b.with_history(items)
        };
        b.start_process(command(scenario), &egui::Context::default())
            .unwrap();
        wait_for(&mut b, |e| {
            matches!(e, BackendEvent::HistoryLoaded { error: None })
        });
        let expected = if scenario == "resume" {
            "local"
        } else {
            "replay"
        };
        assert!(matches!(b.items(),[Item::User{text,..}] if text==expected));
        assert!(b.history_images.is_none());
    }
}

#[test]
fn lista_paginada_sem_abrir_sessao() {
    let b = backend(false);
    let mut proc =
        AcpProcess::spawn(&b.cwd, command("list"), "teste", &egui::Context::default()).unwrap();
    let page = proc
        .list_page(&b.profile, Some(&b.cwd), Some("p2"))
        .unwrap();
    assert_eq!(page["nextCursor"], "p3");
    assert_eq!(page["sessions"][0]["sessionId"], "sessao-teste");
}

#[test]
fn perfis_separam_permissoes_modos_e_capacidades() {
    let mut b = backend(true);
    b.set_mode("bypassPermissions", false);
    assert!(!b.skip_permissions);
    assert_eq!(b.mode, "revisor");
    assert_eq!(
        b.profile
            .command("bypassPermissions")
            .get_args()
            .collect::<Vec<_>>(),
        ["acp"]
    );
    let agy = Profile::Antigravity {
        account: None,
        databases: vec![],
    };
    assert!(agy.skip("bypassPermissions"));
    assert_eq!(agy.effort_id(), "thought_level");
    assert_eq!(agy.initialize(), acp_protocol::initialize_params());
    assert_eq!(b.profile.effort_id(), "effort");
    assert_eq!(b.profile.local_mode("revisor"), "revisor");
    b.pending_prompt = Some(("cancelar".into(), vec![]));
    b.interrupt();
    assert!(b.pending_prompt.is_none());
    assert!(matches!(
        b.poll().as_slice(),
        [BackendEvent::TurnDone { failed: false, .. }]
    ));
}

#[test]
fn antigravity_preserva_configuracao_no_mesmo_transporte() {
    let mut b = AcpBackend::with_profile(
        "sessao-teste".into(),
        std::env::temp_dir(),
        false,
        None,
        Some("high".into()),
        "acceptEdits".into(),
        Profile::Antigravity {
            account: None,
            databases: vec![],
        },
    );
    b.start_process(command("agy"), &egui::Context::default())
        .unwrap();
    wait_for(
        &mut b,
        |e| matches!(e,BackendEvent::ModeChanged(m) if m=="acceptEdits"),
    );
}

#[test]
fn configuracao_recusada_descarta_prompt_sem_enviar() {
    let mut b = backend(true);
    b.phase = Phase::Configuring {
        req_id: 3,
        is_load: false,
    };
    b.pending_prompt = Some(("não enviar".into(), vec![]));
    let mut events = vec![];
    b.handle_message(
        acp_protocol::parse(
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":"agente inválido"}}"#,
        )
        .unwrap(),
        &mut events,
    );
    assert_eq!(b.phase, Phase::Idle);
    assert!(b.pending_prompt.is_none());
    assert!(matches!(
        events.as_slice(),
        [BackendEvent::TurnDone { failed: true, .. }]
    ));
}
