//! Isolamento por worktrees, validação de caminhos reais (incluindo junções/symlinks), montagem
//! da candidata combinada e revisão independente com invalidação por hash de conteúdo.
//!
//! Nunca descarta alterações prévias do usuário, nunca resolve conflito por sobrescrita e nunca
//! apaga worktrees automaticamente em caso de falha ou cancelamento.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};

use super::domain::{SessionKey, TaskId};

/// Serializa operações que alteram o diretório Git comum (`worktree add`).
pub(super) static GIT_COMMON_LOCK: Mutex<()> = Mutex::new(());

/// Retrato da base Git antes de iniciar escritores.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BaseSnapshot {
    pub repo_root: PathBuf,
    pub base_rev: String,
    pub dirty_files: Vec<String>,
}

/// Alteração verificada em um arquivo de uma worktree de executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChange {
    Write(Vec<u8>),
    Delete,
}

/// Conjunto de alterações coletado de um executor após validação de escopo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskChangeset {
    pub task: TaskId,
    pub session: SessionKey,
    pub worktree: PathBuf,
    pub changes: BTreeMap<String, FileChange>,
}

/// Resultado da montagem da candidata de integração.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateBuild {
    pub worktree: PathBuf,
    pub base_rev: String,
    pub content_hash: String,
    pub touched_files: Vec<String>,
}

/// Parecer de revisão independente vinculado ao hash exato da candidata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewVerdict {
    pub candidate_hash: String,
    pub reviewer: SessionKey,
    pub criteria: Vec<(String, bool, String)>,
    pub tests_passed: bool,
}

#[test]
fn parecer_incompleto_ou_de_outra_candidata_nao_conta_como_reprovacao() {
    let mut verdict = ReviewVerdict {
        candidate_hash: "abc".into(),
        reviewer: SessionKey(2),
        criteria: vec![],
        tests_passed: false,
    };
    let authors = BTreeSet::from([SessionKey(1)]);
    assert_eq!(verdict.first_review_outcome("abc", &authors), None);
    verdict.criteria.push(("teste".into(), true, "log".into()));
    assert_eq!(verdict.first_review_outcome("outro", &authors), None);
    assert_eq!(verdict.first_review_outcome("abc", &authors), Some(false));
    verdict.tests_passed = true;
    assert_eq!(verdict.first_review_outcome("abc", &authors), Some(true));
    verdict.reviewer = SessionKey(1);
    assert_eq!(verdict.first_review_outcome("abc", &authors), None);
}

impl ReviewVerdict {
    /// Um parecer incompleto, parcial ou sobre outra candidata não é uma reprovação.
    pub fn first_review_outcome(
        &self,
        hash: &str,
        implementers: &BTreeSet<SessionKey>,
    ) -> Option<bool> {
        if self.candidate_hash != hash
            || implementers.contains(&self.reviewer)
            || self.criteria.is_empty()
            || self.criteria.iter().any(|(_, _, ev)| ev.trim().is_empty())
        {
            return None;
        }
        Some(self.tests_passed && self.criteria.iter().all(|(_, ok, _)| *ok))
    }

    /// Verifica se o parecer é independente (revisor fora das sessões implementadoras), completo
    /// e ainda válido para o hash atual da candidata.
    pub fn validate(&self, current_hash: &str, implementers: &BTreeSet<SessionKey>) -> Result<()> {
        ensure!(
            !implementers.contains(&self.reviewer),
            "revisão precisa ocorrer em sessão independente sem histórico do implementador"
        );
        ensure!(
            self.candidate_hash == current_hash,
            "revisão invalidada: o conteúdo da candidata mudou após o parecer"
        );
        ensure!(
            !self.criteria.is_empty(),
            "revisão exige evidência por critério de aceite"
        );
        ensure!(
            self.criteria
                .iter()
                .all(|(_, ok, ev)| *ok && !ev.trim().is_empty()),
            "há critérios sem evidência ou reprovados na revisão"
        );
        ensure!(
            self.tests_passed,
            "os testes sobre a candidata atual não passaram"
        );
        Ok(())
    }
}

/// Caminho para mostrar ao usuário, sem o prefixo `\\?\` que o `canonicalize` põe.
pub fn display_path(path: &std::path::Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}").into();
    }
    s.strip_prefix(r"\\?\")
        .map_or_else(|| path.to_owned(), PathBuf::from)
}

/// Argumentos do Git como se digitam, para as mensagens de erro.
fn shown_args(args: &[&str]) -> String {
    args.iter()
        .map(|a| display_path(Path::new(a)).to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .current_dir(cwd)
        .output()
        .with_context(|| format!("falha ao executar git {}", shown_args(args)))?;
    ensure!(
        out.status.success(),
        "git {} falhou: {}",
        shown_args(args),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Fixa a revisão base e lista arquivos fora da base sem alterar nada na pasta original.
pub fn inspect_base(repo: &Path) -> Result<BaseSnapshot> {
    let repo_root = repo
        .canonicalize()
        .context("pasta do repositório indisponível")?;
    let base_rev = run_git(&repo_root, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let status = run_git(&repo_root, &["status", "--porcelain"])?;
    let dirty_files = status
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l[3.min(l.len())..].trim().to_string())
        .collect();
    Ok(BaseSnapshot {
        repo_root,
        base_rev,
        dirty_files,
    })
}

/// Valida que um caminho relativo ou absoluto permanece dentro da raiz permitida após resolver
/// componentes `..` e links/junções existentes.
pub fn ensure_inside_root(root: &Path, candidate: &Path) -> Result<PathBuf> {
    let canon_root = root.canonicalize().context("raiz inválida")?;
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canon_root.join(candidate)
    };
    // Rejeita `..` antes mesmo de tocar no disco.
    for comp in joined.components() {
        if matches!(comp, Component::ParentDir) {
            bail!(
                "caminho tenta escapar da raiz permitida: {}",
                candidate.display()
            );
        }
    }
    // Se o alvo (ou um ancestral existente) for symlink/junção, canoniza e verifica prefixo.
    let mut probe = joined.as_path();
    while !probe.exists() {
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent;
    }
    if probe.exists() {
        let canon_probe = probe.canonicalize()?;
        ensure!(
            canon_probe.starts_with(&canon_root),
            "caminho resolvido ({}) sai da raiz permitida ({})",
            canon_probe.display(),
            canon_root.display()
        );
    }
    Ok(joined)
}

/// Reserva caminhos por escritor e recusa sobreposições antes da execução.
#[derive(Default)]
pub struct PathReservations {
    owners: BTreeMap<String, TaskId>,
}

impl PathReservations {
    pub fn reserve(&mut self, task: TaskId, paths: &[String]) -> Result<()> {
        for raw in paths {
            let norm = normalize_rel(raw)?.to_lowercase();
            if let Some((_, &other)) = self.owners.iter().find(|(path, owner)| {
                **owner != task
                    && (path.as_str() == norm
                        || norm.starts_with(&format!("{path}/"))
                        || path.starts_with(&format!("{norm}/")))
            }) {
                bail!("caminho {norm} já reservado pela tarefa {other}");
            }
        }
        for raw in paths {
            let norm = normalize_rel(raw)?;
            self.owners.insert(norm.to_lowercase(), task);
        }
        Ok(())
    }
}

/// Cria uma worktree isolada a partir da revisão base aprovada (serializando o lock do Git).
pub fn create_worktree(repo: &Path, base_rev: &str, dest: &Path) -> Result<PathBuf> {
    let _guard = GIT_COMMON_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("lock git envenenado"))?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dest_str = dest.to_string_lossy().to_string();
    run_git(repo, &["worktree", "add", "--detach", &dest_str, base_rev])?;
    Ok(dest.canonicalize()?)
}

/// `git worktree move/remove` de uma pasta da orquestração. No Windows um processo com a pasta
/// como diretório atual (MCPs do hub sobem lá) faz o Git falhar com "Permission denied":
/// encerra-os antes e tenta de novo enquanto o sistema ainda não soltou a pasta.
pub(super) fn git_on_worktree(repo: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    crate::mcp_hub::release_dir(dir);
    let mut tries = 0;
    loop {
        match run_git(repo, args) {
            Ok(out) => return Ok(out),
            Err(e) if tries >= 10 || !dir.exists() => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
    }
}

/// Remove uma worktree criada pelo Prumo (tarefa ou candidata) e poda o registro dela no
/// repositório de origem. Worktree órfã (repositório apagado, `.git` quebrado) só tem a pasta
/// apagada. Nunca é chamada sobre a pasta do projeto: quem chama confere que o caminho está
/// dentro da pasta de dados do Prumo.
pub fn remove_worktree(worktree: &Path) -> Result<()> {
    let _guard = GIT_COMMON_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("lock git envenenado"))?;
    let common = run_git(
        worktree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()
    .map(|s| PathBuf::from(s.trim()));
    let repo_root = common
        .as_deref()
        .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
        .and_then(Path::parent)
        .filter(|root| root.canonicalize().ok() != worktree.canonicalize().ok());
    if let Some(root) = repo_root {
        let wt = worktree.to_string_lossy().to_string();
        if git_on_worktree(root, worktree, &["worktree", "remove", "--force", &wt]).is_ok() {
            let _ = run_git(root, &["worktree", "prune"]);
            return Ok(());
        }
    }
    if worktree.exists() {
        std::fs::remove_dir_all(worktree)
            .with_context(|| format!("não foi possível apagar {}", worktree.display()))?;
    }
    if let Some(root) = repo_root {
        let _ = run_git(root, &["worktree", "prune"]);
    }
    Ok(())
}

/// Coleta o diff real da worktree e valida que todos os arquivos alterados/criados/excluídos
/// respeitam o escopo reservado.
pub fn collect_changeset(
    task: TaskId,
    session: SessionKey,
    worktree: &Path,
    base_rev: &str,
    allowed_prefixes: &[String],
) -> Result<TaskChangeset> {
    let cs = read_changes(task, session, worktree, base_rev)?;
    validate_scope(&cs, allowed_prefixes)?;
    Ok(cs)
}

pub(super) fn read_changes(
    task: TaskId,
    session: SessionKey,
    worktree: &Path,
    base_rev: &str,
) -> Result<TaskChangeset> {
    ensure!(worktree.is_dir(), "worktree da tarefa {task} ausente");
    // Compara com a revisão base, não só com o índice: o que o executor commitou dentro da
    // própria worktree também entra (o `status` sozinho via zero mudanças nesse caso).
    let tracked = run_git(
        worktree,
        &["diff", "--no-renames", "--name-only", "-z", base_rev],
    )?;
    let untracked = run_git(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let mut changes = BTreeMap::new();
    for raw in tracked
        .split('\0')
        .chain(untracked.split('\0'))
        .filter(|s| !s.is_empty())
    {
        let norm = normalize_rel(raw)?;
        let full = ensure_inside_root(worktree, Path::new(&norm))?;
        if full.exists() {
            let bytes = std::fs::read(&full)?;
            changes.insert(norm, FileChange::Write(bytes));
        } else {
            changes.insert(norm, FileChange::Delete);
        }
    }

    Ok(TaskChangeset {
        task,
        session,
        worktree: worktree.to_path_buf(),
        changes,
    })
}

pub(super) fn validate_scope(cs: &TaskChangeset, allowed_prefixes: &[String]) -> Result<()> {
    let task = cs.task;
    let allowed: Vec<String> = allowed_prefixes
        .iter()
        .map(|p| normalize_rel(p))
        .collect::<Result<_>>()?;

    for name in cs.changes.keys() {
        let norm = normalize_rel(name)?;
        ensure!(&norm == name, "caminho não canônico");
        let permitted = allowed
            .iter()
            .any(|prefix| norm == *prefix || norm.starts_with(&format!("{prefix}/")));
        ensure!(
            permitted,
            "alteração fora do escopo autorizado da tarefa {task}: {norm}"
        );
    }
    Ok(())
}

/// Monta uma candidata em worktree de integração separada na ordem das dependências.
/// Bloqueia qualquer sobreposição/conflito sem sobrescrever e mantém origens intactas.
pub fn assemble_candidate(
    repo: &Path,
    base_rev: &str,
    candidate_dest: &Path,
    changesets: &[TaskChangeset],
) -> Result<CandidateBuild> {
    let mut seen: BTreeMap<String, TaskId> = BTreeMap::new();
    for cs in changesets {
        for path in cs.changes.keys() {
            if let Some(&prev) = seen.get(path) {
                bail!(
                    "conflito de sobreposição no arquivo {path} entre {prev} e {}; integração automática bloqueada",
                    cs.task
                );
            }
            seen.insert(path.clone(), cs.task);
        }
    }

    let wt = create_worktree(repo, base_rev, candidate_dest)?;
    let mut touched = Vec::new();
    for cs in changesets {
        for (rel, change) in &cs.changes {
            let full = ensure_inside_root(&wt, Path::new(rel))?;
            match change {
                FileChange::Write(bytes) => {
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&full, bytes)?;
                }
                FileChange::Delete => {
                    if full.exists() {
                        std::fs::remove_file(&full)?;
                    }
                }
            }
            touched.push(rel.clone());
        }
    }
    touched.sort();

    Ok(CandidateBuild {
        worktree: wt,
        base_rev: base_rev.to_string(),
        content_hash: changes_hash(base_rev, changesets),
        touched_files: touched,
    })
}

fn changes_hash(base: &str, sets: &[TaskChangeset]) -> String {
    let sorted: BTreeMap<_, _> = sets.iter().flat_map(|cs| cs.changes.iter()).collect();
    let mut data = base.as_bytes().to_vec();
    for (name, change) in sorted {
        data.extend_from_slice(&name.len().to_le_bytes());
        data.extend_from_slice(name.as_bytes());
        match change {
            FileChange::Delete => data.push(b'D'),
            FileChange::Write(bytes) => {
                data.push(b'W');
                data.extend_from_slice(&bytes.len().to_le_bytes());
                data.extend_from_slice(bytes);
            }
        }
    }
    fnv1a_128_hex(&data)
}

impl CandidateBuild {
    pub fn verify(&self) -> Result<()> {
        let current = collect_changeset(
            TaskId(0),
            SessionKey(0),
            &self.worktree,
            &self.base_rev,
            &self.touched_files,
        )?;
        ensure!(
            changes_hash(&self.base_rev, &[current]) == self.content_hash,
            "O conteúdo da candidata mudou. Monte e revise novamente."
        );
        Ok(())
    }
}

pub(super) fn normalize_rel(raw: &str) -> Result<String> {
    let clean = raw.replace('\\', "/");
    let trimmed = clean.trim_start_matches("./").trim_end_matches('/');
    ensure!(
        !trimmed.is_empty()
            && !trimmed.starts_with('/')
            && !trimmed.contains(':')
            && trimmed.split('/').all(|p| !p.is_empty()
                && !p.ends_with(['.', ' '])
                && !p.eq_ignore_ascii_case(".git")
                && !p.chars().any(char::is_control)),
        "caminho relativo inválido: {raw}"
    );
    Ok(trimmed.to_string())
}

fn fnv1a_128_hex(data: &[u8]) -> String {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut h = OFFSET;
    for &b in data {
        h ^= u128::from(b);
        h = h.wrapping_mul(PRIME);
    }
    format!("{h:032x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_repo(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("prumo {label} ação-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} falhou");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "teste@exemplo.local"]);
        git(&["config", "user.name", "Teste"]);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/base.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "base"]);
        dir
    }

    #[test]
    fn coleta_inclui_o_que_o_executor_commitou_na_propria_worktree() {
        let repo = init_temp_repo("wt-commit");
        let base = inspect_base(&repo).unwrap();
        let dest = repo
            .parent()
            .unwrap()
            .join(format!("wt-commit-{}", uuid::Uuid::new_v4()));
        let wt = create_worktree(&repo, &base.base_rev, &dest).unwrap();
        std::fs::write(wt.join("src/commitado.txt"), "feito").unwrap();
        std::fs::remove_file(wt.join("src/base.txt")).unwrap();
        run_git(&wt, &["add", "-A"]).unwrap();
        run_git(
            &wt,
            &[
                "-c",
                "user.email=t@exemplo.local",
                "-c",
                "user.name=T",
                "commit",
                "-q",
                "-m",
                "executor",
            ],
        )
        .unwrap();
        std::fs::write(wt.join("solto.txt"), "sem commit").unwrap();

        assert!(collect_changeset(TaskId(1), SessionKey(2), &wt, &base.base_rev, &[]).is_err());
        let cs = collect_changeset(
            TaskId(1),
            SessionKey(2),
            &wt,
            &base.base_rev,
            &["src".into(), "solto.txt".into()],
        )
        .unwrap();
        let paths: Vec<&str> = cs.changes.keys().map(String::as_str).collect();
        assert_eq!(
            paths,
            vec!["solto.txt", "src/base.txt", "src/commitado.txt"]
        );
        assert_eq!(cs.changes["src/base.txt"], FileChange::Delete);
        remove_worktree(&wt).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn remover_worktree_apaga_a_pasta_e_o_registro_no_repositorio() {
        let repo = init_temp_repo("wt-rm");
        let base = inspect_base(&repo).unwrap();
        let dest = repo
            .parent()
            .unwrap()
            .join(format!("wt-rm-{}", uuid::Uuid::new_v4()));
        let wt = create_worktree(&base.repo_root, &base.base_rev, &dest).unwrap();
        std::fs::write(wt.join("novo.txt"), "sujo").unwrap();
        remove_worktree(&wt).unwrap();
        assert!(!wt.exists());
        let list = run_git(&repo, &["worktree", "list", "--porcelain"]).unwrap();
        assert_eq!(list.matches("worktree ").count(), 1, "{list}");
        assert!(repo.join("src/base.txt").exists(), "repositório intacto");

        // Órfã (sem repositório válido): só a pasta sai.
        let orfa = repo
            .parent()
            .unwrap()
            .join(format!("wt-orfa-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&orfa).unwrap();
        std::fs::write(orfa.join(".git"), "gitdir: C:/nao/existe").unwrap();
        remove_worktree(&orfa).unwrap();
        assert!(!orfa.exists());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn combina_alteracoes_disjuntas_bloqueia_conflito_e_invalida_revisao() {
        let repo = init_temp_repo("wt-ok");
        let base = inspect_base(&repo).unwrap();
        assert!(base.dirty_files.is_empty());

        // Base suja é relatada sem descartar.
        std::fs::write(repo.join("sujo.txt"), "local").unwrap();
        assert_eq!(inspect_base(&repo).unwrap().dirty_files, vec!["sujo.txt"]);

        let wt1_path = repo
            .parent()
            .unwrap()
            .join(format!("wt1-{}", uuid::Uuid::new_v4()));
        let wt2_path = repo
            .parent()
            .unwrap()
            .join(format!("wt2-{}", uuid::Uuid::new_v4()));
        let cand_path = repo
            .parent()
            .unwrap()
            .join(format!("cand-{}", uuid::Uuid::new_v4()));
        let cand2_path = repo
            .parent()
            .unwrap()
            .join(format!("cand2-{}", uuid::Uuid::new_v4()));

        let wt1 = create_worktree(&repo, &base.base_rev, &wt1_path).unwrap();
        let wt2 = create_worktree(&repo, &base.base_rev, &wt2_path).unwrap();

        std::fs::write(wt1.join("src/a.txt"), "emitido").unwrap();
        std::fs::write(wt2.join("src/b.txt"), "preferencias").unwrap();

        // Violação de escopo bloqueia coleta.
        assert!(
            collect_changeset(
                TaskId(1),
                SessionKey(1),
                &wt1,
                &base.base_rev,
                &["src/b.txt".into()]
            )
            .is_err()
        );

        let cs1 = collect_changeset(
            TaskId(1),
            SessionKey(1),
            &wt1,
            &base.base_rev,
            &["src/a.txt".into()],
        )
        .unwrap();
        let cs2 = collect_changeset(
            TaskId(2),
            SessionKey(2),
            &wt2,
            &base.base_rev,
            &["src/b.txt".into()],
        )
        .unwrap();

        let cand = assemble_candidate(
            &repo,
            &base.base_rev,
            &cand_path,
            &[cs1.clone(), cs2.clone()],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(cand.worktree.join("src/a.txt")).unwrap(),
            "emitido"
        );
        assert_eq!(
            std::fs::read_to_string(cand.worktree.join("src/b.txt")).unwrap(),
            "preferencias"
        );
        cand.verify().unwrap();
        std::fs::write(cand.worktree.join("src/a.txt"), "alterado").unwrap();
        assert!(cand.verify().is_err());
        // Pasta original permanece intacta.
        assert!(!repo.join("src/a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(repo.join("sujo.txt")).unwrap(),
            "local"
        );

        // Conflito no mesmo arquivo bloqueia integração automática.
        std::fs::write(wt2.join("src/a.txt"), "conflito").unwrap();
        let cs2_conflict = collect_changeset(
            TaskId(2),
            SessionKey(2),
            &wt2,
            &base.base_rev,
            &["src/a.txt".into(), "src/b.txt".into()],
        )
        .unwrap();
        assert!(
            assemble_candidate(&repo, &base.base_rev, &cand2_path, &[cs1, cs2_conflict]).is_err()
        );

        // Revisão independente e invalidação ao mudar conteúdo.
        let implementers: BTreeSet<SessionKey> =
            [SessionKey(1), SessionKey(2)].into_iter().collect();
        let bad_reviewer = ReviewVerdict {
            candidate_hash: cand.content_hash.clone(),
            reviewer: SessionKey(1),
            criteria: vec![("c1".into(), true, "ok".into())],
            tests_passed: true,
        };
        assert!(
            bad_reviewer
                .validate(&cand.content_hash, &implementers)
                .is_err()
        );

        let good_review = ReviewVerdict {
            candidate_hash: cand.content_hash.clone(),
            reviewer: SessionKey(9),
            criteria: vec![("c1".into(), true, "cargo test passou".into())],
            tests_passed: true,
        };
        assert!(
            good_review
                .validate(&cand.content_hash, &implementers)
                .is_ok()
        );
        assert!(good_review.validate("outro-hash", &implementers).is_err());

        // Caminho escapando da raiz é bloqueado.
        assert!(ensure_inside_root(&repo, Path::new("../fora.txt")).is_err());

        let _ = std::fs::remove_dir_all(wt1);
        let _ = std::fs::remove_dir_all(wt2);
        let _ = std::fs::remove_dir_all(cand.worktree);
        let _ = std::fs::remove_dir_all(cand2_path);
        let _ = std::fs::remove_dir_all(repo);
    }
}
