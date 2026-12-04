//! "Continuar no terminal": abre o Windows Terminal na pasta da conversa com o comando de resume
//! do binário oficial.

use std::path::Path;
use std::process::Command;

use crate::model::Thread;

pub fn resume(thread: &Thread) -> Result<(), String> {
    if thread.provider == crate::model::Provider::Codex {
        return Err("Continuar conversas do Codex no terminal ainda não está disponível".into());
    }
    if !thread.cwd.is_dir() {
        return Err(format!("A pasta não existe mais: {}", thread.cwd.display()));
    }
    let binary = thread.provider.binary();
    let args = ["--resume", thread.id.as_str()];

    // Windows Terminal: `wt -d <pasta> claude --resume <id>`.
    let wt = Command::new("wt")
        .arg("-d")
        .arg(&thread.cwd)
        .arg(binary)
        .args(args)
        .spawn();
    match wt {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Sem Windows Terminal: console comum via `start`.
            Command::new("cmd")
                .args(["/C", "start", "Prumo", "/D"])
                .arg(&thread.cwd)
                .arg(binary)
                .args(args)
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
