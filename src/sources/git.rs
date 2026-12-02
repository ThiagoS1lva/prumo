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
    Ok(Some(parse_status(&out)))
}

#[cfg(test)]
mod tests {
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
