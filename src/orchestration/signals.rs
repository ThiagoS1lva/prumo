//! Sinais do adaptador (fim de turno, falha, saída), prazos e entrega dos resultados prontos ao
//! coordenador. Um resultado só vale para a tentativa corrente de uma tarefa ainda viva; o resto
//! fica registrado como sinal ignorado.

use super::clock::Clock;
use super::core::Orchestrator;
use super::domain::{DeliveryId, Outcome, SessionKey, Signal, TaskId, TaskState};
use super::journal::{Action, Entry};

impl<C: Clock> Orchestrator<C> {
    /// Aplica o que o adaptador observou na sessão e entrega o que ficou pronto.
    pub fn signal(&mut self, session: SessionKey, signal: Signal) {
        if self.state.paused {
            return;
        }
        let Some(s) = self.state.sessions.get(&session) else {
            self.ignore(session, "sessão desconhecida");
            return;
        };
        if !s.open {
            self.ignore(session, "sessão encerrada");
            return;
        }
        let busy = s.busy;
        match signal {
            Signal::TurnStarted => {
                if busy {
                    self.ignore(session, "sessão já em turno");
                } else {
                    self.log(Entry::TurnStarted { session });
                }
            }
            Signal::SendAccepted => {}
            Signal::TurnDone { final_text } => self.end_turn(session, Outcome::Done(final_text)),
            Signal::SendFailed(e) | Signal::TurnFailed(e) | Signal::Exited(e) => {
                self.end_turn(session, Outcome::Failed(e))
            }
        }
        self.pump();
    }

    pub fn budget_spent(&self) -> bool {
        self.state
            .limits
            .active_budget_ms
            .is_some_and(|ms| self.state.active_at(self.clock.now()) >= ms)
    }

    /// Confere os prazos: tentativa vencida falha, o executor é interrompido e o coordenador
    /// recebe a falha.
    pub fn tick(&mut self) {
        if self.state.paused {
            return;
        }
        if !self.state.canceled && self.budget_spent() {
            self.cancel_run();
            let root = &self.state.sessions[&self.root()];
            if root.busy && root.delivery.as_ref().is_none_or(|d| d.confirmed) {
                self.act(Action::Interrupt {
                    session: self.root(),
                });
            }
            return;
        }
        let now = self.clock.now();
        let expired: Vec<TaskId> = self
            .state
            .tasks
            .iter()
            .filter(|(_, t)| t.state == TaskState::Running && t.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for task in expired {
            let reason = "prazo esgotado".to_string();
            self.finish_task(task, Outcome::Failed(reason));
            let child = self.state.tasks[&task].child;
            if self.state.sessions.get(&child).is_some_and(|s| s.busy) {
                self.act(Action::Interrupt { session: child });
            } else {
                self.close(child);
            }
            self.cancel_descendants(child, "prazo da tarefa pai esgotado");
        }
        self.pump();
    }

    fn ignore(&mut self, session: SessionKey, reason: &'static str) {
        self.log(Entry::Ignored {
            session,
            reason: reason.into(),
        });
    }

    fn end_turn(&mut self, session: SessionKey, outcome: Outcome) {
        let s = &self.state.sessions[&session];
        if !s.busy {
            self.ignore(session, "turno já encerrado");
            return;
        }
        let task = s.task;
        let before = task.map(|t| self.state.tasks[&t].state.clone());
        // O `apply` leva a tarefa de `Canceling` a `Canceled`.
        self.log(Entry::TurnEnded { session });
        let (Some(task), Some(before)) = (task, before) else {
            return;
        };
        match before {
            TaskState::Running => {
                let t = &self.state.tasks[&task];
                let s = &self.state.sessions[&session];
                let waiting_for_more = !s.inbox.is_empty()
                    || !s.messages.is_empty()
                    || !self.live_children(session).is_empty();
                let outcome = match t.submitted.clone() {
                    // O resultado registrado vale, diga o texto final o que disser.
                    Some(sub) => sub.outcome(),
                    // Delegou (ou tem mensagem) e ainda espera: a sessão fica estacionada, sem
                    // vaga, até a próxima entrega; a tarefa continua em execução.
                    None if waiting_for_more && matches!(outcome, Outcome::Done(_)) => return,
                    None => outcome,
                };
                self.finish_task(task, outcome);
                self.cancel_descendants(session, "a tarefa pai terminou");
            }
            TaskState::Canceling => self.ignore(session, "tarefa cancelada"),
            _ => self.ignore(session, "tentativa encerrada"),
        }
        self.close(session);
    }

    /// Fecha a tentativa corrente e põe o resultado na caixa do pai.
    fn finish_task(&mut self, task: TaskId, outcome: Outcome) {
        let attempt = self.state.tasks[&task].attempt;
        self.log(Entry::AttemptEnded { attempt, outcome });
    }

    /// Entrega os resultados prontos às sessões livres, agrupados num turno por sessão.
    pub(super) fn pump(&mut self) {
        if self.state.paused || self.state.canceled || self.budget_spent() {
            return;
        }
        self.dispatch();
        let ready: Vec<SessionKey> = self
            .state
            .sessions
            .iter()
            .filter(|(_, s)| s.open && !s.busy && (!s.inbox.is_empty() || !s.messages.is_empty()))
            .map(|(k, _)| *k)
            .collect();
        for session in ready {
            let s = &self.state.sessions[&session];
            let (tasks, messages) = (s.inbox.clone(), s.messages.clone());
            let delivery = DeliveryId(self.fresh_id());
            let items = tasks
                .iter()
                .map(|t| (*t, self.state.tasks[t].attempt))
                .collect();
            let mut text = if tasks.is_empty() {
                String::from("[Prumo] Mensagens de outros membros da execução.")
            } else {
                self.delivery_text(&tasks)
            };
            for m in &messages {
                text.push_str(&format!("\n--- Mensagem {m}"));
            }
            self.act(Action::Deliver {
                session,
                delivery,
                items,
                text,
                messages: messages.len(),
            });
        }
    }

    fn delivery_text(&self, tasks: &[TaskId]) -> String {
        let mut text = String::from("[Prumo] Resultados das tarefas delegadas.");
        for id in tasks {
            let t = &self.state.tasks[id];
            let who = t.target.label();
            match &t.outcome {
                Some(Outcome::Done(body)) => {
                    text.push_str(&format!("\n--- Tarefa {id} ({who}): concluída\n{body}"));
                }
                Some(Outcome::Failed(e)) => {
                    text.push_str(&format!("\n--- Tarefa {id} ({who}): falhou: {e}"));
                }
                None => {}
            }
        }
        text
    }
}

#[cfg(test)]
#[test]
fn orcamento_acumula_turnos_sem_cobrar_pausa_ou_ociosidade() {
    use super::clock::ManualClock;
    use super::core::Limits;
    let clock = ManualClock::default();
    let mut run = Orchestrator::new(
        clock.clone(),
        Limits {
            active_budget_ms: Some(100),
            ..Default::default()
        },
        vec![],
        Default::default(),
    );
    let root = run.root();
    clock.advance(1000);
    run.signal(root, Signal::TurnStarted);
    clock.advance(60);
    run.log(Entry::Paused);
    clock.advance(2000);
    run.resume(&[], None).unwrap();
    run.signal(root, Signal::TurnStarted);
    clock.advance(39);
    run.tick();
    assert!(!run.is_canceled());
    clock.advance(1);
    run.tick();
    assert!(run.is_canceled());
    assert!(
        run.take_actions()
            .contains(&Action::Interrupt { session: root })
    );
    assert!(run.replay_matches());
}

#[cfg(test)]
#[test]
fn orcamento_soma_turnos_paralelos_apenas_depois_da_confirmacao() {
    use super::core::Limits;
    use super::sim::{Sim, request};
    use crate::model::Provider;
    let mut sim = Sim::new(
        &[Provider::Codex],
        Limits {
            active_budget_ms: Some(100),
            ..Default::default()
        },
    );
    let root = sim.root();
    sim.orch.signal(root, Signal::TurnStarted);
    sim.orch
        .delegate(root, request("r", Provider::Codex))
        .unwrap();
    let seq = sim
        .orch
        .outbox
        .iter()
        .find(|(_, a)| matches!(a, Action::SendTask { .. }))
        .unwrap()
        .0;
    sim.clock.advance(20);
    sim.orch.log(Entry::Confirmed { seq });
    sim.clock.advance(39);
    sim.orch.tick();
    assert!(!sim.orch.is_canceled());
    sim.clock.advance(1);
    assert!(
        sim.orch
            .delegate(root, request("r2", Provider::Codex))
            .is_err()
    );
    sim.orch.tick();
    assert!(sim.orch.is_canceled());
    assert!(sim.orch.replay_matches());
}
