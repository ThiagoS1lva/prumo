//! Workers de cotas, catálogo e sessões do Codex via app-server.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use crossbeam_channel::{Receiver, Sender};
use eframe::egui;

use crate::model::{Provider, ProviderUsage, Thread, UsageKey};
use crate::sources::{SourceError, agy_usage, claude_usage};

use super::{CodexCatalogCmd, Update, UsageCmd};

#[derive(Default)]
pub(super) struct CodexService {
    pub(super) binary: Option<PathBuf>,
    pub(super) rpc: Option<crate::sources::codex_rpc::CodexRpc>,
    pub(super) home: Option<PathBuf>,
}

pub(super) type CodexServiceHandle = Arc<Mutex<CodexService>>;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_usage(
    ctx: egui::Context,
    tx: Sender<Update>,
    refresh_rx: Receiver<UsageCmd>,
    refresh_minutes: u64,
    probe_dir: PathBuf,
    codex_service: CodexServiceHandle,
    mut agy_accounts: Vec<String>,
    mut opencode_binary: Option<PathBuf>,
) {
    let minutes = |m: u64| Duration::from_secs(m.max(1) * 60);
    let mut interval = minutes(refresh_minutes);
    let agy_cooldown = Duration::from_secs(60);
    let probe_one = move |key: UsageKey,
                          tx: Sender<Update>,
                          ctx: egui::Context,
                          dir: PathBuf,
                          opencode: Option<PathBuf>| {
        std::thread::spawn(move || {
            let _ = tx.send(Update::UsageStarted(key.clone()));
            ctx.request_repaint();
            let result = match key.provider {
                Provider::Claude => claude_usage::fetch(&dir),
                Provider::Antigravity => {
                    agy_usage::fetch_for_account(&dir, key.account_id.as_deref())
                }
                Provider::Opencode => match &opencode {
                    Some(binary) => crate::sources::opencode_usage::fetch(binary, &dir),
                    None => Err(crate::sources::SourceError::new("OpenCode indisponível")),
                },
                Provider::Codex => Err(crate::sources::SourceError::new(
                    "Falha interna ao sondar a cota do Codex",
                )),
            };
            let _ = tx.send(Update::Usage {
                key,
                result,
                at: Utc::now(),
            });
            ctx.request_repaint();
        })
    };
    std::thread::Builder::new()
        .name("cotas".into())
        .spawn(move || {
            let mut last_agy: HashMap<Option<String>, Instant> = HashMap::new();
            loop {
                let now = Instant::now();
                last_agy.insert(None, now);
                for id in &agy_accounts {
                    last_agy.insert(Some(id.clone()), now);
                }
                let mut keys = vec![
                    UsageKey::provider(Provider::Claude),
                    UsageKey::provider(Provider::Antigravity),
                ];
                keys.extend(agy_accounts.iter().cloned().map(UsageKey::agy_account));
                // Só com o executável: sem ele o OpenCode some da interface.
                let opencode = crate::sources::opencode_bin::find(opencode_binary.as_deref());
                if opencode.is_some() {
                    keys.push(UsageKey::provider(Provider::Opencode));
                }
                let handles: Vec<_> = keys
                    .into_iter()
                    .map(|key| {
                        probe_one(
                            key,
                            tx.clone(),
                            ctx.clone(),
                            probe_dir.clone(),
                            opencode.clone(),
                        )
                    })
                    .collect();
                let _ = tx.send(Update::UsageStarted(UsageKey::provider(Provider::Codex)));
                ctx.request_repaint();
                if let Some(update) = read_codex_models(&codex_service, &probe_dir, &ctx) {
                    let _ = tx.send(update);
                    ctx.request_repaint();
                }
                let codex_result = poll_codex_usage(&codex_service, &probe_dir, &ctx);
                let _ = tx.send(Update::Usage {
                    key: UsageKey::provider(Provider::Codex),
                    result: codex_result,
                    at: Utc::now(),
                });
                ctx.request_repaint();
                for h in handles {
                    let _ = h.join();
                }

                // Espera o intervalo ou um "Atualizar"; trocar o intervalo recomeça a espera.
                let mut deadline = Instant::now() + interval;
                let mut refresh_now = false;
                loop {
                    let wait = if refresh_now {
                        Duration::ZERO
                    } else {
                        deadline.saturating_duration_since(Instant::now())
                    };
                    match refresh_rx.recv_timeout(wait) {
                        Ok(UsageCmd::Now) => refresh_now = true,
                        Ok(UsageCmd::SetAgyAccounts(ids)) => {
                            agy_accounts = ids;
                            refresh_now = true;
                        }
                        Ok(UsageCmd::AntigravityTurnDone(account_id)) => {
                            let ready = last_agy
                                .get(&account_id)
                                .is_none_or(|t| t.elapsed() >= agy_cooldown);
                            if ready {
                                last_agy.insert(account_id.clone(), Instant::now());
                                let key = match account_id {
                                    Some(id) => UsageKey::agy_account(id),
                                    None => UsageKey::provider(Provider::Antigravity),
                                };
                                let _ = probe_one(
                                    key,
                                    tx.clone(),
                                    ctx.clone(),
                                    probe_dir.clone(),
                                    None,
                                );
                            }
                        }
                        Ok(UsageCmd::SetOpencodeBinary(binary)) => {
                            opencode_binary = binary;
                            refresh_now = true;
                        }
                        Ok(UsageCmd::Interval(m)) => {
                            interval = minutes(m);
                            deadline = Instant::now() + interval;
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => break,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .expect("thread de cotas");
}

pub(super) fn spawn_codex_catalog(
    ctx: egui::Context,
    tx: Sender<Update>,
    commands: Receiver<CodexCatalogCmd>,
    service: CodexServiceHandle,
    usage_cmds: Sender<UsageCmd>,
) {
    std::thread::Builder::new()
        .name("codex-skills".into())
        .spawn(move || {
            let tick = crossbeam_channel::tick(Duration::from_millis(500));
            loop {
                crossbeam_channel::select! {
                    recv(commands) -> command => match command {
                        Ok(CodexCatalogCmd::Load { cwd, request_id }) => {
                            let mut service = service.lock().unwrap();
                            let result = ensure_codex_service(&mut service, &cwd, &ctx)
                                .map_err(|error| error.message)
                                .and_then(|rpc| rpc.list_skills(&cwd).map_err(|error| format!("{error:#}")));
                            let _ = tx.send(Update::CodexSkills { cwd, request_id, result });
                            ctx.request_repaint();
                        }
                        Ok(CodexCatalogCmd::SetBinary(binary)) => {
                            let mut service = service.lock().unwrap();
                            if service.binary != binary {
                                reset_codex_service(&mut service);
                                service.binary = binary;
                                let _ = usage_cmds.send(UsageCmd::Now);
                            }
                        }
                        Err(_) => break,
                    },
                    recv(tick) -> _ => {
                        if let Ok(mut service) = service.try_lock()
                            && let Some(rpc) = &mut service.rpc
                            && rpc.take_notifications().iter().any(|event| event["method"] == "skills/changed")
                        {
                            let _ = tx.send(Update::CodexSkillsChanged);
                            ctx.request_repaint();
                        }
                    }
                }
            }
        })
        .expect("thread de skills do Codex");
}

/// Lê o `model/list` e registra o resultado em `cli_models` (estado das Configurações).
pub(super) fn read_codex_models(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Option<Update> {
    use crate::sources::cli_models;
    let mut service = service.lock().unwrap();
    let result = ensure_codex_service(&mut service, cwd, ctx)
        .map_err(|error| error.message)
        .and_then(|rpc| rpc.list_models().map_err(|error| format!("{error:#}")));
    cli_models::finish(
        Provider::Codex,
        result.as_ref().map(Vec::len).map_err(String::clone),
    );
    let models = result.ok()?;
    Some(Update::CodexModels {
        binary: service.binary.clone(),
        models,
    })
}

fn poll_codex_usage(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<ProviderUsage, SourceError> {
    let mut service = service.lock().unwrap();
    let rpc = ensure_codex_service(&mut service, cwd, ctx)?;
    let result = crate::sources::codex_usage::read(rpc);
    if result.is_err() {
        reset_codex_service(&mut service);
    }
    result
}

pub(super) fn list_codex_threads(
    service: &CodexServiceHandle,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<Vec<Thread>, SourceError> {
    let mut service = service.lock().unwrap();
    let rpc = ensure_codex_service(&mut service, cwd, ctx)?;
    let result = crate::sources::codex_sessions::list(rpc);
    if result.is_err() {
        reset_codex_service(&mut service);
    }
    result
}

fn ensure_codex_service<'a>(
    service: &'a mut CodexService,
    cwd: &std::path::Path,
    ctx: &egui::Context,
) -> Result<&'a mut crate::sources::codex_rpc::CodexRpc, SourceError> {
    if service.rpc.as_mut().is_some_and(|rpc| !rpc.is_alive()) {
        reset_codex_service(service);
    }
    if service.rpc.is_none() {
        let mut rpc =
            crate::sources::codex_rpc::CodexRpc::spawn(service.binary.as_deref(), cwd, ctx)
                .map_err(|error| SourceError::new(error.to_string()))?;
        let init = rpc
            .initialize(
                "prumo",
                "Prumo",
                env!("CARGO_PKG_VERSION"),
                Duration::from_secs(10),
            )
            .map_err(|error| SourceError::new(error.to_string()).check_login(Provider::Codex))?;
        if !init.codex_home.is_empty() {
            service.home = Some(PathBuf::from(init.codex_home));
        }
        service.rpc = Some(rpc);
    }
    Ok(service.rpc.as_mut().unwrap())
}

fn reset_codex_service(service: &mut CodexService) {
    if let Some(mut rpc) = service.rpc.take() {
        rpc.shutdown();
    }
    service.home = None;
}

pub(super) fn codex_home(service: &CodexServiceHandle) -> Option<PathBuf> {
    service.lock().ok()?.home.clone()
}
