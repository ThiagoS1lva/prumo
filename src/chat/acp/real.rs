//! Conversa curta com o `opencode` instalado, pelo próprio backend do Prumo, numa pasta
//! temporária. **Gasta cota**: só roda com `PRUMO_OPENCODE_MODELO` definido, para que
//! `cargo test dados_reais -- --ignored` continue sem gastar nada. Imprime só contagens, tipos
//! e nomes de ferramenta, nunca o texto das respostas.
//!
//! `PRUMO_OPENCODE_MODELO=opencode/<modelo>-free cargo test dados_reais_opencode_conversa -- --ignored --nocapture`
//!
//! Depois do primeiro turno, o processo é encerrado e a conversa reaberta com `session/resume`
//! e o histórico lido do `opencode.db`, como o app faz: o segundo turno precisa lembrar a cor.
//! No fim, bifurca a conversa (`session/fork`), confere a cópia no banco e apaga as duas
//! (`session/delete`), sem deixar sessões de teste no `opencode.db`.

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

const SECOND: &str = "Qual cor eu escolhi há pouco? Responda só com a cor.";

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
        private_mcp: vec![],
    };
    let mut b: AcpBackend = crate::chat::opencode::backend(&binary, &cfg);
    let ctx = egui::Context::default();
    b.send_turn(PROMPT, &[], &cfg, &ctx).unwrap();
    let start = Instant::now();
    let (outcome, permissions, forms) = run_turn(&mut b, start);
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
    let last = last_answer(&b);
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
    let session_id = b.session_id.clone();
    b.shutdown();
    assert!(!outcome.0, "o turno falhou: {:?}", outcome.1);

    // Reabre como o app: histórico do banco local e `session/resume`, sem replay.
    let db = crate::sources::opencode_sessions::db_path().unwrap();
    let history =
        crate::sources::opencode_transcript::load(&db, &session_id, crate::i18n::Language::PtBr)
            .unwrap();
    let local = history.len();
    let cfg = SessionConfig {
        session_id,
        is_new: false,
        model: None,
        mode: String::new(),
        ..cfg
    };
    let mut b = crate::chat::opencode::backend(&binary, &cfg).resume_with_history(history);
    b.send_turn(SECOND, &[], &cfg, &ctx).unwrap();
    let start = Instant::now();
    let (outcome, _, _) = run_turn(&mut b, start);
    let last = last_answer(&b);
    println!(
        "retomada: sem replay={} itens locais {local}, depois {}; cita azul: {:?}; {:.0} s",
        b.resume,
        b.items().len(),
        last.as_ref().map(|t| t.contains("azul")),
        start.elapsed().as_secs_f64()
    );
    let session_id = b.session_id.clone();
    b.shutdown();
    assert!(!outcome.0, "o segundo turno falhou: {:?}", outcome.1);

    let copy = crate::chat::opencode::fork(&binary, &dir, &session_id).unwrap();
    let copied = crate::sources::opencode_transcript::load(&db, &copy, crate::i18n::Language::PtBr)
        .map(|items| items.len());
    crate::chat::opencode::delete(&binary, &dir, &[copy.clone(), session_id.clone()]).unwrap();
    let gone = [&copy, &session_id].map(|id| {
        crate::sources::opencode_transcript::load(&db, id, crate::i18n::Language::PtBr).is_err()
    });
    println!("bifurcação: itens na cópia {copied:?}; apagadas {gone:?}");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(copied.is_ok_and(|n| n > 0) && gone == [true, true]);
}

fn last_answer(b: &AcpBackend) -> Option<String> {
    b.items().iter().rev().find_map(|i| match i {
        Item::Assistant { text } => Some(text.to_lowercase()),
        _ => None,
    })
}

/// Roda o turno até o fim respondendo formulários (primeira opção) e permissões (Permitir).
fn run_turn(b: &mut AcpBackend, start: Instant) -> ((bool, Option<String>), usize, usize) {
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
    (outcome, permissions, forms)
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
