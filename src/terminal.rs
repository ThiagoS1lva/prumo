//! Terminal integrado e abertura de pastas no Explorer.

use std::path::Path;
use std::process::Command;

pub(crate) mod embedded;

/// Abre a pasta no Explorer.
pub fn open_folder(path: &Path) -> Result<(), String> {
    Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Não foi possível abrir a pasta: {e}"))
}
