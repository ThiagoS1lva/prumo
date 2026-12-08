//! Testes dos três estados da sidebar: campos salvos, atalhos e botão de recolher.

use super::{Config, PrumoApp, Workers};
use eframe::App as _;
use eframe::egui;

fn app() -> (egui::Context, PrumoApp) {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.threads_loaded = true;
    (ctx, app)
}

fn render(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    events: Vec<egui::Event>,
) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 700.0),
        )),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.ui(ui, eframe_frame));
    out.textures_delta.clear();
}

fn tecla(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn atalho(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    key: egui::Key,
    modifiers: egui::Modifiers,
) {
    // `i.modifiers` só muda com `ModifiersChanged`; o evento de tecla sozinho não o atualiza.
    render(
        ctx,
        app,
        eframe_frame,
        vec![
            egui::Event::ModifiersChanged(modifiers),
            tecla(key, modifiers),
        ],
    );
}

#[test]
fn atalhos_alternam_cada_campo_da_sidebar() {
    let (ctx, mut app) = app();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let com_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;

    atalho(&ctx, &mut app, &mut eframe_frame, egui::Key::B, com_shift);
    assert!(app.config.sidebar_compact, "Ctrl+Shift+B recolhe a sidebar");
    assert!(
        app.config.sidebar_visible,
        "Ctrl+Shift+B não esconde a sidebar"
    );

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::B,
        egui::Modifiers::COMMAND,
    );
    assert!(!app.config.sidebar_visible, "Ctrl+B esconde a sidebar");
    assert!(
        app.config.sidebar_compact,
        "Ctrl+B não mexe na forma compacta"
    );
}

#[test]
fn atalho_compacto_mostra_a_sidebar_escondida() {
    let (ctx, mut app) = app();
    app.config.sidebar_visible = false;
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::B,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    );
    assert!(app.config.sidebar_visible, "o atalho mostra a sidebar");
}

#[test]
fn botao_de_recolher_liga_a_forma_compacta() {
    let (ctx, mut app) = app();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, vec![]);

    let pos = ctx
        .read_response(egui::Id::unique("sidebar_collapse"))
        .expect("o botão de recolher foi desenhado")
        .rect
        .center();
    // O clique só chega ao widget se o ponteiro já estava sobre ele num quadro anterior.
    render(
        &ctx,
        &mut app,
        &mut eframe_frame,
        vec![egui::Event::PointerMoved(pos)],
    );
    for pressed in [true, false] {
        render(
            &ctx,
            &mut app,
            &mut eframe_frame,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(app.config.sidebar_compact);
}

#[test]
fn busca_expande_a_sidebar_compacta() {
    let (ctx, mut app) = app();
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::F,
        egui::Modifiers::COMMAND,
    );
    assert!(
        !app.config.sidebar_compact,
        "Ctrl+F abre a forma com a busca"
    );
    assert!(app.config.sidebar_visible);
}
