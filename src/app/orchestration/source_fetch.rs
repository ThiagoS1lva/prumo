//! Origem da execução vinda do GitHub: com `Issue #` ou `PR #` no lançador, o `gh` lê o texto
//! numa thread antes do início; o início continua sozinho quando a leitura termina.

use crossbeam_channel::Receiver;
use eframe::egui;

use crate::app::PrumoApp;
use crate::orchestration::github_flow::RunSource;
use crate::orchestration::github_source::{self, SourceKind};

/// Leitura em andamento e o pedido que espera por ela.
pub(crate) struct SourceFetch {
    pub chat_id: String,
    team_id: String,
    objective: String,
    rx: Receiver<Result<RunSource, String>>,
}

impl PrumoApp {
    /// Origem pronta para iniciar. `None`: a leitura começou agora (ou falhou, com o erro em
    /// `errors`) e o início deve parar aqui.
    pub(super) fn launch_source(
        &mut self,
        chat_id: &str,
        team_id: &str,
        objective: &str,
        cwd: &std::path::Path,
        ctx: &egui::Context,
    ) -> Option<RunSource> {
        let draft = self
            .orch
            .draft_objective
            .get(chat_id)
            .cloned()
            .unwrap_or_default();
        let kind = match draft.kind {
            super::LaunchSourceKind::Objective => {
                return Some(RunSource::Objective(objective.to_string()));
            }
            super::LaunchSourceKind::Issue => SourceKind::Issue,
            super::LaunchSourceKind::PullRequest => SourceKind::PullRequest,
        };
        let number = match github_source::parse_number(&draft.number) {
            Ok(n) => n,
            Err(e) => {
                self.orch
                    .errors
                    .insert(chat_id.to_string(), format!("Issue/PR: {e}"));
                return None;
            }
        };
        if let Some(source) = self.orch.fetched_sources.remove(chat_id) {
            let same = matches!(
                (&source, kind),
                (RunSource::Issue { number: n, .. }, SourceKind::Issue)
                    | (RunSource::PullRequest { number: n, .. }, SourceKind::PullRequest)
                    if *n == number
            );
            if same {
                return Some(source);
            }
        }
        if self
            .orch
            .source_fetch
            .as_ref()
            .is_some_and(|f| f.chat_id == chat_id)
        {
            return None;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let cwd = cwd.to_path_buf();
        let ctx2 = ctx.clone();
        let now = super::now_ms();
        let spawned = std::thread::Builder::new()
            .name("orquestracao-gh-origem".into())
            .spawn(move || {
                let _ = tx.send(github_source::fetch(&cwd, kind, number, now));
                ctx2.request_repaint();
            });
        if let Err(e) = spawned {
            self.orch
                .errors
                .insert(chat_id.to_string(), format!("Issue/PR: {e}"));
            return None;
        }
        self.orch.errors.remove(chat_id);
        self.orch.source_fetch = Some(SourceFetch {
            chat_id: chat_id.to_string(),
            team_id: team_id.to_string(),
            objective: objective.to_string(),
            rx,
        });
        None
    }

    /// Termina a leitura do GitHub: com o texto, retoma o início; com erro, mostra o motivo.
    pub(in crate::app) fn poll_source_fetch(&mut self, ctx: &egui::Context) {
        let Some(fetch) = &self.orch.source_fetch else {
            return;
        };
        let result = match fetch.rx.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                Err("a leitura do GitHub terminou sem resposta".into())
            }
        };
        let fetch = self.orch.source_fetch.take().expect("conferido acima");
        match result {
            Ok(source) => {
                self.orch
                    .fetched_sources
                    .insert(fetch.chat_id.clone(), source);
                self.start_orchestration_run(&fetch.chat_id, &fetch.team_id, &fetch.objective, ctx);
            }
            Err(e) => {
                self.orch
                    .errors
                    .insert(fetch.chat_id, format!("Issue/PR: {e}"));
            }
        }
    }
}
