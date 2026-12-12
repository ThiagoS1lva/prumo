//! Busca nas configurações pelo modal de verdade: digitar filtra, Enter abre a primeira página,
//! Esc limpa a busca sem fechar o modal e o Esc seguinte fecha.

use eframe::egui;

use super::{Action, Config, PrumoApp, Workers};
use crate::ui::settings::SettingsPage;

const SCREEN: egui::Vec2 = egui::vec2(1400.0, 900.0);

fn frame(ctx: &egui::Context, app: &mut PrumoApp, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.settings(ui.ctx()));
    out.textures_delta.clear();
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Clica no campo de busca: logo abaixo do título da navegação, no canto do modal centrado.
fn focus_search(ctx: &egui::Context, app: &mut PrumoApp) {
    let size = crate::ui::settings::settings_modal_size(SCREEN);
    let corner = ((SCREEN - size) / 2.0).to_pos2();
    let pos = corner + egui::vec2(12.0 + 100.0, 12.0 + 42.0);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
    frame(ctx, app, vec![button(true)]);
    frame(ctx, app, vec![button(false)]);
}

#[test]
fn busca_nas_configuracoes_filtra_abre_e_esc_limpa_antes_de_fechar() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.settings_open = true;
    frame(&ctx, &mut app, Vec::new());

    focus_search(&ctx, &mut app);
    frame(&ctx, &mut app, vec![egui::Event::Text("github".into())]);
    assert_eq!(app.settings_search, "github", "o clique não focou a busca");

    // Enter abre a primeira página encontrada.
    frame(&ctx, &mut app, vec![key(egui::Key::Enter)]);
    assert_eq!(app.settings_page, SettingsPage::Github);

    // Com o foco de volta e texto na busca, o Esc limpa e não fecha.
    focus_search(&ctx, &mut app);
    assert_eq!(app.settings_search, "github");
    frame(&ctx, &mut app, vec![key(egui::Key::Escape)]);
    frame(&ctx, &mut app, Vec::new());
    assert!(app.settings_search.is_empty(), "Esc deveria limpar a busca");
    assert!(
        !app.actions
            .iter()
            .any(|a| matches!(a, Action::CloseSettings)),
        "Esc que limpou a busca não deve fechar o modal"
    );

    // Busca vazia: o Esc seguinte fecha.
    frame(&ctx, &mut app, vec![key(egui::Key::Escape)]);
    assert!(
        app.actions
            .iter()
            .any(|a| matches!(a, Action::CloseSettings)),
        "Esc com a busca vazia fecha o modal"
    );
}
