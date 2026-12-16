//! Servidor ACP simulado em outro processo, sem CLI instalado ou chamadas de modelo.
use super::*;
use crate::chat::backend::SessionConfig;
use serde_json::json;
use std::io::{self, Write};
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
    loop {
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap() == 0 {
            break;
        }
        let req: Value = serde_json::from_str(&line).unwrap();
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
                if scenario == "auth" {
                    let error = json!({"code":-32000,"message":"Authentication required"});
                    println!("{}", json!({"jsonrpc":"2.0","id":id,"error":error}));
                    io::stdout().flush().unwrap();
                    continue;
                }
                if scenario == "agy" {
                    assert_eq!(method, "session/load");
                    reply(id, json!({}));
                    continue;
                }
                if scenario == "resume-recusado" && method == "session/resume" {
                    let error = json!({"code":-32602,"message":"Session not resumable"});
                    println!("{}", json!({"jsonrpc":"2.0","id":id,"error":error}));
                    io::stdout().flush().unwrap();
                    continue;
                }
                let opening = if scenario == "switch" || scenario == "ask" {
                    "new"
                } else if scenario == "resume-recusado" {
                    "load"
                } else {
                    scenario.strip_prefix("chat-").unwrap_or(&scenario)
                };
                assert_eq!(method, format!("session/{opening}"));
                assert!(std::path::Path::new(params["cwd"].as_str().unwrap()).is_absolute());
                assert_eq!(params["mcpServers"], json!([]));
                if opening == "new" {
                    assert!(params.get("sessionId").is_none());
                } else {
                    assert_eq!(params["sessionId"], "sessao-teste");
                }
                if opening == "load" {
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
                if scenario != "switch" {
                    assert_eq!(params["modeId"], "revisor");
                }
                options.push((json!("mode"), params["modeId"].clone()));
                reply(id, json!({}));
            }
            "session/prompt" => {
                if scenario == "switch" && !turn.is_null() {
                    assert_eq!(
                        &options[3..],
                        &[
                            (json!("model"), json!("local/novo")),
                            (json!("effort"), json!("default")),
                            (json!("mode"), json!("plan"))
                        ]
                    );
                    reply(id, json!({"stopReason":"end_turn"}));
                    continue;
                }
                assert_eq!(
                    options,
                    vec![
                        (json!("model"), json!("local/exemplo")),
                        (json!("effort"), json!("high")),
                        (json!("mode"), json!("revisor"))
                    ]
                );
                assert_eq!(params["sessionId"], "sessao-teste");
                if scenario == "ask" {
                    ask_reply(id);
                    return;
                }
                if scenario.starts_with("chat-") {
                    chat_reply(id);
                    continue;
                }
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
                if scenario != "switch" {
                    return;
                }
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
        private_mcp: vec![],
    }
}

fn backend(new: bool) -> AcpBackend {
    let binary = std::env::current_exe().unwrap();
    crate::chat::opencode::backend(&binary, &cfg(new))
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
    // `resume-recusado`: o servidor recusa a retomada e o backend reabre com replay.
    for scenario in ["load", "resume", "resume-recusado"] {
        let mut b = backend(false);
        let items = vec![Item::User {
            text: "local".into(),
            images: vec![],
        }];
        b = if scenario.starts_with("resume") {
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

/// Três perguntas: a primeira respondida, a segunda recusada e a terceira cancelada pela
/// interrupção, que chega antes do `session/cancel`.
fn ask_reply(id: &Value) {
    let schema = json!({
        "type": "object",
        "properties": {
            "cor": {"type": "string", "title": "Cor", "enum": ["azul", "verde"]},
            "cor_custom": {"type": "string", "title": "Outra cor"},
            "vezes": {"type": "integer", "minimum": 1}
        },
        "required": ["cor"]
    });
    let read = || {
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    for (n, expected) in [
        json!({"action":"accept","content":{"cor":"verde","vezes":3}}),
        json!({"action":"decline"}),
        json!({"action":"cancel"}),
    ]
    .into_iter()
    .enumerate()
    {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":200+n,"method":"elicitation/create","params":{
                "sessionId":"sessao-teste","mode":"form","message":"Qual cor?","requestedSchema":schema}})
        );
        io::stdout().flush().unwrap();
        let answer = read();
        assert_eq!(answer["id"], 200 + n);
        assert_eq!(answer["result"], expected);
    }
    let cancel = read();
    assert_eq!(cancel["method"], "session/cancel");
    reply(id, json!({"stopReason":"cancelled"}));
}

fn chat_reply(id: &Value) {
    let update = |u: Value| {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sessao-teste","update":u}})
        )
    };
    let child = json!({"opencode/child-session":{"id":"filha","title":"Pesquisa"}});
    update(json!({"sessionUpdate":"session_info_update","title":"Título"}));
    update(
        json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"compact"},{"name":"revisar"}]}),
    );
    update(
        json!({"sessionUpdate":"session_info_update","_meta":{"opencode/retry":{"attempt":2,"nextRetryAt":"2026-12-12T10:00:00Z"}}}),
    );
    update(
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"análise"}}),
    );
    for (n, expected) in ["once", "always", "reject"].into_iter().enumerate() {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":100+n,"method":"session/request_permission","params":{
            "sessionId":"sessao-teste","toolCall":{"toolCallId":"filha:f","title":"Editar","_meta":child,
            "content":[{"type":"diff","path":"teste","oldText":"a","newText":"b"}]},
            "options":[{"optionId":"once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]}})
        );
        io::stdout().flush().unwrap();
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        let result: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(result["id"], 100 + n);
        assert_eq!(result["result"]["outcome"]["optionId"], expected);
    }
    update(json!({"sessionUpdate":"session_info_update","title":"Filha","_meta":child}));
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"filha:f","title":"Pesquisa: ler","_meta":child}),
    );
    update(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"filha:f","status":"completed","_meta":child}),
    );
    for text in ["par", "cial"] {
        update(
            json!({"sessionUpdate":"agent_message_chunk","_meta":child,"content":{"type":"text","text":text}}),
        );
    }
    update(json!({"sessionUpdate":"compaction_update","status":"started","compactionId":"c"}));
    update(
        json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"text","text":"resumo"}}),
    );
    update(json!({"sessionUpdate":"compaction_update","status":"completed","compactionId":"c"}));
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"resposta"}}),
    );
    update(
        json!({"sessionUpdate":"usage_update","used":100,"size":2000,"cost":{"currency":"USD","amount":0.015}}),
    );
    update(json!({"sessionUpdate":"usage_update","used":1,"size":10,"_meta":child}));
    reply(
        id,
        json!({"stopReason":"end_turn","usage":{"inputTokens":20,"outputTokens":10,"totalTokens":30}}),
    );
}

#[test]
fn opencode_chat_completo_novo_e_reaberto() {
    use crate::chat::{
        backend::Answer,
        session::{ChatSession, Outgoing},
    };
    for new in [true, false] {
        let ctx = egui::Context::default();
        let mut b = backend(new);
        if !new {
            b = b.with_history(vec![Item::Assistant {
                text: "local".into(),
            }]);
        }
        b.start_process(command(if new { "chat-new" } else { "chat-load" }), &ctx)
            .unwrap();
        let c = cfg(new);
        let mut chat = ChatSession::new(
            if new { "rascunho".into() } else { c.session_id },
            c.cwd,
            new,
            Box::new(b),
            c.model,
            c.effort,
            c.mode,
        );
        chat.send(
            Outgoing {
                text: "pergunta".into(),
                display_text: None,
                images: vec![],
                skill: None,
            },
            &ctx,
        );
        let mut answers = [Answer::Allow, Answer::AllowAlways, Answer::Deny].into_iter();
        let start = Instant::now();
        while chat.running {
            chat.poll(&ctx);
            assert!(chat.error.is_none(), "{:?}", chat.error);
            if !chat.approvals.is_empty() {
                assert_eq!(chat.live_stats().unwrap().retry.as_ref().unwrap().0, 2);
                assert_eq!(chat.streaming_thought(), Some("análise"));
                chat.answer(0, answers.next().unwrap(), &ctx);
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(answers.len(), 0);
        assert_eq!(chat.id, "sessao-teste");
        assert_eq!(chat.title.as_deref(), Some("Título"));
        assert_eq!(chat.context, Some((100, 2000)));
        let stats = chat.live_stats().unwrap();
        assert_eq!(stats.tokens, Some((20, 10, 30)));
        assert_eq!(stats.cost_usd, Some(0.015));
        assert!(stats.retry.is_none());
        assert_eq!(chat.available_commands().len(), 2);
        let items = chat.items();
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, Item::User { .. }))
                .count(),
            if new { 1 } else { 2 }
        );
        if !new {
            assert!(matches!(&items[0],Item::User{text,..} if text=="replay"));
        }
        assert!(
            items
                .iter()
                .any(|i| matches!(i,Item::Tool(t) if t.result.is_some()))
        );
        assert!(
            items
                .iter()
                .any(|i| matches!(i,Item::Notice{detail:Some(d),..} if d=="resumo"))
        );
        assert!(
            items
                .iter()
                .any(|i| matches!(i,Item::Notice{detail:Some(d),..} if d=="parcial"))
        );
        assert!(matches!(items.last(),Some(Item::Assistant{text}) if text=="resposta"));
        chat.reap_idle(Duration::ZERO);
        assert!(!chat.uses_working_directory());
    }
}

#[test]
fn opencode_muda_modelo_variante_e_agente_no_proximo_turno() {
    let mut b = backend(true);
    let ctx = egui::Context::default();
    b.start_process(command("switch"), &ctx).unwrap();
    let mut config = cfg(true);
    b.set_resources(vec![acp_protocol::TextResource {
        uri: "file:///exemplo.txt".into(),
        mime: "text/plain".into(),
        text: "contexto".into(),
    }])
    .unwrap();
    b.send_turn("pergunta", &[tests::png_minimo()], &config, &ctx)
        .unwrap();
    wait_for(&mut b, |e| matches!(e, BackendEvent::StreamingDelta(_)));
    config.model = Some("local/novo".into());
    config.effort = Some("default".into());
    config.mode = "plan".into();
    config.is_new = false;
    b.set_model_effort(config.model.as_deref(), config.effort.as_deref(), true);
    b.set_mode("plan", true);
    assert!(b.settings_dirty);
    assert_eq!(b.mode, "revisor");
    assert_eq!(b.model.as_deref(), Some("local/exemplo"));
    b.interrupt();
    wait_for(&mut b, |e| matches!(e, BackendEvent::TurnDone { .. }));
    b.send_turn("segunda", &[], &config, &ctx).unwrap();
    wait_for(&mut b, |e| matches!(e, BackendEvent::TurnDone { .. }));
    assert_eq!(b.mode, "plan");
    assert!(!b.settings_dirty);
}

#[test]
fn opencode_auth_required_guarda_prompt_para_depois_do_login() {
    let mut b = backend(true);
    let ctx = egui::Context::default();
    b.start_process(command("auth"), &ctx).unwrap();
    b.send_turn("pergunta", &[], &cfg(true), &ctx).unwrap();
    let start = Instant::now();
    let error = loop {
        if let Some(BackendEvent::TurnDone {
            failed: true,
            error,
        }) = b
            .poll()
            .into_iter()
            .find(|e| matches!(e, BackendEvent::TurnDone { .. }))
        {
            break error.unwrap();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "Sem resposta");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        crate::sources::account::looks_like_auth_error(&error),
        "{error}"
    );
    assert!(b.process.is_none());
    let (text, images) = b.take_auth_retry().unwrap();
    assert_eq!(text, "pergunta");
    assert!(images.is_empty());
    assert!(b.take_auth_retry().is_none());
}

#[test]
fn opencode_pergunta_em_formulario_aceita_recusa_e_cancela() {
    use crate::chat::backend::Answer;
    let mut b = backend(true);
    let ctx = egui::Context::default();
    b.start_process(command("ask"), &ctx).unwrap();
    b.send_turn("pergunta", &[], &cfg(true), &ctx).unwrap();
    let next = |b: &mut AcpBackend| {
        wait_for(b, |e| matches!(e, BackendEvent::Approval(_)))
            .into_iter()
            .find_map(|e| match e {
                BackendEvent::Approval(a) => Some(a),
                _ => None,
            })
            .unwrap()
    };
    let mut first = next(&mut b);
    assert_eq!(first.summary, "Qual cor?");
    assert!(first.detail.is_empty());
    let RequestKind::Form(form) = &mut first.kind else {
        panic!("esperava formulário");
    };
    let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["cor", "cor_custom", "vezes"]);
    assert!(form.content().is_err(), "cor é obrigatória");
    form.fields[0].toggle(1);
    form.fields[2].text = "3".into();
    b.answer_approval(first, Answer::Submit);

    let second = next(&mut b);
    b.answer_approval(second, Answer::Deny);

    let _third = next(&mut b);
    b.interrupt();
    wait_for(&mut b, |e| matches!(e, BackendEvent::TurnDone { .. }));
    assert!(b.pending_elicitations.is_empty());
}
