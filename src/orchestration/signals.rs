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
        let Some(s) = self.sessions.get_mut(&session) else {
            self.ignore(session, "sessão desconhecida");
            return;
        };
        if !s.open {
            self.ignore(session, "sessão encerrada");
            return;
        }
        match signal {
            Signal::TurnStarted => {
                if s.busy {
                    self.ignore(session, "sessão já em turno");
                } else {
                    s.busy = true;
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
        let now = self.clock.now();
        let expired: Vec<TaskId> = self
            .tasks
            .iter()
            .filter(|(_, t)| t.state == TaskState::Running && t.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for task in expired {
            let reason = "prazo esgotado".to_string();
            self.finish_task(task, Outcome::Failed(reason));
            let child = self.tasks[&task].child;
            if self.sessions.get(&child).is_some_and(|s| s.busy) {
                self.act(Action::Interrupt { session: child });
            } else {
                self.close(child);
            }
        }
        self.pump();
    }

    fn ignore(&mut self, session: SessionKey, reason: &'static str) {
        self.log(Entry::Ignored { session, reason });
    }

    fn end_turn(&mut self, session: SessionKey, outcome: Outcome) {
        let s = self.sessions.get_mut(&session).expect("sessão conferida");
        if !s.busy {
            self.ignore(session, "turno já encerrado");
            return;
        }
        s.busy = false;
        let task = s.task;
        self.log(Entry::TurnEnded { session });
        let Some(task) = task else {
            return;
        };
        match self.tasks[&task].state {
            TaskState::Running => self.finish_task(task, outcome),
            TaskState::Canceling => {
                self.ignore(session, "tarefa cancelada");
                self.tasks.get_mut(&task).expect("tarefa existe").state = TaskState::Canceled;
            }
            _ => self.ignore(session, "tentativa encerrada"),
        }
        self.close(session);
    }

    /// Fecha a tentativa corrente e põe o resultado na caixa do pai.
    fn finish_task(&mut self, task: TaskId, outcome: Outcome) {
        let t = self.tasks.get_mut(&task).expect("tarefa existe");
        t.state = match &outcome {
            Outcome::Done(_) => TaskState::Done,
            Outcome::Failed(e) => TaskState::Failed(e.clone()),
        };
        t.outcome = Some(outcome.clone());
        let (attempt, parent) = (t.attempt, t.parent);
        self.log(Entry::AttemptEnded { attempt, outcome });
        if let Some(p) = self.sessions.get_mut(&parent) {
            p.inbox.push(task);
        }
    }

    /// Entrega os resultados prontos às sessões livres, agrupados num turno por sessão.
    fn pump(&mut self) {
        let ready: Vec<SessionKey> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.open && !s.busy && !s.inbox.is_empty())
            .map(|(k, _)| *k)
            .collect();
        for session in ready {
            let s = self.sessions.get_mut(&session).expect("sessão listada");
            let tasks = std::mem::take(&mut s.inbox);
            s.busy = true;
            let delivery = DeliveryId(self.fresh_id());
            let items = tasks.iter().map(|t| (*t, self.tasks[t].attempt)).collect();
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
            let t = &self.tasks[id];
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
