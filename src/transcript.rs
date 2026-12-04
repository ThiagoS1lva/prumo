//! Transcrição da conversa selecionada: carregada numa thread à parte e recarregada quando o
//! JSONL muda (o watcher de sessões avisa a cada alteração).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui;

use crate::model::Thread;
use crate::sources::claude_sessions::claude_dir;
use crate::sources::claude_transcript::{self, Item};

type Stamp = (SystemTime, u64);

pub struct Transcript {
    /// ID da conversa mostrada.
    pub id: String,
    path: Option<PathBuf>,
    codex_binary: Option<PathBuf>,
    stamp: Option<Stamp>,
    pub items: Option<Result<Arc<Vec<Item>>, String>>,
    pub loading: bool,
    /// Mostra todas as mensagens em vez das últimas.
    pub show_all: bool,
    rx: Option<Receiver<(Stamp, anyhow::Result<Vec<Item>>)>>,
}

impl Transcript {
    pub fn new(thread: &Thread, codex_binary: Option<PathBuf>) -> Self {
        let path = if thread.provider == crate::model::Provider::Claude {
            claude_dir()
                .and_then(|d| claude_transcript::find_session_file(&d.join("projects"), &thread.id))
        } else {
            None
        };
        let mut t = Self {
            id: thread.id.clone(),
            path,
            codex_binary,
            stamp: None,
            items: None,
            loading: false,
            show_all: false,
            rx: None,
        };
        if t.path.is_none() && thread.provider == crate::model::Provider::Claude {
            t.items = Some(Err("Arquivo da conversa não encontrado.".into()));
        }
        t
    }

    /// Recebe o resultado do carregamento e, se o arquivo mudou desde a última leitura, começa
    /// outra. Chamado a cada quadro com a conversa visível.
    pub fn refresh(&mut self, thread: &Thread, ctx: &egui::Context) {
        if let Some(rx) = &self.rx
            && let Ok((stamp, result)) = rx.try_recv()
        {
            self.rx = None;
            self.loading = false;
            self.stamp = Some(stamp);
            self.items = Some(result.map(Arc::new).map_err(|e| format!("{e:#}")));
        }
        if self.rx.is_some() {
            return;
        }
        let stamp = if let Some(path) = &self.path {
            let Ok(meta) = std::fs::metadata(path) else {
                return;
            };
            (
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
            )
        } else if thread.provider == crate::model::Provider::Codex {
            (
                SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_secs(thread.last_activity.timestamp().max(0) as u64),
                0,
            )
        } else {
            return;
        };
        if self.stamp == Some(stamp) {
            return;
        }
        let (tx, rx) = channel();
        let cwd = thread.cwd.clone();
        let thread_id = thread.id.clone();
        let provider = thread.provider;
        let binary = self.codex_binary.clone();
        let path = self.path.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match provider {
                crate::model::Provider::Claude => path
                    .as_deref()
                    .map(|p| claude_transcript::load(p, &cwd))
                    .unwrap_or_else(|| Err(anyhow::anyhow!("Arquivo da conversa não encontrado"))),
                crate::model::Provider::Codex => {
                    load_codex_transcript(binary.as_deref(), &cwd, &thread_id, &ctx)
                }
                crate::model::Provider::Antigravity => Ok(Vec::new()),
            };
            let _ = tx.send((stamp, result));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
        self.loading = true;
    }
}

fn load_codex_transcript(
    binary: Option<&std::path::Path>,
    cwd: &std::path::Path,
    id: &str,
    ctx: &egui::Context,
) -> anyhow::Result<Vec<Item>> {
    let mut rpc = crate::sources::codex_rpc::CodexRpc::spawn(binary, cwd, ctx)?;
    rpc.initialize(
        "prumo",
        "Prumo",
        env!("CARGO_PKG_VERSION"),
        std::time::Duration::from_secs(10),
    )?;
    crate::sources::codex_transcript::load(&mut rpc, id)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
}
