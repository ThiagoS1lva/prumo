//! Trabalhos da aba Entrega fora da thread da interface: montar a candidata (coleta das
//! worktrees e `git worktree add`), commit, push, PR (`gh`) e CI. Um trabalho por execução; os
//! botões ficam desligados enquanto ele roda e o resultado é aplicado no quadro seguinte.

use std::path::PathBuf;

use crossbeam_channel::Receiver;
use eframe::egui;

use crate::i18n::Language;
use crate::orchestration::domain::{SessionKey, TaskId};
use crate::orchestration::github_flow::{
    CiVerdict, CliGitHubService, DraftPr, PublishApproval, PublishPreview, Publisher,
};
use crate::orchestration::workspace::{self, BaseSnapshot, CandidateBuild};

use crate::app::PrumoApp;

/// Passo de publicação pedido pelo usuário.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublishStep {
    Commit,
    Push,
    DraftPr,
    Ci,
}

/// O que o trabalho devolve para a interface aplicar.
#[derive(Debug)]
pub(crate) enum JobOutcome {
    /// Parecer e a conversa que a revisora criou (para agrupar na sidebar).
    Review(
        Option<(crate::model::Provider, String)>,
        Result<workspace::ReviewVerdict, String>,
    ),
    Candidate(Result<(CandidateBuild, Vec<String>), String>),
    Commit(Result<(String, PublishApproval), String>),
    Push(Result<(), String>),
    Pr(Result<DraftPr, String>),
    Ci(Result<CiVerdict, String>),
}

/// Trabalho em andamento de uma execução.
#[derive(Debug, Clone)]
pub(crate) struct DeliveryJob {
    pub label: String,
    rx: Receiver<JobOutcome>,
}

impl DeliveryJob {
    pub(super) fn spawn(
        label: String,
        ctx: &egui::Context,
        work: impl FnOnce() -> JobOutcome + Send + 'static,
    ) -> Self {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = ctx.clone();
        // Sem thread não há trabalho: o canal fecha e `take` devolve o erro.
        let _ = std::thread::Builder::new()
            .name("orquestracao-entrega".into())
            .spawn(move || {
                let _ = tx.send(work());
                ctx.request_repaint();
            });
        Self { label, rx }
    }

    /// Resultado pronto; `Some(Err)` se a thread morreu sem responder.
    fn take(&self) -> Option<Result<JobOutcome, String>> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(Ok(outcome)),
            Err(crossbeam_channel::TryRecvError::Empty) => None,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                Some(Err("o trabalho terminou sem resposta".into()))
            }
        }
    }
}

/// Estado do publicador no momento do pedido (o trabalho usa uma cópia).
pub(crate) struct PublishInput {
    pub candidate: CandidateBuild,
    pub preview: PublishPreview,
    pub committed_sha: Option<String>,
    pub pushed: bool,
    pub pr: Option<DraftPr>,
    pub approval: Option<PublishApproval>,
}

fn run_publish(step: PublishStep, input: PublishInput, lang: Language) -> JobOutcome {
    if matches!(step, PublishStep::Commit)
        && let Err(e) = input.candidate.verify()
    {
        return JobOutcome::Commit(Err(e.to_string()));
    }
    let mut publisher = Publisher::new(CliGitHubService {
        worktree: input.candidate.worktree,
    });
    publisher.committed_sha = input.committed_sha;
    publisher.pushed = input.pushed;
    publisher.pr = input.pr;
    let preview = &input.preview;
    let no_approval = || {
        lang.t(
            "aprove o commit antes (a aprovação vale para remoto, branch, base e candidata)",
            "approve the commit first (the approval covers remote, branch, base and candidate)",
        )
        .to_string()
    };
    let text = |e: anyhow::Error| format!("{e:#}");
    match step {
        PublishStep::Commit => {
            let approval = PublishApproval::for_preview(preview);
            JobOutcome::Commit(
                publisher
                    .approve_commit(preview, &approval)
                    .map(|sha| (sha, approval))
                    .map_err(text),
            )
        }
        PublishStep::Push => JobOutcome::Push(match input.approval {
            Some(a) => publisher.approve_push(preview, &a).map_err(text),
            None => Err(no_approval()),
        }),
        PublishStep::DraftPr => JobOutcome::Pr(match input.approval {
            Some(a) => publisher.approve_draft_pr(preview, &a).map_err(text),
            None => Err(no_approval()),
        }),
        PublishStep::Ci => JobOutcome::Ci(publisher.check_ci(preview).map_err(text)),
    }
}

struct Source {
    task: TaskId,
    session: SessionKey,
    artifact: PathBuf,
    event: Option<String>,
    paths: Vec<String>,
}
fn run_assemble(base: BaseSnapshot, sources: Vec<Source>) -> JobOutcome {
    let mut changesets = Vec::new();
    let mut events = Vec::new();
    for Source {
        task,
        session,
        artifact,
        event,
        paths,
    } in sources
    {
        match crate::orchestration::pool::load_for_delivery(&artifact, &base, task, session, &paths)
        {
            Ok(cs) => {
                if !cs.changes.is_empty()
                    && let Some(id) = event
                {
                    events.push(id);
                }
                changesets.push(cs);
            }
            Err(e) => return JobOutcome::Candidate(Err(format!("Bloqueado na coleta: {e:#}"))),
        }
    }
    if changesets.iter().all(|cs| cs.changes.is_empty()) {
        return JobOutcome::Candidate(Err(
            "Nenhuma alteração de tarefa concluída para integrar.".into()
        ));
    }
    let dest = crate::config::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("orchestration")
        .join("candidates")
        .join(uuid::Uuid::new_v4().to_string());
    JobOutcome::Candidate(
        workspace::assemble_candidate(&base.repo_root, &base.base_rev, &dest, &changesets)
            .map(|build| (build, events))
            .map_err(|e| format!("Integração bloqueada: {e:#}")),
    )
}

impl PrumoApp {
    /// Um trabalho de entrega já roda nesta execução.
    pub(super) fn delivery_busy(&self, chat_id: &str) -> Option<String> {
        self.orch
            .delivery
            .get(chat_id)
            .and_then(|d| d.job.as_ref())
            .map(|j| j.label.clone())
    }

    /// Começa a montar a candidata com as worktrees dos executores.
    pub(super) fn start_assemble_job(
        &mut self,
        chat_id: &str,
        base: BaseSnapshot,
        ctx: &egui::Context,
    ) {
        if self.delivery_busy(chat_id).is_some() {
            return;
        }
        if self
            .orch
            .live
            .get(chat_id)
            .is_some_and(|r| r.driver.pool_status().2 > 0)
        {
            return;
        }
        let sources: Vec<_> = self
            .orch
            .live
            .get(chat_id)
            .map(|run| {
                run.driver
                    .completed_sessions()
                    .into_iter()
                    .filter_map(|session| {
                        let (task, paths) = run.driver.delivery_scope(session)?;
                        // Congela a medição junto com a origem. Turnos posteriores não
                        // podem receber crédito pela candidata já montada.
                        let event = run
                            .driver
                            .turns()
                            .iter()
                            .rev()
                            .find(|t| t.session == session)
                            .map(|t| t.event_id.clone());
                        Some(Source {
                            task,
                            session,
                            artifact: run.driver.artifact_path(session),
                            event,
                            paths,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let label = self
            .config
            .language
            .t("montando a candidata", "assembling the candidate")
            .to_string();
        let job = DeliveryJob::spawn(label, ctx, move || run_assemble(base, sources));
        self.orch
            .delivery
            .entry(chat_id.to_string())
            .or_default()
            .job = Some(job);
    }

    /// Começa um passo de publicação com uma cópia do estado atual.
    pub(super) fn start_publish_job(
        &mut self,
        chat_id: &str,
        step: PublishStep,
        input: PublishInput,
        ctx: &egui::Context,
    ) {
        if self.delivery_busy(chat_id).is_some() {
            return;
        }
        let lang = self.config.language;
        let label = match step {
            PublishStep::Commit => lang.t("fazendo o commit", "committing"),
            PublishStep::Push => lang.t("enviando (push)", "pushing"),
            PublishStep::DraftPr => lang.t("abrindo o PR", "opening the PR"),
            PublishStep::Ci => lang.t("consultando o CI", "checking CI"),
        }
        .to_string();
        let job = DeliveryJob::spawn(label, ctx, move || run_publish(step, input, lang));
        self.orch
            .delivery
            .entry(chat_id.to_string())
            .or_default()
            .job = Some(job);
    }

    /// Aplica os trabalhos de entrega que terminaram (chamado a cada quadro, sem bloquear).
    pub(in crate::app) fn poll_delivery_jobs(&mut self) {
        let lang = self.config.language;
        let mut reviewed = vec![];
        let mut review_threads = Vec::new();
        let mut superseded = Vec::new();
        for (id, ds) in &mut self.orch.delivery {
            let Some(result) = ds.job.as_ref().and_then(DeliveryJob::take) else {
                continue;
            };
            ds.job = None;
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(e) => {
                    ds.publish.notice = Some(e);
                    continue;
                }
            };
            match outcome {
                JobOutcome::Review(thread, result) => {
                    if let Some(thread) = thread {
                        review_threads.push((id.clone(), thread));
                    }
                    match result {
                        Ok(review) => {
                            ds.review = Some(review);
                            reviewed.push(id.clone());
                        }
                        Err(e) => ds.review_status = Some(Err(e)),
                    }
                }
                JobOutcome::Candidate(Ok((build, events))) => {
                    ds.candidate_events = events;
                    // Candidata nova: revisão, commit, push, PR e CI anteriores não valem mais.
                    if let Some(old) = ds.candidate.replace(build) {
                        ds.retained.push_back(old);
                        if let Some(run) = self.orch.live.get(id)
                            && let Some(base) = run.driver.base_snapshot()
                            && run.driver.pool_options().cleanup
                        {
                            let keep = run.driver.pool_options().retain_candidates as usize;
                            while ds.retained.len() > keep {
                                let old = ds.retained.pop_front().unwrap();
                                superseded.push((base.clone(), old));
                            }
                        }
                    }
                    ds.review = None;
                    ds.review_status = None;
                    ds.publish.reset_progress();
                    ds.workspace_notice = Some(
                        lang.t(
                            "Candidata montada; revisão e publicação anteriores invalidadas.",
                            "Candidate assembled; previous review and publishing invalidated.",
                        )
                        .into(),
                    );
                }
                JobOutcome::Candidate(Err(e)) => ds.workspace_notice = Some(e),
                JobOutcome::Commit(Ok((sha, approval))) => {
                    ds.publish.reset_progress();
                    ds.publish.committed_sha = Some(sha);
                    ds.publish.approval = Some(approval);
                    ds.publish.notice = Some(
                        lang.t("Commit aprovado concluído.", "Approved commit done.")
                            .into(),
                    );
                }
                JobOutcome::Push(Ok(())) => {
                    ds.publish.pushed = true;
                    ds.publish.notice = Some(
                        lang.t("Push aprovado concluído.", "Approved push done.")
                            .into(),
                    );
                }
                JobOutcome::Pr(Ok(pr)) => {
                    ds.publish.pr = Some(pr);
                    ds.publish.notice =
                        Some(lang.t("PR em rascunho pronto.", "Draft PR ready.").into());
                }
                JobOutcome::Ci(Ok(verdict)) => {
                    ds.publish.ci = Some(verdict);
                    ds.publish.notice = None;
                }
                JobOutcome::Commit(Err(e))
                | JobOutcome::Push(Err(e))
                | JobOutcome::Pr(Err(e))
                | JobOutcome::Ci(Err(e)) => ds.publish.notice = Some(e),
            }
        }
        for (base, old) in superseded {
            if self.worktree_open_in_app(&old.worktree) {
                continue;
            }
            let dir = crate::config::data_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("orchestration")
                .join("candidates");
            let _ = std::thread::Builder::new()
                .name("pool-candidata".into())
                .spawn(move || {
                    let _ = crate::orchestration::pool::retire_candidate(&base, &dir, &old);
                });
        }
        for id in reviewed {
            self.validate_run_review(&id, lang);
        }
        self.link_review_threads(review_threads, lang);
    }

    /// A conversa da revisora fica no grupo da execução, não solta na lista do projeto.
    fn link_review_threads(
        &mut self,
        threads: Vec<(String, (crate::model::Provider, String))>,
        lang: Language,
    ) {
        let mut touched = Vec::new();
        for (id, (provider, thread)) in threads {
            let Some(run) = self.orch.live.get(&id) else {
                continue;
            };
            let child = crate::orchestration::links::ChildLink {
                provider,
                id: thread,
                role: lang.t("Revisão", "Review").into(),
                task_label: lang.t("revisão", "review").into(),
                run: run.run_tag.clone(),
            };
            let root = crate::orchestration::links::root_key(run.root_provider, &id);
            if self.orch.links.record_child(&root, child) {
                touched.push(id);
            }
        }
        if !touched.is_empty()
            && let Some(path) = self.orch.links_path.as_deref()
            && let Err(e) = self.orch.links.save(path)
        {
            for id in touched {
                if let Some(run) = self.orch.live.get_mut(&id) {
                    run.notice = Some(format!("{e:#}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trabalho_entrega_o_resultado_sem_bloquear_e_acusa_thread_morta() {
        let ctx = egui::Context::default();
        let (gate_tx, gate_rx) = crossbeam_channel::bounded::<()>(1);
        let job = DeliveryJob::spawn("teste".into(), &ctx, move || {
            let _ = gate_rx.recv();
            JobOutcome::Push(Ok(()))
        });
        assert!(job.take().is_none(), "ainda rodando: não bloqueia");
        gate_tx.send(()).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = loop {
            if let Some(r) = job.take() {
                break r;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(matches!(result, Ok(JobOutcome::Push(Ok(())))));

        let dead = DeliveryJob::spawn("morto".into(), &ctx, || panic!("falha simulada"));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = loop {
            if let Some(r) = dead.take() {
                break r;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(result.is_err());
    }
}
