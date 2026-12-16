//! Uma reabertura nunca reexecuta a lista de ações antiga. Só uma decisão explícita cria
//! outra tentativa ou recoloca os resultados interrompidos na caixa da raiz.
use super::clock::Clock;
use super::core::Orchestrator;
use super::domain::{AttemptId, SessionKey, TaskId, TaskState};
use super::journal::{Action, Entry, Journal};
use super::state::RunState;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy)]
pub enum DeliveryDecision {
    Redeliver,
    Dismiss,
}

impl<C: Clock> Orchestrator<C> {
    pub(super) fn recover(clock: C, journal: Journal) -> Result<Self> {
        let state = RunState::replay(journal.records()).context("diário sem início")?;
        let mut orch = Self {
            state,
            clock,
            journal,
            writers: None,
            outbox: Vec::new(),
        };
        orch.log(Entry::Restarted);
        Ok(orch)
    }

    pub fn paused(&self) -> bool {
        self.state.paused
    }

    pub fn uncertain_tasks(&self) -> Vec<TaskId> {
        let mut ids: Vec<_> = self
            .state
            .tasks
            .iter()
            .filter_map(|(id, t)| matches!(t.state, TaskState::Uncertain(_)).then_some(*id))
            .collect();
        ids.sort();
        ids
    }

    pub fn uncertain_delivery(&self) -> Option<&[TaskId]> {
        self.state.sessions[&self.root()]
            .uncertain_delivery
            .as_ref()
            .map(|d| d.tasks.as_slice())
    }

    /// O usuário cancela individualmente as tarefas que não quer repetir. O conjunto
    /// restante precisa coincidir exatamente com as tentativas autorizadas.
    pub(super) fn resume(
        &mut self,
        retry: &[TaskId],
        decision: Option<DeliveryDecision>,
    ) -> Result<()> {
        ensure!(
            self.paused() && !self.is_canceled(),
            "execução não pode ser retomada"
        );
        ensure!(!self.budget_spent(), "tempo ativo esgotado");
        let mut ids = retry.to_vec();
        ids.sort();
        ensure!(
            ids == self.uncertain_tasks(),
            "decida quais tarefas repetir ou cancelar"
        );
        let max = self.state.limits.max_attempts_per_task;
        if let Some(spent) = ids.iter().find(|id| self.state.tasks[id].attempts >= max) {
            anyhow::bail!("a tarefa {spent} já usou as {max} tentativas permitidas; cancele-a");
        }
        let session = self.root();
        match (self.uncertain_delivery(), decision) {
            (Some(tasks), Some(DeliveryDecision::Redeliver)) => self.log(Entry::DeliveryReturned {
                session,
                tasks: tasks.to_vec(),
            }),
            (Some(_), Some(DeliveryDecision::Dismiss)) => {
                self.log(Entry::DeliveryDismissed { session })
            }
            (None, None) => {}
            _ => anyhow::bail!("confira a entrega interrompida"),
        }
        self.log(Entry::Resumed);
        for task in ids {
            let child = SessionKey(self.fresh_id());
            let attempt = AttemptId(self.fresh_id());
            let deadline = self.clock.now().plus_ms(self.state.tasks[&task].timeout_ms);
            self.log(Entry::AttemptRetried {
                task,
                child,
                attempt,
                deadline,
            });
            let text = self.send_text(task);
            let t = &self.state.tasks[&task];
            self.act(Action::OpenSession {
                session: child,
                provider: t.target,
                cwd: self.state.cwd.clone(),
            });
            self.act(Action::SendTask {
                session: child,
                attempt,
                text,
            });
        }
        self.pump();
        Ok(())
    }
}
