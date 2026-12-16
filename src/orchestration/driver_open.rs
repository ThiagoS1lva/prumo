//! Abertura das sessões. A sessão de uma tarefa com base Git ganha uma worktree isolada, e o
//! `git worktree add` roda numa thread: o `poll` (thread da interface) não espera o Git. Enquanto
//! a worktree não fica pronta, os envios para a sessão esperam numa fila; se a criação falha, a
//! tarefa falha com o motivo, sem cair na pasta do projeto.

use std::path::{Path, PathBuf};

use crossbeam_channel::Receiver;

use super::domain::{SessionKey, Signal};
use super::driver::{Driver, SessionFactory, Slot};
use super::journal::Entry;
use super::pool::Lease;
type Prepared = Result<(PathBuf, Lease), String>;
use crate::model::Provider;

/// Sessão esperando a worktree.
pub(super) struct Preparing {
    rx: Option<Receiver<Prepared>>,
    provider: Provider,
    open_seq: u64,
    /// Envios (sequência da ação e texto) que chegaram antes da sessão abrir.
    queued: Vec<(u64, String)>,
}

impl<F: SessionFactory> Driver<F> {
    /// `OpenSession`: a raiz e sessões sem base abrem na hora; as de tarefa esperam a worktree.
    pub(super) fn begin_open(
        &mut self,
        seq: u64,
        session: SessionKey,
        provider: Provider,
        cwd: &Path,
    ) -> bool {
        if self.base_snapshot.is_none() || session == self.root() {
            return self.open_now(session, provider, cwd);
        }
        self.preparing.insert(
            session,
            Preparing {
                rx: None,
                provider,
                open_seq: seq,
                queued: Vec::new(),
            },
        );
        self.start_waiting();
        false
    }

    fn start_waiting(&mut self) {
        let Some(base) = self.base_snapshot.as_ref() else {
            return;
        };
        let mut queue: Vec<_> = self
            .preparing
            .iter()
            .filter(|(_, p)| p.rx.is_none())
            .map(|(&s, p)| (p.open_seq, s))
            .collect();
        queue.sort_unstable();
        for (_, session) in queue {
            let writer = self
                .task_for_session(session)
                .is_none_or(|id| !self.orch.state.tasks[&id].paths.is_empty());
            let Some(mut lease) = self.pool.reserve(writer, &self.ctx) else {
                continue;
            };
            let base = base.clone();
            let dir = self.pool.dir();
            let (tx, rx) = crossbeam_channel::bounded(1);
            let ctx = self.ctx.clone();
            let _ = std::thread::Builder::new()
                .name("orquestracao-worktree".into())
                .spawn(move || {
                    let result = lease
                        .prepare(&base, &dir, session)
                        .map(|path| (path, lease))
                        .map_err(|e| {
                            format!("worktree isolada da tarefa não pôde ser criada: {e:#}")
                        });
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            self.preparing.get_mut(&session).unwrap().rx = Some(rx);
        }
    }

    pub(super) fn finish_all_worktrees(&mut self) {
        for session in self.task_worktrees.keys().copied().collect::<Vec<_>>() {
            self.finish_worktree(session);
        }
    }

    pub(super) fn finish_worktree(&mut self, session: SessionKey) {
        let Some(path) = self.task_worktrees.remove(&session) else {
            return;
        };
        if let Some(base) = self.base_snapshot.clone()
            && let Some(id) = self.task_for_session(session)
        {
            let task = &self.orch.state.tasks[&id];
            self.pool.finish(
                base,
                path,
                id,
                session,
                task.paths.clone(),
                task.state != super::domain::TaskState::Done,
            );
        } else {
            self.pool.active.remove(&session);
        }
    }

    /// Guarda o envio de uma sessão que ainda espera a worktree. `false`: a sessão não espera.
    pub(super) fn queue_while_preparing(
        &mut self,
        seq: u64,
        session: SessionKey,
        text: &str,
    ) -> bool {
        match self.preparing.get_mut(&session) {
            Some(p) => {
                p.queued.push((seq, text.to_string()));
                true
            }
            None => false,
        }
    }

    /// A sessão sai antes de abrir (cancelamento, pausa, fim): os envios na fila falham e a
    /// reserva de worktree volta ao pool.
    pub(super) fn discard_preparing(&mut self, session: SessionKey, reason: &str) {
        let Some(p) = self.preparing.remove(&session) else {
            return;
        };
        // A reserva volta ao pool pelo Drop, mesmo se a thread ainda não terminou.
        drop(p.rx);
        if !p.queued.is_empty() && !self.orch.is_canceled() && !self.orch.paused() {
            self.orch.signal(session, Signal::SendFailed(reason.into()));
        }
    }

    /// Abre as sessões cujas worktrees ficaram prontas e envia o que esperava por elas.
    pub(super) fn poll_preparing(&mut self) {
        self.start_waiting();
        let mut ready = Vec::new();
        for (session, p) in &self.preparing {
            let Some(rx) = &p.rx else { continue };
            match rx.try_recv() {
                Ok(result) => ready.push((*session, result)),
                Err(crossbeam_channel::TryRecvError::Empty) => {}
                Err(crossbeam_channel::TryRecvError::Disconnected) => ready.push((
                    *session,
                    Err("a criação da worktree terminou sem resposta".into()),
                )),
            }
        }
        for (session, result) in ready {
            let Some(p) = self.preparing.remove(&session) else {
                continue;
            };
            match result {
                Ok((path, mut lease)) => {
                    lease.attach();
                    self.pool.active.insert(session, lease);
                    self.task_worktrees.insert(session, path.clone());
                    if self.open_now(session, p.provider, &path) {
                        self.orch.log(Entry::Confirmed { seq: p.open_seq });
                    }
                }
                Err(reason) => {
                    self.open_errors.insert(session, reason);
                }
            }
            for (seq, text) in p.queued {
                if self.send(session, text) {
                    self.orch.log(Entry::Confirmed { seq });
                }
            }
            self.drain();
            if self.storage_error.is_some() {
                return;
            }
        }
    }

    /// Abre a conversa da sessão na pasta dada.
    pub(super) fn open_now(&mut self, session: SessionKey, provider: Provider, cwd: &Path) -> bool {
        let (role_model, role_effort) = self.role_overrides_for_session(session);
        match self.factory.open_with_overrides(
            provider,
            cwd,
            role_model.as_deref(),
            role_effort.as_deref(),
        ) {
            Ok(mut chat) => {
                if session != self.root() {
                    if self
                        .role_of_session(session)
                        .is_some_and(|role| role.fresh_session)
                        && (chat.id.trim().is_empty() || !chat.is_new
                            || !chat.items().is_empty()
                            || chat.running
                            || self.slots.values().any(|slot| {
                                slot.chat.provider == chat.provider && slot.chat.id == chat.id
                            })
                            || chat.pending_send.is_some() || !chat.queue.is_empty()
                            || self.orch.journal().records().iter().any(|r| matches!(&r.entry,
                                Entry::Bound { provider, id, .. } if *provider == chat.provider && id == &chat.id)))
                    {
                        self.open_errors.insert(
                            session,
                            "o papel exige uma sessão nova, sem histórico".into(),
                        );
                        return false;
                    }
                    let tools = self.child_tools(session);
                    chat.private_mcp = vec![self.bridge.grant_tools(session, tools)];
                }
                self.slots.insert(
                    session,
                    Slot {
                        chat,
                        turn_start: 0,
                        turn_started_at: None,
                        tokens_at_start: None,
                    },
                );
                self.bind(session);
                true
            }
            Err(e) => {
                self.open_errors.insert(session, format!("{e:#}"));
                false
            }
        }
    }

    /// Sessões de tarefa ainda esperando a worktree.
    pub fn preparing_sessions(&self) -> usize {
        self.preparing.len()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use eframe::egui;

    use crate::chat::session::ChatSession;
    use crate::model::Provider;
    use crate::orchestration::core::Limits;
    use crate::orchestration::domain::{AgentInfo, SessionKey};
    use crate::orchestration::driver::{Driver, SessionFactory};
    use crate::orchestration::workspace::{self, BaseSnapshot};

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

    fn driver(cwd: &Path) -> Driver<NoProcess> {
        Driver::start(
            NoProcess,
            Provider::Claude,
            cwd.to_path_buf(),
            vec![AgentInfo {
                provider: Provider::Codex,
                model: None,
            }],
            Limits::default(),
            egui::Context::default(),
        )
        .unwrap()
    }

    fn wait(driver: &mut Driver<NoProcess>) {
        let until = Instant::now() + Duration::from_secs(30);
        while driver.preparing_sessions() > 0 {
            assert!(Instant::now() < until, "worktree não ficou pronta");
            std::thread::sleep(Duration::from_millis(10));
            driver.poll_preparing();
        }
    }

    #[test]
    fn worktree_da_tarefa_e_criada_fora_do_poll_e_a_sessao_abre_nela() {
        let repo = std::env::temp_dir().join(format!("prumo-wt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "teste@exemplo.local"]);
        git(&["config", "user.name", "Teste"]);
        std::fs::write(repo.join("a.txt"), "v1").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "inicial"]);

        let mut driver = driver(&repo);
        driver.enable_worktrees(workspace::inspect_base(&repo).unwrap());
        let child = SessionKey(7);
        // Devolve na hora: a sessão espera a worktree, e o envio entra na fila.
        assert!(!driver.begin_open(10, child, Provider::Codex, &repo));
        assert!(driver.chat(child).is_none());
        assert!(driver.queue_while_preparing(11, child, "tarefa"));
        wait(&mut driver);
        let wt = driver.task_worktrees()[&child].clone();
        assert_ne!(wt, repo);
        assert_eq!(driver.chat(child).unwrap().cwd, wt);
        let _ = workspace::remove_worktree(&wt);
        drop(driver);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn falha_ao_criar_worktree_nao_cai_na_pasta_do_projeto() {
        let nao_git = std::env::temp_dir().join(format!("prumo-nao-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&nao_git).unwrap();
        let mut driver = driver(&nao_git);
        driver.enable_worktrees(BaseSnapshot {
            repo_root: nao_git.clone(),
            base_rev: "HEAD".into(),
            dirty_files: Vec::new(),
        });
        let child = SessionKey(99);
        assert!(!driver.begin_open(1, child, Provider::Codex, &nao_git));
        wait(&mut driver);
        assert!(driver.chat(child).is_none(), "não abre na pasta do projeto");
        assert!(driver.open_errors[&child].contains("worktree isolada"));
        assert!(driver.task_worktrees().is_empty());
        // A raiz continua na pasta do projeto e abre na hora.
        let root = driver.root();
        assert!(driver.begin_open(2, root, Provider::Claude, &nao_git));
        let _ = std::fs::remove_dir_all(&nao_git);
    }
}
