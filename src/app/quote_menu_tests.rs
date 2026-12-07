use eframe::egui;

#[test]
fn menu_de_botao_direito_so_abre_sobre_texto_selecionado() {
    use super::{Config, PrumoApp, Workers};
    use crate::model::Provider;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.set_selected(Some((Provider::Claude, "c1".into())));
    app.workspace.focused_mut().transcript_rect = Some(egui::Rect::from_min_size(
        egui::pos2(100.0, 50.0),
        egui::vec2(400.0, 300.0),
    ));
    let frame = |app: &mut PrumoApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |_ui| {
            app.check_quote_selection(&ctx);
            app.quote_menu(&ctx);
        });
        out.textures_delta.clear();
    };
    let right_click = |p: egui::Pos2| {
        [true, false].map(|pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        })
    };
    let inside = egui::pos2(200.0, 120.0);

    // Sem texto selecionado, o botão direito não abre menu.
    frame(&mut app, vec![egui::Event::PointerMoved(inside)]);
    let [down, up] = right_click(inside);
    frame(&mut app, vec![down]);
    frame(&mut app, vec![up]);
    assert!(app.quote_menu.is_none());

    // Com seleção, abre; Citar/Copiar só aparecem aí e nada de popover automático.
    app.quote_selection = Some(("c1".into(), "trecho".into()));
    let [down, up] = right_click(inside);
    frame(&mut app, vec![down]);
    frame(&mut app, vec![up]);
    assert!(app.quote_menu.is_some());
    assert!(app.pending_quote.is_none());

    // Esc fecha o menu e descarta a seleção guardada.
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(app.quote_menu.is_none());
    assert!(app.quote_selection.is_none());

    // Fora da transcrição não abre, mesmo com seleção.
    app.quote_selection = Some(("c1".into(), "trecho".into()));
    let outside = egui::pos2(20.0, 20.0);
    let [down, up] = right_click(outside);
    frame(&mut app, vec![egui::Event::PointerMoved(outside), down]);
    frame(&mut app, vec![up]);
    assert!(app.quote_menu.is_none());
}
