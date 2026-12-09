//! Executor da sincronização de skills: cópia de pastas com releitura prévia, backup e histórico.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::model::Provider;
use crate::sources::skills::crud::{backup_skill_dir, validate_skill_folder_name};
use crate::sources::skills::discover::{ProviderSkillRoots, discover_provider_skills};
use crate::sources::skills::{SkillScope, copy_dir_recursive, folder_fingerprint};
use crate::sources::skills_sync::{ProviderSkillsSnapshot, SkillRef, SkillSyncHistory};

/// Monta o snapshot de skills globais ativas e editáveis para um provider.
pub fn snapshot_provider(roots: &ProviderSkillRoots, provider: Provider) -> ProviderSkillsSnapshot {
    let mut skills = BTreeMap::new();
    for entry in discover_provider_skills(roots, provider, None) {
        if entry.scope == SkillScope::Global && entry.enabled && !entry.readonly {
            skills.insert(
                entry.folder.to_ascii_lowercase(),
                SkillRef {
                    folder: entry.folder,
                    fingerprint: entry.fingerprint,
                    path: entry.path,
                },
            );
        }
    }
    ProviderSkillsSnapshot { provider, skills }
}

/// Copia uma skill nova de `from` para `to`, recusando sobrescrever se já existir no destino.
pub fn apply_copy(
    roots: &ProviderSkillRoots,
    folder: &str,
    from: Provider,
    to: Provider,
) -> Result<PathBuf> {
    let folder = validate_skill_folder_name(folder)?;
    let src_dirs = roots
        .global_skill_dirs(from)
        .context("diretório de origem indisponível")?;
    let dst_dirs = roots
        .global_skill_dirs(to)
        .context("diretório de destino indisponível")?;

    let src = src_dirs.active_root.join(&folder);
    if !src.join("SKILL.md").is_file() {
        bail!(
            "skill de origem '{folder}' não encontrada em {}",
            src.display()
        );
    }
    let dst = dst_dirs.active_root.join(&folder);
    if dst.exists() {
        bail!("destino já possui a pasta '{folder}'; use atualização aprovada");
    }

    let expected_fp = folder_fingerprint(&src)?;
    copy_dir_recursive(&src, &dst)?;
    let actual_fp = folder_fingerprint(&dst)?;
    if actual_fp != expected_fp {
        let _ = fs::remove_dir_all(&dst);
        bail!("verificação de hash falhou após copiar '{folder}'");
    }
    Ok(dst)
}

/// Atualiza uma skill existente em `to` a partir de `from`, salvando backup do destino antes.
pub fn apply_update(
    roots: &ProviderSkillRoots,
    folder: &str,
    from: Provider,
    to: Provider,
) -> Result<PathBuf> {
    let folder = validate_skill_folder_name(folder)?;
    let src_dirs = roots
        .global_skill_dirs(from)
        .context("diretório de origem indisponível")?;
    let dst_dirs = roots
        .global_skill_dirs(to)
        .context("diretório de destino indisponível")?;

    let src = src_dirs.active_root.join(&folder);
    if !src.join("SKILL.md").is_file() {
        bail!(
            "skill de origem '{folder}' não encontrada em {}",
            src.display()
        );
    }
    let dst = dst_dirs.active_root.join(&folder);
    if dst.is_dir() {
        backup_skill_dir(&dst_dirs.backup_root, &folder, &dst)?;
        fs::remove_dir_all(&dst)?;
    }

    let expected_fp = folder_fingerprint(&src)?;
    copy_dir_recursive(&src, &dst)?;
    let actual_fp = folder_fingerprint(&dst)?;
    if actual_fp != expected_fp {
        bail!("verificação de hash falhou após atualizar '{folder}'");
    }
    Ok(dst)
}

/// Lê o histórico `sync.json`. Se não existir, devolve histórico vazio.
pub fn load_history(path: &Path) -> Result<SkillSyncHistory> {
    if !path.is_file() {
        return Ok(SkillSyncHistory::default());
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("falha ao ler {}", path.display()))?;
    let history: SkillSyncHistory = serde_json::from_str(&text)
        .with_context(|| format!("JSON inválido em {}", path.display()))?;
    Ok(history)
}

/// Grava o histórico `sync.json` com escrita atômica.
pub fn save_history(path: &Path, history: &SkillSyncHistory) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(history)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &json)?;
    fs::rename(&tmp, path).or_else(|_| {
        let res = fs::write(path, &json);
        let _ = fs::remove_file(&tmp);
        res
    })?;
    Ok(())
}
