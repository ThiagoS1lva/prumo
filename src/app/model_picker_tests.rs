//! Seletor de modelos com o app de verdade: recentes gravados ao escolher, filtro e teclado.

use eframe::egui;

use super::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;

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
