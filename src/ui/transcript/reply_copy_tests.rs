use super::*;
use crate::chat::{acp::AcpBackend, backend::ChatBackend};
use crate::sources::{claude_transcript, codex_transcript};
use crate::ui::images::ImageCache;
use egui::output::OutputCommand;
use egui_commonmark::CommonMarkCache;
use std::path::Path;

const REPLY: &str =
    "**Análise**\n\n- Um\n\n[Link](https://example.com)\n\n```rust\nfn main() {}\n```";

fn claude_items() -> Vec<Item> {
    let jsonl = r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"Analise"}}
{"uuid":"a1","parentUuid":"u1","type":"assistant","message":{"content":[{"type":"text","text":"**Análise**\n\n- Um"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/main.rs"}}]}}
{"uuid":"u2","parentUuid":"a1","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"saída interna"}]}}
{"uuid":"a2","parentUuid":"u2","type":"assistant","message":{"content":[{"type":"thinking","thinking":"raciocínio"},{"type":"text","text":"[Link](https://example.com)\n\n```rust\nfn main() {}\n```"}]}}"#;
    claude_transcript::parse(jsonl.as_bytes(), Path::new("."))
}

#[test]
fn copia_o_turno_do_claude_completo_no_painel_clicado() {
    let first = claude_items();
    let second = [Item::Assistant {
        text: "Outro painel".into(),
    }];
    // O modo Zen oculta o primeiro texto. A cópia ainda usa os dois blocos originais.
    let first = filter_visible_items(&first, false, ToolNoise::Zen, false);
    let second = filter_visible_items(&second, false, ToolNoise::ShowAll, false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    egui_extras::install_image_loaders(&ctx);
    let mut layouts = [TranscriptLayout::default(), TranscriptLayout::default()];
    let mut cache = CommonMarkCache::default();
    let mut images = ImageCache::default();
    let mut time = 0.0;
    let mut frame = |events, elapsed| {
        time += elapsed;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 480.0),
            )),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            for (index, (layout, transcript)) in
                layouts.iter_mut().zip([&first, &second]).enumerate()
            {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(240.0 * index as f32, 0.0),
                    egui::vec2(240.0, 480.0),
                );
                let mut pane = ui.new_child(
                    egui::UiBuilder::new()
                        .scope_id(ui.scope_id().with(index))
                        .max_rect(rect),
                );
                pane.set_clip_rect(rect);
                items_ui(
                    &mut pane,
                    &transcript.items,
                    &transcript.replies,
                    0,
                    layout,
                    false,
                    false,
                    &mut cache,
                    &mut images,
                    None,
                    "conversa",
                    [Language::PtBr, Language::En][index],
                );
            }
        });
        output.textures_delta.clear();
        output.platform_output
    };
    let initial = frame(vec![], 0.0);
    let mut buttons: Vec<_> = initial
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .filter_map(|(_, node)| {
            matches!(node.label(), Some("Copiar resposta" | "Copy reply"))
                .then(|| node.bounds().unwrap())
        })
        .collect();
    assert_eq!(buttons.len(), 2);
    buttons.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    assert!(buttons[0].x0 >= 0.0 && buttons[0].x1 <= 240.0);
    assert!(buttons[1].x0 >= 240.0 && buttons[1].x1 <= 480.0);
    let pos = egui::pos2(
        ((buttons[0].x0 + buttons[0].x1) / 2.0) as f32,
        ((buttons[0].y0 + buttons[0].y1) / 2.0) as f32,
    );
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(pos)], 0.1);
    frame(vec![click(true)], 0.1);
    let output = frame(vec![click(false)], 0.1);
    assert_eq!(output.commands, [OutputCommand::CopyText(REPLY.into())]);
    let labels = |output: egui::PlatformOutput| {
        output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(frame(vec![], 0.1))
            .iter()
            .filter(|x| *x == "Resposta copiada")
            .count(),
        1
    );
    assert!(
        labels(frame(vec![], 2.0))
            .iter()
            .all(|x| x != "Resposta copiada")
    );
}

#[test]
fn respostas_do_codex_seguem_os_turnos_do_servidor() {
    let items = codex_transcript::parse(serde_json::json!({"turns": [
        {"items": [
            {"type": "userMessage", "text": "Faça o ajuste"},
                {"type": "agentMessage", "text": "Vou ajustar"},
                {"type": "userMessage", "text": "Inclua os testes"},
            {"type": "agentMessage", "text": "Ajustei"}
        ]},
        {"items": [
            {"type": "agentMessage", "text": "Comecei a revisão"},
            {"type": "exitedReviewMode", "review": "Revisão concluída"}
        ]}
    ]}))
    .unwrap();
    let transcript = filter_visible_items(&items, false, ToolNoise::ShowAll, false);
    let replies: Vec<_> = transcript
        .replies
        .iter()
        .map(|reply| reply.markdown())
        .collect();
    assert_eq!(
        replies,
        [
            "Vou ajustar\n\nAjustei",
            "Comecei a revisão\n\nRevisão concluída"
        ]
    );
}

#[test]
fn resposta_do_antigravity_preserva_chunks_e_recuo_do_markdown() {
    let mut chat = AcpBackend::new(
        "acp-teste".into(),
        ".".into(),
        false,
        None,
        None,
        "default".into(),
        None,
    );
    chat.replay_for_test(
        r#"{"method":"session/update","params":{"update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Leia o arquivo"}}}}
{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"    um código"}}}}
{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" em dois chunks"}}}}
{"method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"t1","kind":"read","title":"Ler arquivo"}}}
{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"**Pronto**"}}}}"#,
    );
    assert!(matches!(
        chat.items(),
        [
            Item::User { .. },
            Item::Assistant { .. },
            Item::Tool(_),
            Item::Assistant { .. }
        ]
    ));
    let transcript = filter_visible_items(chat.items(), false, ToolNoise::ShowAll, false);
    assert_eq!(transcript.replies.len(), 1);
    assert_eq!(
        transcript.replies[0].markdown(),
        "    um código em dois chunks\n\n**Pronto**"
    );
}

#[test]
fn resposta_em_andamento_ainda_nao_tem_botao() {
    let mut items = claude_items();
    items.extend(claude_items());
    let transcript = filter_visible_items(&items, false, ToolNoise::ShowAll, true);
    assert_eq!(transcript.replies.len(), 1);
    assert_eq!(transcript.replies[0].markdown(), REPLY);
}
