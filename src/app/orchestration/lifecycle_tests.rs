//! Ciclo de vida da execução ligada à conversa raiz: apagar ou recarregar encerra a execução
//! (auditoria, C8), o compositor armado inicia a equipe e a fila da raiz avisa no turno certo (C7).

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
            run_tag: "exec-teste".into(),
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

#[test]
fn compositor_armado_inicia_a_orquestracao_em_vez_de_um_turno_comum() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.orch
        .armed
        .insert("nova".into(), "desenvolvimento".into());
    app.workspace.idle_mut("nova").draft = "  corrigir o bug do login  ".into();

    app.send_chat("nova", &ctx);

    // As contas ainda não foram lidas: o início fica adiado com o texto do compositor.
    match &app.orch.deferred {
        Some(super::Deferred::Start {
            chat_id,
            team_id,
            objective,
        }) => {
            assert_eq!(chat_id, "nova");
            assert_eq!(team_id, "desenvolvimento");
            assert_eq!(objective, "corrigir o bug do login");
        }
        _ => panic!("o envio armado deveria iniciar (ou adiar) a orquestração"),
    }
    assert!(app.orch.errors.is_empty());
    let draft = match app.chats.get("nova") {
        Some(c) => c.draft.clone(),
        None => app.workspace.idle("nova").draft.clone(),
    };
    assert!(draft.is_empty(), "o objetivo saiu do compositor");
    assert!(
        app.chats
            .get("nova")
            .is_none_or(|c| !c.running && c.items().is_empty()),
        "nada foi enviado como turno comum"
    );
}

#[test]
fn mensagem_na_fila_da_raiz_espera_o_turno_e_acompanha_a_troca_de_id() {
    use crate::orchestration::metrics::AttemptMetric;
    use crate::orchestration::projection::UiCommand;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    live_run(&mut app, &ctx, "nova");

    app.notify_orchestration_root_user_message("nova", "segunda mensagem", true);
    assert_eq!(app.orch.queued_root_messages["nova"].len(), 1);
    app.notify_orchestration_root_user_message("nova", "imediata", false);
    assert_eq!(
        app.orch.queued_root_messages["nova"].len(),
        1,
        "mensagem que já começou não entra na fila"
    );

    app.orch.teams_warning = None;
    app.orch.metrics = Default::default();
    app.orch.links = Default::default();
    app.orch.metrics.record(AttemptMetric {
        event_id: "e1".into(),
        run_id: "nova".into(),
        project_id: "p".into(),
        team_id: "desenvolvimento".into(),
        provider: Provider::Claude,
        effective_model: "m".into(),
        effort: None,
        role: "raiz".into(),
        task_class: "geral".into(),
        wait_ms: 0,
        active_ms: 0,
        approvals: 0,
        tokens: None,
        equivalent_cost_usd: None,
        measurement_source: "teste".into(),
        already_included_in_parent: false,
        failed: false,
        corrections: 0,
        accepted_first_review: None,
        timestamp_ms: 0,
    });
    app.orch.pending.push(UiCommand::PauseRun {
        run_id: "nova".into(),
    });

    use crate::orchestration::links::{ChildLink, root_key};
    // Um arquivo comum como diretório força as duas gravações a falharem.
    let blocked = std::env::current_exe().unwrap();
    app.orch.links_path = Some(blocked.join("links.json"));
    app.orch.metrics_path = Some(blocked.join("metrics.jsonl"));
    for (provider, child) in [(Provider::Claude, "filho-a"), (Provider::Codex, "filho-b")] {
        app.orch.links.record_child(
            &root_key(provider, "nova"),
            ChildLink {
                provider: Provider::Claude,
                id: child.into(),
                role: "teste".into(),
                task_label: "t1".into(),
                run: "r".into(),
            },
        );
    }
    app.orch
        .errors
        .insert("nova".into(), "aviso anterior".into());
    app.rekey_orchestration(Provider::Claude, "nova", "sessao-real");
    assert_eq!(
        app.orch.links.children_of("claude:sessao-real")[0].id,
        "filho-a"
    );
    assert_eq!(app.orch.links.children_of("codex:nova")[0].id, "filho-b");
    assert!(!app.orch.errors.contains_key("nova"));
    let warning = &app.orch.errors["sessao-real"];
    assert!(warning.contains("aviso anterior"), "{warning:?}");
    assert!(
        warning.contains(
            app.config
                .language
                .t("Métricas não gravadas", "Metrics not saved")
        ),
        "{warning:?}"
    );
    assert!(
        warning.contains(
            app.config
                .language
                .t("Vínculos não gravados", "Links not saved")
        ),
        "{warning:?}"
    );
    assert!(
        app.orch
            .view_or_idle("outra", Provider::Claude, Default::default())
            .storage_error
            .is_none()
    );
    assert!(!app.orch.queued_root_messages.contains_key("nova"));
    assert_eq!(app.orch.queued_root_messages["sessao-real"].len(), 1);
    assert_eq!(app.orch.metrics.totals_for_run("nova").attempts, 0);
    assert_eq!(app.orch.metrics.totals_for_run("sessao-real").attempts, 1);
    assert!(matches!(
        &app.orch.pending[0],
        UiCommand::PauseRun { run_id } if run_id == "sessao-real"
    ));
}

#[test]
fn issue_no_lancador_exige_numero_valido_e_usa_o_texto_lido_do_github() {
    use crate::orchestration::github_flow::RunSource;
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::env::temp_dir();
    let draft = app.orch.draft_objective.entry("nova".into()).or_default();
    draft.kind = super::LaunchSourceKind::Issue;
    draft.number = "0".into();
    assert!(
        app.launch_source("nova", "desenvolvimento", "corrigir", &cwd, &ctx)
            .is_none()
    );
    assert!(
        app.orch
            .errors
            .get("nova")
            .unwrap()
            .contains("número inválido")
    );
    assert!(
        app.orch.source_fetch.is_none(),
        "nada vai ao gh com número inválido"
    );

    // Texto já lido do GitHub (para o mesmo número) é usado sem ler de novo.
    app.orch.draft_objective.get_mut("nova").unwrap().number = "#12".into();
    let read = RunSource::Issue {
        repo: "org/projeto-exemplo".into(),
        number: 12,
        title: "Erro ao salvar".into(),
        body: "Passos".into(),
        revision: "2026-12-01T10:00:00Z".into(),
        read_at_ms: 1,
    };
    app.orch.fetched_sources.insert("nova".into(), read.clone());
    assert_eq!(
        app.launch_source("nova", "desenvolvimento", "corrigir", &cwd, &ctx),
        Some(read)
    );
}

#[test]
fn resumo_de_retomada_so_e_consumido_quando_a_conversa_visivel_aceita() {
    use crate::chat::session::{ChatSession, FakeBackend};
    use crate::orchestration::projection::UiCommand;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let cwd = std::env::temp_dir();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), cwd.clone(), workers);
    let id = "raiz";
    live_run(&mut app, &ctx, id);
    app.orch.live.get_mut(id).unwrap().driver.recovery_summary = "decisão anterior".into();
    app.orch.views.get_mut(id).unwrap().recovery_summary = Some("decisão anterior".into());
    let send = |app: &mut PrumoApp| {
        app.orch
            .pending
            .push(UiCommand::SendRecoverySummary { run_id: id.into() });
        app.apply_orchestration_commands(&ctx);
    };
    for (busy, refuse) in [(true, false), (false, true), (false, false)] {
        let mut backend = FakeBackend::new();
        backend.refuse = refuse;
        let mut chat = ChatSession::new(
            id.into(),
            cwd.clone(),
            true,
            Box::new(backend),
            None,
            None,
            String::new(),
        );
        chat.running = busy;
        chat.draft = "rascunho".into();
        app.chats.insert(id.into(), chat);
        send(&mut app);
        let run = &app.orch.live[id];
        let chat = &app.chats[id];
        assert_eq!(chat.draft, "rascunho");
        assert!(chat.queue.is_empty());
        if busy || refuse {
            assert!(run.notice.is_some());
            assert!(chat.items().is_empty());
            assert_eq!(run.driver.recovery_summary, "decisão anterior");
            assert!(app.orch.views[id].recovery_summary.is_some());
        } else {
            assert!(run.notice.is_none());
            assert!(
                matches!(chat.items(), [crate::sources::claude_transcript::Item::User { text, .. }] if text.ends_with("decisão anterior"))
            );
            assert!(run.driver.recovery_summary.is_empty());
            assert!(app.orch.views[id].recovery_summary.is_none());
            assert!(chat.running);
        }
    }
}

#[test]
fn historico_da_raiz_reaberta_entra_no_chat_que_ainda_nao_foi_usado() {
    use crate::model::Thread;
    use crate::sources::claude_transcript::Item;
    use crate::transcript::Transcript;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let cwd = std::env::temp_dir();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), cwd.clone(), workers);
    let historico = vec![
        Item::User {
            text: "pedido anterior".into(),
            images: vec![],
        },
        Item::Assistant {
            text: "resposta anterior".into(),
        },
    ];
    for (id, running) in [("raiz-livre", false), ("raiz-ocupada", true)] {
        let thread = Thread {
            provider: Provider::Claude,
            account_id: None,
            id: id.into(),
            title: "Raiz".into(),
            cwd: cwd.clone(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        };
        app.threads.push(thread.clone());
        app.ensure_chat(id);
        let chat = app.chats.get_mut(id).unwrap();
        assert!(chat.items().is_empty(), "o chat nasce sem histórico");
        chat.draft = "rascunho".into();
        chat.running = running;
        // O histórico já lido (sem arquivo de verdade, `refresh` não o troca).
        let mut transcript = Transcript::new(&thread, None);
        transcript.items = Some(Ok(std::sync::Arc::new(historico.clone())));
        app.orch.root_history = Some(transcript);
        app.resume_deferred_orchestration(&ctx);
        assert!(app.orch.root_history.is_none(), "a leitura é consumida");
        let chat = &app.chats[id];
        assert_eq!(chat.draft, "rascunho", "o rascunho é preservado");
        if running {
            assert!(chat.items().is_empty(), "chat em uso não é recriado");
        } else {
            assert_eq!(chat.items().len(), 2, "o histórico entra no chat");
        }
    }
}

#[test]
fn reabrir_execucao_ja_aberta_so_seleciona_a_raiz() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    live_run(&mut app, &ctx, "raiz-aberta");
    let path = std::env::temp_dir().join("execucao-aberta.sqlite");
    app.orch.live.get_mut("raiz-aberta").unwrap().db_path = Some(path.clone());

    app.reopen_saved_run(None, &path, &ctx);
    assert!(
        app.orch.errors.is_empty(),
        "nem abre o banco travado de novo"
    );
    assert_eq!(app.orch.live.len(), 1);
    assert!(matches!(
        app.actions.last(),
        Some(Action::Select(Provider::Claude, id)) if id == "raiz-aberta"
    ));
    app.apply_actions(&ctx);
    assert_eq!(
        app.selected(),
        Some(&(Provider::Claude, "raiz-aberta".to_string()))
    );
}
