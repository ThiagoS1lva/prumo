//! Abertura das sessões. A sessão de uma tarefa com base Git ganha uma worktree isolada, e o
//! `git worktree add` roda numa thread: o `poll` (thread da interface) não espera o Git. Enquanto
//! a worktree não fica pronta, os envios para a sessão esperam numa fila; se a criação falha, a
//! tarefa falha com o motivo, sem cair na pasta do projeto.

use std::path::{Path, PathBuf};

use crossbeam_channel::Receiver;

use super::domain::{SessionKey, Signal};
use super::driver::{Driver, SessionFactory, Slot};
use super::journal::Entry;
use crate::model::Provider;

/// Sessão esperando a worktree.
pub(super) struct Preparing {
    rx: Receiver<Result<PathBuf, String>>,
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
        let Some(base) = self
            .base_snapshot
            .clone()
            .filter(|_| session != self.root())
        else {
            return self.open_now(session, provider, cwd);
        };
        let dest = crate::config::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("orchestration")
            .join("worktrees")
            .join(format!("{}-s{}", uuid::Uuid::new_v4(), session.0));
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = self.ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("orquestracao-worktree".into())
            .spawn(move || {
                let result =
                    super::workspace::create_worktree(&base.repo_root, &base.base_rev, &dest)
                        .map_err(|e| {
                            format!("worktree isolada da tarefa não pôde ser criada: {e:#}")
                        });
                if let Err(unsent) = tx.send(result) {
                    // Ninguém espera mais (tarefa cancelada, execução fechada): não deixa órfã.
                    if let Ok(path) = unsent.into_inner() {
                        let _ = super::workspace::remove_worktree(&path);
                    }
                }
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            self.open_errors.insert(
                session,
                format!("worktree isolada da tarefa não pôde ser criada: {e}"),
            );
            return false;
        }
        self.preparing.insert(
            session,
            Preparing {
                rx,
                provider,
                open_seq: seq,
                queued: Vec::new(),
            },
        );
        false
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
    /// worktree já criada é removida em segundo plano.
    pub(super) fn discard_preparing(&mut self, session: SessionKey, reason: &str) {
        let Some(p) = self.preparing.remove(&session) else {
            return;
        };
        if let Ok(Ok(path)) = p.rx.try_recv() {
            let _ = std::thread::Builder::new()
                .name("orquestracao-worktree".into())
                .spawn(move || super::workspace::remove_worktree(&path));
        }
        // Com a fila descartada a thread acha o canal fechado e limpa sozinha.
        drop(p.rx);
        if !p.queued.is_empty() && !self.orch.is_canceled() && !self.orch.paused() {
            self.orch.signal(session, Signal::SendFailed(reason.into()));
        }
    }

    /// Abre as sessões cujas worktrees ficaram prontas e envia o que esperava por elas.
    pub(super) fn poll_preparing(&mut self) {
        let mut ready = Vec::new();
        for (session, p) in &self.preparing {
            match p.rx.try_recv() {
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
                Ok(path) => {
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
