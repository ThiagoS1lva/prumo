//! Workers em segundo plano: leitura das sessões e sondagem das cotas. Mandam os resultados para
//! a UI por canal e pedem um repaint.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::sources::{SourceError, agy_sessions, agy_usage, claude_sessions, claude_usage};

pub enum Update {
    Threads {
        claude: Vec<Thread>,
        /// Gasto de cada resposta do Claude (com subagentes), para somar por janela.
        claude_costs: Vec<CostEvent>,
        antigravity: Result<Vec<Thread>, SourceError>,
    },
    UsageStarted(Provider),
    /// Uma versão nova do Prumo foi baixada e está pronta para aplicar.
    AppUpdateReady {
        version: String,
        info: Box<velopack::UpdateInfo>,
    },
    Usage {
        provider: Provider,
        result: Result<ProviderUsage, SourceError>,
        at: DateTime<Utc>,
    },
}

pub struct Workers {
    pub updates: Receiver<Update>,
    refresh_usage: Sender<()>,
}

impl Workers {
    pub fn start(ctx: egui::Context, refresh_minutes: u64, probe_dir: PathBuf) -> Self {
        let (tx, updates) = unbounded();
        let (refresh_usage, refresh_rx) = unbounded();
        spawn_sessions(ctx.clone(), tx.clone());
        crate::updater::spawn(ctx.clone(), tx.clone());
        spawn_usage(ctx, tx, refresh_rx, refresh_minutes, probe_dir);
        Self {
            updates,
            refresh_usage,
        }
    }

    /// Pede uma nova sondagem das cotas agora (botão "Atualizar").
    pub fn refresh_usage(&self) {
        let _ = self.refresh_usage.send(());
    }
}

const SESSIONS_POLL: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_millis(800);

fn spawn_sessions(ctx: egui::Context, tx: Sender<Update>) {
    std::thread::Builder::new()
        .name("sessoes".into())
        .spawn(move || {
            let projects_dir = claude_sessions::claude_dir().map(|d| d.join("projects"));
            let (fs_tx, fs_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
            // Sem o watcher (pasta inexistente, erro do SO), a releitura a cada 30 s cobre.
            let _watcher = projects_dir.as_ref().and_then(|dir| {
                let mut w = notify::recommended_watcher(fs_tx).ok()?;
                w.watch(dir, notify::RecursiveMode::Recursive).ok()?;
                Some(w)
            });

            let mut cache = claude_sessions::ClaudeSessionCache::default();
            loop {
                let claude = projects_dir
                    .as_deref()
                    .map(|d| cache.scan(d))
                    .unwrap_or_default();
                let antigravity = agy_sessions::read_all(&agy_sessions::db_paths());
                if tx
                    .send(Update::Threads {
                        claude: claude.threads,
                        claude_costs: claude.costs,
                        antigravity,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();

                // Espera uma mudança em disco (ou o tempo de releitura) e junta a rajada de
                // eventos que o Claude gera ao escrever.
                if fs_rx.recv_timeout(SESSIONS_POLL).is_ok() {
                    while fs_rx.recv_timeout(DEBOUNCE).is_ok() {}
                }
            }
        })
        .expect("thread de sessões");
}

fn spawn_usage(
    ctx: egui::Context,
    tx: Sender<Update>,
    refresh_rx: Receiver<()>,
    refresh_minutes: u64,
    probe_dir: PathBuf,
) {
    let interval = Duration::from_secs(refresh_minutes.max(1) * 60);
    std::thread::Builder::new()
        .name("cotas".into())
        .spawn(move || {
            loop {
                let handles: Vec<_> = [Provider::Claude, Provider::Antigravity]
                    .into_iter()
                    .map(|provider| {
                        let (tx, ctx, dir) = (tx.clone(), ctx.clone(), probe_dir.clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(Update::UsageStarted(provider));
                            ctx.request_repaint();
                            let result = match provider {
                                Provider::Claude => claude_usage::fetch(&dir),
                                Provider::Antigravity => agy_usage::fetch(&dir),
                            };
                            let _ = tx.send(Update::Usage {
                                provider,
                                result,
                                at: Utc::now(),
                            });
                            ctx.request_repaint();
                        })
                    })
                    .collect();
                for h in handles {
                    let _ = h.join();
                }

                match refresh_rx.recv_timeout(interval) {
                    // Cliques repetidos em "Atualizar" viram uma sondagem só.
                    Ok(()) => while refresh_rx.try_recv().is_ok() {},
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .expect("thread de cotas");
}
