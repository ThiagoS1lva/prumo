//! Localiza o executável oficial do Codex sem acessar credenciais ou dados privados.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static DEFAULT_BINARY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Busca o binário na ordem configurada, PATH e instalação do app desktop.
/// Só guarda em cache quando encontra um executável válido: instalar o Codex com o Prumo aberto
/// passa a funcionar sem reiniciar o app.
pub fn find(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    if let Ok(guard) = DEFAULT_BINARY.lock()
        && let Some(cached) = guard.as_ref()
        && cached.is_file()
    {
        return Some(cached.clone());
    }
    let found = find_with(
        None,
        std::env::var_os("PATH"),
        directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()),
    );
    if let Some(path) = &found
        && let Ok(mut guard) = DEFAULT_BINARY.lock()
    {
        *guard = Some(path.clone());
    }
    found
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
            let candidate = dir.join("codex.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
            if let Some(candidate) = npm_binary(&dir) {
                return Some(candidate);
            }
        }
    }

    home.map(|home| home.join(".codex").join(".sandbox-bin").join("codex.exe"))
        .filter(|path| path.is_file())
}

/// O npm põe no PATH só atalhos (`codex`, um script de shell, e `codex.cmd`), que o
/// `CreateProcessW` recusa (erro 193). O executável vem no pacote da plataforma.
fn npm_binary(dir: &Path) -> Option<PathBuf> {
    if !dir.join("codex.cmd").is_file() {
        return None;
    }
    let (package, triple) = if cfg!(target_arch = "aarch64") {
        ("codex-win32-arm64", "aarch64-pc-windows-msvc")
    } else {
        ("codex-win32-x64", "x86_64-pc-windows-msvc")
    };
    let modules = dir.join("node_modules").join("@openai");
    // Dentro do pacote `codex` ou içado para o lado dele.
    [
        modules.join("codex").join("node_modules").join("@openai"),
        modules,
    ]
    .into_iter()
    .map(|base| {
        base.join(package)
            .join("vendor")
            .join(triple)
            .join("bin")
            .join("codex.exe")
    })
    .find(|candidate| candidate.is_file())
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
    fn instalacao_npm_usa_o_exe_do_pacote_e_nao_o_script() {
        let (package, triple) = if cfg!(target_arch = "aarch64") {
            ("codex-win32-arm64", "aarch64-pc-windows-msvc")
        } else {
            ("codex-win32-x64", "x86_64-pc-windows-msvc")
        };
        for base in [
            "npm/node_modules/@openai/codex/node_modules/@openai",
            "npm/node_modules/@openai",
        ] {
            let temp = TempDir::new();
            temp.file("npm/codex");
            temp.file("npm/codex.cmd");
            let exe = temp.file(format!("{base}/{package}/vendor/{triple}/bin/codex.exe"));
            let path = std::env::join_paths([temp.0.join("npm")]).unwrap();
            assert_eq!(find_with(None, Some(path), None), Some(exe));
        }
    }

    #[test]
    fn ignora_o_script_sem_extensao_no_path() {
        let temp = TempDir::new();
        temp.file("npm/codex");
        let fallback = temp.file("home/.codex/.sandbox-bin/codex.exe");
        let path = std::env::join_paths([temp.0.join("npm")]).unwrap();
        assert_eq!(
            find_with(None, Some(path), Some(temp.0.join("home"))),
            Some(fallback)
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
