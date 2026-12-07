//! Agentes de verdade em dois painéis ao mesmo tempo (Claude + Codex). Gasta um turno curto de
//! cada um; por isso só roda com `--ignored`:
//!
//! `cargo test real_agents -- --ignored --nocapture`
//!
//! A pasta é a descartável do projeto (`%LOCALAPPDATA%\prumo\teste-ui`). O Antigravity fica de
//! fora: o `agy acp` não autentica sob o harness de agente (veja `CLAUDE.md`).

use std::time::{Duration, Instant};

use eframe::egui;

use super::{Config, PrumoApp, Workers};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 700.0);

fn frame(ctx: &egui::Context, app: &mut PrumoApp) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.workspace.clear_rects();
        egui::CentralPanel::default().show(ui, |ui| app.central(ui, ctx));
    });
    out.textures_delta.clear();
}

fn respostas(app: &PrumoApp, id: &str) -> String {
    app.chats[id]
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Assistant { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
        .to_uppercase()
}

#[test]
#[ignore = "usa o Claude (haiku) e o Codex de verdade"]
fn claude_e_codex_respondem_ao_mesmo_tempo_cada_um_no_seu_painel() {
    if crate::sources::codex_bin::find(None).is_none() {
        eprintln!("Codex não encontrado: teste pulado");
        return;
    }
    let pasta = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA"))
        .join("prumo")
        .join("teste-ui");
    std::fs::create_dir_all(&pasta).unwrap();

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let config = Config {
        notifications: false,
        model: Some("haiku".into()),
        codex_model: std::env::var("PRUMO_TESTE_CODEX_MODEL")
            .ok()
            .or_else(|| Some("gpt-6-luna".into())),
        ..Config::default()
    };
    let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);

    let claude = app.new_chat(Provider::Claude, pasta.clone());
    let codex = app.new_chat(Provider::Codex, pasta);
    app.workspace.set_focus(0);
    app.workspace.focused_mut().conversation = Some((Provider::Claude, claude.clone()));
    app.workspace.open_beside((Provider::Codex, codex.clone()));
    assert_eq!(app.workspace.pane_count(), 2);

    // Cada painel recebe a sua tarefa pelo compositor dele, quase ao mesmo tempo.
    app.chats.get_mut(&claude).unwrap().draft =
        "Responda somente com a palavra ABACAXI, sem usar ferramentas.".into();
    app.chats.get_mut(&codex).unwrap().draft =
        "Responda somente com a palavra BANANA, sem usar ferramentas.".into();
    app.send_chat(&claude, &ctx);
    app.send_chat(&codex, &ctx);

    let inicio = Instant::now();
    let mut juntos = false;
    let mut terminou = [None::<Duration>; 2];
    while inicio.elapsed() < Duration::from_secs(240) {
        frame(&ctx, &mut app);
        app.poll_chats(&ctx);
        let ids = [&claude, &codex];
        // O Claude e o Codex podem trocar o id da sessão ao começar: segue o painel.
        let atuais: Vec<String> = app
            .workspace
            .panes()
            .iter()
            .filter_map(|p| p.conversation.as_ref().map(|(_, id)| id.clone()))
            .collect();
        assert_eq!(atuais.len(), 2, "os painéis perderam a conversa");
        assert!(atuais.iter().all(|id| app.chats.contains_key(id)));
        let _ = ids;

        let rodando: Vec<bool> = atuais.iter().map(|id| app.chats[id].running).collect();
        juntos |= rodando.iter().all(|r| *r);
        for (i, id) in atuais.iter().enumerate() {
            let chat = &app.chats[id];
            assert!(chat.error.is_none(), "painel {i}: erro {:?}", chat.error);
            if terminou[i].is_none() && !chat.running && !respostas(&app, id).is_empty() {
                terminou[i] = Some(inicio.elapsed());
            }
        }
        if terminou.iter().all(Option::is_some) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let atuais: Vec<String> = app
        .workspace
        .panes()
        .iter()
        .filter_map(|p| p.conversation.as_ref().map(|(_, id)| id.clone()))
        .collect();
    let texto_claude = respostas(&app, &atuais[0]);
    let texto_codex = respostas(&app, &atuais[1]);
    eprintln!("claude ({:?}): {texto_claude:?}", terminou[0]);
    eprintln!("codex  ({:?}): {texto_codex:?}", terminou[1]);
    eprintln!("rodaram ao mesmo tempo: {juntos}");

    assert!(
        terminou.iter().all(Option::is_some),
        "um dos turnos não terminou em 240 s"
    );
    assert!(texto_claude.contains("ABACAXI"), "claude: {texto_claude:?}");
    assert!(
        !texto_claude.contains("BANANA"),
        "a resposta do Codex vazou para o Claude"
    );
    assert!(texto_codex.contains("BANANA"), "codex: {texto_codex:?}");
    assert!(
        !texto_codex.contains("ABACAXI"),
        "a resposta do Claude vazou para o Codex"
    );
    assert!(juntos, "os dois turnos não chegaram a rodar ao mesmo tempo");
    for id in &atuais {
        assert!(
            app.chats[id].approvals.is_empty(),
            "sobrou pedido de aprovação"
        );
    }
}
