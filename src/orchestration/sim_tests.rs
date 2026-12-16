//! Testes da simulação (etapa 0 do plano): ida e volta, pedido repetido, resultado duplicado,
//! retornos fora de ordem, falhas, prazo e cancelamento. Todo teste confere o registro inteiro
//! com `journal::check_quiescent`.

use super::core::Limits;
use super::domain::{Actor, Signal, TaskId, TaskState, ToolError};
use super::sim::{Fault, Sim, request};
use crate::model::Provider;

fn task(sim: &Sim, n: usize) -> TaskId {
    sim.receipts[n].as_ref().expect("delegação aceita").task
}

fn state(sim: &Sim, n: usize) -> TaskState {
    let t = task(sim, n);
    sim.orch.status(Actor::User, t).expect("status").state
}

#[test]
fn ida_e_volta_entrega_o_valor_exato_ao_coordenador() {
    let mut sim = Sim::section_2();
    let secret = sim.secrets[0].clone();
    assert!(!sim.plan[0].objective.contains(&secret));
    sim.user_turn();
    sim.run();

    let root = sim.root();
    let child = sim.child(0);
    assert_eq!(
        sim.turns_of(root),
        ["Delegado; aguardando o retorno.", &secret]
    );
    assert_eq!(sim.turns_of(child), [secret.as_str()]);
    assert_eq!((sim.sends(), sim.deliveries()), (1, 1));
    assert_eq!(state(&sim, 0), TaskState::Done);
    let status = sim
        .orch
        .status(Actor::Session(root), task(&sim, 0))
        .unwrap();
    assert_eq!(status.result.as_deref(), Some(secret.as_str()));
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn pedido_repetido_devolve_o_mesmo_recibo_sem_reenviar() {
    let mut sim = Sim::section_2();
    let mut changed = request("r1", Provider::Codex);
    changed.objective = "Outro objetivo".into();
    sim.plan = vec![sim.plan[0].clone(), sim.plan[0].clone(), changed];
    sim.user_turn();
    sim.run();

    assert_eq!(sim.receipts[0], sim.receipts[1]);
    assert!(matches!(sim.receipts[2], Err(ToolError::Conflict(_))));
    assert_eq!((sim.sends(), sim.deliveries()), (1, 1));
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn resultado_duplicado_do_executor_e_entregue_uma_vez() {
    let mut sim = Sim::section_2();
    sim.faults = vec![Fault::DoneTwice];
    sim.user_turn();
    sim.run();

    let secret = sim.secrets[0].clone();
    assert_eq!(sim.turns_of(sim.root()).last(), Some(&secret.as_str()));
    assert_eq!(sim.deliveries(), 1);
    assert_eq!(sim.ignored("sessão encerrada"), 1);
    assert_eq!(sim.violations(), vec![]);
}

fn two_children() -> Sim {
    let mut sim = Sim::new(&[Provider::Codex, Provider::Antigravity], Limits::default());
    sim.secrets = vec!["valor-codex".into(), "valor-antigravity".into()];
    sim.plan = vec![
        request("r1", Provider::Codex),
        request("r2", Provider::Antigravity),
    ];
    sim
}

#[test]
fn retornos_fora_de_ordem_nao_trocam_as_tarefas() {
    let mut sim = two_children();
    sim.user_turn();
    // O primeiro executor fica retido: o segundo termina antes.
    sim.dispatch();
    sim.hold(sim.child(0));
    sim.run();
    sim.release(sim.child(0));
    sim.run();

    let root = sim.root();
    assert_eq!(
        sim.turns_of(root)[1..],
        ["valor-antigravity", "valor-codex"]
    );
    let r0 = sim.orch.status(Actor::User, task(&sim, 0)).unwrap().result;
    let r1 = sim.orch.status(Actor::User, task(&sim, 1)).unwrap().result;
    assert_eq!(r0.as_deref(), Some("valor-codex"));
    assert_eq!(r1.as_deref(), Some("valor-antigravity"));
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn resultados_prontos_durante_o_turno_do_coordenador_saem_numa_entrega() {
    let mut sim = two_children();
    sim.hold(sim.root());
    sim.user_turn();
    sim.run();
    assert_eq!(sim.deliveries(), 0, "raiz ocupada não recebe entrega");
    sim.release(sim.root());
    sim.run();

    assert_eq!(sim.deliveries(), 1);
    assert_eq!(
        sim.turns_of(sim.root())[1],
        "valor-codex\nvalor-antigravity"
    );
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn falha_de_envio_ou_do_turno_chega_ao_coordenador() {
    for (fault, reason) in [
        (Fault::SendFails, "envio recusado"),
        (Fault::TurnFails, "erro do modelo"),
    ] {
        let mut sim = Sim::section_2();
        sim.faults = vec![fault];
        sim.user_turn();
        sim.run();

        assert_eq!(state(&sim, 0), TaskState::Failed(reason.into()));
        let last = sim.turns_of(sim.root()).last().map(|s| s.to_string());
        assert_eq!(last, Some(format!("falhou: {reason}")));
        assert_eq!(sim.violations(), vec![], "{fault:?}");
    }
}

#[test]
fn prazo_vencido_interrompe_o_executor_e_avisa_o_coordenador() {
    let mut sim = Sim::section_2();
    sim.faults = vec![Fault::Hangs];
    sim.plan[0].deadline_ms = Some(1_000);
    sim.user_turn();
    sim.run();
    assert_eq!(state(&sim, 0), TaskState::Running);

    sim.clock.advance(999);
    sim.orch.tick();
    sim.run();
    assert_eq!(state(&sim, 0), TaskState::Running);

    sim.clock.advance(1);
    sim.orch.tick();
    sim.run();
    assert_eq!(state(&sim, 0), TaskState::Failed("prazo esgotado".into()));
    assert_eq!(
        sim.turns_of(sim.root()).last(),
        Some(&"falhou: prazo esgotado")
    );
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn resposta_que_chega_depois_do_prazo_e_descartada() {
    let mut sim = Sim::section_2();
    sim.plan[0].deadline_ms = Some(1_000);
    sim.user_turn();
    sim.dispatch();
    let child = sim.child(0);
    sim.hold(child);
    sim.run();
    sim.clock.advance(1_000);
    sim.orch.tick();
    sim.run();
    sim.release(child);
    sim.run();

    assert_eq!(sim.deliveries(), 1);
    assert_eq!(sim.ignored("tentativa encerrada"), 1);
    assert_eq!(state(&sim, 0), TaskState::Failed("prazo esgotado".into()));
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn cancelamento_durante_o_turno_nao_entrega_o_retorno_atrasado() {
    let mut sim = Sim::section_2();
    sim.user_turn();
    sim.dispatch();
    let child = sim.child(0);
    sim.hold(child);
    sim.run();

    let root = Actor::Session(sim.root());
    let canceled = sim.orch.cancel_task(root, task(&sim, 0));
    assert_eq!(canceled, Ok(TaskState::Canceling));
    sim.run();
    assert_eq!(state(&sim, 0), TaskState::Canceling, "aguarda o executor");
    sim.release(child);
    sim.run();

    assert_eq!(state(&sim, 0), TaskState::Canceled);
    assert_eq!(sim.deliveries(), 0);
    assert_eq!(sim.turns_of(sim.root()).len(), 1);
    assert_eq!(sim.ignored("tarefa cancelada"), 1);
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn cancelar_a_execucao_interrompe_os_filhos_e_recusa_novas_delegacoes() {
    let mut sim = two_children();
    sim.faults = vec![Fault::Hangs, Fault::Hangs];
    sim.user_turn();
    sim.run();
    sim.orch.cancel_run();
    sim.run();

    assert_eq!(state(&sim, 0), TaskState::Canceled);
    assert_eq!(state(&sim, 1), TaskState::Canceled);
    let root = sim.root();
    sim.orch.signal(root, Signal::TurnStarted);
    let again = sim.orch.delegate(root, request("r3", Provider::Codex));
    assert!(matches!(again, Err(ToolError::Forbidden(_))));
    assert_eq!(sim.deliveries(), 0);
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn ferramentas_recusam_pedidos_fora_das_regras() {
    let limits = Limits {
        max_tasks: 1,
        ..Limits::default()
    };
    let mut sim = Sim::new(&[Provider::Codex], limits);
    let mut empty = request("r0", Provider::Codex);
    empty.objective = "  ".into();
    sim.plan = vec![
        empty,
        request("r1", Provider::Opencode),
        request("r2", Provider::Codex),
        request("r3", Provider::Codex),
    ];
    sim.user_turn();
    sim.run();

    let codes: Vec<&str> = sim
        .receipts
        .iter()
        .map(|r| r.as_ref().map_or_else(|e| e.code(), |_| "ok"))
        .collect();
    assert_eq!(
        codes,
        ["invalid_request", "unavailable", "ok", "limit_reached"]
    );

    let child = sim.child(0);
    let from_child = sim.orch.delegate(child, request("r4", Provider::Codex));
    assert!(matches!(from_child, Err(ToolError::Forbidden(_))));
    let other = sim.orch.status(Actor::Session(child), task(&sim, 2));
    assert!(matches!(other, Err(ToolError::Forbidden(_))));
    assert_eq!(sim.violations(), vec![]);
}

#[test]
fn sinal_de_sessao_desconhecida_ou_encerrada_e_ignorado() {
    let mut sim = Sim::section_2();
    sim.user_turn();
    sim.run();
    let child = sim.child(0);
    let late = Signal::TurnDone {
        final_text: "atrasado".into(),
    };
    sim.orch.signal(child, late.clone());
    sim.orch.signal(super::domain::SessionKey(99), late);

    assert_eq!(sim.ignored("sessão encerrada"), 1);
    assert_eq!(sim.ignored("sessão desconhecida"), 1);
    assert_eq!(sim.deliveries(), 1);
    assert_eq!(sim.violations(), vec![]);
}
