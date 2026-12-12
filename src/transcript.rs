//! Transcrição da conversa selecionada: carregada numa thread à parte e recarregada quando o
//! JSONL muda (o watcher de sessões avisa a cada alteração).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui;

use crate::chat::cache_ttl::CacheState;
use crate::model::Thread;
use crate::sources::claude_sessions::claude_dir;
use crate::sources::claude_transcript::{self, Item};

type Stamp = (SystemTime, u64);
type Loaded = (
    Stamp,
    anyhow::Result<Vec<Item>>,
    Option<CacheState>,
    Option<(u64, u64)>,
);

pub struct Transcript {
    /// ID da conversa mostrada.
    pub id: String,
    path: Option<PathBuf>,
    codex_binary: Option<PathBuf>,
    stamp: Option<Stamp>,
    pub items: Option<Result<Arc<Vec<Item>>, String>>,
    /// Estado do cache de prompt (Claude) lido do JSONL.
    pub cache: Option<CacheState>,
    /// Último tamanho de contexto `(usado, janela)` lido do histórico (Claude/Codex).
    pub context: Option<(u64, u64)>,
    pub loading: bool,
    /// Mostra todas as mensagens em vez das últimas.
    pub show_all: bool,
    rx: Option<Receiver<Loaded>>,
}

impl Transcript {
    pub fn new(thread: &Thread, codex_binary: Option<PathBuf>) -> Self {
        let path = match thread.provider {
            crate::model::Provider::Claude => claude_dir().and_then(|d| {
                claude_transcript::find_session_file(&d.join("projects"), &thread.id)
            }),
            crate::model::Provider::Antigravity => {
                crate::sources::agy_transcript::find_transcript_file(
                    &thread.id,
                    thread.account_id.as_deref(),
                )
            }
            crate::model::Provider::Codex | crate::model::Provider::Opencode => None,
        };
        let mut t = Self {
            id: thread.id.clone(),
            path,
            codex_binary,
            stamp: None,
            items: None,
            cache: None,
            context: None,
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
    pub fn refresh(&mut self, thread: &Thread, ctx: &egui::Context, lang: crate::i18n::Language) {
        if let Some(rx) = &self.rx
            && let Ok((stamp, result, cache, context)) = rx.try_recv()
        {
            self.rx = None;
            self.loading = false;
            self.stamp = Some(stamp);
            self.items = Some(result.map(Arc::new).map_err(|e| format!("{e:#}")));
            if cache.is_some() {
                self.cache = cache;
            }
            if context.is_some() {
                self.context = context;
            }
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
        } else if matches!(
            thread.provider,
            crate::model::Provider::Codex | crate::model::Provider::Opencode
        ) {
            (
                SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_millis(
                        thread.last_activity.timestamp_millis().max(0) as u64,
                    ),
                if thread.provider == crate::model::Provider::Opencode {
                    lang as u64
                } else {
                    0
                },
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
            let (result, cache, context) = match provider {
                crate::model::Provider::Claude => match path.as_deref() {
                    Some(p) => {
                        let items = claude_transcript::load(p, &cwd);
                        let (cache, context) = crate::chat::cache_ttl::read_claude_jsonl(p);
                        (items, cache, context)
                    }
                    None => (
                        Err(anyhow::anyhow!("Arquivo da conversa não encontrado")),
                        None,
                        None,
                    ),
                },
                crate::model::Provider::Opencode => {
                    let items = crate::sources::opencode_sessions::db_path()
                        .ok_or_else(|| anyhow::anyhow!("OpenCode"))
                        .and_then(|path| {
                            crate::sources::opencode_transcript::load(&path, &thread_id, lang)
                        })
                        .map_err(|_| {
                            anyhow::anyhow!(crate::i18n::chat::opencode_unavailable(lang))
                        });
                    (items, None, None)
                }
                crate::model::Provider::Codex => {
                    let items = load_codex_transcript(binary.as_deref(), &cwd, &thread_id, &ctx);
                    let context = crate::sources::codex_tokens::codex_dir().and_then(|dir| {
                        crate::sources::codex_tokens::read_thread_context(&dir, &thread_id)
                    });
                    (items, None, context)
                }
                crate::model::Provider::Antigravity => match path.as_deref() {
                    Some(p) => (crate::sources::agy_transcript::load(p, &cwd), None, None),
                    None => (Ok(Vec::new()), None, None),
                },
            };
            let _ = tx.send((stamp, result, cache, context));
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
