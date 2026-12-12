//! Descoberta local sem executar o CLI ou abrir os dados do usuário.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const NPM_EXE: &str = "npm/node_modules/@opencode/cli/bin/opencode.exe";

pub fn find(configured: Option<&Path>) -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    find_with(
        configured,
        std::env::var_os("PATH").as_deref(),
        appdata.as_deref(),
    )
}

fn find_with(
    configured: Option<&Path>,
    path: Option<&OsStr>,
    appdata: Option<&Path>,
) -> Option<PathBuf> {
    // Ignora entradas vazias e relativas para não buscar executáveis no projeto aberto.
    let valid = |p: &Path| {
        p.is_absolute()
            && p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            && p.is_file()
    };
    configured
        .filter(|p| valid(p))
        .map(Path::to_owned)
        .or_else(|| {
            path.into_iter()
                .flat_map(std::env::split_paths)
                .map(|dir| dir.join("opencode.exe"))
                .find(|p| valid(p))
        })
        .or_else(|| appdata.map(|dir| dir.join(NPM_EXE)).filter(|p| valid(p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn prefere_config_depois_path_e_npm_sem_aceitar_atalhos() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let dir = root.join("Com espaços");
        let npm = root.join(NPM_EXE);
        fs::create_dir_all(npm.parent().unwrap()).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let custom = root.join("custom.EXE");
        let exe = dir.join("opencode.exe");
        let shim = dir.join("opencode.cmd");
        let path = std::env::join_paths([Path::new("."), dir.as_path()]).unwrap();
        let resolve = |p: &Path| find_with(Some(p), Some(&path), Some(&root));
        fs::write(&shim, []).unwrap();
        assert_eq!(resolve(&shim), None);
        fs::write(&npm, []).unwrap();
        assert_eq!(resolve(&shim).as_ref(), Some(&npm));
        fs::write(&exe, []).unwrap();
        assert_eq!(resolve(&custom).as_ref(), Some(&exe));
        fs::write(&custom, []).unwrap();
        assert_eq!(resolve(&custom).as_ref(), Some(&custom));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sem_ambiente_nao_busca_na_pasta_atual() {
        assert_eq!(find_with(None, None, None), None);
        assert_eq!(find_with(None, Some(OsStr::new("")), None), None);
    }
}
