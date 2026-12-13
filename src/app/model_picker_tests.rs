//! Seletor de modelos com o app de verdade: recentes gravados ao escolher, filtro e teclado.

use eframe::egui;

use super::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;
use crate::ui::model_picker;

fn app(ctx: &egui::Context) -> PrumoApp {
    let (workers, _updates) = Workers::with_test_updates();
    PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers)
}

#[test]
fn escolher_modelo_grava_nos_recentes() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let id = app.new_chat(Provider::Claude, std::env::temp_dir());
    for model in ["opus", "haiku", "opus"] {
        app.actions.push(Action::PickChatModel(
            id.clone(),
            Provider::Claude,
            Some(model.into()),
        ));
        app.apply_actions(&ctx);
    }
    assert_eq!(app.config.recent_models, ["claude:opus", "claude:haiku"]);
}

const SCREEN: egui::Vec2 = egui::vec2(1000.0, 760.0);

fn frame(ctx: &egui::Context, app: &mut PrumoApp, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.workspace.clear_rects();
        egui::CentralPanel::default().show(ui, |ui| app.central(ui, ctx));
    });
    out.textures_delta.clear();
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .to_vec()
}

/// O que o seletor listou no último quadro: as chaves das linhas e a destacada.
fn listed(ctx: &egui::Context, id: &str) -> (Vec<String>, Option<String>) {
    let tid = model_picker::test_id(id, "linhas");
    ctx.data(|d| d.get_temp(tid))
        .expect("o seletor não foi desenhado")
}

fn providers(rows: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = rows.iter().map(|k| k.split(':').next().unwrap()).collect();
    out.dedup();
    out
}

#[test]
fn seletor_filtra_por_clique_e_teclado_e_escolhe_com_enter() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let id = app.new_chat(
        Provider::Claude,
        std::path::PathBuf::from("C:/projeto-exemplo"),
    );
    app.workspace.focused_mut().conversation = Some((Provider::Claude, id.clone()));
    app.open_chat_model_picker = Some(id.clone());
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let (todos, hl) = listed(&ctx, &id);
    assert_eq!(providers(&todos), ["claude", "antigravity", "codex"]);
    assert_eq!(hl, None);
    let altura = ctx.data(|d| d.get_temp::<f32>(model_picker::test_id(&id, "altura")));
    let altura = altura.unwrap();

    // Clique no segmento do Antigravity (o ponteiro passa por cima antes, como no egui real).
    let segmentos: Vec<(String, egui::Rect)> = ctx
        .data(|d| d.get_temp(model_picker::test_id(&id, "segmentos")))
        .unwrap();
    let agy = segmentos
        .iter()
        .find(|(k, _)| k == "antigravity")
        .unwrap()
        .1;
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(agy.center())],
    );
    let click = [true, false].map(|pressed| egui::Event::PointerButton {
        pos: agy.center(),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    frame(&ctx, &mut app, click.to_vec());
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.config.model_picker_filter, "antigravity");
    assert_eq!(providers(&listed(&ctx, &id).0), ["antigravity"]);

    // Alt+← volta para Claude; Alt+← de novo vai para Favoritos (vazio) e Alt+→ volta.
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowLeft, egui::Modifiers::ALT),
    );
    assert_eq!(app.config.model_picker_filter, "claude");
    assert_eq!(providers(&listed(&ctx, &id).0), ["claude"]);
    // A altura do popover não muda com o filtro, nem com a lista vazia dos Favoritos.
    let altura_agora =
        |ctx: &egui::Context| ctx.data(|d| d.get_temp::<f32>(model_picker::test_id(&id, "altura")));
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowLeft, egui::Modifiers::ALT),
    );
    assert_eq!(app.config.model_picker_filter, "favorites");
    assert!(listed(&ctx, &id).0.is_empty());
    assert_eq!(altura_agora(&ctx), Some(altura));
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowLeft, egui::Modifiers::ALT),
    );
    assert_eq!(app.config.model_picker_filter, "");
    assert_eq!(altura_agora(&ctx), Some(altura));
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowRight, egui::Modifiers::ALT),
    );
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowRight, egui::Modifiers::ALT),
    );
    assert_eq!(app.config.model_picker_filter, "claude");

    // Busca: o primeiro resultado fica destacado; ↓ e ↑ movem e Enter escolhe e fecha.
    frame(&ctx, &mut app, vec![egui::Event::Text("o".into())]);
    let (linhas, hl) = listed(&ctx, &id);
    assert!(linhas.len() >= 2, "{linhas:?}");
    assert_eq!(hl.as_ref(), Some(&linhas[0]));
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowDown, egui::Modifiers::NONE),
    );
    assert_eq!(listed(&ctx, &id).1.as_ref(), Some(&linhas[1]));
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowUp, egui::Modifiers::NONE),
    );
    frame(
        &ctx,
        &mut app,
        key(egui::Key::ArrowUp, egui::Modifiers::NONE),
    );
    assert_eq!(listed(&ctx, &id).1.as_ref(), Some(&linhas[0]));
    frame(&ctx, &mut app, key(egui::Key::Enter, egui::Modifiers::NONE));
    let escolhido = linhas[0].strip_prefix("claude:").unwrap().to_string();
    assert!(
        app.actions.iter().any(
            |a| matches!(a, Action::PickChatModel(c, Provider::Claude, m)
            if *c == id && m.as_deref().unwrap_or("") == escolhido)
        ),
        "{:?}",
        app.actions.len()
    );
    app.apply_actions(&ctx);
    assert_eq!(app.config.recent_models.first(), Some(&linhas[0]));
    assert!(
        app.chats[&id].items().is_empty(),
        "o Enter não pode enviar a mensagem"
    );

    // Fechado: o próximo quadro não desenha o seletor.
    ctx.data_mut(|d| {
        d.remove_temp::<(Vec<String>, Option<String>)>(model_picker::test_id(&id, "linhas"))
    });
    frame(&ctx, &mut app, vec![]);
    let tid = model_picker::test_id(&id, "linhas");
    assert!(
        ctx.data(|d| d.get_temp::<(Vec<String>, Option<String>)>(tid))
            .is_none()
    );
}

#[test]
fn seletor_abre_e_fecha_sem_panico() {
    let ctx = egui::Context::default();
    let mut app = app(&ctx);
    let id = app.new_chat(
        Provider::Claude,
        std::path::PathBuf::from("C:/projeto-exemplo"),
    );
    app.workspace.focused_mut().conversation = Some((Provider::Claude, id.clone()));
    for fechar in [
        key(egui::Key::Escape, egui::Modifiers::NONE),
        [true, false]
            .map(|pressed| egui::Event::PointerButton {
                pos: egui::pos2(5.0, 5.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            })
            .to_vec(),
    ] {
        app.open_chat_model_picker = Some(id.clone());
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0))],
        );
        frame(&ctx, &mut app, fechar);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
    }
}
