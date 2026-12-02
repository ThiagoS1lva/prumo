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
    stamp: Option<Stamp>,
    pub items: Option<Result<Arc<Vec<Item>>, String>>,
    pub loading: bool,
    /// Mostra todas as mensagens em vez das últimas.
    pub show_all: bool,
    rx: Option<Receiver<(Stamp, anyhow::Result<Vec<Item>>)>>,
}

impl Transcript {
    pub fn new(thread: &Thread) -> Self {
        let path = claude_dir()
            .and_then(|d| claude_transcript::find_session_file(&d.join("projects"), &thread.id));
        let mut t = Self {
            id: thread.id.clone(),
            path,
            stamp: None,
            items: None,
            loading: false,
            show_all: false,
            rx: None,
        };
        if t.path.is_none() {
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
        let Some(path) = &self.path else {
            return;
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let stamp = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if self.stamp == Some(stamp) {
            return;
        }
        let (tx, rx) = channel();
        let path = path.clone();
        let cwd = thread.cwd.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((stamp, claude_transcript::load(&path, &cwd)));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
        self.loading = true;
    }
}
