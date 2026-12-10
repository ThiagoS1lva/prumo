//! Estado do Git local de cada projeto: branch, upstream, commits à frente/atrás e alterações.
//!
//! Tudo vem do binário `git` (`git status --porcelain=v2 --branch`), sem rede e sem pegar a trava
//! do índice (`--no-optional-locks`), para não brigar com o agente que está mexendo no repositório.
//! O formato porcelain v2 é estável e não é traduzido, ao contrário das mensagens de erro do `git`.

mod diff;
mod push;
mod sync;
#[cfg(test)]
pub(crate) mod worktrees;
pub use push::{PushOutcome, PushRequest, PushTarget, push};
pub use sync::{RemoteReview, pull_reviewed, push_reviewed, refresh_remote};

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{SourceError, probe};
use crate::i18n::Language;

#[cfg(test)]
pub use diff::DiffLine;
pub use diff::{DiffLineKind, FileDiff, file_diff};

/// Estado de um repositório, como o `git status` vê.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// Branch em checkout; `None` com o HEAD destacado.
    pub branch: Option<String>,
    /// Commit do HEAD encurtado (7 caracteres); `None` num repositório sem commits.
    pub head_short: Option<String>,
    pub head_oid: Option<String>,
    /// Upstream configurado (ex.: `origin/main`).
    pub upstream: Option<String>,
    pub default_branch: Option<String>,
    pub outgoing_commits: Vec<String>,
    pub publish_remotes: Vec<String>,
    /// Commits a enviar e a puxar. Só existem se o upstream existe no remoto.
    pub ahead: u32,
    pub behind: u32,
    /// Arquivos com mudança no índice (staged).
    pub staged: u32,
    /// Arquivos com mudança na árvore de trabalho ainda fora do índice.
    pub unstaged: u32,
    /// Arquivos novos, fora do Git.
    pub untracked: u32,
    /// Arquivos em conflito (merge/rebase).
    pub conflicts: u32,
    /// Linhas adicionadas e removidas nos arquivos rastreados (staged ou não) em relação ao
    /// `HEAD`. Arquivos novos entram em `untracked`, não aqui.
    pub lines_added: u32,
    pub lines_removed: u32,
}

impl GitStatus {
    /// Há algo não commitado (inclui arquivos novos e conflitos).
    pub fn is_dirty(&self) -> bool {
        self.staged + self.unstaged + self.untracked + self.conflicts > 0
    }

    /// Nome curto para a sidebar: a branch, ou o commit quando o HEAD está destacado.
    pub fn label(&self) -> String {
        self.label_for(Language::PtBr)
    }

    /// Nome curto para a sidebar no idioma escolhido.
    pub fn label_for(&self, lang: Language) -> String {
        match (&self.branch, &self.head_short) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => h.clone(),
            (None, None) => lang.t("(sem commits)", "(no commits)").into(),
        }
    }

    /// Texto do tooltip, uma informação por linha.
    pub fn describe(&self) -> String {
        self.describe_for(Language::PtBr)
    }

    /// Texto do tooltip no idioma escolhido.
    pub fn describe_for(&self, lang: Language) -> String {
        let mut lines = Vec::new();
        match (&self.branch, &self.upstream) {
            (Some(b), Some(u)) => lines.push(format!("{b} → {u}")),
            (Some(b), None) => {
                lines.push(format!("{b} {}", lang.t("(sem upstream)", "(no upstream)")));
            }
            (None, _) => lines.push(format!(
                "{} {}",
                lang.t("HEAD destacado em", "Detached HEAD at"),
                self.label_for(lang)
            )),
        }
        if self.upstream.is_some() {
            lines.push(match lang {
                Language::PtBr => format!("{} a enviar · {} a puxar", self.ahead, self.behind),
                Language::En => format!("{} to push · {} to pull", self.ahead, self.behind),
            });
        }
        if self.conflicts > 0 {
            lines.push(match lang {
                Language::PtBr => format!(
                    "{} em conflito",
                    plural(self.conflicts, "arquivo", "arquivos")
                ),
                Language::En => format!("{} in conflict", plural(self.conflicts, "file", "files")),
            });
        }
        if self.is_dirty() {
            lines.push(match lang {
                Language::PtBr => format!(
                    "{} staged · {} não staged · {}",
                    self.staged,
                    self.unstaged,
                    plural(self.untracked, "novo", "novos")
                ),
                Language::En => format!(
                    "{} staged · {} unstaged · {} new",
                    self.staged, self.unstaged, self.untracked
                ),
            });
        } else {
            lines.push(lang.t("Sem alterações locais", "No local changes").into());
        }
        lines.join("\n")
    }
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Interpreta a saída de `git status --porcelain=v2 --branch`. Linhas desconhecidas são ignoradas.
pub fn parse_status(out: &str) -> GitStatus {
    let mut s = GitStatus::default();
    for line in out.lines() {
        if let Some(header) = line.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" if value != "(initial)" => {
                    s.head_short = Some(value.chars().take(7).collect());
                    s.head_oid = Some(value.to_owned());
                }
                "branch.head" if value != "(detached)" => s.branch = Some(value.to_string()),
                "branch.upstream" => s.upstream = Some(value.to_string()),
                "branch.ab" => {
                    for part in value.split_whitespace() {
                        if let Some(n) = part.strip_prefix('+') {
                            s.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            s.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let mut fields = line.splitn(3, ' ');
        match (fields.next(), fields.next()) {
            // Alterado (1) ou renomeado/copiado (2): `XY`, X = índice, Y = árvore ('.' = igual).
            (Some("1" | "2"), Some(xy)) => {
                let mut chars = xy.chars();
                if chars.next().is_some_and(|x| x != '.') {
                    s.staged += 1;
                }
                if chars.next().is_some_and(|y| y != '.') {
                    s.unstaged += 1;
                }
            }
            (Some("u"), _) => s.conflicts += 1,
            (Some("?"), _) => s.untracked += 1,
            _ => {}
        }
    }
    s
}

/// Pasta `.git` do repositório que contém `dir`, procurando nas pastas acima. Aceita o `.git` em
/// forma de arquivo (`gitdir: ...`) dos submódulos. `None` se `dir` não está num repositório.
pub fn find_git_dir(dir: &Path) -> Option<PathBuf> {
    for ancestor in dir.ancestors() {
        let candidate = ancestor.join(".git");
        if candidate.is_dir() {
            return Some(candidate);
        }
        if candidate.is_file() {
            let text = std::fs::read_to_string(&candidate).ok()?;
            let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            let target = PathBuf::from(target);
            return Some(if target.is_absolute() {
                target
            } else {
                ancestor.join(target)
            });
        }
    }
    None
}

const STATUS_TIMEOUT: Duration = Duration::from_secs(20);

/// Lê o estado do repositório em `dir`. `Ok(None)` quando a pasta não está num repositório Git.
pub fn status(dir: &Path) -> Result<Option<GitStatus>, SourceError> {
    if find_git_dir(dir).is_none() {
        return Ok(None);
    }
    let out = probe::run(
        "git",
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
        ],
        dir,
        STATUS_TIMEOUT,
    )?;
    let mut st = parse_status(&out);
    st.default_branch =
        default_remote_branch(dir).and_then(|name| name.strip_prefix("origin/").map(str::to_owned));
    if st.ahead > 0
        && let Ok(log) = git(
            dir,
            &["log", "-20", "--format=%h %s", "@{upstream}..HEAD", "--"],
        )
    {
        st.outgoing_commits = log.lines().map(str::to_owned).collect();
    }
    if st.upstream.is_none() && st.branch.is_some() && st.head_oid.is_some() && st.conflicts == 0 {
        if let Ok(remotes) = git(dir, &["remote"]) {
            st.publish_remotes = remotes.lines().map(str::to_owned).collect();
        }
        if !st.publish_remotes.is_empty()
            && let Ok(log) = git(
                dir,
                &[
                    "log",
                    "-20",
                    "--format=%h %s",
                    "HEAD",
                    "--not",
                    "--remotes",
                    "--",
                ],
            )
        {
            st.outgoing_commits = log.lines().map(str::to_owned).collect();
        }
    }
    // Só com mudança em arquivo rastreado e com `HEAD` (repositório sem commits não tem base).
    if st.staged + st.unstaged > 0 && st.head_short.is_some() {
        let out = probe::run(
            "git",
            &[
                "--no-optional-locks",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--numstat",
                "-z",
                "HEAD",
            ],
            dir,
            STATUS_TIMEOUT,
        )?;
        (st.lines_added, st.lines_removed) = sum_numstat(&parse_numstat_z(&out));
    }
    Ok(Some(st))
}

/// Soma as linhas do `--numstat` (binários, sem contagem, não entram).
pub fn sum_numstat(numstat: &[(Option<u32>, Option<u32>, String)]) -> (u32, u32) {
    numstat.iter().fold((0, 0), |(a, r), (add, del, _)| {
        (a + add.unwrap_or(0), r + del.unwrap_or(0))
    })
}

// ---------------------------------------------------------------------------------------------
// Alterações e diffs (painel "Alterações"). Tudo só leitura: o Prumo nunca faz stage nem descarta.
// ---------------------------------------------------------------------------------------------

/// Árvore vazia do Git: base dos diffs num repositório ainda sem commits.
pub(super) const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// Arquivos novos acima disso ficam sem contagem de linhas (cada um seria lido do disco).
const MAX_UNTRACKED_COUNTED: usize = 300;
/// Arquivo novo maior que isso não tem as linhas contadas nem o diff montado.
pub(super) const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflict,
}

impl ChangeKind {
    /// Letra mostrada à direita da linha, como no Explorer do VS Code.
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::Modified => "M",
            ChangeKind::Added => "A",
            ChangeKind::Deleted => "D",
            ChangeKind::Renamed => "R",
            ChangeKind::Copied => "C",
            ChangeKind::TypeChanged => "T",
            ChangeKind::Untracked => "U",
            ChangeKind::Conflict => "!",
        }
    }

    #[allow(dead_code)]
    pub fn describe(self) -> &'static str {
        self.describe_for(Language::PtBr)
    }

    pub fn describe_for(self, lang: Language) -> &'static str {
        match self {
            ChangeKind::Modified => lang.t("Alterado", "Modified"),
            ChangeKind::Added => lang.t("Adicionado", "Added"),
            ChangeKind::Deleted => lang.t("Apagado", "Deleted"),
            ChangeKind::Renamed => lang.t("Renomeado", "Renamed"),
            ChangeKind::Copied => lang.t("Copiado", "Copied"),
            ChangeKind::TypeChanged => lang.t("Tipo alterado", "Type changed"),
            ChangeKind::Untracked => lang.t("Novo (fora do Git)", "Untracked"),
            ChangeKind::Conflict => lang.t("Em conflito", "Conflict"),
        }
    }

    fn from_status(code: &str) -> Self {
        match code.chars().next() {
            Some('A') => ChangeKind::Added,
            Some('D') => ChangeKind::Deleted,
            Some('R') => ChangeKind::Renamed,
            Some('C') => ChangeKind::Copied,
            Some('T') => ChangeKind::TypeChanged,
            Some('U') => ChangeKind::Conflict,
            _ => ChangeKind::Modified,
        }
    }
}

/// Um arquivo alterado, com caminho relativo à raiz do repositório (barras `/`, como o Git dá).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    /// Caminho antigo, em renomeações e cópias.
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    /// Linhas adicionadas e removidas; `None` em arquivo binário ou sem contagem.
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub binary: bool,
}

impl ChangedFile {
    /// Nome do arquivo e a pasta (vazia na raiz), para a linha da lista.
    pub fn name_and_dir(&self) -> (&str, &str) {
        match self.path.rsplit_once('/') {
            Some((dir, name)) => (name, dir),
            None => (self.path.as_str(), ""),
        }
    }
}

/// As duas seções do painel: o que não foi commitado e o que foi commitado na branch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitChanges {
    /// Raiz do repositório (onde rodam os comandos e de onde partem os caminhos).
    pub root: PathBuf,
    /// O repositório já tem commits (sem eles a base é a árvore vazia).
    pub has_head: bool,
    pub worktree: Vec<ChangedFile>,
    /// Referência comparada na seção "Commitado na branch" (ex.: `origin/main`).
    pub base: Option<String>,
    pub branch: Vec<ChangedFile>,
}

/// Qual comparação um diff mostra.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffSource {
    /// Árvore de trabalho contra o HEAD (staged + não staged juntos).
    Worktree,
    /// Commits da branch desde a base (`base...HEAD`).
    Branch(String),
}

/// Interpreta `git diff --numstat -z`: `+\t-\tcaminho\0`, ou `+\t-\t\0antigo\0novo\0` em
/// renomeações. Binário vem como `-\t-`. Devolve `(adicionadas, removidas, caminho novo)`.
pub fn parse_numstat_z(out: &str) -> Vec<(Option<u32>, Option<u32>, String)> {
    let mut items = Vec::new();
    let mut tokens = out.split('\0');
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        let mut parts = token.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = if path.is_empty() {
            // Renomeação: os dois caminhos vêm nos próximos tokens.
            let _old = tokens.next();
            match tokens.next() {
                Some(new) => new.to_string(),
                None => continue,
            }
        } else {
            path.to_string()
        };
        items.push((a.parse().ok(), d.parse().ok(), path));
    }
    items
}

/// Interpreta `git diff --name-status -z`: `M\0caminho\0`, ou `R087\0antigo\0novo\0`.
pub fn parse_name_status_z(out: &str) -> Vec<(ChangeKind, String, Option<String>)> {
    let mut items = Vec::new();
    let mut tokens = out.split('\0');
    while let Some(code) = tokens.next() {
        if code.is_empty() {
            continue;
        }
        let kind = ChangeKind::from_status(code);
        let Some(first) = tokens.next() else { break };
        if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
            let Some(second) = tokens.next() else { break };
            items.push((kind, second.to_string(), Some(first.to_string())));
        } else {
            items.push((kind, first.to_string(), None));
        }
    }
    items
}

/// Junta `name-status` e `numstat` (pelo caminho novo) numa lista de arquivos.
pub fn merge_changes(
    statuses: Vec<(ChangeKind, String, Option<String>)>,
    numstat: &[(Option<u32>, Option<u32>, String)],
) -> Vec<ChangedFile> {
    statuses
        .into_iter()
        .map(|(kind, path, old_path)| {
            let stat = numstat.iter().find(|(_, _, p)| *p == path);
            let (added, removed) = stat.map_or((None, None), |(a, d, _)| (*a, *d));
            ChangedFile {
                binary: stat.is_some() && added.is_none() && removed.is_none(),
                path,
                old_path,
                kind,
                added,
                removed,
            }
        })
        .collect()
}

/// Opções comuns: sem cor nem diff externo da configuração do usuário, com renomeações.
pub(super) const DIFF_ARGS: [&str; 5] = [
    "--no-optional-locks",
    "diff",
    "--no-color",
    "--no-ext-diff",
    "-M",
];

pub(super) fn git(root: &Path, args: &[&str]) -> Result<String, SourceError> {
    probe::run("git", args, root, STATUS_TIMEOUT)
}

/// Raiz do repositório que contém `dir`.
pub fn toplevel(dir: &Path) -> Result<PathBuf, SourceError> {
    let out = git(dir, &["rev-parse", "--show-toplevel"])?;
    let root = out.trim();
    if root.is_empty() {
        return Err(SourceError::new(
            "Não foi possível achar a raiz do repositório",
        ));
    }
    Ok(PathBuf::from(root))
}

fn diff_list(root: &Path, range: &str) -> Result<Vec<ChangedFile>, SourceError> {
    let mut args: Vec<&str> = DIFF_ARGS.to_vec();
    args.extend(["--name-status", "-z", range]);
    let statuses = parse_name_status_z(&git(root, &args)?);
    if statuses.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<&str> = DIFF_ARGS.to_vec();
    args.extend(["--numstat", "-z", range]);
    let numstat = parse_numstat_z(&git(root, &args)?);
    Ok(merge_changes(statuses, &numstat))
}

/// Conta as linhas de um arquivo novo lendo do disco. `None` se for grande ou binário.
fn count_lines(path: &Path) -> Option<u32> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_UNTRACKED_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return None;
    }
    let mut lines = bytes.iter().filter(|&&b| b == b'\n').count() as u32;
    if bytes.last().is_some_and(|&b| b != b'\n') {
        lines += 1;
    }
    Some(lines)
}

fn untracked(root: &Path) -> Result<Vec<ChangedFile>, SourceError> {
    let out = git(
        root,
        &[
            "--no-optional-locks",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    let paths: Vec<&str> = out.split('\0').filter(|p| !p.is_empty()).collect();
    let count = paths.len() <= MAX_UNTRACKED_COUNTED;
    Ok(paths
        .into_iter()
        .map(|p| {
            let lines = if count {
                count_lines(&root.join(p))
            } else {
                None
            };
            ChangedFile {
                path: p.to_string(),
                old_path: None,
                kind: ChangeKind::Untracked,
                added: lines,
                removed: lines.map(|_| 0),
                binary: count && lines.is_none() && is_binary_file(&root.join(p)),
            }
        })
        .collect())
}

pub(super) fn is_binary_file(path: &Path) -> bool {
    use std::io::Read;
    let mut buf = [0u8; 8000];
    std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut buf))
        .is_ok_and(|n| buf[..n].contains(&0))
}

/// Ref existe? (`git rev-parse --verify -q`).
fn ref_exists(root: &Path, name: &str) -> bool {
    git(root, &["rev-parse", "--verify", "-q", name]).is_ok_and(|o| !o.trim().is_empty())
}

/// Branch padrão do remoto `origin` (ex.: `origin/main`), se houver.
pub fn default_remote_branch(root: &Path) -> Option<String> {
    if let Ok(out) = git(root, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
        && let Some(name) = out.trim().strip_prefix("refs/remotes/")
        && !name.is_empty()
    {
        return Some(name.to_string());
    }
    ["origin/main", "origin/master"]
        .into_iter()
        .find(|r| ref_exists(root, r))
        .map(str::to_string)
}

/// Base da seção "Commitado na branch": a branch padrão do remoto; na própria branch padrão, o
/// upstream (mostra o que falta enviar).
pub fn branch_base(status: &GitStatus, default: Option<&str>) -> Option<String> {
    let default_short = default.and_then(|d| d.split_once('/').map(|(_, b)| b));
    match (&status.branch, default) {
        (Some(branch), Some(_)) if Some(branch.as_str()) == default_short => {
            status.upstream.clone()
        }
        (_, Some(default)) => Some(default.to_string()),
        (_, None) => status.upstream.clone(),
    }
}

/// Lista as alterações do repositório que contém `dir`.
pub fn changes(dir: &Path, status: &GitStatus) -> Result<GitChanges, SourceError> {
    let root = toplevel(dir)?;
    let has_head = status.head_short.is_some();
    let head = if has_head { "HEAD" } else { EMPTY_TREE };
    let mut worktree = diff_list(&root, head)?;
    if status.conflicts > 0 {
        let out = git(&root, &["diff", "--name-only", "--diff-filter=U", "-z"]).unwrap_or_default();
        for path in out.split('\0').filter(|p| !p.is_empty()) {
            if let Some(f) = worktree.iter_mut().find(|f| f.path == path) {
                f.kind = ChangeKind::Conflict;
            }
        }
    }
    worktree.extend(untracked(&root)?);

    let base = if has_head {
        branch_base(status, default_remote_branch(&root).as_deref())
            .filter(|b| ref_exists(&root, b))
    } else {
        None
    };
    let branch = match &base {
        // Sem merge-base (históricos sem relação) a seção só fica vazia.
        Some(b) => diff_list(&root, &format!("{b}...HEAD")).unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(GitChanges {
        root,
        has_head,
        worktree,
        base,
        branch,
    })
}
