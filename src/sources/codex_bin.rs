//! Localiza o executável oficial do Codex sem acessar credenciais ou dados privados.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// Será usado pelo spawn do app-server na etapa 2.
#[allow(dead_code)]
static DEFAULT_BINARY: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Busca o binário na ordem configurada, PATH e instalação do app desktop.
// Será usado pelo spawn do app-server na etapa 2.
#[allow(dead_code)]
pub fn find(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    DEFAULT_BINARY
        .get_or_init(|| {
            find_with(
                None,
                std::env::var_os("PATH"),
                directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()),
            )
        })
        .clone()
}

fn find_with(
    configured: Option<&Path>,
    path: Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(path) = configured.filter(|p| p.is_file()) {
        return Some(path.to_path_buf());
    }

    if let Some(path) = path {
        for dir in std::env::split_paths(&path) {
            for name in ["codex.exe", "codex"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    home.map(|home| home.join(".codex").join(".sandbox-bin").join("codex.exe"))
        .filter(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("prumo-codex-bin-{nonce}"));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, path: impl AsRef<Path>) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"").unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn prefere_caminho_configurado_ao_path_e_home() {
        let temp = TempDir::new();
        let configured = temp.file("custom/codex.exe");
        temp.file("path/codex.exe");
        temp.file("home/.codex/.sandbox-bin/codex.exe");
        let path = std::env::join_paths([temp.0.join("path")]).unwrap();
        assert_eq!(
            find_with(Some(&configured), Some(path), Some(temp.0.join("home"))),
            Some(configured)
        );
    }

    #[test]
    fn procura_no_path_antes_do_home() {
        let temp = TempDir::new();
        let in_path = temp.file("path/codex.exe");
        temp.file("home/.codex/.sandbox-bin/codex.exe");
        let path = std::env::join_paths([temp.0.join("path")]).unwrap();
        assert_eq!(
            find_with(None, Some(path), Some(temp.0.join("home"))),
            Some(in_path)
        );
    }

    #[test]
    fn usa_sandbox_bin_do_home_como_ultimo_recurso() {
        let temp = TempDir::new();
        let fallback = temp.file("home/.codex/.sandbox-bin/codex.exe");
        assert_eq!(
            find_with(None, None, Some(temp.0.join("home"))),
            Some(fallback)
        );
    }
}
