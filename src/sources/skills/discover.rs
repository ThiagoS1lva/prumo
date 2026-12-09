//! Descoberta unificada de skills em disco para Claude, Antigravity e Codex.
//!
//! Usa caminhos reais medidos na Etapa 0 (`docs/skills.md`) e aceita raízes injetáveis
//! (`ProviderSkillRoots`) para que todos os testes rodem isolados sem tocar no perfil do usuário.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::model::Provider;
use crate::sources::claude_sessions::claude_dir;
use crate::sources::commands::parse_skill_markdown;

use super::crud::SkillDirs;
use super::{SkillEntry, SkillScope, read_skill_dir};

/// Raízes de diretórios de skills para os três providers (injetável em testes).
#[derive(Debug, Clone)]
pub struct ProviderSkillRoots {
    pub claude_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub prumo_skills_dir: PathBuf,
}

impl ProviderSkillRoots {
    /// Constrói as raízes a partir das variáveis de ambiente e pastas padrão do sistema.
    pub fn from_system() -> Self {
        let home_dir = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let codex_home = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home_dir.as_ref().map(|h| h.join(".codex")));
        let prumo_skills_dir = directories::BaseDirs::new()
            .map(|d| d.data_local_dir().join("prumo").join("skills"))
            .unwrap_or_else(|| std::env::temp_dir().join("prumo").join("skills"));
        Self {
            claude_dir: claude_dir(),
            codex_home,
            home_dir,
            prumo_skills_dir,
        }
    }

    /// Diretórios de CRUD (`active`, `disabled`, `backup`) para skills globais de um provider.
    pub fn global_skill_dirs(&self, provider: Provider) -> Option<SkillDirs> {
        let active_root = match provider {
            Provider::Claude => self.claude_dir.as_ref()?.join("skills"),
            Provider::Antigravity => self
                .home_dir
                .as_ref()?
                .join(".gemini")
                .join("config")
                .join("skills"),
            Provider::Codex => self.codex_home.as_ref()?.join("skills"),
        };
        let slug = provider_slug(provider);
        Some(SkillDirs {
            active_root,
            disabled_root: self.prumo_skills_dir.join("disabled").join(slug),
            backup_root: self.prumo_skills_dir.join("backup").join(slug),
        })
    }
}

/// Descobre todas as skills (globais ativas/desativadas, do projeto e built-ins) de um provider.
pub fn discover_provider_skills(
    roots: &ProviderSkillRoots,
    provider: Provider,
    cwd: Option<&Path>,
) -> Vec<SkillEntry> {
    let mut out = Vec::new();
    let slug = provider_slug(provider);
    let disabled_root = roots.prumo_skills_dir.join("disabled").join(slug);

    match provider {
        Provider::Claude => {
            if let Some(dir) = cwd {
                scan_skill_folders(
                    &dir.join(".claude").join("skills"),
                    provider,
                    SkillScope::Project,
                    true,
                    &mut out,
                );
                scan_legacy_markdown_commands(
                    &dir.join(".claude").join("commands"),
                    provider,
                    SkillScope::Project,
                    &mut out,
                );
            }
            if let Some(cdir) = &roots.claude_dir {
                scan_skill_folders(
                    &cdir.join("skills"),
                    provider,
                    SkillScope::Global,
                    true,
                    &mut out,
                );
                scan_legacy_markdown_commands(
                    &cdir.join("commands"),
                    provider,
                    SkillScope::Global,
                    &mut out,
                );
            }
            scan_skill_folders(
                &disabled_root,
                provider,
                SkillScope::Global,
                false,
                &mut out,
            );
        }
        Provider::Antigravity => {
            if let Some(dir) = cwd {
                scan_skill_folders(
                    &dir.join(".gemini").join("skills"),
                    provider,
                    SkillScope::Project,
                    true,
                    &mut out,
                );
                scan_skill_folders(
                    &dir.join(".agent").join("skills"),
                    provider,
                    SkillScope::Project,
                    true,
                    &mut out,
                );
            }
            if let Some(home) = &roots.home_dir {
                scan_skill_folders(
                    &home.join(".gemini").join("config").join("skills"),
                    provider,
                    SkillScope::Global,
                    true,
                    &mut out,
                );
                scan_skill_folders(
                    &home.join(".agents").join("skills"),
                    provider,
                    SkillScope::Global,
                    true,
                    &mut out,
                );
                scan_skill_folders(
                    &home
                        .join(".gemini")
                        .join("antigravity-cli")
                        .join("builtin")
                        .join("skills"),
                    provider,
                    SkillScope::Builtin,
                    true,
                    &mut out,
                );
            }
            scan_skill_folders(
                &disabled_root,
                provider,
                SkillScope::Global,
                false,
                &mut out,
            );
        }
        Provider::Codex => {
            if let Some(dir) = cwd {
                scan_skill_folders(
                    &dir.join(".codex").join("skills"),
                    provider,
                    SkillScope::Project,
                    true,
                    &mut out,
                );
                scan_skill_folders(
                    &dir.join(".agents").join("skills"),
                    provider,
                    SkillScope::Project,
                    true,
                    &mut out,
                );
            }
            if let Some(codex) = &roots.codex_home {
                scan_skill_folders(
                    &codex.join("skills"),
                    provider,
                    SkillScope::Global,
                    true,
                    &mut out,
                );
            }
            if let Some(home) = &roots.home_dir {
                scan_skill_folders(
                    &home.join(".agents").join("skills"),
                    provider,
                    SkillScope::Global,
                    true,
                    &mut out,
                );
            }
            scan_skill_folders(
                &disabled_root,
                provider,
                SkillScope::Global,
                false,
                &mut out,
            );
        }
    }

    dedupe_entries(out)
}

/// Descobre skills de todos os três providers (Claude, Antigravity, Codex).
pub fn discover_all_skills(roots: &ProviderSkillRoots, cwd: Option<&Path>) -> Vec<SkillEntry> {
    let mut all = Vec::new();
    for provider in [Provider::Claude, Provider::Antigravity, Provider::Codex] {
        all.extend(discover_provider_skills(roots, provider, cwd));
    }
    all
}

fn provider_slug(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "claude",
        Provider::Antigravity => "antigravity",
        Provider::Codex => "codex",
    }
}

fn scan_skill_folders(
    dir: &Path,
    provider: Provider,
    scope: SkillScope,
    enabled: bool,
    out: &mut Vec<SkillEntry>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();

    for subdir in subdirs {
        if let Ok(Some(entry)) = read_skill_dir(&subdir, provider, scope, enabled) {
            out.push(entry);
        }
    }
}

/// Comandos legados `.claude/commands/*.md` entram como somente leitura na listagem.
fn scan_legacy_markdown_commands(
    dir: &Path,
    provider: Provider,
    scope: SkillScope,
    out: &mut Vec<SkillEntry>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    files.sort();

    for file in files {
        let Ok(content) = fs::read_to_string(&file) else {
            continue;
        };
        let fallback = file
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let Some(parsed) = parse_skill_markdown(&content, &fallback) else {
            continue;
        };
        out.push(SkillEntry {
            name: parsed.name,
            folder: fallback,
            description: parsed.description,
            argument_hint: parsed.argument_hint,
            provider,
            scope,
            path: dir.to_path_buf(),
            skill_file: file,
            extra_files: Vec::new(),
            fingerprint: String::new(),
            readonly: scope == SkillScope::Builtin,
            enabled: true,
        });
    }
}

/// Remove duplicatas dentro do mesmo `(provider, scope, enabled)` preservando a primeira ocorrência.
fn dedupe_entries(entries: Vec<SkillEntry>) -> Vec<SkillEntry> {
    let mut seen: HashSet<(Provider, u8, bool, String)> = HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let scope_id = match entry.scope {
            SkillScope::Project => 0,
            SkillScope::Global => 1,
            SkillScope::Builtin => 2,
        };
        let key = (
            entry.provider,
            scope_id,
            entry.enabled,
            entry.name.to_ascii_lowercase(),
        );
        if seen.insert(key) {
            out.push(entry);
        }
    }
    out
}
