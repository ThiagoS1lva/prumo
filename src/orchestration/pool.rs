//! Worktrees exclusivas por turno de uso, com entrega independente da pasta reciclada.
use super::{
    domain::{SessionKey, TaskId},
    workspace::{self, BaseSnapshot, FileChange, TaskChangeset, run_git},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Manifest {
    base: String,
    task: TaskId,
    session: SessionKey,
    scope: Vec<String>,
    files: BTreeMap<String, Option<usize>>,
}

// Cabeçalho JSON seguido dos bytes originais, inclusive binários, e SHA-256 do conjunto.
fn save(
    base: &BaseSnapshot,
    path: &Path,
    task: TaskId,
    session: SessionKey,
    scope: &[String],
    artifact: &Path,
) -> Result<()> {
    let dir = artifact.parent().context("diretório do artefato ausente")?;
    check_owner(base, dir, path)?;
    let cs = workspace::read_changes(task, session, path, &base.base_rev)?;
    let files = cs
        .changes
        .iter()
        .map(|(name, c)| {
            (
                name.clone(),
                match c {
                    FileChange::Write(bytes) => Some(bytes.len()),
                    FileChange::Delete => None,
                },
            )
        })
        .collect();
    let mut bytes = serde_json::to_vec(&Manifest {
        base: base.base_rev.clone(),
        task,
        session,
        scope: scope.to_vec(),
        files,
    })?;
    bytes.push(b'\n');
    for change in cs.changes.values() {
        if let FileChange::Write(data) = change {
            bytes.extend(data)
        }
    }

    let hash = Sha256::digest(&bytes);
    bytes.extend_from_slice(&hash);
    let tmp = artifact.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    ensure!(!artifact.exists(), "artefato já existe");
    fs::rename(tmp, artifact)?;
    ensure!(
        decode(artifact, base)?.1.changes == cs.changes,
        "não foi possível confirmar a cópia"
    );
    Ok(())
}

fn decode(file: &Path, base: &BaseSnapshot) -> Result<(Vec<String>, TaskChangeset)> {
    let bytes =
        fs::read(file).with_context(|| format!("artefato indisponível: {}", file.display()))?;
    let (payload, hash) = bytes.split_at(bytes.len().saturating_sub(32));
    ensure!(Sha256::digest(payload)[..] == *hash, "artefato corrompido");
    let end = payload
        .iter()
        .position(|&x| x == b'\n')
        .context("sem manifesto")?;
    let m: Manifest = serde_json::from_slice(&payload[..end])?;
    ensure!(m.base == base.base_rev, "base divergente");
    let mut data = &payload[end + 1..];
    let mut changes = BTreeMap::new();
    for (name, len) in m.files {
        ensure!(workspace::normalize_rel(&name)? == name, "caminho inválido");
        let change = if let Some(n) = len {
            let (part, rest) = data.split_at_checked(n).context("artefato incompleto")?;
            data = rest;
            FileChange::Write(part.to_vec())
        } else {
            FileChange::Delete
        };
        changes.insert(name, change);
    }
    ensure!(data.is_empty(), "dados excedentes");
    Ok((
        m.scope,
        TaskChangeset {
            task: m.task,
            session: m.session,
            worktree: file.into(),
            changes,
        },
    ))
}

pub fn load(
    file: &Path,
    base: &BaseSnapshot,
    task: TaskId,
    session: SessionKey,
    scope: &[String],
) -> Result<TaskChangeset> {
    let (saved, cs) = decode(file, base)?;
    ensure!(
        cs.task == task && cs.session == session && saved == scope,
        "artefato de outra tentativa ou escopo"
    );
    workspace::validate_scope(&cs, scope)?;
    Ok(cs)
}

/// Uma queda pode ocorrer depois de confirmar a tarefa no diário e antes da cópia.
pub fn load_for_delivery(
    file: &Path,
    base: &BaseSnapshot,
    task: TaskId,
    session: SessionKey,
    scope: &[String],
) -> Result<TaskChangeset> {
    if file.try_exists()? {
        return load(file, base, task, session, scope);
    }
    let dir = file.parent().context("pasta da execução ausente")?;
    let source = dir.join(session.to_string());
    check_owner(base, dir, &source)?;
    workspace::collect_changeset(task, session, &source, &base.base_rev, scope)
}

fn check_owner(base: &BaseSnapshot, dir: &Path, path: &Path) -> Result<()> {
    let canon = path.canonicalize()?;
    ensure!(
        canon.parent() == Some(dir.canonicalize()?.as_path()) && canon.join(".git").is_file(),
        "pasta fora do pool"
    );
    let git = |p: &Path| -> Result<PathBuf> {
        Ok(PathBuf::from(
            run_git(
                p,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )?
            .trim(),
        )
        .canonicalize()?)
    };
    ensure!(
        git(&canon)? == git(&base.repo_root)? && canon != base.repo_root,
        "repositório incorreto"
    );
    let top =
        PathBuf::from(run_git(&canon, &["rev-parse", "--show-toplevel"])?.trim()).canonicalize()?;
    ensure!(
        top == canon && run_git(&canon, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim() == "HEAD",
        "worktree não está destacada"
    );
    Ok(())
}

fn relocate(base: &BaseSnapshot, path: &Path, dest: &Path) -> Result<PathBuf> {
    ensure!(!dest.try_exists()?, "destino da worktree ocupado");
    let _guard = workspace::GIT_COMMON_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("lock Git"))?;
    workspace::git_on_worktree(
        &base.repo_root,
        path,
        &[
            "worktree",
            "move",
            &path.to_string_lossy(),
            &dest.to_string_lossy(),
        ],
    )?;
    Ok(dest.canonicalize()?)
}

fn pristine(base: &BaseSnapshot, path: &Path) -> Result<()> {
    ensure!(
        run_git(path, &["rev-parse", "HEAD"])?.trim() == base.base_rev
            && run_git(
                path,
                &[
                    "status",
                    "--porcelain",
                    "--ignored",
                    "--untracked-files=all"
                ]
            )?
            .is_empty(),
        "a worktree não voltou à base"
    );
    Ok(())
}

fn checkout(
    base: &BaseSnapshot,
    dir: &Path,
    idle: Option<PathBuf>,
    session: SessionKey,
) -> Result<PathBuf> {
    let dest = dir.join(session.to_string());
    if let Some(old) = idle {
        check_owner(base, dir, &old)?;
        pristine(base, &old)?;
        relocate(base, &old, &dest)
    } else {
        workspace::create_worktree(&base.repo_root, &base.base_rev, &dest)
    }
}

fn park_ignored(path: &Path, dir: &Path, session: SessionKey) -> Result<()> {
    let ignored = run_git(
        path,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )?;
    let park = dir.join(format!("ignored-{session}"));
    for name in ignored.split('\0').filter(|s| !s.is_empty()) {
        let rel = workspace::normalize_rel(name)?;
        let source = workspace::ensure_inside_root(path, Path::new(&rel))?;
        let target = workspace::ensure_inside_root(dir, &park.join(&rel))?;
        ensure!(!target.try_exists()?, "destino de recuperação ocupado");
        fs::create_dir_all(target.parent().context("sem pasta de recuperação")?)?;
        fs::rename(source, target)?;
    }
    Ok(())
}

fn recycle(base: &BaseSnapshot, dir: &Path, path: &Path, artifact: &Path) -> Result<PathBuf> {
    check_owner(base, dir, path)?;
    let (scope, cs) = decode(artifact, base)?;
    ensure!(
        path.file_name() == Some(std::ffi::OsStr::new(&cs.session.to_string())),
        "sessão divergente"
    );
    ensure!(
        workspace::read_changes(cs.task, cs.session, path, &base.base_rev)?.changes == cs.changes,
        "mudança após a captura"
    );
    // Não redireciona uma sessão antiga para os arquivos do próximo executor.
    let idle = relocate(
        base,
        path,
        &dir.join(format!(
            "idle-{}-{}",
            usize::from(!scope.is_empty()),
            cs.session
        )),
    )?;
    ensure!(
        workspace::read_changes(cs.task, cs.session, &idle, &base.base_rev)?.changes == cs.changes,
        "mudança durante o fechamento"
    );
    // Ignorados nunca entram na entrega. Move-os para fora da vaga sem apagá-los.
    park_ignored(&idle, dir, cs.session)?;
    // Preserva commits locais antes de voltar à revisão congelada.
    let head = run_git(&idle, &["rev-parse", "HEAD"])?;
    if head.trim() != base.base_rev {
        run_git(
            &idle,
            &[
                "update-ref",
                &format!("refs/prumo/{}", uuid::Uuid::new_v4()),
                head.trim(),
            ],
        )?;
    }
    // O índice pode ter uma versão diferente da árvore de trabalho. Preserva-a também.
    if !run_git(&idle, &["diff", "--cached", "--name-only", "-z"])?.is_empty() {
        let tree = run_git(&idle, &["write-tree"])?;
        run_git(
            &idle,
            &[
                "update-ref",
                &format!("refs/prumo/{}", uuid::Uuid::new_v4()),
                tree.trim(),
            ],
        )?;
    }
    check_owner(base, dir, &idle)?;
    // Reposiciona o índice sem descartar arquivos que apareceram após a cópia.
    run_git(&idle, &["reset", "--mixed", &base.base_rev])?;
    let current = workspace::read_changes(cs.task, cs.session, &idle, &base.base_rev)?;
    ensure!(
        current.changes == cs.changes,
        "a worktree mudou durante a reciclagem"
    );
    if !run_git(&idle, &["diff", "--name-only", "-z"])?.is_empty() {
        run_git(&idle, &["restore", "--worktree", "--", "."])?;
    }
    for name in run_git(&idle, &["ls-files", "--others", "--exclude-standard", "-z"])?
        .split('\0')
        .filter(|s| !s.is_empty())
    {
        let full = workspace::ensure_inside_root(&idle, Path::new(name))?;
        ensure!(
            matches!(cs.changes.get(name),Some(FileChange::Write(data)) if fs::read(&full).ok().as_ref()==Some(data)),
            "arquivo sem cópia: {name}"
        );
        fs::remove_file(full)?;
    }
    pristine(base, &idle)?;
    Ok(idle)
}

/// Nunca descarta uma candidata alterada, publicada, com itens ignorados ou de outro projeto.
pub fn retire_candidate(
    base: &BaseSnapshot,
    dir: &Path,
    old: &workspace::CandidateBuild,
) -> Result<()> {
    let path = &old.worktree;
    check_owner(base, dir, path)?;
    ensure!(
        old.base_rev == base.base_rev
            && run_git(path, &["rev-parse", "HEAD"])?.trim() == base.base_rev,
        "commit diferente"
    );
    ensure!(
        run_git(
            path,
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z"
            ]
        )?
        .is_empty(),
        "arquivos ignorados"
    );
    ensure!(
        run_git(path, &["diff", "--cached", "--name-only", "-z"])?.is_empty(),
        "índice alterado"
    );
    old.verify()?;
    // Mover falha se houver bloqueio do Git. Confere de novo no endereço reservado.
    let retired = relocate(
        base,
        path,
        &dir.join(format!("retired-{}", uuid::Uuid::new_v4())),
    )?;
    let moved = workspace::CandidateBuild {
        worktree: retired.clone(),
        ..old.clone()
    };
    moved.verify()?;
    let path = &retired;
    let current = workspace::collect_changeset(
        TaskId(0),
        SessionKey(0),
        path,
        &base.base_rev,
        &old.touched_files,
    )?;
    for (name, change) in &current.changes {
        let full = workspace::ensure_inside_root(path, Path::new(name))?;
        if let FileChange::Write(bytes) = change {
            ensure!(
                &fs::read(&full)? == bytes,
                "arquivo mudou durante a limpeza"
            );
        }
        if run_git(path, &["--literal-pathspecs", "ls-files", "-z", "--", name])?.is_empty() {
            fs::remove_file(full)?;
        } else {
            run_git(
                path,
                &["--literal-pathspecs", "restore", "--worktree", "--", name],
            )?;
        }
    }
    pristine(base, path)?;
    let _guard = workspace::GIT_COMMON_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("lock Git"))?;
    workspace::git_on_worktree(
        &base.repo_root,
        path,
        &["worktree", "remove", &path.to_string_lossy()],
    )?;
    Ok(())
}

mod slots;
pub use slots::Options;
pub(super) use slots::{Lease, Pool};
#[cfg(test)]
mod tests;
