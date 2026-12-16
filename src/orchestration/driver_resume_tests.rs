//! Pausa em execução, retomada e reabertura ligada à conversa visível (auditoria, C5).

use std::path::{Path, PathBuf};

use eframe::egui;

use super::core::Limits;
use super::domain::{AgentInfo, Signal, TaskState};
use super::driver::{Driver, SessionFactory};
use super::reconcile::Scope;
use super::recovery::DeliveryDecision;
use super::sim::request;
use super::teams::{TeamLimits, TeamRegistry};
use super::workspace::BaseSnapshot;
use crate::chat::session::ChatSession;
use crate::model::Provider;

/// Conversas sem processo; a conta do Codex pode estar "deslogada".
struct NoProcess {
    codex_logged_out: bool,
}

impl SessionFactory for NoProcess {
    fn account(&self, provider: Provider, _: &Path) -> anyhow::Result<String> {
        if provider == Provider::Codex && self.codex_logged_out {
            anyhow::bail!("sem login");
        }
        Ok("conta@exemplo.local".into())
    }
    fn open(&mut self, _: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
        Ok(ChatSession::new_claude(
            "filho".into(),
            cwd.to_path_buf(),
            true,
            Vec::new(),
            None,
            None,
            "default".into(),
        ))
    }
}

fn factory() -> NoProcess {
    NoProcess {
        codex_logged_out: false,
    }
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("prumo-pausa-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn external(cwd: PathBuf) -> Driver<NoProcess> {
    Driver::start_external_root(
        factory(),
        cwd,
        vec![AgentInfo {
            provider: Provider::Codex,
            model: None,
        }],
        Limits::default(),
        egui::Context::default(),
    )
    .unwrap()
    .0
}

#[test]
fn pausa_em_execucao_em_memoria_retoma_e_reentrega() {
    let mut driver = external(std::env::temp_dir());
    let root = driver.root();
    let task = driver
        .orch
        .delegate(root, request("r1", Provider::Codex))
        .unwrap()
        .task;
    // Sem processo: descarta a abertura/envio ao executor e encerra o turno dele.
    driver.orch.outbox.clear();
    let child = driver.orch.state.tasks[&task].child;
    driver.orch.signal(
        child,
        Signal::TurnDone {
            final_text: "valor".into(),
        },
    );
    driver.drain();
    assert!(matches!(
        driver.orch.state.tasks[&task].state,
        TaskState::Done
    ));

    // A entrega ainda não confirmada fica incerta: a fila esvazia e nada sai em pausa.
    driver.pause().unwrap();
    assert!(driver.orchestrator().paused());
    assert!(driver.pause().is_err(), "pausa dupla");
    assert!(driver.pop_root_delivery().is_none());
    assert!(driver.orchestrator().uncertain_delivery().is_some());

    // Execução em memória: retoma sem `.sqlite` nem identidade de projeto.
    assert!(driver.resume(&[], None).is_err(), "falta decidir a entrega");
    driver
        .resume(&[], Some(DeliveryDecision::Redeliver))
        .unwrap();
    assert!(!driver.orchestrator().paused());
    let (_, text) = driver
        .pop_root_delivery()
        .expect("entrega devolvida à fila");
    assert!(text.contains("valor"));
}

#[test]
fn pausa_em_execucao_deixa_tarefa_incerta_e_retoma_depois_de_cancelar() {
    let mut driver = external(std::env::temp_dir());
    let root = driver.root();
    let task = driver
        .orch
        .delegate(root, request("r1", Provider::Codex))
        .unwrap()
        .task;
    driver.orch.outbox.clear();
    driver.pause().unwrap();
    assert_eq!(driver.orchestrator().uncertain_tasks(), vec![task]);
    assert!(
        driver.resume(&[], None).is_err(),
        "tarefa incerta sem decisão"
    );
    driver.cancel_task(task).unwrap();
    driver.resume(&[], None).unwrap();
    assert!(!driver.orchestrator().paused());
    assert!(driver.orchestrator().replay_matches());
}

#[test]
fn reabre_pausada_na_conversa_do_diario_com_equipe_e_base_salvas() {
    let dir = temp_dir();
    let file = dir.join("execucao.sqlite");
    let team = TeamRegistry::with_defaults().teams[0].freeze(&dir, &TeamLimits::app_ceiling());
    let base = BaseSnapshot {
        repo_root: dir.clone(),
        base_rev: "abc123".into(),
        dirty_files: vec!["a.txt".into()],
    };
    let mut driver = external(dir.clone());
    driver.attach_team(team.clone());
    driver.enable_worktrees(base.clone());
    driver
        .persist_external(&file, Provider::Claude, "conversa-raiz", None)
        .unwrap();

    // Pausa em execução mantém o diário aberto e a retomada confere o projeto.
    driver.pause().unwrap();
    assert!(
        Driver::reopen_external(factory(), &file, egui::Context::default(), &[]).is_err(),
        "o diário segue em uso"
    );
    driver.resume(&[], None).unwrap();

    // Fechar o app: pausa e solta o diário; a retomada no condutor fechado é recusada.
    driver.pause_and_save().unwrap();
    assert!(driver.resume(&[], None).is_err());
    drop(driver);

    let (driver, _grant) =
        Driver::reopen_external(factory(), &file, egui::Context::default(), &[]).unwrap();
    assert!(driver.orchestrator().paused());
    assert_eq!(driver.bound_root_chat(), Some("conversa-raiz"));
    assert_eq!(driver.frozen_team(), Some(&team));
    assert_eq!(driver.base_snapshot(), Some(&base));
    // Sem raiz escondida: a raiz é a conversa visível do app.
    assert!(driver.chat(driver.root()).is_none());
    assert_eq!(driver.open_children(), 0);
    assert!(
        driver
            .recovery_summary
            .contains("Sessão anterior: conversa-raiz")
    );
    drop(driver);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn escopo_tolera_executor_deslogado_mas_nao_a_raiz() {
    let dir = temp_dir();
    let logged_out = NoProcess {
        codex_logged_out: true,
    };
    let scope = Scope::capture(&logged_out, &dir, [Provider::Claude, Provider::Codex]).unwrap();
    assert_eq!(scope.accounts.len(), 1, "o Codex deslogado fica de fora");
    assert!(Scope::capture(&logged_out, &dir, [Provider::Codex, Provider::Claude]).is_err());

    // Conta registrada que agora não se identifica não bloqueia a retomada.
    let full = Scope::capture(&factory(), &dir, [Provider::Claude, Provider::Codex]).unwrap();
    assert_eq!(full.accounts.len(), 2);
    assert!(full.verify(&logged_out, &dir).is_ok());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pool_entrega_apos_fechar_e_reabrir_o_diario() {
    use super::{pool, workspace};
    let dir = temp_dir();
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    workspace::run_git(&repo, &["init", "-q"]).unwrap();
    workspace::run_git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@test.local",
            "commit",
            "--allow-empty",
            "-qm",
            "base",
        ],
    )
    .unwrap();
    let base = workspace::inspect_base(&repo).unwrap();
    let mut driver = external(repo);
    driver.configure_pool(pool::Options {
        writers: 1,
        cleanup: false,
        ..Default::default()
    });
    driver.enable_worktrees(base.clone());
    let file = dir.join("execucao.sqlite");
    driver
        .persist_external(
            &file,
            Provider::Claude,
            "raiz",
            Some("conta@exemplo.local".into()),
        )
        .unwrap();
    let mut req = request("primeira", Provider::Codex);
    req.paths = vec!["novo".into()];
    let task = driver.orch.delegate(driver.root(), req).unwrap().task;
    let child = driver.orch.state.tasks[&task].child;
    driver
        .orch
        .outbox
        .retain(|(_, action)| matches!(action, super::journal::Action::OpenSession { .. }));
    driver.drain();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while driver.preparing_sessions() > 0 {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(10));
        driver.poll_preparing();
    }
    let wt = driver.task_worktrees()[&child].clone();
    std::fs::write(wt.join("novo"), "feito").unwrap();
    driver.orch.signal(
        child,
        Signal::TurnDone {
            final_text: "feito".into(),
        },
    );
    driver.drain();
    while driver.pool_status().2 > 0 {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(driver.pool_status().3, None);
    let artifact = driver.artifact_path(child);
    assert!(artifact.exists());
    driver.pause_and_save().unwrap();
    drop(driver);
    let (driver, _) =
        Driver::reopen_external(factory(), &file, egui::Context::default(), &[]).unwrap();
    assert_eq!(driver.pool_options().writers, 1);
    assert_eq!(driver.artifact_path(child), artifact);
    let (id, scope) = driver.delivery_scope(child).unwrap();
    let cs = pool::load_for_delivery(&artifact, &base, id, child, &scope).unwrap();
    assert_eq!(
        cs.changes["novo"],
        workspace::FileChange::Write(b"feito".to_vec())
    );
    drop(driver);
    std::fs::remove_dir_all(artifact.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
