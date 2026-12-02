//! Auto-update pelo Velopack, a partir das GitHub Releases do repositório público.
//!
//! Ao abrir (e a cada 6 h), procura uma versão nova e já baixa em segundo plano. Quando termina,
//! a sidebar oferece "Reiniciar para atualizar". Rodando fora de uma instalação do Velopack (ex.:
//! `cargo run`), o `UpdateManager` não inicializa e nada acontece.

use std::time::Duration;

use crossbeam_channel::Sender;
use eframe::egui;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, sources::GithubSource};

use crate::worker::Update;

const REPO_URL: &str = "https://github.com/ThiagoS1lva/prumo";
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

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

pub fn spawn(ctx: egui::Context, tx: Sender<Update>) {
    std::thread::Builder::new()
        .name("atualizacao".into())
        .spawn(move || {
            let Some(um) = manager() else {
                return;
            };
            loop {
                if let Ok(UpdateCheck::UpdateAvailable(info)) = um.check_for_updates()
                    && um.download_updates(&info, None).is_ok()
                {
                    let version = info.TargetFullRelease.Version.clone();
                    let _ = tx.send(Update::AppUpdateReady { version, info });
                    ctx.request_repaint();
                    // Já há uma atualização pronta; não precisa procurar de novo.
                    return;
                }
                std::thread::sleep(CHECK_INTERVAL);
            }
        })
        .expect("thread de atualização");
}

/// Fecha o app, aplica a atualização baixada e reabre.
pub fn apply_and_restart(info: &UpdateInfo) -> Result<(), String> {
    let um = manager().ok_or("Atualização indisponível fora do instalador")?;
    um.apply_updates_and_restart(info)
        .map_err(|e| format!("Não foi possível aplicar a atualização: {e}"))
}
