//! Conversa curta com o `opencode` instalado, pelo próprio backend do Prumo, numa pasta
//! temporária. **Gasta cota**: só roda com `PRUMO_OPENCODE_MODELO` definido, para que
//! `cargo test dados_reais -- --ignored` continue sem gastar nada. Imprime só contagens, tipos
//! e nomes de ferramenta, nunca o texto das respostas.
//!
//! `PRUMO_OPENCODE_MODELO=opencode/<modelo>-free cargo test dados_reais_opencode_conversa -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use eframe::egui;

use super::AcpBackend;
use crate::chat::backend::{Answer, BackendEvent, ChatBackend, SessionConfig};
use crate::chat::form::FieldKind;
use crate::chat::request::RequestKind;
use crate::sources::claude_transcript::Item;

const PROMPT: &str = "Teste automatizado do cliente. Faça exatamente isto, em ordem: \
1) crie o arquivo ola.txt nesta pasta com o conteúdo oi; \
2) use a ferramenta question para me perguntar qual cor eu prefiro, com as opções azul e verde; \
3) responda em uma frase curta qual cor eu escolhi.";

#[test]
#[ignore = "conversa real: gasta cota e só roda com PRUMO_OPENCODE_MODELO"]
fn dados_reais_opencode_conversa() {
    let Ok(model) = std::env::var("PRUMO_OPENCODE_MODELO") else {
        println!("defina PRUMO_OPENCODE_MODELO para rodar");
        return;
    };
    let binary = crate::sources::opencode_bin::find(None).expect("opencode não encontrado");
    let dir = std::env::temp_dir().join(format!("prumo-opencode-conversa-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = SessionConfig {
        cwd: dir.clone(),
        session_id: "rascunho".into(),
        is_new: true,
        model: Some(model),
        effort: None,
        mode: "default".into(),
        mcp_disabled: vec![],
        mcp_enabled: vec![],
        agy_account: None,
        skill: None,
    };
    let mut b: AcpBackend = crate::chat::opencode::backend(&binary, &cfg);
    let ctx = egui::Context::default();
    b.send_turn(PROMPT, &[], &cfg, &ctx).unwrap();

    let start = Instant::now();
    let (mut permissions, mut forms) = (0, 0);
    let outcome = 'turn: loop {
        for event in b.poll() {
            match event {
                BackendEvent::Approval(mut approval) => {
                    let answer = match &mut approval.kind {
                        RequestKind::Form(form) => {
                            forms += 1;
                            // Os nomes dos campos vêm da ferramenta `question`, não do usuário.
                            println!(
                                "formulário: {:?}",
                                form.fields
                                    .iter()
                                    .map(|f| {
                                        (
                                            f.name.as_str(),
                                            kind_name(f),
                                            f.required,
                                            !f.title.is_empty(),
                                            !f.description.is_empty(),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            );
                            for field in &mut form.fields {
                                match field.kind {
                                    FieldKind::Choice { .. } => field.toggle(0),
                                    FieldKind::Number { .. } if field.required => {
                                        field.text = "1".into()
                                    }
                                    FieldKind::Text { .. } if field.required => {
                                        field.text = "azul".into()
                                    }
                                    _ => {}
                                }
                            }
                            println!("  content válido: {}", form.content().is_ok());
                            Answer::Submit
                        }
                        other => {
                            permissions += 1;
                            println!("permissão: {}", request_name(other));
                            Answer::Allow
                        }
                    };
                    b.answer_approval(approval, answer);
                }
                BackendEvent::TurnDone { failed, error } => break 'turn (failed, error),
                BackendEvent::Exited(stderr) => {
                    panic!(
                        "o opencode encerrou: {}",
                        stderr.lines().last().unwrap_or("")
                    )
                }
                _ => {}
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "o turno não terminou em 5 min"
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for item in b.items() {
        let key = match item {
            Item::User { .. } => "usuário".to_string(),
            Item::Assistant { .. } => "resposta".to_string(),
            Item::Thinking { .. } => "raciocínio".to_string(),
            Item::Tool(t) => format!(
                "ferramenta {}{}",
                t.name,
                if t.result.as_ref().is_some_and(|r| r.is_error) {
                    " (erro)"
                } else {
                    ""
                }
            ),
            Item::Notice { .. } => "aviso".to_string(),
            _ => "outro".to_string(),
        };
        *kinds.entry(key).or_default() += 1;
    }
    let file = std::fs::read_to_string(dir.join("ola.txt")).ok();
    // A primeira opção (azul) foi a escolhida: a resposta final deve citá-la.
    let last = b.items().iter().rev().find_map(|i| match i {
        Item::Assistant { text } => Some(text.to_lowercase()),
        _ => None,
    });
    println!(
        "resposta final cita azul: {:?}, verde: {:?}",
        last.as_ref().map(|t| t.contains("azul")),
        last.as_ref().map(|t| t.contains("verde"))
    );
    println!("turno: falhou={} erro={:?}", outcome.0, outcome.1);
    println!("itens: {kinds:?}");
    println!("permissões {permissions}, formulários {forms}");
    println!("ola.txt: {:?}", file.as_deref().map(str::trim));
    println!("custo: {:?}", b.live_stats().map(|s| s.cost_usd));
    println!("{:.0} s", start.elapsed().as_secs_f64());
    b.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!outcome.0, "o turno falhou: {:?}", outcome.1);
}

fn kind_name(field: &crate::chat::form::FormField) -> &'static str {
    match field.kind {
        FieldKind::Text { .. } => "texto",
        FieldKind::Number { .. } => "número",
        FieldKind::Bool => "sim/não",
        FieldKind::Choice { multi: true, .. } => "várias",
        FieldKind::Choice { .. } => "uma",
    }
}

fn request_name(kind: &RequestKind) -> &'static str {
    match kind {
        RequestKind::Permission => "comum",
        RequestKind::Choice { .. } => "opções",
        _ => "outro",
    }
}
