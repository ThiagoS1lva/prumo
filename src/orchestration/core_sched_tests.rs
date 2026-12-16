//! Agendamento no núcleo (M1 da auditoria): recursão com sessão estacionada, vagas, grafo de
//! dependências, teto de turnos e de tentativas, `submit_result` sem matar o turno e mensagens
//! laterais entregues de verdade.

use std::path::PathBuf;

use super::clock::ManualClock;
use super::core::{Limits, Orchestrator};
use super::domain::{
    Actor, AgentInfo, Recipient, SessionKey, Signal, Submission, TaskId, TaskState, ToolError,
};
use super::journal::{self, Action, Journal};
use super::sim::request;
use crate::model::Provider;

fn orch(limits: Limits) -> Orchestrator<ManualClock> {
    let agents = [Provider::Codex, Provider::Claude]
        .into_iter()
        .map(|provider| AgentInfo {
            provider,
            model: None,
        })
        .collect();
    Orchestrator::new(
        ManualClock::default(),
        limits,
        agents,
        PathBuf::from("projeto-exemplo"),
    )
}

fn delegate(
    o: &mut Orchestrator<ManualClock>,
    from: SessionKey,
    id: &str,
    can_delegate: bool,
) -> Result<TaskId, ToolError> {
    let mut req = request(id, Provider::Codex);
    req.can_delegate = can_delegate;
    req.account = "Codex:conta-a".into();
    o.delegate(from, req).map(|r| r.task)
}

fn child(o: &Orchestrator<ManualClock>, task: TaskId) -> SessionKey {
    o.state.tasks[&task].child
}

fn state(o: &Orchestrator<ManualClock>, task: TaskId) -> TaskState {
    o.state.tasks[&task].state.clone()
}

fn done(o: &mut Orchestrator<ManualClock>, session: SessionKey, text: &str) {
    o.signal(
        session,
        Signal::TurnDone {
            final_text: text.into(),
        },
    );
}

/// Ações de envio (`SendTask`/`Deliver`) para a sessão, com o texto.
fn turns_for(actions: &[Action], session: SessionKey) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::SendTask {
                session: s, text, ..
            }
            | Action::Deliver {
                session: s, text, ..
            } if *s == session => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn closes(actions: &[Action], session: SessionKey) -> bool {
    actions
        .iter()
        .any(|a| matches!(a, Action::CloseSession { session: s } if *s == session))
}

#[test]
fn executor_que_delega_fica_estacionado_ate_o_neto_responder() {
    let mut o = orch(Limits::default());
    let root = o.root();
    o.signal(root, Signal::TurnStarted);
    let t1 = delegate(&mut o, root, "pai", true).unwrap();
    let s1 = child(&o, t1);
    assert!(
        o.state.tasks[&t1].prompt.contains("pode delegar"),
        "o pedido não proíbe a delegação"
    );
    let t2 = delegate(&mut o, s1, "neto", true).unwrap();
    let s2 = child(&o, t2);
    // Nível 2 é o teto padrão: o neto não delega, diga o papel o que disser.
    assert!(matches!(
        delegate(&mut o, s2, "bisneto", true),
        Err(ToolError::LimitReached(_))
    ));
    o.take_actions();

    // O pai encerra o turno esperando o neto: continua em execução, sem fechar a sessão.
    done(&mut o, s1, "delegado, aguardando");
    assert_eq!(state(&o, t1), TaskState::Running);
    assert!(!closes(&o.take_actions(), s1));

    // O neto termina: o resultado volta ao pai numa mensagem nova, não à raiz.
    done(&mut o, s2, "neto pronto");
    let actions = o.take_actions();
    assert!(turns_for(&actions, s1)[0].contains("neto pronto"));
    assert!(turns_for(&actions, root).is_empty());

    // O pai fecha a tarefa; só agora a raiz recebe.
    done(&mut o, root, "raiz livre");
    done(&mut o, s1, "pai concluiu com o neto");
    let actions = o.take_actions();
    assert_eq!(state(&o, t1), TaskState::Done);
    assert!(closes(&actions, s1));
    assert!(turns_for(&actions, root)[0].contains("pai concluiu com o neto"));
    assert!(o.replay_matches());
    assert!(journal::check(o.journal().records()).is_empty());
}

#[test]
fn papel_sem_delegacao_e_recusado_e_o_pedido_diz_para_nao_delegar() {
    let mut o = orch(Limits::default());
    let root = o.root();
    let t1 = delegate(&mut o, root, "folha", false).unwrap();
    assert!(o.state.tasks[&t1].prompt.contains("Não delegue"));
    assert!(matches!(
        {
            let s1 = child(&o, t1);
            delegate(&mut o, s1, "x", true)
        },
        Err(ToolError::Forbidden(_))
    ));
}

#[test]
fn vagas_da_execucao_e_da_conta_seguram_a_fila() {
    let limits = Limits {
        max_concurrent: 2,
        max_concurrent_per_account: 1,
        ..Limits::default()
    };
    let mut o = orch(limits);
    let root = o.root();
    let a = delegate(&mut o, root, "a", false).unwrap();
    let b = delegate(&mut o, root, "b", false).unwrap();
    assert_eq!(state(&o, a), TaskState::Running);
    assert_eq!(state(&o, b), TaskState::Waiting, "mesma conta, uma vaga");
    assert!(
        o.status(Actor::User, b)
            .unwrap()
            .reason
            .unwrap()
            .contains("vaga")
    );
    // Sessão de tarefa na fila não abre processo.
    let actions = o.take_actions();
    assert!(turns_for(&actions, child(&o, b)).is_empty());

    let sa = child(&o, a);
    done(&mut o, sa, "a pronto");
    assert_eq!(state(&o, b), TaskState::Running, "vaga liberada");
    assert_eq!(turns_for(&o.take_actions(), child(&o, b)).len(), 1);
}

#[test]
fn dependencia_so_entre_irmas_e_falha_do_pre_requisito_propaga() {
    let mut o = orch(Limits::default());
    let root = o.root();
    let a = delegate(&mut o, root, "a", true).unwrap();
    let mut dependent = request("b", Provider::Codex);
    dependent.depends_on = vec![a];
    let b = o.delegate(root, dependent).unwrap().task;
    assert_eq!(state(&o, b), TaskState::Waiting);
    assert!(
        o.status(Actor::User, b)
            .unwrap()
            .reason
            .unwrap()
            .contains(&a.to_string())
    );

    // O executor de `a` não pode depender da própria tarefa (ancestral): seria esperar a si.
    let mut cyclic = request("c", Provider::Codex);
    cyclic.depends_on = vec![a];
    assert!(matches!(
        o.delegate(child(&o, a), cyclic),
        Err(ToolError::Cycle(_))
    ));

    o.signal(
        child(&o, a),
        Signal::TurnFailed("compilação quebrou".into()),
    );
    assert!(matches!(
        state(&o, b),
        TaskState::Failed(reason) if reason.contains("pré-requisito")
    ));
    assert!(o.replay_matches());
}

#[test]
fn teto_de_turnos_reserva_a_sintese() {
    let limits = Limits {
        max_turns: 3,
        ..Limits::default()
    };
    let mut o = orch(limits);
    let root = o.root();
    o.signal(root, Signal::TurnStarted);
    delegate(&mut o, root, "a", false).unwrap();
    assert!(matches!(
        delegate(&mut o, root, "b", false),
        Err(ToolError::LimitReached(_))
    ));
}

#[test]
fn submit_result_vale_no_fim_do_turno_sem_matar_a_sessao() {
    let mut o = orch(Limits::default());
    let root = o.root();
    let t = delegate(&mut o, root, "a", false).unwrap();
    let s = child(&o, t);
    let attempt = o.state.tasks[&t].attempt;
    o.take_actions();
    let sub = Submission {
        accepted: true,
        summary: "feito".into(),
        tests: vec!["cargo test".into()],
        files: vec!["src/x.rs".into()],
        pending: vec!["revisar textos".into()],
    };
    assert!(matches!(
        o.submit_result(s, super::domain::AttemptId(999), sub.clone()),
        Err(ToolError::StaleAttempt(_))
    ));
    o.submit_result(s, attempt, sub.clone()).unwrap();
    assert!(o.take_actions().is_empty(), "a sessão segue no turno");
    assert_eq!(state(&o, t), TaskState::Running);
    assert_eq!(o.status(Actor::User, t).unwrap().submission, Some(sub));

    done(&mut o, s, "texto final qualquer");
    let status = o.status(Actor::User, t).unwrap();
    assert_eq!(status.state, TaskState::Done);
    let result = status.result.unwrap();
    assert!(
        result.starts_with("feito") && result.contains("cargo test"),
        "{result}"
    );

    // Tarefa cancelada não aceita resultado.
    let t2 = delegate(&mut o, root, "b", false).unwrap();
    let a2 = o.state.tasks[&t2].attempt;
    o.cancel_task(Actor::User, t2).unwrap();
    assert!(matches!(
        o.submit_result(child(&o, t2), a2, Submission::default()),
        Err(ToolError::StaleAttempt(_))
    ));
}

#[test]
fn mensagem_lateral_chega_no_proximo_turno_e_segura_o_fim_da_tarefa() {
    let mut o = orch(Limits::default());
    let root = o.root();
    let t = delegate(&mut o, root, "a", false).unwrap();
    let s = child(&o, t);
    o.take_actions();
    let to = o
        .send_message(root, Recipient::Task(t), "contrato", "use a API nova")
        .unwrap();
    assert_eq!(to, s);
    assert!(o.take_actions().is_empty(), "executor ocupado: espera");

    done(&mut o, s, "parcial");
    assert_eq!(
        state(&o, t),
        TaskState::Running,
        "recebe a mensagem antes de fechar"
    );
    let actions = o.take_actions();
    let text = &turns_for(&actions, s)[0];
    assert!(text.contains("[contrato]") && text.contains("use a API nova"));

    done(&mut o, s, "final com a API nova");
    assert_eq!(state(&o, t), TaskState::Done);
    assert!(matches!(
        o.send_message(root, Recipient::Task(t), "x", "y"),
        Err(ToolError::Unavailable(_))
    ));
    assert!(matches!(
        o.send_message(root, Recipient::Session(root), "x", "y"),
        Err(ToolError::InvalidRequest(_))
    ));
    assert!(o.replay_matches());
}

#[test]
fn cancelar_a_tarefa_cancela_a_subarvore_e_guarda_o_motivo() {
    let mut o = orch(Limits::default());
    let root = o.root();
    let t1 = delegate(&mut o, root, "pai", true).unwrap();
    let s1 = child(&o, t1);
    let t2 = delegate(&mut o, s1, "neto", false).unwrap();
    o.cancel_task_because(Actor::Session(root), t1, "escopo mudou".into())
        .unwrap();
    assert_eq!(state(&o, t2), TaskState::Canceling);
    assert_eq!(
        o.status(Actor::User, t1).unwrap().reason.as_deref(),
        Some("escopo mudou")
    );
}

#[test]
fn repeticao_respeita_o_teto_de_tentativas() {
    let limits = Limits {
        max_attempts_per_task: 1,
        ..Limits::default()
    };
    let mut o = orch(limits);
    let root = o.root();
    let t = delegate(&mut o, root, "a", false).unwrap();
    o.take_actions();
    let records = o.journal().records().to_vec();
    let mut reopened = Orchestrator::recover(
        ManualClock::default(),
        Journal {
            records: records.clone(),
        },
    )
    .unwrap();
    let err = reopened.resume(&[t], None).unwrap_err().to_string();
    assert!(err.contains("tentativas"), "{err}");
    // Com o teto padrão (2), a mesma repetição passa.
    let mut records = records;
    if let super::journal::Entry::RunStarted { limits, .. } = &mut records[0].entry {
        limits.max_attempts_per_task = 2;
    }
    let mut reopened = Orchestrator::recover(ManualClock::default(), Journal { records }).unwrap();
    reopened.resume(&[t], None).unwrap();
}

#[test]
fn reserva_antes_do_despacho_e_preserva_escopo_no_diario() {
    let mut o = orch(Limits::default());
    let root = o.root();
    o.signal(root, Signal::TurnStarted);
    let mut req = request("primeira", Provider::Codex);
    req.paths = vec!["src".into()];
    let task = o.delegate(root, req.clone()).unwrap().task;
    assert_eq!(o.state.tasks[&task].paths, req.paths);
    assert!(o.replay_matches());
    req.request_id = "outra".into();
    for path in [r"SRC\lib.rs", "../fora", "src/./outra", "C:/Windows"] {
        req.paths = vec![path.into()];
        assert!(matches!(
            o.delegate(root, req.clone()),
            Err(ToolError::InvalidRequest(_))
        ));
    }
    req.paths = vec!["src2".into()];
    assert!(o.delegate(root, req).is_ok());
}

#[test]
fn espera_por_worktree_nao_gasta_turnos_e_leitor_tem_vaga_propria() {
    let mut o = orch(Limits::default());
    o.writers = Some(1);
    let root = o.root();
    let mut a = request("a", Provider::Codex);
    a.paths = vec!["a".into()];
    let t = o.delegate(root, a).unwrap().task;
    let mut b = request("b", Provider::Codex);
    b.paths = vec!["b".into()];
    let u = o.delegate(root, b).unwrap().task;
    assert_eq!(o.waiting_reason(u), "aguardando worktree");
    let v = o
        .delegate(root, request("leitor", Provider::Claude))
        .unwrap()
        .task;
    let w = o
        .delegate(root, request("leitor2", Provider::Claude))
        .unwrap()
        .task;
    assert_eq!(state(&o, v), TaskState::Running);
    assert_eq!(state(&o, w), TaskState::Waiting);
    assert_eq!(state(&o, u), TaskState::Waiting);
    let c = child(&o, t);
    done(&mut o, c, "feito");
    assert_eq!(state(&o, u), TaskState::Running);
    assert_eq!(state(&o, w), TaskState::Waiting);
}
