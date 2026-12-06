//! Leitura e parsing de diffs unificados de arquivos (rastreados e não rastreados).

use std::path::Path;

use super::super::SourceError;
use super::{
    ChangeKind, ChangedFile, DIFF_ARGS, DiffSource, EMPTY_TREE, GitChanges, MAX_UNTRACKED_BYTES,
    git, is_binary_file,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// Cabeçalho de trecho (`@@ -1,6 +1,7 @@ ...`).
    Hunk,
    Context,
    Added,
    Removed,
    /// Aviso do Git (`\ No newline at end of file`).
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    pub binary: bool,
}

/// Interpreta um diff unificado de um arquivo (cabeçalhos `diff --git`, `index`, `---`/`+++`
/// ignorados). Tolera CRLF e linhas sem trecho aberto.
pub fn parse_unified(out: &str) -> FileDiff {
    let mut diff = FileDiff::default();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for raw in out.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix("@@") {
            in_hunk = true;
            let (o, n) = parse_hunk_header(rest);
            old = o;
            new = n;
            diff.lines.push(DiffLine {
                kind: DiffLineKind::Hunk,
                old: None,
                new: None,
                text: line.to_string(),
            });
            continue;
        }
        if !in_hunk {
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                diff.binary = true;
            }
            continue;
        }
        let (kind, text) = match line.chars().next() {
            Some('+') => (DiffLineKind::Added, &line[1..]),
            Some('-') => (DiffLineKind::Removed, &line[1..]),
            Some(' ') => (DiffLineKind::Context, &line[1..]),
            Some('\\') => (DiffLineKind::Note, line),
            // Linha vazia no fim da saída, ou o próximo `diff --git` (vários arquivos).
            _ => {
                if line.starts_with("diff --git") {
                    in_hunk = false;
                }
                continue;
            }
        };
        let (o, n) = match kind {
            DiffLineKind::Added => {
                new += 1;
                (None, Some(new - 1))
            }
            DiffLineKind::Removed => {
                old += 1;
                (Some(old - 1), None)
            }
            DiffLineKind::Context => {
                old += 1;
                new += 1;
                (Some(old - 1), Some(new - 1))
            }
            _ => (None, None),
        };
        diff.lines.push(DiffLine {
            kind,
            old: o,
            new: n,
            text: text.to_string(),
        });
    }
    diff
}

/// `-12,5 +14,6 @@ contexto` -> (12, 14): primeiras linhas antiga e nova do trecho.
fn parse_hunk_header(rest: &str) -> (u32, u32) {
    let mut old = 0;
    let mut new = 0;
    for part in rest.split_whitespace() {
        if let Some(n) = part.strip_prefix('-') {
            old = n
                .split(',')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(n) = part.strip_prefix('+') {
            new = n
                .split(',')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if part == "@@" {
            break;
        }
    }
    (old, new)
}

/// Diff de um arquivo novo (fora do Git): todas as linhas como adicionadas, lidas do disco.
fn untracked_diff(path: &Path) -> Result<FileDiff, SourceError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| SourceError::new(format!("Não foi possível ler o arquivo: {e}")))?;
    if meta.len() > MAX_UNTRACKED_BYTES || is_binary_file(path) {
        return Ok(FileDiff {
            lines: Vec::new(),
            binary: true,
        });
    }
    let bytes = std::fs::read(path)
        .map_err(|e| SourceError::new(format!("Não foi possível ler o arquivo: {e}")))?;
    let text = String::from_utf8_lossy(&bytes);
    let lines = text
        .lines()
        .enumerate()
        .map(|(i, l)| DiffLine {
            kind: DiffLineKind::Added,
            old: None,
            new: Some(i as u32 + 1),
            text: l.to_string(),
        })
        .collect();
    Ok(FileDiff {
        lines,
        binary: false,
    })
}

/// Diff de um arquivo, sem abri-lo no editor.
pub fn file_diff(
    changes: &GitChanges,
    source: &DiffSource,
    file: &ChangedFile,
) -> Result<FileDiff, SourceError> {
    if file.kind == ChangeKind::Untracked {
        return untracked_diff(&changes.root.join(&file.path));
    }
    let range = match source {
        DiffSource::Worktree if changes.has_head => "HEAD".to_string(),
        DiffSource::Worktree => EMPTY_TREE.to_string(),
        DiffSource::Branch(base) => format!("{base}...HEAD"),
    };
    let mut args: Vec<&str> = DIFF_ARGS.to_vec();
    args.push(&range);
    args.push("--");
    if let Some(old) = &file.old_path {
        args.push(old);
    }
    args.push(&file.path);
    Ok(parse_unified(&git(&changes.root, &args)?))
}

#[cfg(test)]
mod tests {
    fn raw_fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/git")
            .join(name);
        String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
    }

    #[test]
    fn junta_name_status_e_numstat_com_renomeacao_e_binario() {
        let statuses = parse_name_status_z(&raw_fixture("name-status-z.bin"));
        let numstat = parse_numstat_z(&raw_fixture("numstat-z.bin"));
        // O binário (sem contagem) não entra na soma.
        assert_eq!(sum_numstat(&numstat), (4, 2));
        let files = merge_changes(statuses, &numstat);
        let resumo: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.kind.letter(),
                    f.path.as_str(),
                    f.added,
                    f.removed,
                    f.binary,
                )
            })
            .collect();
        assert_eq!(
            resumo,
            vec![
                ("M", "a.txt", Some(2), Some(1), false),
                ("A", "add.txt", Some(1), Some(0), false),
                ("D", "apagar.txt", Some(0), Some(1), false),
                ("A", "img.bin", None, None, true),
                ("R", "src/novo.txt", Some(1), Some(0), false),
            ]
        );
        assert_eq!(files[4].old_path.as_deref(), Some("velho.txt"));
        assert_eq!(files[4].name_and_dir(), ("novo.txt", "src"));
        assert_eq!(files[0].name_and_dir(), ("a.txt", ""));
    }

    #[test]
    fn interpreta_diff_unificado_com_numeros_de_linha() {
        let diff = parse_unified(&raw_fixture("diff-alterado.txt"));
        assert!(!diff.binary);
        let kinds: Vec<_> = diff.lines.iter().map(|l| l.kind).collect();
        use DiffLineKind::*;
        assert_eq!(
            kinds,
            vec![
                Hunk, Context, Removed, Added, Context, Context, Context, Context, Added
            ]
        );
        assert_eq!(diff.lines[2].text, "linha 2");
        assert_eq!((diff.lines[2].old, diff.lines[2].new), (Some(2), None));
        assert_eq!((diff.lines[3].old, diff.lines[3].new), (None, Some(2)));
        assert_eq!((diff.lines[8].old, diff.lines[8].new), (None, Some(7)));
        assert_eq!(diff.lines[8].text, "linha 7");
    }

    #[test]
    fn diff_de_renomeacao_comeca_no_trecho() {
        let diff = parse_unified(&raw_fixture("diff-renomeado.txt"));
        assert_eq!(diff.lines[0].kind, DiffLineKind::Hunk);
        assert_eq!(diff.lines[1].old, Some(5));
        assert_eq!(diff.lines.last().unwrap().new, Some(8));
    }

    #[test]
    fn diff_binario() {
        let diff = parse_unified(&raw_fixture("diff-binario.txt"));
        assert!(diff.binary);
        assert!(diff.lines.is_empty());
    }

    #[test]
    fn base_da_branch() {
        let mut s = GitStatus {
            branch: Some("feat/x".into()),
            upstream: Some("origin/feat/x".into()),
            ..Default::default()
        };
        assert_eq!(
            branch_base(&s, Some("origin/main")).as_deref(),
            Some("origin/main")
        );
        // Na própria branch padrão: o que falta enviar.
        s.branch = Some("main".into());
        s.upstream = Some("origin/main".into());
        assert_eq!(
            branch_base(&s, Some("origin/main")).as_deref(),
            Some("origin/main")
        );
        s.upstream = None;
        assert_eq!(branch_base(&s, Some("origin/main")), None);
        // Sem remoto padrão: cai no upstream.
        s.branch = Some("feat/y".into());
        s.upstream = Some("fork/feat/y".into());
        assert_eq!(branch_base(&s, None).as_deref(), Some("fork/feat/y"));
    }

    use super::super::*;
    use super::*;

    fn fixture(name: &str) -> GitStatus {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/git")
            .join(name);
        parse_status(&std::fs::read_to_string(path).unwrap())
    }

    #[test]
    fn repositorio_limpo_e_em_dia() {
        let s = fixture("status-limpo.txt");
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.head_short.as_deref(), Some("c6808ff"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (0, 0));
        assert!(!s.is_dirty());
        assert_eq!(
            s.describe(),
            "main → origin/main\n0 a enviar · 0 a puxar\nSem alterações locais"
        );
    }

    #[test]
    fn conta_staged_nao_staged_novos_e_renomeados() {
        let s = fixture("status-sujo.txt");
        assert_eq!((s.ahead, s.behind), (1, 0));
        // `2 RM`: renomeado no índice e alterado na árvore conta nos dois.
        assert_eq!(s.staged, 1);
        assert_eq!(s.unstaged, 2);
        assert_eq!(s.untracked, 1);
        assert_eq!(s.conflicts, 0);
        assert!(s.is_dirty());
    }

    #[test]
    fn branch_sem_upstream() {
        let s = fixture("status-sem-upstream.txt");
        assert_eq!(s.branch.as_deref(), Some("feat/sem-upstream"));
        assert_eq!(s.upstream, None);
        assert_eq!(
            s.describe(),
            "feat/sem-upstream (sem upstream)\nSem alterações locais"
        );
    }

    #[test]
    fn head_destacado_mostra_o_commit() {
        let s = fixture("status-detached.txt");
        assert_eq!(s.branch, None);
        assert_eq!(s.label(), "c6808ff");
        assert!(s.describe().starts_with("HEAD destacado em c6808ff"));
    }

    #[test]
    fn repositorio_sem_commits() {
        let s = fixture("status-inicial.txt");
        assert_eq!(s.head_short, None);
        assert_eq!(s.branch.as_deref(), Some("main"));
        // Upstream configurado mas ainda inexistente no remoto: sem `branch.ab`.
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (0, 0));
        assert_eq!(s.untracked, 1);
    }

    #[test]
    fn conta_conflitos() {
        let s = fixture("status-conflito.txt");
        assert_eq!(s.conflicts, 1);
        assert_eq!(s.staged, 3);
        assert_eq!(s.unstaged, 0);
        assert!(s.describe().contains("1 arquivo em conflito"));
    }

    #[test]
    fn aceita_fim_de_linha_crlf() {
        let s = parse_status("# branch.head main\r\n# branch.ab +2 -3\r\n? x\r\n");
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!((s.ahead, s.behind), (2, 3));
        assert_eq!(s.untracked, 1);
    }

    #[test]
    fn acha_git_dir_nas_pastas_acima_e_em_arquivo_gitdir() {
        let base = std::env::temp_dir().join(format!("prumo-git-{}", uuid::Uuid::new_v4()));
        let sub = base.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(find_git_dir(&sub), None);

        std::fs::create_dir_all(base.join(".git")).unwrap();
        assert_eq!(find_git_dir(&sub), Some(base.join(".git")));

        let modulo = base.join("a");
        std::fs::write(modulo.join(".git"), "gitdir: ../.git/modules/a\n").unwrap();
        assert_eq!(find_git_dir(&sub), Some(modulo.join("../.git/modules/a")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn change_kind_e_name_and_dir() {
        assert_eq!(ChangeKind::Modified.letter(), "M");
        assert_eq!(ChangeKind::Untracked.letter(), "U");
        assert_eq!(ChangeKind::Conflict.letter(), "!");
        assert_eq!(ChangeKind::Renamed.describe(), "Renomeado");

        let root_file = ChangedFile {
            path: "Cargo.toml".into(),
            old_path: None,
            kind: ChangeKind::Modified,
            added: Some(1),
            removed: Some(0),
            binary: false,
        };
        assert_eq!(root_file.name_and_dir(), ("Cargo.toml", ""));

        let nested = ChangedFile {
            path: "src/ui/app.rs".into(),
            ..root_file
        };
        assert_eq!(nested.name_and_dir(), ("app.rs", "src/ui"));
    }
}
