//! "Continuar no terminal": abre o Windows Terminal na pasta da conversa com o comando de resume
//! do binário oficial.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::model::Thread;

pub(crate) mod embedded;

pub fn resume(thread: &Thread, codex_binary: Option<&Path>) -> Result<(), String> {
    if !thread.cwd.is_dir() {
        return Err(format!("A pasta não existe mais: {}", thread.cwd.display()));
    }
    let binary = if thread.provider == crate::model::Provider::Codex {
        crate::sources::codex_bin::find(codex_binary).ok_or_else(|| {
            "`codex` não encontrado; configure codex_binary no config.toml".to_string()
        })?
    } else {
        PathBuf::from(thread.provider.binary())
    };
    let args = if thread.provider == crate::model::Provider::Codex {
        vec!["resume", thread.id.as_str()]
    } else {
        vec!["--resume", thread.id.as_str()]
    };

    // Windows Terminal: `wt -d <pasta> claude --resume <id>`.
    let wt = Command::new("wt")
        .arg("-d")
        .arg(&thread.cwd)
        .arg(&binary)
        .args(&args)
        .spawn();
    match wt {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Sem Windows Terminal: console comum via `start`.
            Command::new("cmd")
                .args(["/C", "start", "Prumo", "/D"])
                .arg(&thread.cwd)
                .arg(&binary)
                .args(&args)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Não foi possível abrir o terminal: {e}"))
        }
        Err(e) => Err(format!("Não foi possível abrir o Windows Terminal: {e}")),
    }
}

/// Abre a pasta no Explorer.
pub fn open_folder(path: &Path) -> Result<(), String> {
    Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Não foi possível abrir a pasta: {e}"))
}
