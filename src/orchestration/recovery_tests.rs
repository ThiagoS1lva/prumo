//! Interrupções nas fronteiras de despacho, sem processos externos nem cota.
use super::clock::ManualClock;
use super::core::Orchestrator;
use super::domain::{Actor, Signal, TaskState};
use super::journal::{self, Action, Entry};
use super::recovery::DeliveryDecision;
use super::sim::Sim;
use super::store::Store;
use crate::model::Provider;

type Run = Orchestrator<ManualClock>;

fn restart(run: Run) -> Run {
    let mut recovered = Orchestrator::recover(ManualClock::default(), run.journal).unwrap();
    recovered.tick();
    assert!(recovered.paused());
    assert!(recovered.take_actions().is_empty());
    assert!(recovered.replay_matches());
    recovered
}

fn done() -> Signal {
    Signal::TurnDone {
        final_text: "resultado".into(),
    }
}

fn confirm_last(run: &mut Run) {
    let seq = run.outbox.last().unwrap().0;
    run.log(Entry::Confirmed { seq });
}

#[test]
fn envio_interrompido_exige_decisao_mesmo_confirmado() {
    for confirmed in [false, true] {
        let mut sim = Sim::section_2();
        sim.plan[0].deadline_ms = Some(75);
        sim.user_turn();
        let req = sim.plan.remove(0);
        let task = sim.receipts.remove(0).unwrap().task;
        let old = sim.orch.state.tasks[&task].clone();
        if confirmed {
            confirm_last(&mut sim.orch);
        }
        let mut run = restart(restart(sim.orch));
        assert_eq!(run.state.tasks[&task].send_confirmed, confirmed);
        assert!(run.delegate(run.root(), req.clone()).is_err());
        assert!(run.resume(&[], None).is_err());
        assert!(run.resume(&[task, task], None).is_err());
        run.resume(&[task], None).unwrap();
        let new = run.state.tasks[&task].clone();
        assert_eq!(new.deadline.0, 75);
        assert_ne!(old.attempt, new.attempt);
        assert_ne!(old.child, new.child);
        assert_eq!(run.delegate(run.root(), req).unwrap().task, task);
        assert!(
            matches!(run.take_actions().as_slice(), [Action::OpenSession{..},Action::SendTask{attempt,..}] if *attempt == new.attempt)
        );
        run.signal(old.child, done());
        assert_eq!(run.state.tasks[&task].state, TaskState::Running);
        run.signal(new.child, done());
        assert!(run.replay_matches());
        assert!(journal::check_quiescent(run.journal().records()).is_empty());
    }
}

#[test]
fn pode_cancelar_tarefa_incerta_sem_repetir() {
    let mut sim = Sim::section_2();
    sim.user_turn();
    let mut run = restart(sim.orch);
    let task = run.uncertain_tasks()[0];
    assert_eq!(run.cancel_task(Actor::User, task), Ok(TaskState::Canceled));
    run.resume(&[], None).unwrap();
    assert!(run.take_actions().is_empty());
}

#[test]
fn resultado_na_fila_espera_retomada_e_entrega_interrompida_exige_decisao() {
    for confirmed in [false, true] {
        for decision in [DeliveryDecision::Redeliver, DeliveryDecision::Dismiss] {
            let mut sim = Sim::section_2();
            sim.user_turn();
            let task = sim.receipts.remove(0).unwrap().task;
            let child = sim.orch.state.tasks[&task].child;
            sim.orch.signal(child, done());
            let mut run = restart(sim.orch);
            assert!(run.uncertain_delivery().is_none());
            run.resume(&[], None).unwrap();
            assert!(matches!(
                run.outbox.as_slice(),
                [(_, Action::Deliver { .. })]
            ));
            if confirmed {
                confirm_last(&mut run);
            }
            let mut run = restart(restart(run));
            assert_eq!(run.uncertain_delivery(), Some([task].as_slice()));
            assert!(run.resume(&[], None).is_err());
            run.resume(&[], Some(decision)).unwrap();
            let actions = run.take_actions();
            match decision {
                DeliveryDecision::Redeliver => {
                    assert!(
                        matches!(actions.as_slice(), [Action::Deliver { text,.. }] if text.contains("resultado"))
                    );
                    run.signal(run.root(), done());
                }
                DeliveryDecision::Dismiss => assert!(actions.is_empty()),
            }
            let mut run = restart(run);
            run.resume(&[], None).unwrap();
            assert!(run.take_actions().is_empty());
            assert!(journal::check_quiescent(run.journal().records()).is_empty());
            assert!(run.replay_matches());
        }
    }
}

#[test]
fn copia_do_banco_reabre_e_versao_futura_e_recusada() {
    let path = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
    let copy = path.with_extension("copy");
    let mut sim = Sim::section_2();
    sim.user_turn();
    let store = Store::create(&path, Provider::Claude, sim.orch.journal()).unwrap();
    drop(store);
    std::fs::copy(&path, &copy).unwrap();
    let (store, provider, journal) = Store::open(&copy).unwrap();
    assert_eq!(provider, Provider::Claude);
    assert_eq!(journal.records(), sim.orch.journal().records());
    store.db.execute_batch("PRAGMA user_version=99").unwrap();
    drop(store);
    assert!(Store::open(&copy).is_err());
    assert!(Store::create(&copy, provider, &journal).is_err());
    assert!(Store::open(&path).is_ok());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(copy).unwrap();
}

#[test]
fn disco_cheio_desfaz_todo_o_lote_inclusive_o_inicio_do_turno() {
    let path = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
    let mut sim = Sim::section_2();
    let mut store = Store::create(&path, Provider::Claude, sim.orch.journal()).unwrap();
    // O SQLite não diminui o limite abaixo do número de páginas em uso.
    store.db.execute_batch("PRAGMA max_page_count=1").unwrap();
    sim.plan[0].context = "x".repeat(14000);
    sim.user_turn();
    assert!(sim.receipts[0].is_ok());
    let error = store.append(sim.orch.journal()).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<rusqlite::Error>()
            .unwrap()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    drop(store);
    let (store, _, journal) = Store::open(&path).unwrap();
    assert_eq!(journal.records().len(), 1);
    let run = Orchestrator::recover(ManualClock::default(), journal).unwrap();
    assert!(run.uncertain_tasks().is_empty());
    assert!(run.outbox.is_empty());
    drop(store);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn reconciliacao_confere_revisao_conta_e_historico() {
    use super::driver::SessionFactory;
    use super::reconcile::{self, Scope};
    use crate::model::Thread;
    use std::cell::RefCell;
    use std::path::Path;
    use std::process::Command;

    struct AccountFactory(RefCell<String>);
    impl SessionFactory for AccountFactory {
        fn account(&self, _provider: Provider, _cwd: &Path) -> anyhow::Result<String> {
            Ok(self.0.borrow().clone())
        }
        fn open(
            &mut self,
            _provider: Provider,
            _cwd: &Path,
        ) -> anyhow::Result<crate::chat::session::ChatSession> {
            unreachable!()
        }
    }

    let dir = std::env::temp_dir().join(format!("prumo-rec-{}", uuid::Uuid::new_v4()));
    let other = std::env::temp_dir().join(format!("prumo-rec-other-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} falhou");
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "teste@exemplo.local"]);
    git(&["config", "user.name", "Teste"]);
    std::fs::write(dir.join("a.txt"), "v1").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "inicial"]);

    let factory = AccountFactory(RefCell::new("conta-a".into()));
    let scope = Scope::capture(&factory, &dir, [Provider::Claude]).unwrap();
    assert!(scope.revision.is_some());
    assert!(scope.verify(&factory, &dir).is_ok());

    // Conta divergente bloqueia.
    *factory.0.borrow_mut() = "conta-b".into();
    assert!(scope.verify(&factory, &dir).is_err());
    *factory.0.borrow_mut() = "conta-a".into();

    // Outra pasta bloqueia.
    assert!(scope.verify(&factory, &other).is_err());

    // HEAD que andou não bloqueia a reabertura; só vira aviso.
    assert!(!scope.revision_changed(&dir));
    std::fs::write(dir.join("a.txt"), "v2").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "segundo"]);
    assert!(scope.verify(&factory, &dir).is_ok());
    assert!(scope.revision_changed(&dir));

    // Histórico: reconcilia ID trocado (ACP) e rejeita sessão de outra pasta.
    let mut journal = super::journal::Journal::default();
    journal.push(super::clock::Tick(0), Entry::Scope(scope));
    journal.push(
        super::clock::Tick(1),
        Entry::Bound {
            session: super::state::RunState::ROOT,
            provider: Provider::Claude,
            id: "provisorio".into(),
            account: None,
        },
    );
    journal.push(
        super::clock::Tick(2),
        Entry::Bound {
            session: super::state::RunState::ROOT,
            provider: Provider::Claude,
            id: "real-acp".into(),
            account: None,
        },
    );
    assert!(reconcile::summary(&journal).contains("Sessão anterior: real-acp"));

    let mut thread = Thread {
        id: "real-acp".into(),
        provider: Provider::Claude,
        cwd: dir.clone(),
        title: String::new(),
        created_at: Some(chrono::Utc::now()),
        last_activity: chrono::Utc::now(),
        model: None,
        cost_usd: None,
        work_dir: None,
        account_id: None,
    };
    let links = reconcile::history(&journal, std::slice::from_ref(&thread)).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].id, "real-acp");
    assert!(links[0].found);

    // Executor numa worktree do pool, já movida para a vaga ociosa: a reabertura aceita.
    journal.push(
        super::clock::Tick(3),
        Entry::Bound {
            session: super::domain::SessionKey(3),
            provider: Provider::Codex,
            id: "executor".into(),
            account: None,
        },
    );
    let pool = crate::config::data_dir()
        .unwrap()
        .join(r"orchestration\pools\exec\s3");
    let executor = Thread {
        id: "executor".into(),
        provider: Provider::Codex,
        cwd: std::path::PathBuf::from(format!(r"\\?\{}", pool.display())),
        ..thread.clone()
    };
    let links = reconcile::history(&journal, &[thread.clone(), executor.clone()]).unwrap();
    assert!(links.iter().all(|l| l.found));
    // A raiz numa worktree e o executor fora da pasta de dados continuam bloqueados.
    let root_in_pool = Thread {
        cwd: pool.clone(),
        ..thread.clone()
    };
    assert!(reconcile::history(&journal, &[root_in_pool, executor.clone()]).is_err());
    let executor_elsewhere = Thread {
        cwd: other.clone(),
        ..executor
    };
    assert!(reconcile::history(&journal, &[thread.clone(), executor_elsewhere]).is_err());

    thread.cwd = other.clone();
    assert!(reconcile::history(&journal, &[thread]).is_err());

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
}

#[test]
fn migracao_v1_para_v2_em_copia_preserva_diario() {
    let path = std::env::temp_dir().join(format!("prumo-v1-{}.sqlite", uuid::Uuid::new_v4()));
    let copy = path.with_extension("v2.sqlite");
    let mut sim = Sim::section_2();
    sim.user_turn();
    // Cria um banco exatamente no formato v1 (sem tabela metadata).
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE execution(provider TEXT NOT NULL);
             CREATE TABLE events(seq INTEGER PRIMARY KEY, record TEXT NOT NULL);
             PRAGMA user_version=1;",
        )
        .unwrap();
        db.execute(
            "INSERT INTO execution VALUES (?)",
            [serde_json::to_string(&Provider::Claude).unwrap()],
        )
        .unwrap();
        for rec in sim.orch.journal().records() {
            db.execute(
                "INSERT INTO events VALUES (?, ?)",
                rusqlite::params![rec.seq as i64, serde_json::to_string(rec).unwrap()],
            )
            .unwrap();
        }
    }
    std::fs::copy(&path, &copy).unwrap();
    let (mut store, provider, journal) = Store::open(&copy).unwrap();
    assert_eq!(provider, Provider::Claude);
    assert_eq!(journal.records(), sim.orch.journal().records());
    let ver: i64 = store
        .db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 2);
    store.set_metadata("team", "desenvolvimento").unwrap();
    assert_eq!(
        store.get_metadata("team").unwrap().as_deref(),
        Some("desenvolvimento")
    );
    drop(store);
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(copy);
}
