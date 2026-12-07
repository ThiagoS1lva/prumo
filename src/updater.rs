//! Verificação de versões no GitHub Releases e download sob demanda pelo Velopack.

use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use eframe::egui;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, VelopackAsset, sources::GithubSource};

use crate::i18n::{Language, alerts as i18n_alerts};
use crate::worker::Update;

const REPO_URL: &str = "https://github.com/ThiagoS1lva/prumo";
pub const RELEASES_URL: &str = "https://github.com/ThiagoS1lva/prumo/releases/latest";
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

pub enum Command {
    Check,
    Download(Box<UpdateInfo>),
}

pub enum State {
    Checking,
    UpToDate,
    Available {
        info: Box<UpdateInfo>,
        error: Option<String>,
    },
    Downloading(String),
    Ready(Box<VelopackAsset>),
    CheckFailed(String),
    Unavailable,
}

impl State {
    pub fn has_update(&self) -> bool {
        matches!(
            self,
            Self::Available { .. } | Self::Downloading(_) | Self::Ready(_)
        )
    }
}

fn manager() -> Option<UpdateManager> {
    UpdateManager::new(GithubSource::new(REPO_URL, None, false), None, None).ok()
}

/// O Prumo está rodando a partir de uma instalação do Velopack?
pub fn installed() -> bool {
    manager().is_some()
}

/// AppUserModelID para as notificações. Instalado, o Velopack registra `velopack.Prumo` no
/// atalho e no processo, e o aviso aparece como "Prumo"; fora dele (ex.: `cargo run`), usa o ID do
/// PowerShell, que sempre existe.
pub fn toast_app_id() -> String {
    if installed() {
        "velopack.Prumo".into()
    } else {
        tauri_winrt_notification::Toast::POWERSHELL_APP_ID.into()
    }
}

pub fn spawn(ctx: egui::Context, tx: Sender<Update>) -> Sender<Command> {
    let (commands, rx) = unbounded();
    std::thread::Builder::new()
        .name("atualizacao".into())
        .spawn(move || {
            let publish = |state| {
                let _ = tx.send(Update::AppUpdateState(state));
                ctx.request_repaint();
            };
            let Some(um) = manager() else {
                publish(State::Unavailable);
                return;
            };
            if let Some(package) = um.get_update_pending_restart() {
                publish(State::Ready(Box::new(package)));
                return;
            }
            run(
                rx,
                || um.check_for_updates().map_err(|error| error.to_string()),
                |info| {
                    um.download_updates(info, None)
                        .map_err(|error| error.to_string())
                },
                publish,
            );
        })
        .expect("thread de atualização");
    commands
}

fn run(
    commands: Receiver<Command>,
    check: impl Fn() -> Result<UpdateCheck, String>,
    download: impl Fn(&UpdateInfo) -> Result<(), String>,
    publish: impl Fn(State),
) {
    let mut command = Command::Check;
    loop {
        match command {
            Command::Check => {
                publish(State::Checking);
                publish(match check() {
                    Ok(UpdateCheck::UpdateAvailable(info)) => {
                        State::Available { info, error: None }
                    }
                    Ok(UpdateCheck::NoUpdateAvailable) => State::UpToDate,
                    Ok(UpdateCheck::RemoteIsEmpty) => {
                        State::CheckFailed("Nenhuma versão disponível no GitHub Releases.".into())
                    }
                    Err(error) => State::CheckFailed(error),
                });
            }
            Command::Download(info) => match download(&info) {
                Ok(()) => {
                    publish(State::Ready(Box::new(info.TargetFullRelease)));
                    return;
                }
                Err(error) => publish(State::Available {
                    info,
                    error: Some(error),
                }),
            },
        }
        command = match commands.recv_timeout(CHECK_INTERVAL) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => Command::Check,
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

/// Fecha o app, aplica a atualização baixada e reabre.
#[allow(dead_code)]
pub fn apply_and_restart(package: &VelopackAsset) -> Result<(), String> {
    apply_and_restart_for(Language::PtBr, package)
}

/// Fecha o app, aplica a atualização baixada e reabre (mensagens de erro no idioma escolhido).
#[allow(dead_code)]
pub fn apply_and_restart_for(lang: Language, package: &VelopackAsset) -> Result<(), String> {
    let um = manager().ok_or_else(|| i18n_alerts::updater_unavailable(lang).to_string())?;
    um.apply_updates_and_restart(package)
        .map_err(|e| i18n_alerts::updater_apply_failed(lang, &e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn consultas_so_avisam_e_cada_tentativa_de_download_exige_um_comando() {
        let downloads = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let (commands, rx) = unbounded();
            let (states, received) = unbounded();
            let downloads = &downloads;
            scope.spawn(move || {
                run(
                    rx,
                    || {
                        Ok(UpdateCheck::UpdateAvailable(Box::new(UpdateInfo {
                            TargetFullRelease: VelopackAsset {
                                Version: "0.9.3".into(),
                                ..Default::default()
                            },
                            BaseRelease: None,
                            DeltasToTarget: Vec::new(),
                            IsDowngrade: false,
                        })))
                    },
                    |_| {
                        if downloads.fetch_add(1, Ordering::Relaxed) == 0 {
                            Err("conexão perdida".into())
                        } else {
                            Ok(())
                        }
                    },
                    |state| states.send(state).unwrap(),
                );
            });
            let next = || received.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(matches!(next(), State::Checking));
            assert!(matches!(next(), State::Available { error: None, .. }));
            assert_eq!(downloads.load(Ordering::Relaxed), 0);

            commands.send(Command::Check).unwrap();
            assert!(matches!(next(), State::Checking));
            let State::Available { info, error: None } = next() else {
                panic!("a busca manual deve informar a versão disponível");
            };
            assert_eq!(downloads.load(Ordering::Relaxed), 0);

            commands.send(Command::Download(info)).unwrap();
            let State::Available {
                info,
                error: Some(_),
            } = next()
            else {
                panic!("a versão deve continuar disponível se o download falhar");
            };
            assert_eq!(downloads.load(Ordering::Relaxed), 1);
            commands.send(Command::Download(info)).unwrap();
            assert!(matches!(next(), State::Ready(package) if package.Version == "0.9.3"));
            assert_eq!(downloads.load(Ordering::Relaxed), 2);
        });
    }
}
