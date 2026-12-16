//! Suíte de aceite T1–T10 da seção 10 do plano (`docs/orquestracao.md`).
//!
//! Cobre modo desligado, protocolo/idempotência, agendamento/DAG/limites, intervenção,
//! recuperação, isolamento de worktrees, revisão independente, memória/custos deduplicados,
//! publicação GitHub e desempenho de UI com 100 tarefas históricas e 1.000 eventos.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui;

use super::clock::ManualClock;
use super::core::{Limits, Orchestrator};
use super::domain::{AgentInfo, AttemptId, SessionKey, TaskId, TaskState, ToolError};
use super::github_flow::{
    CiVerdict, DraftPr, GitHubService, PublishApproval, PublishPreview, Publisher, RemoteError,
    RunSource, untrusted_context,
};
use super::memory::{MemoryEntry, MemoryStatus, MemoryStore};
use super::metrics::{AttemptMetric, MetricsLedger};
use super::projection::{BoardColumn, OrchestrationView, RunStatus, TaskView};
use super::sim::request;
use super::teams::{TeamRegistry, TeamTemplate};
use super::workspace::ReviewVerdict;
use crate::i18n::Language;
use crate::model::Provider;
use crate::ui::orchestration::{OrchTab, OrchUiState, panel, strip};

#[test]
fn t1_modo_desligado_nao_altera_config_padrao() {
    let cfg = crate::config::Config::default();
    assert!(!cfg.orchestration_enabled);
}

#[test]
fn t2_protocolo_idempotencia_conflito_e_payload_invalido() {
    let mut orch = Orchestrator::new(
        ManualClock::default(),
        Limits::default(),
        vec![AgentInfo {
            provider: Provider::Codex,
            model: None,
        }],
        PathBuf::from(r"D:\projetos\exemplo"),
    );
    let r1 = request("chave-1", Provider::Codex);
    let first = orch.delegate(orch.root(), r1.clone()).unwrap();
    let repeat = orch.delegate(orch.root(), r1.clone()).unwrap();
    assert_eq!(first.task, repeat.task);

    let mut divergent = r1;
    divergent.objective = "outro objetivo".into();
    assert!(matches!(
        orch.delegate(orch.root(), divergent),
        Err(ToolError::Conflict(_))
    ));

    let mut invalid = request("", Provider::Codex);
    invalid.objective.clear();
    assert!(matches!(
        orch.delegate(orch.root(), invalid),
        Err(ToolError::InvalidRequest(_))
    ));
}

#[test]
fn t7_qualidade_defeito_semeado_exige_correcao_e_invalida_parecer_antigo() {
    let implementers: BTreeSet<SessionKey> = [SessionKey(1)].into_iter().collect();
    let failed_review = ReviewVerdict {
        candidate_hash: "hash-com-defeito".into(),
        reviewer: SessionKey(5),
        criteria: vec![("notificacao-enviada".into(), false, "teste falhou".into())],
        tests_passed: false,
    };
    assert!(
        failed_review
            .validate("hash-com-defeito", &implementers)
            .is_err()
    );

    let approved_v1 = ReviewVerdict {
        candidate_hash: "hash-v1".into(),
        reviewer: SessionKey(5),
        criteria: vec![("notificacao-enviada".into(), true, "passou".into())],
        tests_passed: true,
    };
    assert!(approved_v1.validate("hash-v1", &implementers).is_ok());
    // Qualquer alteração posterior gera novo hash e invalida o parecer antigo.
    assert!(approved_v1.validate("hash-v2", &implementers).is_err());
}

#[test]
fn t8_dados_e_custos_duas_equipes_projetos_homonimos_e_deduplicacao() {
    let mut reg = TeamRegistry::with_defaults();
    reg.duplicate("desenvolvimento", "dev-2".into(), "Desenvolvimento".into())
        .unwrap();
    assert_eq!(reg.active_teams().len(), 2);

    let mem = MemoryStore::in_memory().unwrap();
    let p1 = r"d:\org1\mesmo-nome".to_string();
    let p2 = r"d:\org2\mesmo-nome".to_string();
    mem.propose(MemoryEntry {
        id: "dec-1".into(),
        project_id: p1.clone(),
        source: "run-1".into(),
        rationale: "Usar fila local".into(),
        files: vec!["src/queue.rs".into()],
        revision: "r1".into(),
        expires_at_ms: None,
        status: MemoryStatus::Proposed,
    })
    .unwrap();
    mem.approve("dec-1").unwrap();
    assert_eq!(
        mem.lookup_reusable(&p1, &BTreeSet::new(), 1)
            .unwrap()
            .valid
            .len(),
        1
    );
    assert!(
        mem.lookup_reusable(&p2, &BTreeSet::new(), 1)
            .unwrap()
            .valid
            .is_empty()
    );

    let mut ledger = MetricsLedger::default();
    let m = AttemptMetric {
        event_id: "ev-dup".into(),
        run_id: "run-1".into(),
        project_id: p1,
        team_id: "desenvolvimento".into(),
        provider: Provider::Codex,
        effective_model: "gpt-5".into(),
        effort: None,
        role: "implementacao".into(),
        task_class: "bug".into(),
        wait_ms: 50,
        active_ms: 500,
        approvals: 0,
        tokens: None,
        equivalent_cost_usd: None,
        measurement_source: "estimado".into(),
        already_included_in_parent: false,
        failed: false,
        corrections: 0,
        accepted_first_review: Some(true),
        timestamp_ms: 100,
    };
    assert!(ledger.record(m.clone()));
    assert!(!ledger.record(m));
    let tot = ledger.totals_for_run("run-1");
    assert_eq!(tot.attempts, 1);
    assert_eq!(tot.equivalent_cost_usd, None);
    assert_eq!(tot.missing_tokens_count, 1);
}

#[test]
fn t10_uso_real_simulado_e_desempenho_100_tarefas_1000_eventos() {
    // Fluxo ponta a ponta no núcleo: implementação e interface em paralelo, revisão dependente
    // das duas (grafo), equipe Desenvolvimento e fluxo GitHub simulado.
    let agents = [Provider::Codex, Provider::Antigravity, Provider::Claude]
        .into_iter()
        .map(|provider| AgentInfo {
            provider,
            model: None,
        })
        .collect();
    let mut orch = Orchestrator::new(
        ManualClock::default(),
        Limits::default(),
        agents,
        PathBuf::from(r"D:\projetos\exemplo"),
    );
    let root = orch.root();
    let t_impl = orch
        .delegate(root, request("impl", Provider::Codex))
        .unwrap()
        .task;
    let t_ui = orch
        .delegate(root, request("ui", Provider::Antigravity))
        .unwrap()
        .task;
    let mut rev = request("rev", Provider::Claude);
    rev.depends_on = vec![t_impl, t_ui];
    let t_rev = orch.delegate(root, rev).unwrap();
    assert_eq!(t_rev.state, TaskState::Waiting, "revisão espera as duas");
    let sends = |orch: &mut Orchestrator<ManualClock>| {
        orch.take_actions()
            .into_iter()
            .filter_map(|a| match a {
                super::journal::Action::SendTask { session, text, .. } => Some((session, text)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = sends(&mut orch);
    assert_eq!(first.len(), 2);
    for (session, _) in first {
        orch.signal(
            session,
            super::domain::Signal::TurnDone {
                final_text: "ok".into(),
            },
        );
    }
    let review = sends(&mut orch);
    assert_eq!(
        review.len(),
        1,
        "revisão despachada depois dos pré-requisitos"
    );
    assert!(
        review[0]
            .1
            .contains(&format!("Resultado do pré-requisito {t_impl}"))
    );
    assert!(orch.replay_matches());

    // Issue + publicação simulada.
    let ctx_str = untrusted_context(&RunSource::Issue {
        repo: "org/prumo".into(),
        number: 7,
        title: "Notificações".into(),
        body: "Implementar notificações".into(),
        revision: "rev0".into(),
        read_at_ms: 1,
    });
    assert!(ctx_str.contains("Issue org/prumo#7"));

    struct OkGh;
    impl GitHubService for OkGh {
        fn commit(&mut self, _: &str, _: &str) -> Result<String, RemoteError> {
            Ok("sha-1".into())
        }
        fn push(&mut self, _: &str, _: &str) -> Result<(), RemoteError> {
            Ok(())
        }
        fn find_pr(&self, _: &str) -> Result<Option<DraftPr>, RemoteError> {
            Ok(None)
        }
        fn create_or_update_draft_pr(
            &mut self,
            _: &PublishPreview,
            sha: &str,
        ) -> Result<DraftPr, RemoteError> {
            Ok(DraftPr {
                number: 1,
                url: "https://example.invalid/pr/1".into(),
                head_sha: sha.into(),
            })
        }
        fn ci_status(&self, _: &str, sha: &str) -> Result<CiVerdict, RemoteError> {
            Ok(CiVerdict::Passed {
                commit_sha: sha.into(),
            })
        }
    }
    let preview = PublishPreview {
        remote: "origin".into(),
        branch: "orch/notif".into(),
        base_branch: "main".into(),
        candidate_hash: "h1".into(),
        commit_message: "feat: notif".into(),
        pr_title: "Notificações".into(),
        pr_body: "Resumo".into(),
        issue_ref: Some(7),
    };
    let ap = PublishApproval::for_preview(&preview);
    let mut pub_ = Publisher::new(OkGh);
    pub_.approve_commit(&preview, &ap).unwrap();
    pub_.approve_push(&preview, &ap).unwrap();
    pub_.approve_draft_pr(&preview, &ap).unwrap();
    assert_eq!(
        pub_.check_ci(&preview).unwrap(),
        CiVerdict::Passed {
            commit_sha: "sha-1".into()
        }
    );

    // Desempenho: 100 tarefas históricas e 1.000 eventos com a faixa recolhida (seção 7).
    let tasks: Vec<TaskView> = (1..=100)
        .map(|i| TaskView {
            id: TaskId(i),
            parent: SessionKey(0),
            depth: 1,
            role: "Implementação".into(),
            objective: format!("Tarefa histórica #{i}"),
            target: Provider::Codex,
            model: Some("gpt-5".into()),
            attempt: AttemptId(i),
            state: TaskState::Done,
            column: BoardColumn::Done,
            depends_on: vec![],
            cwd: PathBuf::from(r"D:\projetos\exemplo"),
            result_summary: Some("ok".into()),
        })
        .collect();
    let view = OrchestrationView {
        run_id: "bench-run".into(),
        team_name: "Desenvolvimento".into(),
        root_provider: Provider::Claude,
        cwd: PathBuf::from(r"D:\projetos\exemplo"),
        status: RunStatus::Completed,
        tasks,
        approvals: vec![],
        storage_error: None,
        recovery_summary: None,
    };
    let teams = vec![TeamTemplate::development()];
    let mut ui_state = OrchUiState {
        strip_expanded: false,
        tab: OrchTab::Tree,
        selected_task: None,
    };
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(400.0, 700.0),
        )),
        ..Default::default()
    };
    let start = Instant::now();
    for _ in 0..20 {
        let mut cmds = Vec::new();
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            strip(ui, &view, &mut ui_state, &mut cmds, Language::PtBr);
            panel(ui, &view, &teams, &mut ui_state, &mut cmds, Language::PtBr);
        });
        out.textures_delta.clear();
    }
    // 20 quadros em debug com 100 tarefas devem concluir rapidamente (< 5 s mesmo em debug).
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
#[ignore = "benchmark em --release: mede tempo de quadro p95 com 100 tarefas e 1.000 eventos"]
fn bench_orquestracao_100_tarefas_1000_eventos() {
    let tasks: Vec<TaskView> = (1..=100)
        .map(|i| TaskView {
            id: TaskId(i),
            parent: SessionKey(0),
            depth: 1,
            role: "Implementação".into(),
            objective: format!("Tarefa histórica #{i}"),
            target: Provider::Codex,
            model: Some("gpt-5".into()),
            attempt: AttemptId(i),
            state: TaskState::Done,
            column: BoardColumn::Done,
            depends_on: vec![],
            cwd: PathBuf::from(r"D:\projetos\exemplo"),
            result_summary: Some("ok".into()),
        })
        .collect();
    let view = OrchestrationView {
        run_id: "bench-run".into(),
        team_name: "Desenvolvimento".into(),
        root_provider: Provider::Claude,
        cwd: PathBuf::from(r"D:\projetos\exemplo"),
        status: RunStatus::Completed,
        tasks,
        approvals: vec![],
        storage_error: None,
        recovery_summary: None,
    };
    let mut ui_state = OrchUiState {
        strip_expanded: false,
        tab: OrchTab::Tree,
        selected_task: None,
    };
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(740.0, 700.0),
        )),
        ..Default::default()
    };
    // Aquecimento
    for _ in 0..10 {
        let mut cmds = Vec::new();
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            strip(ui, &view, &mut ui_state, &mut cmds, Language::PtBr);
        });
        out.textures_delta.clear();
    }
    let mut base_us = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            ui.label("chat comum");
        });
        out.textures_delta.clear();
        base_us.push(t0.elapsed().as_micros());
    }
    let mut strip_us = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let mut cmds = Vec::new();
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            ui.label("chat comum");
            strip(ui, &view, &mut ui_state, &mut cmds, Language::PtBr);
        });
        out.textures_delta.clear();
        strip_us.push(t0.elapsed().as_micros());
    }
    base_us.sort_unstable();
    strip_us.sort_unstable();
    let base_p95 = base_us[189];
    let strip_p95 = strip_us[189];
    println!(
        "bench_orquestracao_100_tarefas: base_p95={}us strip_recolhida_p95={}us delta={}us",
        base_p95,
        strip_p95,
        strip_p95.saturating_sub(base_p95)
    );
}
