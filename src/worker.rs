//! Workers em segundo plano: leitura das sessões e sondagem das cotas. Mandam os resultados para
//! a UI por canal e pedem um repaint.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use notify::Watcher;

use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::sources::commands::{self, SlashCommand};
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
    /// Lista de comandos `/` e skills descoberta via probe em segundo plano.
    Commands {
        provider: Provider,
        cwd: Option<PathBuf>,
        commands: Vec<SlashCommand>,
    },
}

/// Pedidos para a thread de cotas.
enum UsageCmd {
    /// Sondar agora (botão "Atualizar").
    Now,
    /// Sondar só o Antigravity após um turno (no máximo uma vez por minuto).
    AntigravityTurnDone,
    /// Novo intervalo entre sondagens, em minutos.
    Interval(u64),
}

pub struct Workers {
    pub updates: Receiver<Update>,
    usage_cmds: Sender<UsageCmd>,
}

impl Workers {
    pub fn start(ctx: egui::Context, refresh_minutes: u64, probe_dir: PathBuf) -> Self {
        let (tx, updates) = unbounded();
        let (usage_cmds, refresh_rx) = unbounded();
        spawn_sessions(ctx.clone(), tx.clone());
        crate::updater::spawn(ctx.clone(), tx.clone());
        spawn_command_probe(ctx.clone(), tx.clone(), probe_dir.clone());
        spawn_usage(ctx, tx, refresh_rx, refresh_minutes, probe_dir);
        Self {
            updates,
            usage_cmds,
        }
    }

    /// Pede uma nova sondagem das cotas agora (botão "Atualizar").
    pub fn refresh_usage(&self) {
        let _ = self.usage_cmds.send(UsageCmd::Now);
    }

    /// Avisa que um turno do Antigravity terminou: dispara `/usage` no máximo uma vez por minuto.
    pub fn notify_agy_turn_done(&self) {
        let _ = self.usage_cmds.send(UsageCmd::AntigravityTurnDone);
    }

    /// Muda o intervalo das sondagens automáticas (vale a partir da próxima espera).
    pub fn set_usage_interval(&self, minutes: u64) {
        let _ = self.usage_cmds.send(UsageCmd::Interval(minutes));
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
    refresh_rx: Receiver<UsageCmd>,
    refresh_minutes: u64,
    probe_dir: PathBuf,
) {
    let minutes = |m: u64| Duration::from_secs(m.max(1) * 60);
    let mut interval = minutes(refresh_minutes);
    let agy_cooldown = Duration::from_secs(60);
    let probe_one = |provider: Provider, tx: Sender<Update>, ctx: egui::Context, dir: PathBuf| {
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
    };
    std::thread::Builder::new()
        .name("cotas".into())
        .spawn(move || {
            loop {
                let mut last_agy = std::time::Instant::now();
                let handles: Vec<_> = [Provider::Claude, Provider::Antigravity]
                    .into_iter()
                    .map(|provider| probe_one(provider, tx.clone(), ctx.clone(), probe_dir.clone()))
                    .collect();
                for h in handles {
                    let _ = h.join();
                }

                // Espera o intervalo ou um "Atualizar"; trocar o intervalo recomeça a espera.
                let mut deadline = std::time::Instant::now() + interval;
                loop {
                    let wait = deadline.saturating_duration_since(std::time::Instant::now());
                    match refresh_rx.recv_timeout(wait) {
                        Ok(UsageCmd::Now) => {
                            // Cliques repetidos em "Atualizar" viram uma sondagem só.
                            while refresh_rx.try_recv().is_ok() {}
                            break;
                        }
                        Ok(UsageCmd::AntigravityTurnDone) => {
                            if last_agy.elapsed() >= agy_cooldown {
                                last_agy = std::time::Instant::now();
                                let _ = probe_one(
                                    Provider::Antigravity,
                                    tx.clone(),
                                    ctx.clone(),
                                    probe_dir.clone(),
                                );
                            }
                        }
                        Ok(UsageCmd::Interval(m)) => {
                            interval = minutes(m);
                            deadline = std::time::Instant::now() + interval;
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => break,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .expect("thread de cotas");
}

/// Probe único na inicialização: pergunta ao `claude -p` (0 tokens, sem persistir sessão)
/// a lista exata de comandos `/` e skills instalados.
fn spawn_command_probe(ctx: egui::Context, tx: Sender<Update>, probe_dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("comandos".into())
        .spawn(move || {
            let _ = std::fs::create_dir_all(&probe_dir);
            if let Ok(cmds) = commands::probe_claude_commands(&probe_dir)
                && !cmds.is_empty()
            {
                let _ = tx.send(Update::Commands {
                    provider: Provider::Claude,
                    cwd: None,
                    commands: cmds,
                });
                ctx.request_repaint();
            }
        });
}
