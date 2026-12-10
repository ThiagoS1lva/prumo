//! Inventário e operações locais de worktrees pelo Git.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::projects::{is_within, norm};
use crate::sources::{SourceError, probe};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub main: bool,
    pub locked: bool,
    pub missing: bool,
    pub git_link: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inventory {
    pub common: PathBuf,
    pub trees: Vec<Worktree>,
}

impl Inventory {
    pub(crate) fn find_checkout(&self, path: &Path) -> Option<&Worktree> {
        let key = norm(path);
        let mut available = self.trees.iter().filter(|tree| !tree.missing);
        if let Some(tree) = available.clone().find(|tree| norm(&tree.path) == key) {
            return Some(tree);
        }
        // O Git pode listar a mesma pasta por um caminho diferente, como numa junção do Windows.
        let canonical = path.canonicalize().ok()?;
        available.find(|tree| tree.path.canonicalize().is_ok_and(|path| path == canonical))
    }
}

fn run(root: &Path, args: &[&str]) -> Result<String, SourceError> {
    let args: Vec<_> = ["--no-optional-locks"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let result = probe::run_with(
        "git",
        &args,
        root,
        &[],
        Duration::from_secs(30),
        probe::OnTimeout::KillTree,
    )
    .map_err(|err| err.into_source_error("git"))?;
    if result.success {
        Ok(result.stdout)
    } else {
        Err(SourceError::new(if result.stderr.trim().is_empty() {
            format!("git: {:?}", result.code)
        } else {
            result.stderr.trim().to_owned()
        }))
    }
}

fn common_dir(root: &Path) -> Result<PathBuf, SourceError> {
    let path = run(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(PathBuf::from(path.trim_end_matches(['\r', '\n'])))
}

pub(crate) fn read_git_link(path: &Path) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(path.join(".git"))
        .ok()?
        .take(8193)
        .read_to_end(&mut data)
        .ok()?;
    (data.starts_with(b"gitdir: ") && data.len() <= 8192).then_some(data)
}

fn parse(input: &str) -> Vec<Worktree> {
    input
        .split("\0\0")
        .enumerate()
        .filter_map(|(index, record)| {
            let mut fields = record.split('\0');
            let path = PathBuf::from(fields.next()?.strip_prefix("worktree ")?);
            let mut row = Worktree {
                path,
                branch: None,
                main: index == 0,
                locked: false,
                missing: false,
                git_link: None,
            };
            for field in fields {
                let (name, value) = field.split_once(' ').unwrap_or((field, ""));
                match name {
                    "branch" => {
                        row.branch = Some(
                            value
                                .strip_prefix("refs/heads/")
                                .unwrap_or(value)
                                .to_owned(),
                        )
                    }
                    "locked" => row.locked = true,
                    "prunable" | "bare" => row.missing = true,
                    _ => {}
                }
            }
            Some(row)
        })
        .collect()
}

pub(crate) fn inventory(root: &Path) -> Result<Inventory, SourceError> {
    let common = common_dir(root)?;
    let mut trees = parse(&run(root, &["worktree", "list", "--porcelain", "-z"])?);
    for tree in &mut trees {
        if !tree.missing {
            tree.missing = !tree.path.is_dir()
                || !common_dir(&tree.path).is_ok_and(|dir| norm(&dir) == norm(&common));
            if !tree.missing && !tree.main {
                tree.git_link = read_git_link(&tree.path);
                tree.missing = tree.git_link.is_none();
            }
        }
    }
    Ok(Inventory { common, trees })
}

pub(crate) fn create(
    root: &Path,
    branch: &str,
    base: &str,
    path: &Path,
) -> Result<(), SourceError> {
    let list = inventory(root)?;
    let path_text = path
        .to_str()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| SourceError::new("Invalid absolute path"))?;
    let parent = path
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(|| SourceError::new("Destination parent does not exist"))?;
    let filename = path
        .file_name()
        .ok_or_else(|| SourceError::new("Invalid destination"))?;
    let destination = norm(&parent.join(filename));
    if path.symlink_metadata().is_ok()
        || list.trees.iter().any(|tree| {
            let existing = tree
                .path
                .canonicalize()
                .unwrap_or_else(|_| tree.path.clone());
            is_within(&destination, &norm(&existing))
        })
    {
        return Err(SourceError::new(
            "Destination already exists or is inside a worktree",
        ));
    }
    if branch.is_empty() || branch.starts_with('-') || branch == "HEAD" {
        return Err(SourceError::new("Invalid branch name"));
    }
    run(root, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    let commit = run(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    run(
        root,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            "--",
            path_text,
            commit.trim(),
        ],
    )?;
    Ok(())
}

/// `status --ignored` é necessário porque a remoção normal do Git apaga ignorados.
pub(crate) fn removal_check(
    root: &Path,
    tree: &Worktree,
    common: &Path,
) -> Result<(), SourceError> {
    if tree.main || tree.locked || tree.missing || norm(&common_dir(&tree.path)?) != norm(common) {
        return Err(SourceError::new("Worktree cannot be removed"));
    }
    let status = run(
        &tree.path,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ],
    )?;
    let index = run(&tree.path, &["ls-files", "--stage", "-z"])?;
    if !status.is_empty() || index.split('\0').any(|line| line.starts_with("160000 ")) {
        return Err(SourceError::new(
            "Worktree has changes, local files or submodules",
        ));
    }
    if norm(&common_dir(root)?) != norm(common) {
        return Err(SourceError::new("Repository changed"));
    }
    Ok(())
}

pub(crate) fn remove(root: &Path, expected: &Worktree, common: &Path) -> Result<(), SourceError> {
    let list = inventory(root)?;
    let tree = list
        .trees
        .iter()
        .find(|tree| {
            norm(&tree.path) == norm(&expected.path)
                && tree.branch == expected.branch
                && tree.git_link == expected.git_link
        })
        .ok_or_else(|| SourceError::new("Worktree changed; review the inventory again"))?;
    removal_check(root, tree, common)?;
    let path = tree
        .path
        .to_str()
        .ok_or_else(|| SourceError::new("Invalid path"))?;
    run(root, &["worktree", "remove", "--", path])?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_repository(base: &Path) -> PathBuf {
    let root = base.join("projeto");
    std::fs::create_dir_all(&root).unwrap();
    run(&root, &["init", "-q"]).unwrap();
    std::fs::write(root.join(".gitignore"), "ignorado.txt\n").unwrap();
    run(&root, &["add", ".gitignore"]).unwrap();
    run(
        &root,
        &[
            "-c",
            "user.name=Prumo",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "início",
        ],
    )
    .unwrap();
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconhece_worktrees_e_preserva_arquivos_e_branch() {
        let base = std::env::temp_dir().join(format!("prumo-worktrees-{}", uuid::Uuid::new_v4()));
        let root = test_repository(&base);
        let linked = base.join("tarefa com acento ção");
        assert!(create(&root, "tarefa/invalida", "ref-inexistente", &linked).is_err());
        assert!(create(&root, "tarefa/interna", "HEAD", &root.join("interna")).is_err());
        create(&root, "tarefa/exemplo", "HEAD", &linked).unwrap();
        assert!(create(&root, "tarefa/exemplo", "HEAD", &base.join("outra")).is_err());
        assert!(create(&root, "tarefa/ocupada", "HEAD", &linked).is_err());
        let list = inventory(&root).unwrap();
        assert_eq!(list.trees.len(), 2);
        assert_eq!(
            norm(&list.common),
            norm(&inventory(&linked).unwrap().common)
        );
        let tree = &list.trees[1];
        assert!(!tree.missing);
        assert_eq!(tree.branch.as_deref(), Some("tarefa/exemplo"));
        assert!(remove(&root, &list.trees[0], &list.common).is_err());
        let ignored = linked.join("ignorado.txt");
        std::fs::write(&ignored, "preservar").unwrap();
        assert!(remove(&root, tree, &list.common).is_err());
        assert!(ignored.exists());
        std::fs::remove_file(ignored).unwrap();
        let local = linked.join("local.txt");
        std::fs::write(&local, "preservar").unwrap();
        assert!(remove(&root, tree, &list.common).is_err());
        assert!(local.exists());
        std::fs::remove_file(local).unwrap();
        remove(&root, tree, &list.common).unwrap();
        assert!(!linked.exists());
        run(
            &root,
            &["show-ref", "--verify", "refs/heads/tarefa/exemplo"],
        )
        .unwrap();
        assert_eq!(inventory(&root).unwrap().trees.len(), 1);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn interpreta_estado_destacado_bloqueado_e_ausente() {
        let rows = parse(
            "worktree C:/repo\0HEAD 123\0branch refs/heads/main\0\0worktree C:/outra\0HEAD 123\0detached\0locked motivo\0prunable motivo\0\0",
        );
        assert!(rows[0].main);
        assert_eq!(rows[0].branch.as_deref(), Some("main"));
        assert!(!rows[1].main && rows[1].locked && rows[1].missing);
        assert_eq!(rows[1].branch, None);
    }
}
