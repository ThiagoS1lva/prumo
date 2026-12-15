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

    /// Confere os prazos: tentativa vencida falha, o executor é interrompido e o coordenador
    /// recebe a falha.
    pub fn tick(&mut self) {
        if self.state.paused {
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
            TaskState::Running => self.finish_task(task, outcome),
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
        if self.state.paused || self.state.canceled {
            return;
        }
        let ready: Vec<SessionKey> = self
            .state
            .sessions
            .iter()
            .filter(|(_, s)| s.open && !s.busy && !s.inbox.is_empty())
            .map(|(k, _)| *k)
            .collect();
        for session in ready {
            let tasks = self.state.sessions[&session].inbox.clone();
            let delivery = DeliveryId(self.fresh_id());
            let items = tasks
                .iter()
                .map(|t| (*t, self.state.tasks[t].attempt))
                .collect();
            let text = self.delivery_text(&tasks);
            self.act(Action::Deliver {
                session,
                delivery,
                items,
                text,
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
