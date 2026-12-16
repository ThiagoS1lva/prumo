//! Integração de UI no `Driver`: aprovações interativas vinculadas à tentativa,
//! projeção somente-leitura, transcrição viva de tarefas e envio de orientação humana.

use std::path::PathBuf;

use crate::chat::backend::Answer;
use crate::chat::request::RequestKind;
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

use super::domain::{SessionKey, TaskId};
use super::driver::{Driver, SessionFactory};
use super::projection::{ApprovalView, OrchestrationView};

impl<F: SessionFactory> Driver<F> {
    /// Pasta de trabalho da execução.
    pub fn cwd(&self) -> &std::path::Path {
        &self.orch.state.cwd
    }

    /// Ativa isolamento por worktrees para sessões filhas sobre a base Git inspecionada.
    pub fn enable_worktrees(&mut self, base: super::workspace::BaseSnapshot) {
        self.orch.writers = Some(self.pool.limit(true));
        self.base_snapshot = Some(base);
    }

    pub fn configure_pool(&mut self, opts: super::pool::Options) {
        self.pool = super::pool::Pool::new(opts)
    }
    pub fn pool_options(&self) -> super::pool::Options {
        self.pool.options
    }
    pub fn pool_status(&self) -> (usize, usize, usize, Option<String>) {
        self.pool.status()
    }

    pub fn completed_sessions(&self) -> Vec<SessionKey> {
        self.orch
            .state
            .tasks
            .values()
            .filter(|t| t.state == super::domain::TaskState::Done)
            .map(|t| t.child)
            .collect()
    }
    pub fn artifact_path(&self, s: SessionKey) -> PathBuf {
        self.pool.artifact(s)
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
            let role = task.display_role();
            out.push(super::links::ChildLink {
                provider: task.target,
                id,
                role,
                task_label: tid.to_string(),
                run: String::new(),
            });
        }
        out
    }

    /// Apenas a tentativa atual concluída pode contribuir para a candidata.
    pub fn delivery_scope(&self, session: SessionKey) -> Option<(TaskId, Vec<String>)> {
        let id = self.task_for_session(session)?;
        let task = &self.orch.state.tasks[&id];
        matches!(task.state, super::domain::TaskState::Done).then(|| (id, task.paths.clone()))
    }

    pub fn new_review_key(&mut self, provider: Provider, candidate_hash: String) -> SessionKey {
        let session = SessionKey(self.orch.fresh_id());
        self.orch.log(super::journal::Entry::ReviewRequested {
            session,
            provider,
            candidate_hash,
        });
        session
    }
    pub fn task_for_session(&self, session: SessionKey) -> Option<TaskId> {
        self.orch
            .state
            .tasks
            .iter()
            .find(|(_, t)| t.child == session)
            .map(|(tid, _)| *tid)
    }

    /// Projeção somente-leitura para a UI (faixa e painel lateral).
    pub fn view(
        &self,
        run_id: impl Into<String>,
        team_name: impl Into<String>,
        root_provider: Provider,
        approvals: Vec<ApprovalView>,
    ) -> OrchestrationView {
        let mut view = OrchestrationView::from_state(
            run_id,
            team_name,
            root_provider,
            &self.orch.state,
            approvals,
            self.storage_error.clone(),
            (!self.recovery_summary.is_empty()).then(|| self.recovery_summary.clone()),
        );
        // O modelo do cartão é o do papel, quando a equipe fixa um; senão o global do provider.
        if let Some(team) = &self.team {
            for task in &mut view.tasks {
                if let Ok(role) = super::roles::resolve_role(&team.roles, &task.role)
                    && let Some(model) = &role.preferred_model
                {
                    task.model = Some(model.clone());
                }
            }
        }
        view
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
                    attempt: task_info.map(|(id, _)| {
                        super::domain::AttemptId(self.orch.state.tasks[&id].attempts.max(1).into())
                    }),
                    provider: slot.chat.provider,
                    account: slot.chat.agy_account.clone(),
                    action: ap.summary.clone(),
                    target_path: display_path(&slot.chat.cwd),
                    scope,
                    is_question: matches!(ap.kind, RequestKind::Questions(_)),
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
            // Tarefa cancelando também recusa: a aprovação faria o executor continuar.
            if task.state.is_final()
                || task.state == super::domain::TaskState::Canceling
                || task.attempt.0 != attempt_num
                || task.child != session
            {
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
    /// Orientação do usuário a um executor. Entra na fila de mensagens do núcleo: chega no
    /// próximo turno livre e segura o fim da tarefa até ser lida (o executor não é fechado antes).
    pub fn send_task_guidance(&mut self, task_id: TaskId, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("orientação vazia".into());
        }
        if self.closed || self.storage_error.is_some() {
            return Err("execução fechada".into());
        }
        let root = self.root();
        let result = self.orch.send_message(
            root,
            super::domain::Recipient::Task(task_id),
            "orientação do usuário",
            text,
        );
        self.drain();
        result.map(|_| ()).map_err(|e| e.message().to_string())
    }
}

use super::workspace::display_path;

#[test]
fn caminho_da_aprovacao_sem_prefixo_verbatim() {
    assert_eq!(
        display_path(r"\\?\C:\repo".as_ref()),
        PathBuf::from(r"C:\repo")
    );
    assert_eq!(
        display_path(r"\\?\UNC\host\repo".as_ref()),
        PathBuf::from(r"\\host\repo")
    );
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

    #[test]
    fn tarefa_cancelando_nao_aceita_aprovacao_e_orientacao_invalida_devolve_erro() {
        let dir = std::env::temp_dir().join("prumo_orch_aprovacao_test");
        let _ = std::fs::create_dir_all(&dir);
        let mut driver = Driver::start(
            DummyFactory,
            Provider::Claude,
            dir.clone(),
            vec![AgentInfo {
                provider: Provider::Codex,
                model: None,
            }],
            Limits::default(),
            egui::Context::default(),
        )
        .unwrap();
        driver.interactive_approvals = true;
        let root = driver.root();
        // Sem `drain`: nenhuma conversa real sobe.
        let task = driver
            .orch
            .delegate(
                root,
                crate::orchestration::sim::request("r", Provider::Codex),
            )
            .unwrap()
            .task;
        let child = driver.orch.state.tasks[&task].child;
        let mut chat = DummyFactory.open(Provider::Codex, &dir).unwrap();
        chat.approvals.push(Approval::request(
            "req-9".into(),
            RequestKind::Permission,
            "Apagar pasta".into(),
        ));
        driver.slots.insert(
            child,
            crate::orchestration::driver::Slot {
                chat,
                turn_start: 0,
                turn_started_at: None,
                tokens_at_start: None,
            },
        );
        driver
            .orch
            .cancel_task(crate::orchestration::domain::Actor::User, task)
            .unwrap();
        let pending = driver.pending_approvals("run-1");
        assert_eq!(pending.len(), 1);
        assert!(!driver.answer_approval(&pending[0].id, true), "cancelando");

        let missing = driver.send_task_guidance(crate::orchestration::domain::TaskId(99), "oi");
        assert!(missing.unwrap_err().contains("não existe"));
        assert!(driver.send_task_guidance(task, "  ").is_err());
    }

    #[test]
    fn acesso_total_aprova_permissoes_e_deixa_perguntas_para_o_usuario() {
        use crate::chat::session::FakeBackend;

        let ctx = egui::Context::default();
        let mut chat = ChatSession::new(
            "filho".into(),
            std::env::temp_dir(),
            true,
            Box::new(FakeBackend::new()),
            None,
            None,
            "bypassPermissions".into(),
        );
        for (id, kind) in [
            ("p1", RequestKind::Permission),
            ("q1", RequestKind::Questions(Vec::new())),
            ("p2", RequestKind::Permission),
        ] {
            chat.approvals
                .push(Approval::request(id.into(), kind, "Pedido".into()));
        }
        crate::orchestration::driver::allow_permissions(&mut chat, &ctx);
        let left: Vec<&str> = chat.approvals.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(left, ["q1"]);
    }
}
