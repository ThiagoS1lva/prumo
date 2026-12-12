use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::acp_protocol::ToolCall;
use super::super::backend::{BackendEvent, ChatBackend};
use super::tools::{format_tool_args, summarize_tool, tool_result};
use super::*;
use crate::chat::request::RequestKind;
use crate::sources::claude_transcript::{Item, ToolResult};

impl AcpBackend {
    pub(crate) fn replay_for_test(&mut self, messages: &str) {
        let mut events = Vec::new();
        for line in messages.lines() {
            self.handle_message(acp_protocol::parse(line).unwrap(), &mut events);
        }
        self.flush_chunk(&mut events);
    }
}

#[test]
fn processa_captura_real_do_acp_em_itens_e_eventos() {
    let mut backend = AcpBackend::new(
        "00000000-0000-4000-8000-000000000001".into(),
        PathBuf::from(r"C:\Users\usuario\AppData\Local\prumo\acp-teste"),
        false,
        None,
        None,
        "default".into(),
        None,
    );
    backend.phase = Phase::Ready;

    let mut events = Vec::new();
    for line in include_str!("../../../tests/fixtures/acp/captura.ndjson").lines() {
        if let Some(msg) = acp_protocol::parse(line) {
            backend.handle_message(msg, &mut events);
        }
    }
    backend.flush_chunk(&mut events);

    // Modelos dinâmicos + "Padrão do Antigravity".
    assert_eq!(backend.available_models().len(), 9);
    assert_eq!(backend.available_efforts().len(), 5);

    // Aprovações emitidas (comando permitir, comando negar, edição).
    let approvals: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            BackendEvent::Approval(a) => Some(a),
            _ => None,
        })
        .collect();
    assert_eq!(approvals.len(), 3);
    assert!(!approvals[0].supports_reason);
    assert!(approvals[2].diff.is_some());

    // Ferramentas na transcrição incluem diff e falha na negação.
    let tools: Vec<_> = backend
        .items()
        .iter()
        .filter_map(|i| match i {
            Item::Tool(t) => Some(t),
            _ => None,
        })
        .collect();
    assert!(tools.iter().any(|t| t.diff.is_some()));
    assert!(
        tools
            .iter()
            .any(|t| t.result.as_ref().is_some_and(|r| r.is_error))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::Context(u, s) if *u > 0 && *s == 1_048_576))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::Title(t) if t == "Criar Arquivo Ola.txt"))
    );
}

#[test]
fn entrar_e_sair_de_acesso_total_marca_reinicio() {
    let mut backend = AcpBackend::new(
        "s1".into(),
        PathBuf::from("."),
        true,
        None,
        None,
        "bypassPermissions".into(),
        None,
    );
    assert!(backend.skip_permissions);
    // Com processo desligado, mudar o modo apenas atualiza o modo.
    backend.set_mode("default", false);
    assert_eq!(backend.mode, "default");
    assert!(!backend.restart_pending);
}

#[test]
fn alteracao_por_fora_usa_last_modified_time_do_banco() {
    let dir = std::env::temp_dir().join(format!("prumo-agy-fora-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let db = dir.join("conversation_summaries.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"CREATE TABLE conversation_summaries (
                conversation_id text PRIMARY KEY,
                last_modified_time datetime NOT NULL
            );
            INSERT INTO conversation_summaries VALUES ('c1', '2026-12-02 01:00:00+00:00');"#,
    )
    .unwrap();

    let mut backend = AcpBackend::with_profile(
        "c1".into(),
        PathBuf::from("."),
        false,
        None,
        None,
        "default".into(),
        Profile::Antigravity {
            account: None,
            databases: vec![db.clone()],
        },
    );
    backend.last_check = Instant::now() - Duration::from_secs(10);
    assert!(
        !backend.check_outside(false),
        "primeira leitura só registra"
    );

    // Mudança com o chat ocupado não acende o aviso.
    conn.execute(
            "UPDATE conversation_summaries SET last_modified_time = '2026-12-02 01:01:00+00:00' WHERE conversation_id = 'c1'",
            [],
        )
        .unwrap();
    backend.last_check = Instant::now() - Duration::from_secs(10);
    assert!(!backend.check_outside(true));

    // Mudança com o chat parado acende o aviso.
    conn.execute(
            "UPDATE conversation_summaries SET last_modified_time = '2026-12-02 01:02:00+00:00' WHERE conversation_id = 'c1'",
            [],
        )
        .unwrap();
    backend.last_check = Instant::now() - Duration::from_secs(10);
    assert!(backend.check_outside(false));

    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_chamadas_mcp_como_servidor_e_ferramenta() {
    let direct = ToolCall {
        id: "1".into(),
        name: "mcp_prumo-teste_ping".into(),
        title: "Run mcp_prumo-teste_ping".into(),
        kind: "other".into(),
        status: "completed".into(),
        args: json!({}),
        raw_output: Some(json!("pong")),
        diff: None,
        text_output: Some("pong".into()),
    };
    assert_eq!(
        summarize_tool(&direct, Path::new(".")),
        "prumo-teste · ping"
    );

    let lazy = ToolCall {
        id: "2".into(),
        name: "call_mcp_tool".into(),
        title: "call_mcp_tool".into(),
        kind: "other".into(),
        status: "completed".into(),
        args: json!({ "ServerName": "supabase", "ToolName": "list_tables" }),
        raw_output: None,
        diff: None,
        text_output: None,
    };
    assert_eq!(
        summarize_tool(&lazy, Path::new(".")),
        "supabase · list_tables"
    );
}

#[test]
fn resume_ferramentas_padrao_e_resultado() {
    let cwd = Path::new("C:/proj");
    let tc = |name: &str, status: &str, args: Value, raw_output: Option<Value>| ToolCall {
        id: "1".into(),
        name: name.into(),
        title: String::new(),
        kind: "other".into(),
        status: status.into(),
        args,
        raw_output,
        diff: None,
        text_output: None,
    };

    let run = tc(
        "run_command",
        "completed",
        json!({"CommandLine": "cargo test"}),
        Some(json!({"output": "ok"})),
    );
    assert_eq!(summarize_tool(&run, cwd), "Rodar `cargo test`");
    assert_eq!(format_tool_args(&run.args), "cargo test");
    assert_eq!(
        tool_result(&run),
        Some(ToolResult {
            text: "ok".into(),
            is_error: false,
            images: Vec::new(),
        })
    );

    let read = tc(
        "read_file",
        "failed",
        json!({"Path": "C:\\proj\\src\\main.rs"}),
        None,
    );
    assert_eq!(summarize_tool(&read, cwd), "Ler `src\\main.rs`");
    assert_eq!(
        tool_result(&read),
        Some(ToolResult {
            text: "Ferramenta falhou.".into(),
            is_error: true,
            images: Vec::new(),
        })
    );

    let pending = tc(
        "edit_file",
        "running",
        json!({"Path": "C:/proj/a.rs"}),
        None,
    );
    assert_eq!(summarize_tool(&pending, cwd), "Editar `a.rs`");
    assert_eq!(tool_result(&pending), None);
}

fn choice_backend() -> AcpBackend {
    let mut backend = AcpBackend::new(
        "s1".into(),
        PathBuf::from("."),
        false,
        None,
        None,
        "default".into(),
        None,
    );
    backend.phase = Phase::Ready;
    backend
}

fn permission_line(options: Value) -> String {
    json!({
        "jsonrpc": "2.0", "id": "9", "method": "session/request_permission",
        "params": {
            "sessionId": "s1",
            "toolCall": {"toolCallId": "call-1", "title": "Rodar comando", "kind": "execute",
                         "rawInput": {"command": "npm install"}},
            "options": options,
        },
    })
    .to_string()
}

#[test]
fn opcoes_padrao_continuam_como_permissao() {
    let mut backend = choice_backend();
    let mut events = Vec::new();
    let line = permission_line(json!([
        {"optionId": "a", "name": "Permitir", "kind": "allow_once"},
        {"optionId": "r", "name": "Negar", "kind": "reject_once"},
    ]));
    backend.handle_message(acp_protocol::parse(&line).unwrap(), &mut events);
    let [BackendEvent::Approval(approval)] = events.as_slice() else {
        panic!("esperava uma aprovação");
    };
    assert_eq!(approval.kind, RequestKind::Permission);
}

#[test]
fn opcoes_proprias_viram_botoes_e_respondem_a_escolhida() {
    let mut backend = choice_backend();
    let mut events = Vec::new();
    let line = permission_line(json!([
        {"optionId": "a", "name": "Permitir", "kind": "allow_once"},
        {"optionId": "p", "name": "Permitir neste projeto", "kind": "allow_project"},
        {"optionId": "r", "name": "Negar", "kind": "reject_once"},
    ]));
    backend.handle_message(acp_protocol::parse(&line).unwrap(), &mut events);
    let Some(BackendEvent::Approval(approval)) = events.pop() else {
        panic!("esperava uma aprovação");
    };
    let RequestKind::Choice { options, .. } = &approval.kind else {
        panic!("esperava opções");
    };
    let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["Permitir", "Permitir neste projeto", "Negar"]);
    assert!(options[2].is_reject() && !options[1].is_reject());

    let pending = backend.pending_approvals.get(&approval.id).unwrap();
    assert_eq!(pending.option_ids, ["a", "p", "r"]);
}

#[test]
fn pedido_desconhecido_vira_aviso() {
    let mut backend = choice_backend();
    let mut events = Vec::new();
    let line = json!({"jsonrpc": "2.0", "id": 3, "method": "session/elicitation", "params": {}})
        .to_string();
    backend.handle_message(acp_protocol::parse(&line).unwrap(), &mut events);
    assert!(backend.items().iter().any(|i| matches!(
        i,
        Item::Notice { text, detail: Some(d) }
            if text == "Pedido do Antigravity não suportado" && d.starts_with("session/elicitation")
    )));
}

pub(super) fn png_minimo() -> Attachment {
    let mut bytes = Vec::new();
    image::RgbaImage::new(2, 2)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    Attachment::from_bytes(bytes).unwrap()
}

#[test]
fn imagens_do_historico_entram_na_mensagem_certa() {
    let user = |t: &str| Item::User {
        text: t.into(),
        images: Vec::new(),
    };
    let mut items = vec![user("a"), Item::Assistant { text: "r".into() }, user("b")];
    let img = png_minimo();
    assert!(super::apply_history_images(
        &mut items,
        vec![Vec::new(), vec![img.clone()]]
    ));
    assert!(matches!(&items[0], Item::User { images, .. } if images.is_empty()));
    assert!(matches!(&items[2], Item::User { images, .. } if images == std::slice::from_ref(&img)));
    // Número de mensagens diferente do de passos: não adivinha.
    let mut items = vec![user("a")];
    assert!(!super::apply_history_images(
        &mut items,
        vec![vec![], vec![img]]
    ));
    assert!(matches!(&items[0], Item::User { images, .. } if images.is_empty()));
}

#[test]
fn historico_inicial_nao_pisca_no_load_e_preserva_prompt_pendente() {
    let initial = vec![
        Item::User {
            text: "oi".into(),
            images: Vec::new(),
        },
        Item::Assistant {
            text: "olá".into()
        },
    ];
    let mut backend = AcpBackend::new(
        "s1".into(),
        PathBuf::from("."),
        false,
        None,
        None,
        "default".into(),
        None,
    )
    .with_history(initial.clone());
    backend.push_user_message("nova pergunta".into(), Vec::new());
    backend.pending_prompt = Some(("nova pergunta".into(), Vec::new()));
    backend.phase = Phase::Initializing { init_id: 1 };

    let mut events = Vec::new();
    let init_ok = json!({"jsonrpc": "2.0", "id": 1, "result": {}}).to_string();
    backend.handle_message(acp_protocol::parse(&init_ok).unwrap(), &mut events);

    // Durante o session/load, o histórico + mensagem recém-enviada seguem visíveis.
    assert_eq!(backend.items().len(), 3);
    assert!(matches!(
        &backend.items()[2],
        Item::User { text, .. } if text == "nova pergunta"
    ));

    // Simula o replay do session/load e sua resposta de sucesso.
    backend.phase = Phase::Opening {
        req_id: 2,
        is_load: true,
    };
    let chunk = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s1", "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "oi"}}}
    })
    .to_string();
    backend.handle_message(acp_protocol::parse(&chunk).unwrap(), &mut events);
    let load_ok = json!({"jsonrpc": "2.0", "id": 2, "result": {}}).to_string();
    backend.handle_message(acp_protocol::parse(&load_ok).unwrap(), &mut events);

    // Após concluir o load, os itens vêm do replay + a nova pergunta pendente.
    assert_eq!(backend.items().len(), 2);
    assert!(matches!(&backend.items()[0], Item::User { text, .. } if text == "oi"));
    assert!(matches!(
        &backend.items()[1],
        Item::User { text, .. } if text == "nova pergunta"
    ));

    // Se o load falhar antes de preencher items, o histórico de fallback é restaurado.
    let mut failing = AcpBackend::new(
        "s2".into(),
        PathBuf::from("."),
        false,
        None,
        None,
        "default".into(),
        None,
    )
    .with_history(initial);
    failing.fallback_items = std::mem::take(&mut failing.items);
    failing.shutdown();
    assert_eq!(failing.items().len(), 2);
}
