//! Execução cuja conversa raiz é a do `PrumoApp` (`external_root`): início, persistência,
//! vínculo da raiz, turnos observados pela UI e a fila de entregas à raiz. Uma entrega só é
//! confirmada no diário depois que a conversa visível de fato começou o turno; envio recusado
//! volta para a fila com espera, sem travar a raiz nem perder os resultados.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use eframe::egui;

use crate::chat::backend::PrivateMcp;
use crate::model::Provider;

use super::bridge::Bridge;
use super::clock::SystemClock;
use super::core::{Limits, Orchestrator};
use super::domain::{AgentInfo, Signal};
use super::driver::{Driver, SessionFactory, TurnRecord};
use super::journal::Entry;
use super::store::Store;

/// Espera antes de tentar de novo uma entrega que a conversa raiz recusou.
const ROOT_DELIVERY_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

impl<F: SessionFactory> Driver<F> {
    /// Inicia a orquestração reutilizando a conversa já aberta no `PrumoApp` como raiz (sem criar
    /// uma segunda sessão raiz escondida nem trocar o modelo escolhido no compositor).
    pub fn start_external_root(
        factory: F,
        cwd: PathBuf,
        agents: Vec<AgentInfo>,
        limits: Limits,
        ctx: egui::Context,
    ) -> anyhow::Result<(Self, PrivateMcp)> {
        let bridge = Bridge::start()?;
        bridge.set_repaint(ctx.clone());
        let orch = Orchestrator::new(SystemClock::new(), limits, agents, cwd);
        let grant = bridge.grant_tools(orch.root(), &super::mcp::ROOT_TOOLS);
        let driver = Self {
            orch,
            store: None,
            storage_error: None,
            previous: Vec::new(),
            recovery_summary: String::new(),
            bound: HashMap::new(),
            bridge,
            factory,
            ctx,
            slots: HashMap::new(),
            external_root: true,
            pending_root_deliveries: VecDeque::new(),
            root_delivery_retry_at: None,
            pending_root_interrupt: false,
            closed: false,
            team: None,
            routing_log: Vec::new(),
            base_snapshot: None,
            pool: Default::default(),
            task_worktrees: HashMap::new(),
            preparing: HashMap::new(),
            open_errors: HashMap::new(),
            turns: Vec::new(),
            calls: Vec::new(),
            send_failures: Vec::new(),
            executor_context: None,
            denied_approvals: 0,
            interactive_approvals: true,
            full_access: true,
            root_turn_started_at: None,
        };
        Ok((driver, grant))
    }

    /// Ativa a persistência SQLite para uma execução cuja raiz vive no `PrumoApp`.
    pub fn persist_external(
        &mut self,
        path: &Path,
        root_provider: Provider,
        root_chat_id: &str,
        root_account: Option<String>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.store.is_none() && self.orch.journal().records().len() == 1,
            "execução já iniciada"
        );
        let scope = super::reconcile::Scope::capture(
            &self.factory,
            &self.orch.state.cwd,
            std::iter::once(root_provider).chain(self.orch.state.agents.iter().map(|a| a.provider)),
        )?;
        self.orch.log(Entry::Scope(scope));
        self.notify_external_root_bound(root_chat_id, root_provider, root_account);
        match Store::create(path, root_provider, self.orch.journal()) {
            Ok(store) => self.store = Some(store),
            Err(error) => {
                self.orch.journal.records.truncate(1);
                self.bound.clear();
                return Err(error);
            }
        }
        self.finish_persist()
    }

    /// Registra o vínculo atual de ID/conta da conversa raiz externa (inclusive após troca de ID ACP).
    pub fn notify_external_root_bound(
        &mut self,
        chat_id: &str,
        provider: Provider,
        account: Option<String>,
    ) {
        let root = self.root();
        if self.bound.get(&root).map(String::as_str) != Some(chat_id) {
            self.bound.insert(root, chat_id.to_string());
            self.orch.log(Entry::Bound {
                session: root,
                id: chat_id.to_string(),
                provider,
                account,
            });
            let _ = self.checkpoint();
        }
    }

    /// Informa ao núcleo que a conversa raiz externa iniciou um turno (do usuário ou de entrega).
    pub fn notify_external_root_turn_started(&mut self, user_text: Option<&str>) {
        if self.orch.paused() || self.orch.is_canceled() || self.storage_error.is_some() {
            return;
        }
        let root = self.root();
        if let Some(text) = user_text
            && self.store.is_some()
        {
            self.orch.log(Entry::UserMessage(text.to_owned()));
        }
        self.orch.signal(root, Signal::TurnStarted);
        self.root_turn_started_at = Some(std::time::Instant::now());
        let _ = self.checkpoint();
    }

    /// Informa ao núcleo que a conversa raiz externa concluiu um turno e despacha entregas pendentes.
    pub fn notify_external_root_turn_done(
        &mut self,
        provider: Provider,
        effective_model: Option<String>,
        effort: Option<String>,
        outcome: Result<String, String>,
    ) {
        if self.orch.paused() || self.storage_error.is_some() {
            return;
        }
        let root = self.root();
        let active_ms = self
            .root_turn_started_at
            .take()
            .map_or(0, |t| t.elapsed().as_millis() as u64);
        self.turns.push(TurnRecord {
            event_id: uuid::Uuid::new_v4().to_string(),
            session: root,
            provider,
            effective_model,
            effort,
            tokens: None,
            active_ms,
            wait_ms: 0,
            outcome: outcome.clone(),
        });
        let signal = match outcome {
            Ok(final_text) => Signal::TurnDone { final_text },
            Err(e) => Signal::TurnFailed(e),
        };
        self.orch.signal(root, signal);
        self.drain();
    }

    /// Retira a próxima entrega pendente destinada à conversa raiz externa (nada enquanto a
    /// espera depois de um envio recusado não passar).
    pub fn pop_root_delivery(&mut self) -> Option<(u64, String)> {
        if self.orch.is_canceled() {
            return None;
        }
        if self
            .root_delivery_retry_at
            .is_some_and(|at| std::time::Instant::now() < at)
        {
            return None;
        }
        self.pending_root_deliveries.pop_front()
    }

    /// Devolve uma entrega à frente da fila caso a conversa raiz ainda esteja ocupada.
    pub fn requeue_root_delivery(&mut self, seq: u64, text: String) {
        self.pending_root_deliveries.push_front((seq, text));
    }

    /// A conversa visível começou o turno da entrega: só agora a ação vale como confirmada.
    pub fn confirm_root_delivery(&mut self, seq: u64) {
        self.root_delivery_retry_at = None;
        if self.storage_error.is_some() {
            return;
        }
        self.orch.log(Entry::Confirmed { seq });
        self.root_turn_started_at = Some(std::time::Instant::now());
        let _ = self.checkpoint();
    }

    /// O envio à conversa visível foi recusado: a entrega volta à frente da fila e é tentada de
    /// novo depois de uma espera. A raiz continua ocupada com ela; nada se perde.
    pub fn fail_root_delivery(&mut self, seq: u64, text: String, reason: String) {
        self.pending_root_deliveries.push_front((seq, text));
        self.root_delivery_retry_at = Some(std::time::Instant::now() + ROOT_DELIVERY_RETRY);
        self.send_failures.push((self.root(), reason));
    }

    /// Consome pedido pendente de interrupção na conversa raiz externa.
    pub fn take_root_interrupt(&mut self) -> bool {
        std::mem::take(&mut self.pending_root_interrupt)
    }

    /// Revoga a credencial da ponte privada da conversa raiz ao encerrar ou desativar o modo.
    pub fn revoke_root_bridge(&mut self) {
        self.bridge.revoke(self.root());
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui;

    use crate::chat::session::ChatSession;
    use crate::model::Provider;
    use crate::orchestration::core::Limits;
    use crate::orchestration::domain::{AgentInfo, Signal};
    use crate::orchestration::driver::{Driver, SessionFactory};
    use crate::orchestration::journal::Entry;
    use crate::orchestration::sim::request;

    struct NoProcess;
    impl SessionFactory for NoProcess {
        fn account(&self, _: Provider, _: &Path) -> anyhow::Result<String> {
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

    /// Execução com raiz externa e uma tarefa concluída cuja entrega à raiz está na fila.
    fn with_pending_delivery() -> (Driver<NoProcess>, u64) {
        let (mut driver, _grant) = Driver::start_external_root(
            NoProcess,
            std::env::temp_dir(),
            vec![AgentInfo {
                provider: Provider::Codex,
                model: None,
            }],
            Limits::default(),
            egui::Context::default(),
        )
        .unwrap();
        let root = driver.root();
        let task = driver
            .orch
            .delegate(root, request("r1", Provider::Codex))
            .unwrap()
            .task;
        // Sem processo real: descarta a abertura/envio ao executor e encerra o turno dele.
        driver.orch.outbox.clear();
        let child = driver.orch.state.tasks[&task].child;
        driver.orch.signal(
            child,
            Signal::TurnDone {
                final_text: "valor".into(),
            },
        );
        driver.drain();
        let (seq, text) = driver.pop_root_delivery().expect("entrega na fila");
        assert!(text.contains("valor"));
        (driver, seq)
    }

    fn confirmed(driver: &Driver<NoProcess>, seq: u64) -> bool {
        driver
            .orch
            .journal()
            .records()
            .iter()
            .any(|r| r.entry == Entry::Confirmed { seq })
    }

    #[test]
    fn entrega_a_raiz_externa_so_confirma_quando_o_turno_comeca() {
        let (mut driver, seq) = with_pending_delivery();
        assert!(!confirmed(&driver, seq), "enfileirar não é entregar");

        // Envio recusado: volta para a fila com espera, raiz continua ocupada com a entrega.
        driver.fail_root_delivery(seq, "texto".into(), "processo não abriu".into());
        assert!(
            driver.pop_root_delivery().is_none(),
            "espera antes de repetir"
        );
        assert_eq!(driver.pending_root_deliveries.len(), 1);
        assert!(driver.orch.state.sessions[&driver.root()].busy);
        assert!(!confirmed(&driver, seq));

        driver.root_delivery_retry_at = None;
        let (again, _) = driver.pop_root_delivery().unwrap();
        assert_eq!(again, seq);
        driver.confirm_root_delivery(seq);
        assert!(confirmed(&driver, seq));

        // O fim do turno da entrega libera a raiz sem registro de "sessão já em turno".
        driver.notify_external_root_turn_done(Provider::Claude, None, None, Ok("ok".into()));
        assert!(!driver.orch.state.sessions[&driver.root()].busy);
        assert!(!driver.orch.journal().records().iter().any(|r| matches!(
            &r.entry,
            Entry::Ignored { reason, .. } if reason == "sessão já em turno"
        )));
    }

    #[test]
    fn raiz_externa_sem_slots_cancela_tarefa_encerra_e_conta_filhos() {
        let (mut driver, _) = with_pending_delivery();
        assert_eq!(driver.open_children(), 0);
        let root = driver.root();
        let task = driver
            .orch
            .delegate(root, {
                let mut r = request("r2", Provider::Codex);
                r.objective = "outra".into();
                r
            })
            .unwrap()
            .task;
        driver.orch.outbox.clear();
        assert!(
            driver.cancel_task(task).is_ok(),
            "slots vazios não é execução fechada"
        );
        driver.shutdown();
        assert!(
            driver.orch.is_canceled(),
            "shutdown cancela mesmo sem slot da raiz"
        );
        assert!(driver.pending_root_deliveries.is_empty());
        assert!(
            driver.cancel_task(task).is_err(),
            "depois do shutdown está fechada"
        );
    }
}
