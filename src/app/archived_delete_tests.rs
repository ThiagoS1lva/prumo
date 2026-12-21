//! "Excluir conversas arquivadas" nas configurações: a confirmação abre por cima do modal e, ao
//! confirmar, as arquivadas saem da lista sem fechar as configurações.

use eframe::egui;

use super::{Action, Config, PrumoApp, Workers};
use crate::model::{Provider, Thread};
use crate::ui::settings::SettingsPage;

fn frame(ctx: &egui::Context, app: &mut PrumoApp) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 900.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.settings(ui.ctx());
        if app.confirm_delete.is_some() {
            app.delete_dialog(ui.ctx());
        }
    });
    out.textures_delta.clear();
    app.apply_actions(ctx);
}

fn conversa(id: &str) -> Thread {
    Thread {
        provider: Provider::Claude,
        account_id: None,
        id: id.to_string(),
        title: "Conversa de exemplo".to_string(),
        cwd: std::env::temp_dir(),
        created_at: None,
        last_activity: chrono::Utc::now(),
        model: None,
        cost_usd: None,
        work_dir: None,
    }
}

#[test]
fn excluir_arquivadas_pelas_configuracoes() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.threads = vec![conversa("a"), conversa("b"), conversa("c")];
    app.config.archived = vec!["claude:a".into(), "claude:c".into()];
    app.settings_open = true;
    app.settings_page = SettingsPage::Geral;
    frame(&ctx, &mut app);

    app.actions.push(Action::RequestDeleteThreads(vec![
        "claude:a".into(),
        "claude:c".into(),
    ]));
    frame(&ctx, &mut app);
    assert_eq!(app.confirm_delete.as_ref().map(Vec::len), Some(2));

    app.actions.push(Action::ConfirmDeleteThreads);
    frame(&ctx, &mut app);
    assert!(app.config.archived.is_empty());
    assert_eq!(app.config.deleted, ["claude:a", "claude:c"]);
    assert!(app.settings_open, "confirmar não fecha as configurações");
}
