//! Descoberta, impressão digital e CRUD de skills (`*/SKILL.md`) por provider.
//!
//! Etapa 1 (docs/skills.md): modelo, leitura de uma pasta de skill, hash determinístico
//! de todos os arquivos da pasta e operações em disco com cópia de segurança.

pub mod crud;
pub mod discover;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::model::Provider;
use crate::sources::commands::parse_skill_markdown;

/// Origem da skill no disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillScope {
    Global,
    Project,
    Builtin,
}

/// Metadados completos de uma skill lida do disco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub folder: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub provider: Provider,
    pub scope: SkillScope,
    pub path: PathBuf,
    pub skill_file: PathBuf,
    /// Caminhos relativos (com `/`) dos arquivos auxiliares além de `SKILL.md`.
    pub extra_files: Vec<String>,
    /// Hash estável (FNV-1a 64-bit em hex) de todos os arquivos da pasta da skill.
    pub fingerprint: String,
    pub readonly: bool,
    pub enabled: bool,
}

/// Lê uma pasta de skill (`<dir>/SKILL.md` + anexos). Devolve `Ok(None)` se não houver `SKILL.md`.
pub fn read_skill_dir(
    dir: &Path,
    provider: Provider,
    scope: SkillScope,
    enabled: bool,
) -> Result<Option<SkillEntry>> {
    let skill_file = dir.join("SKILL.md");
    if !skill_file.is_file() {
        return Ok(None);
    }
    let content = fs::read_to_string(&skill_file)
        .with_context(|| format!("falha ao ler {}", skill_file.display()))?;
    let folder = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let Some(parsed) = parse_skill_markdown(&content, &folder) else {
        return Ok(None);
    };

    let files = collect_relative_files(dir)?;
    let extra_files = files
        .iter()
        .filter(|rel| !rel.eq_ignore_ascii_case("SKILL.md"))
        .cloned()
        .collect();
    let fingerprint = hash_files(dir, &files)?;

    Ok(Some(SkillEntry {
        name: parsed.name,
        folder,
        description: parsed.description,
        argument_hint: parsed.argument_hint,
        provider,
        scope,
        path: dir.to_path_buf(),
        skill_file,
        extra_files,
        fingerprint,
        readonly: scope == SkillScope::Builtin,
        enabled,
    }))
}

/// Calcula o hash determinístico (FNV-1a 64-bit) de todos os arquivos dentro de `dir`.
pub fn folder_fingerprint(dir: &Path) -> Result<String> {
    let files = collect_relative_files(dir)?;
    hash_files(dir, &files)
}

/// Copia recursivamente todos os arquivos e subpastas de `src` para `dst`.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("falha ao criar {}", dst.display()))?;
    for entry in fs::read_dir(src).with_context(|| format!("falha ao listar {}", src.display()))? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target).with_context(|| {
                format!(
                    "falha ao copiar {} para {}",
                    path.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

fn collect_relative_files(root: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    walk_files(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk_files(root: &Path, current: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)
        .with_context(|| format!("falha ao listar {}", current.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            walk_files(root, &path, out)?;
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let norm = rel.to_string_lossy().replace('\\', "/");
            out.push(norm);
        }
    }
    Ok(())
}

/// FNV-1a 64-bit estável entre versões do Rust (não depende de `DefaultHasher`).
fn hash_files(root: &Path, relative_paths: &[String]) -> Result<String> {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(PRIME);
        }
    };

    for rel in relative_paths {
        feed(&mut hash, rel.as_bytes());
        feed(&mut hash, &[0]);
        let bytes =
            fs::read(root.join(rel)).with_context(|| format!("falha ao ler {} para hash", rel))?;
        feed(&mut hash, &bytes);
        feed(&mut hash, &[0xff]);
    }
    Ok(format!("{hash:016x}"))
}
