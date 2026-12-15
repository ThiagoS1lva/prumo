//! Integração de UI no `Driver`: aprovações interativas vinculadas à tentativa,
//! projeção somente-leitura, transcrição viva de tarefas e envio de orientação humana.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use eframe::egui;

use crate::chat::backend::{Answer, PrivateMcp};
use crate::chat::request::RequestKind;
use crate::chat::session::Outgoing;
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

use super::bridge::Bridge;
use super::clock::SystemClock;
use super::core::{Limits, Orchestrator};
use super::domain::{AgentInfo, SessionKey, Signal, TaskId};
use super::driver::{Driver, SessionFactory, TurnRecord};
use super::journal::Entry;
use super::projection::{ApprovalView, OrchestrationView};
use super::store::Store;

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
        let grant = bridge.grant(orch.root());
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
            pending_root_interrupt: false,
            team: None,
            scheduler: None,
            routing_log: Vec::new(),
            base_snapshot: None,
            task_worktrees: HashMap::new(),
            open_errors: HashMap::new(),
            turns: Vec::new(),
            calls: Vec::new(),
            send_failures: Vec::new(),
            executor_context: None,
            denied_approvals: 0,
            interactive_approvals: true,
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
        Ok(())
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
        let _ = self.checkpoint();
    }

    /// Informa ao núcleo que a conversa raiz externa concluiu um turno e despacha entregas pendentes.
    pub fn notify_external_root_turn_done(
        &mut self,
        provider: Provider,
        effective_model: Option<String>,
        effort: Option<String>,
        tokens: Option<u64>,
        active_ms: u64,
        outcome: Result<String, String>,
    ) {
        let root = self.root();
        self.turns.push(TurnRecord {
            session: root,
            provider,
            effective_model,
            effort,
            tokens,
            active_ms,
            outcome: outcome.clone(),
        });
        let signal = match outcome {
            Ok(final_text) => Signal::TurnDone { final_text },
            Err(e) => Signal::TurnFailed(e),
        };
        self.orch.signal(root, signal);
        self.drain();
    }

    /// Retira a próxima entrega pendente destinada à conversa raiz externa.
    pub fn pop_root_delivery(&mut self) -> Option<String> {
        self.pending_root_deliveries.pop_front()
    }

    /// Devolve uma entrega à frente da fila caso a conversa raiz ainda esteja ocupada.
    pub fn requeue_root_delivery(&mut self, text: String) {
        self.pending_root_deliveries.push_front(text);
    }

    /// Consome pedido pendente de interrupção na conversa raiz externa.
    pub fn take_root_interrupt(&mut self) -> bool {
        std::mem::take(&mut self.pending_root_interrupt)
    }

    /// Revoga a credencial da ponte privada da conversa raiz ao encerrar ou desativar o modo.
    pub fn revoke_root_bridge(&mut self) {
        self.bridge.revoke(self.root());
    }

    /// Pasta de trabalho da execução.
    pub fn cwd(&self) -> &std::path::Path {
        &self.orch.state.cwd
    }

    /// Ativa isolamento por worktrees para sessões filhas sobre a base Git inspecionada.
    pub fn enable_worktrees(&mut self, base: super::workspace::BaseSnapshot) {
        self.base_snapshot = Some(base);
    }

    /// Retrato da base Git vinculada à execução, quando disponível.
    pub fn base_snapshot(&self) -> Option<&super::workspace::BaseSnapshot> {
        self.base_snapshot.as_ref()
    }

    /// Worktrees isoladas criadas para executores desta execução.
    pub fn task_worktrees(&self) -> &std::collections::HashMap<SessionKey, PathBuf> {
        &self.task_worktrees
    }

    /// Lista os subagentes vinculados a sessões reais desta execução para agrupamento na sidebar.
    pub fn bound_children(&self) -> Vec<super::links::ChildLink> {
        let mut out = Vec::new();
        for (tid, task) in &self.orch.state.tasks {
            let id = self
                .slots
                .get(&task.child)
                .map(|s| s.chat.id.clone())
                .or_else(|| self.bound.get(&task.child).cloned());
            let Some(id) = id else {
                continue;
            };
            let role = task
                .prompt
                .lines()
                .find_map(|l| l.strip_prefix("Papel: ").map(str::trim))
                .filter(|s| !s.is_empty())
                .unwrap_or("executor")
                .to_string();
            out.push(super::links::ChildLink {
                provider: task.target,
                id,
                role,
                task_label: tid.to_string(),
            });
        }
        out
    }

    /// Retorna o `TaskId` associado a uma sessão filha, se existir.
    pub fn task_for_session(&self, session: SessionKey) -> Option<TaskId> {
        self.orch
            .state
            .tasks
            .iter()
            .find(|(_, t)| t.child == session)
            .map(|(tid, _)| *tid)
    }

    /// Prepara uma worktree isolada para sessões filhas quando `base_snapshot` está ativo.
    pub(super) fn prepare_session_cwd(
        &mut self,
        session: SessionKey,
        fallback: &std::path::Path,
    ) -> PathBuf {
        if session == self.root() {
            return fallback.to_path_buf();
        }
        let Some(base) = &self.base_snapshot else {
            return fallback.to_path_buf();
        };
        let dest = crate::config::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("orchestration")
            .join("worktrees")
            .join(format!("{}-s{}", uuid::Uuid::new_v4(), session.0));
        match super::workspace::create_worktree(&base.repo_root, &base.base_rev, &dest) {
            Ok(wt) => {
                self.task_worktrees.insert(session, wt.clone());
                wt
            }
            Err(_) => fallback.to_path_buf(),
        }
    }

    /// Projeção somente-leitura para a UI (faixa e painel lateral).
    pub fn view(
        &self,
        run_id: impl Into<String>,
        team_name: impl Into<String>,
        root_provider: Provider,
        approvals: Vec<ApprovalView>,
    ) -> OrchestrationView {
        OrchestrationView::from_state(
            run_id,
            team_name,
            root_provider,
            &self.orch.state,
            approvals,
            self.storage_error.clone(),
            (!self.recovery_summary.is_empty()).then(|| self.recovery_summary.clone()),
        )
    }

    /// Lista aprovações pendentes vinculadas a `(sessão, tarefa, tentativa, id)` para a UI.
    pub fn pending_approvals(&self, run_id: &str) -> Vec<ApprovalView> {
        let mut out = Vec::new();
        for (&session, slot) in &self.slots {
            if slot.chat.approvals.is_empty() {
                continue;
            }
            let task_info = self
                .orch
                .state
                .tasks
                .iter()
                .find(|(_, t)| t.child == session)
                .map(|(tid, t)| (*tid, t.attempt));
            let task_num = task_info.map(|(tid, _)| tid.0).unwrap_or(0);
            let attempt_num = task_info.map(|(_, att)| att.0).unwrap_or(0);
            for ap in &slot.chat.approvals {
                let scope = if ap.detail.trim().is_empty() {
                    format!("{:?}", ap.kind)
                } else {
                    ap.detail.clone()
                };
                out.push(ApprovalView {
                    id: format!("{}:{}:{}:{}", session.0, task_num, attempt_num, ap.id),
                    run_id: run_id.to_string(),
                    task: task_info.map(|(tid, _)| tid),
                    attempt: task_info.map(|(_, att)| att),
                    provider: slot.chat.provider,
                    account: slot.chat.agy_account.clone(),
                    action: ap.summary.clone(),
                    target_path: slot.chat.cwd.clone(),
                    scope,
                });
            }
        }
        out
    }

    /// Responde a uma aprovação vinculada à tentativa atual; recusa itens vencidos ou cancelados.
    pub fn answer_approval(&mut self, bound_id: &str, allow: bool) -> bool {
        let mut parts = bound_id.splitn(4, ':');
        let Some(sess_id) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(task_num) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(attempt_num) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(raw_id) = parts.next() else {
            return false;
        };
        let session = SessionKey(sess_id);
        if task_num > 0 {
            let Some(task) = self.orch.state.tasks.get(&TaskId(task_num)) else {
                return false;
            };
            if task.state.is_final() || task.attempt.0 != attempt_num || task.child != session {
                return false;
            }
        }
        let Some(slot) = self.slots.get_mut(&session) else {
            return false;
        };
        let Some(idx) = slot.chat.approvals.iter().position(|a| a.id == raw_id) else {
            return false;
        };
        let ans = match (&mut slot.chat.approvals[idx].kind, allow) {
            (RequestKind::Questions(qs), true) => {
                for q in qs.iter_mut() {
                    if q.other.trim().is_empty() && !q.selected.iter().any(|&s| s) {
                        if let Some(first) = q.selected.first_mut() {
                            *first = true;
                        } else {
                            q.other = "Sim".into();
                        }
                    }
                }
                Answer::Submit
            }
            (_, true) => Answer::Allow,
            (_, false) => {
                slot.chat.approvals[idx].reason =
                    "Recusado pelo usuário no Modo Orquestração.".into();
                self.denied_approvals += 1;
                Answer::Deny
            }
        };
        slot.chat.answer(idx, ans, &self.ctx);
        true
    }

    /// Retorna um resumo da transcrição viva de uma tarefa (para inspeção ao lado na UI).
    pub fn task_transcript(
        &self,
        task_id: TaskId,
    ) -> Option<(Provider, PathBuf, Vec<String>, bool)> {
        let task = self.orch.state.tasks.get(&task_id)?;
        let slot = self.slots.get(&task.child)?;
        let mut lines = Vec::new();
        for item in slot.chat.items() {
            match item {
                Item::User { text, .. } => lines.push(format!("Usuário: {}", text.trim())),
                Item::Assistant { text } => lines.push(format!("Agente: {}", text.trim())),
                _ => {}
            }
        }
        if let Some(streaming) = &slot.chat.streaming
            && !streaming.trim().is_empty()
        {
            lines.push(format!("Agente (ao vivo): {}", streaming.trim()));
        }
        Some((
            slot.chat.provider,
            slot.chat.cwd.clone(),
            lines,
            slot.chat.running,
        ))
    }

    /// Envia orientação humana diretamente para a sessão aberta de uma tarefa.
    pub fn send_task_guidance(&mut self, task_id: TaskId, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let Some(child) = self.orch.state.tasks.get(&task_id).map(|t| t.child) else {
            return false;
        };
        let Some(slot) = self.slots.get_mut(&child) else {
            return false;
        };
        slot.chat.send(
            Outgoing {
                text: text.to_string(),
                ..Default::default()
            },
            &self.ctx,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui;

    use crate::chat::backend::Approval;
    use crate::chat::request::RequestKind;
    use crate::chat::session::ChatSession;
    use crate::model::Provider;
    use crate::orchestration::core::Limits;
    use crate::orchestration::domain::AgentInfo;
    use crate::orchestration::driver::{Driver, SessionFactory};

    struct DummyFactory;
    impl SessionFactory for DummyFactory {
        fn account(&self, _: Provider, _: &Path) -> anyhow::Result<String> {
            Ok("dev@prumo.local".into())
        }
        fn open(&mut self, _: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
            Ok(ChatSession::new_claude(
                "s1".into(),
                cwd.to_path_buf(),
                true,
                Vec::new(),
                None,
                None,
                "default".into(),
            ))
        }
    }

    #[test]
    fn aprovacao_interativa_encaminha_responde_e_recusa_id_invalido() {
        let dir = std::env::temp_dir().join("prumo_orch_aprovacao_test");
        let _ = std::fs::create_dir_all(&dir);
        let mut driver = Driver::start(
            DummyFactory,
            Provider::Claude,
            dir,
            vec![AgentInfo {
                provider: Provider::Claude,
                model: None,
            }],
            Limits::default(),
            egui::Context::default(),
        )
        .unwrap();
        driver.interactive_approvals = true;
        let root = driver.root();
        driver
            .slots
            .get_mut(&root)
            .unwrap()
            .chat
            .approvals
            .push(Approval::request(
                "req-1".into(),
                RequestKind::Permission,
                "Escrever arquivo".into(),
            ));
        let pending = driver.pending_approvals("run-1");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].action, "Escrever arquivo");

        // Tentativa/tarefa errada é recusada.
        assert!(!driver.answer_approval("0:99:1:req-1", true));
        // ID exato funciona e limpa a fila.
        assert!(driver.answer_approval(&pending[0].id, false));
        assert_eq!(driver.denied_approvals, 1);
        assert!(driver.pending_approvals("run-1").is_empty());
    }
}
