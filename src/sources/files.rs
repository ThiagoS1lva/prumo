//! Listagem e filtro de arquivos do projeto para o autocomplete de menções `@`.
//!
//! Em repositórios Git usa `git --no-optional-locks ls-files --cached --others --exclude-standard -z`
//! para respeitar `.gitignore` sem disputar trava do índice. Fora do Git, faz caminhada recursiva
//! ignorando pastas pesadas conhecidas, com teto de segurança.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use super::probe;

const MAX_WALK_FILES: usize = 10_000;
const MAX_WALK_DEPTH: usize = 12;
const GIT_LIST_TIMEOUT: Duration = Duration::from_secs(5);

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".venv",
    "__pycache__",
    ".cache",
];

/// Arquivo do projeto indexado para menção `@caminho`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    /// Caminho relativo sempre com `/` (ex.: `src/ui/composer.rs`).
    pub path: String,
    /// Nome do arquivo (ex.: `composer.rs`).
    pub name: String,
    /// Pasta relativa sem barra final (ex.: `src/ui`); vazia na raiz.
    pub dir: String,
}

impl ProjectFile {
    /// Constrói a partir de um caminho relativo (aceita `/` ou `\`).
    pub fn from_rel_path(raw: &str) -> Option<Self> {
        let mut norm = raw.replace('\\', "/");
        while let Some(stripped) = norm.strip_prefix("./") {
            norm = stripped.to_string();
        }
        let norm = norm.trim_start_matches('/').to_string();
        if norm.is_empty() {
            return None;
        }
        let (dir, name) = match norm.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), norm.clone()),
        };
        if name.is_empty() {
            return None;
        }
        Some(Self {
            path: norm,
            name,
            dir,
        })
    }
}

/// Lista os arquivos do projeto a partir de `dir`.
///
/// Tenta primeiro `git ls-files` (respeitando `.gitignore` e incluindo não rastreados).
/// Se falhar ou não for repositório Git, cai na caminhada recursiva com exclusões.
pub fn list_project_files(dir: &Path) -> Vec<ProjectFile> {
    if !dir.is_dir() {
        return Vec::new();
    }
    if let Some(files) = list_git_files(dir) {
        return files;
    }
    walk_project_files(dir)
}

fn list_git_files(dir: &Path) -> Option<Vec<ProjectFile>> {
    let out = probe::run_raw(
        "git",
        &[
            "--no-optional-locks",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        dir,
        GIT_LIST_TIMEOUT,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for entry in out.stdout.split('\0') {
        if entry.is_empty() {
            continue;
        }
        if let Some(pf) = ProjectFile::from_rel_path(entry)
            && seen.insert(pf.path.clone())
        {
            files.push(pf);
        }
    }
    Some(files)
}

fn walk_project_files(root: &Path) -> Vec<ProjectFile> {
    let mut files = Vec::new();
    walk_dir(root, "", 0, &mut files);
    files
}

fn walk_dir(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<ProjectFile>) {
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_WALK_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        if out.len() >= MAX_WALK_FILES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if ft.is_dir() {
            if IGNORED_DIRS.contains(&name) {
                continue;
            }
            let sub_prefix = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            walk_dir(&entry.path(), &sub_prefix, depth + 1, out);
        } else if ft.is_file() {
            let rel = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            if let Some(pf) = ProjectFile::from_rel_path(&rel) {
                out.push(pf);
            }
        }
    }
}

/// Filtra e ranqueia `files` para a busca `query`, limitando a `limit` resultados.
#[cfg_attr(not(test), expect(dead_code))]
pub fn filter_files<'a>(
    files: &'a [ProjectFile],
    query: &str,
    limit: usize,
) -> Vec<&'a ProjectFile> {
    filter_files_ranked(files, query, None, limit)
}

/// Como [`filter_files`], mas aceita um conjunto de caminhos alterados no Git para desempate.
pub fn filter_files_ranked<'a>(
    files: &'a [ProjectFile],
    query: &str,
    changed: Option<&HashSet<String>>,
    limit: usize,
) -> Vec<&'a ProjectFile> {
    if limit == 0 || files.is_empty() {
        return Vec::new();
    }
    let q = normalize_for_search(query.trim());
    let is_changed = |path: &str| changed.is_some_and(|set| set.contains(path));

    if q.is_empty() {
        let mut ranked: Vec<(bool, usize, usize, &ProjectFile)> = files
            .iter()
            .map(|f| {
                let depth = f.path.bytes().filter(|&b| b == b'/').count();
                (!is_changed(&f.path), depth, f.path.len(), f)
            })
            .collect();
        ranked.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.path.cmp(&b.3.path))
        });
        return ranked.into_iter().take(limit).map(|x| x.3).collect();
    }

    let mut matches: Vec<(u8, bool, usize, &ProjectFile)> = Vec::new();
    for f in files {
        let name_norm = normalize_for_search(&f.name);
        let tier = if name_norm.starts_with(&q) {
            Some(0)
        } else if name_norm.contains(&q) {
            Some(1)
        } else if fuzzy_match(&q, &name_norm) {
            Some(2)
        } else {
            let path_norm = normalize_for_search(&f.path);
            if path_norm.contains(&q) {
                Some(3)
            } else if fuzzy_match(&q, &path_norm) {
                Some(4)
            } else {
                None
            }
        };
        if let Some(t) = tier {
            matches.push((t, !is_changed(&f.path), f.path.len(), f));
        }
    }

    matches.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.path.cmp(&b.3.path))
    });
    matches.into_iter().take(limit).map(|x| x.3).collect()
}

fn fuzzy_match(query: &str, target: &str) -> bool {
    let mut q_chars = query.chars();
    let Some(mut cur) = q_chars.next() else {
        return true;
    };
    for tc in target.chars() {
        if tc == cur {
            match q_chars.next() {
                Some(next) => cur = next,
                None => return true,
            }
        }
    }
    false
}

/// Normaliza texto para busca: minúsculas, sem acentos latinos comuns e `\` convertido para `/`.
pub fn normalize_for_search(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = if c == '\\' { '/' } else { c };
        for lc in c.to_lowercase() {
            out.push(fold_latin_accent(lc));
        }
    }
    out
}

fn fold_latin_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ý' | 'ÿ' => 'y',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("prumo-files-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect(tag);
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn git_repo_respeita_gitignore_e_inclui_nao_rastreados() {
        let tmp = TempDir::new("git");
        let root = tmp.path();

        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::write(root.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("ignored_dir")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("novo.txt"), "nao rastreado").unwrap();
        std::fs::write(root.join("debug.log"), "ignorado").unwrap();
        std::fs::write(root.join("ignored_dir/secret.txt"), "ignorado").unwrap();

        let add = Command::new("git")
            .args(["add", "src/main.rs", ".gitignore"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(add.success());

        let files = list_project_files(root);
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"src/main.rs"));
        assert!(paths.contains(&"novo.txt"));
        assert!(!paths.contains(&"debug.log"));
        assert!(!paths.contains(&"ignored_dir/secret.txt"));
    }

    #[test]
    fn pasta_sem_git_ignora_pastas_pesadas_e_respeita_teto() {
        let tmp = TempDir::new("walk");
        let root = tmp.path();

        std::fs::create_dir_all(root.join("src/ui")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::write(root.join("README.md"), "# oi").unwrap();
        std::fs::write(root.join("src/ui/app.rs"), "").unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "").unwrap();
        std::fs::write(root.join("target/debug/bin.exe"), "").unwrap();
        std::fs::write(root.join(".git/objects/x"), "").unwrap();

        let files = list_project_files(root);
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["README.md", "src/ui/app.rs"]);

        // Verifica o teto de MAX_WALK_FILES sem criar 10k arquivos no disco: testamos walk_dir
        // preenchendo até o limite - 1.
        let mut capped = (0..MAX_WALK_FILES - 1)
            .map(|i| ProjectFile::from_rel_path(&format!("f{i}.txt")).unwrap())
            .collect::<Vec<_>>();
        walk_dir(root, "", 0, &mut capped);
        assert_eq!(capped.len(), MAX_WALK_FILES);
    }

    #[test]
    fn filter_files_ordena_e_normaliza_acentos_e_barras() {
        let files = [
            ProjectFile::from_rel_path("docs/ação.md").unwrap(),
            ProjectFile::from_rel_path("src/ui/composer.rs").unwrap(),
            ProjectFile::from_rel_path("src/my_composer.rs").unwrap(),
            ProjectFile::from_rel_path("src/app.rs").unwrap(),
            ProjectFile::from_rel_path("src/components/button.rs").unwrap(),
            ProjectFile::from_rel_path("composer_helper.rs").unwrap(),
            ProjectFile::from_rel_path("src/c_o_m_p.rs").unwrap(),
        ];

        // Prefixo do nome > substring do nome > fuzzy no nome > caminho
        let res: Vec<&str> = filter_files(&files, "comp", 10)
            .into_iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(
            res,
            vec![
                "composer_helper.rs",
                "src/ui/composer.rs",
                "src/my_composer.rs",
                "src/c_o_m_p.rs",
                "src/components/button.rs",
            ]
        );

        // Ignora maiúsculas e acentos
        let acento: Vec<&str> = filter_files(&files, "ACAO", 10)
            .into_iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(acento, vec!["docs/ação.md"]);

        // Aceita barra invertida '\'
        let barra: Vec<&str> = filter_files(&files, "ui\\comp", 10)
            .into_iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(barra, vec!["src/ui/composer.rs"]);

        // Fuzzy no nome
        let fuzzy: Vec<&str> = filter_files(&files, "cmpsr", 10)
            .into_iter()
            .map(|f| f.path.as_str())
            .collect();
        assert!(fuzzy.contains(&"src/ui/composer.rs"));
    }
}
