//! Estado do Git local de cada projeto: branch, upstream, commits à frente/atrás e alterações.
//!
//! Tudo vem do binário `git` (`git status --porcelain=v2 --branch`), sem rede e sem pegar a trava
//! do índice (`--no-optional-locks`), para não brigar com o agente que está mexendo no repositório.
//! O formato porcelain v2 é estável e não é traduzido, ao contrário das mensagens de erro do `git`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{SourceError, probe};

/// Estado de um repositório, como o `git status` vê.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// Branch em checkout; `None` com o HEAD destacado.
    pub branch: Option<String>,
    /// Commit do HEAD encurtado (7 caracteres); `None` num repositório sem commits.
    pub head_short: Option<String>,
    /// Upstream configurado (ex.: `origin/main`).
    pub upstream: Option<String>,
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
        match (&self.branch, &self.head_short) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => h.clone(),
            (None, None) => "(sem commits)".into(),
        }
    }

    /// Texto do tooltip, uma informação por linha.
    pub fn describe(&self) -> String {
        let mut lines = Vec::new();
        match (&self.branch, &self.upstream) {
            (Some(b), Some(u)) => lines.push(format!("{b} → {u}")),
            (Some(b), None) => lines.push(format!("{b} (sem upstream)")),
            (None, _) => lines.push(format!("HEAD destacado em {}", self.label())),
        }
        if self.upstream.is_some() {
            lines.push(format!("{} a enviar · {} a puxar", self.ahead, self.behind));
        }
        if self.conflicts > 0 {
            lines.push(format!(
                "{} em conflito",
                plural(self.conflicts, "arquivo", "arquivos")
            ));
        }
        if self.is_dirty() {
            lines.push(format!(
                "{} staged · {} não staged · {}",
                self.staged,
                self.unstaged,
                plural(self.untracked, "novo", "novos")
            ));
        } else {
            lines.push("Sem alterações locais".into());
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
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// Arquivos novos acima disso ficam sem contagem de linhas (cada um seria lido do disco).
const MAX_UNTRACKED_COUNTED: usize = 300;
/// Arquivo novo maior que isso não tem as linhas contadas nem o diff montado.
const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;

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

    pub fn describe(self) -> &'static str {
        match self {
            ChangeKind::Modified => "Alterado",
            ChangeKind::Added => "Adicionado",
            ChangeKind::Deleted => "Apagado",
            ChangeKind::Renamed => "Renomeado",
            ChangeKind::Copied => "Copiado",
            ChangeKind::TypeChanged => "Tipo alterado",
            ChangeKind::Untracked => "Novo (fora do Git)",
            ChangeKind::Conflict => "Em conflito",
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
const DIFF_ARGS: [&str; 5] = [
    "--no-optional-locks",
    "diff",
    "--no-color",
    "--no-ext-diff",
    "-M",
];

fn git(root: &Path, args: &[&str]) -> Result<String, SourceError> {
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

fn is_binary_file(path: &Path) -> bool {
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
}
