//! Apagar ou recarregar a conversa raiz encerra a execução ligada a ela (auditoria, C8).

use eframe::egui;

use super::{AppSessionFactory, LiveRun};
use crate::app::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;
use crate::orchestration::core::Limits;
use crate::orchestration::driver::Driver;
use crate::orchestration::teams::{TeamLimits, TeamRegistry};

fn live_run(app: &mut PrumoApp, ctx: &egui::Context, chat_id: &str) {
    let cwd = std::env::temp_dir();
    let factory = AppSessionFactory::new(Config::default(), None, Default::default());
    let (driver, _grant) = Driver::start_external_root(
        factory,
        cwd.clone(),
        Vec::new(),
        Limits::default(),
        ctx.clone(),
    )
    .unwrap();
    let team = TeamRegistry::with_defaults().teams[0].freeze(&cwd, &TeamLimits::app_ceiling());
    let view = driver.view(chat_id, &team.team_name, Provider::Claude, Vec::new());
    app.orch.views.insert(chat_id.into(), view);
    app.orch
        .armed
        .insert(chat_id.into(), "desenvolvimento".into());
    app.orch.live.insert(
        chat_id.into(),
        LiveRun {
            driver,
            db_path: None,
            team,
            root_provider: Provider::Claude,
            persisted: false,
            turns_recorded: 0,
            notice: None,
        },
    );
}

#[test]
fn apagar_ou_recarregar_a_raiz_encerra_a_execucao() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    live_run(&mut app, &ctx, "raiz-a");
    live_run(&mut app, &ctx, "raiz-b");

    app.confirm_delete = Some(vec!["claude:raiz-a".into()]);
    app.actions.push(Action::ConfirmDeleteThreads);
    app.apply_actions(&ctx);
    assert!(!app.orch.live.contains_key("raiz-a"));
    assert!(!app.orch.views.contains_key("raiz-a"));
    assert!(!app.orch.armed.contains_key("raiz-a"));
    assert!(app.orch.live.contains_key("raiz-b"), "outra execução segue");

    app.actions.push(Action::ReloadChat("raiz-b".into()));
    app.apply_actions(&ctx);
    assert!(app.orch.live.is_empty());
    assert!(app.orch.views.is_empty());
    assert_eq!(app.running_chats(), 0);
}
