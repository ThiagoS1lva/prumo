//! Operações de escrita em disco para skills, com backup prévio e validação de nomes.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use super::copy_dir_recursive;

const MAX_BACKUPS: usize = 5;

/// Diretórios de trabalho para CRUD de uma skill (injetáveis para testes isolados).
#[derive(Debug, Clone)]
pub struct SkillDirs {
    pub active_root: PathBuf,
    pub disabled_root: PathBuf,
    pub backup_root: PathBuf,
}

/// Valida o nome da pasta de uma skill para evitar path traversal e caracteres inválidos no Windows.
pub fn validate_skill_folder_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        bail!("o nome da pasta da skill não pode ficar vazio");
    }
    if name == "." || name == ".." {
        bail!("nome de pasta inválido: {name}");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        bail!("nome de pasta não pode terminar com ponto ou espaço: {name}");
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()
    }) {
        bail!("nome de pasta contém caracteres inválidos: {name}");
    }
    Ok(name.to_string())
}

/// Cria uma nova skill em `active_root/<folder>` com `SKILL.md` e arquivos auxiliares opcionais.
pub fn create_skill(
    dirs: &SkillDirs,
    folder: &str,
    skill_md_content: &str,
    extra_files: &[(&str, &[u8])],
) -> Result<PathBuf> {
    let folder = validate_skill_folder_name(folder)?;
    let target = dirs.active_root.join(&folder);
    if has_case_insensitive_entry(&dirs.active_root, &folder)? {
        bail!("já existe uma skill com a pasta '{folder}'");
    }
    fs::create_dir_all(&target).with_context(|| format!("falha ao criar {}", target.display()))?;
    fs::write(target.join("SKILL.md"), skill_md_content)
        .with_context(|| format!("falha ao gravar SKILL.md em {}", target.display()))?;

    for (rel, bytes) in extra_files {
        let rel_path = sanitize_relative_path(rel)?;
        let full = target.join(&rel_path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&full, bytes)
            .with_context(|| format!("falha ao gravar anexo {}", full.display()))?;
    }
    Ok(target)
}

/// Atualiza o `SKILL.md` de uma skill existente, gravando backup antes e usando escrita atômica.
pub fn update_skill_markdown(dirs: &SkillDirs, folder: &str, new_content: &str) -> Result<()> {
    let folder = validate_skill_folder_name(folder)?;
    let skill_dir = dirs.active_root.join(&folder);
    if !skill_dir.is_dir() {
        bail!(
            "skill '{folder}' não encontrada em {}",
            dirs.active_root.display()
        );
    }
    backup_skill_dir(&dirs.backup_root, &folder, &skill_dir)?;

    let skill_file = skill_dir.join("SKILL.md");
    let tmp_file = skill_dir.join(".SKILL.md.prumo.tmp");
    fs::write(&tmp_file, new_content)
        .with_context(|| format!("falha ao gravar temporário {}", tmp_file.display()))?;
    fs::rename(&tmp_file, &skill_file).or_else(|_| {
        // No Windows, rename pode falhar se o destino existir; fallback seguro.
        let res = fs::write(&skill_file, new_content);
        let _ = fs::remove_file(&tmp_file);
        res
    })?;
    Ok(())
}

/// Desativa uma skill movendo-a de `active_root` para `disabled_root` (com backup prévio).
pub fn disable_skill(dirs: &SkillDirs, folder: &str) -> Result<PathBuf> {
    let folder = validate_skill_folder_name(folder)?;
    let src = dirs.active_root.join(&folder);
    if !src.is_dir() {
        bail!("skill ativa '{folder}' não encontrada");
    }
    if has_case_insensitive_entry(&dirs.disabled_root, &folder)? {
        bail!("já existe uma skill desativada com a pasta '{folder}'");
    }
    backup_skill_dir(&dirs.backup_root, &folder, &src)?;
    fs::create_dir_all(&dirs.disabled_root)?;
    let dst = dirs.disabled_root.join(&folder);
    move_dir(&src, &dst)?;
    Ok(dst)
}

/// Reativa uma skill movendo-a de `disabled_root` de volta para `active_root`.
pub fn enable_skill(dirs: &SkillDirs, folder: &str) -> Result<PathBuf> {
    let folder = validate_skill_folder_name(folder)?;
    let src = dirs.disabled_root.join(&folder);
    if !src.is_dir() {
        bail!("skill desativada '{folder}' não encontrada");
    }
    if has_case_insensitive_entry(&dirs.active_root, &folder)? {
        bail!("já existe uma skill ativa com a pasta '{folder}'");
    }
    fs::create_dir_all(&dirs.active_root)?;
    let dst = dirs.active_root.join(&folder);
    move_dir(&src, &dst)?;
    Ok(dst)
}

/// Remove uma skill (ativa ou desativada) depois de salvar cópia de segurança.
pub fn remove_skill(dirs: &SkillDirs, folder: &str, enabled: bool) -> Result<()> {
    let folder = validate_skill_folder_name(folder)?;
    let root = if enabled {
        &dirs.active_root
    } else {
        &dirs.disabled_root
    };
    let target = root.join(&folder);
    if !target.is_dir() {
        bail!("skill '{folder}' não encontrada em {}", root.display());
    }
    backup_skill_dir(&dirs.backup_root, &folder, &target)?;
    fs::remove_dir_all(&target)
        .with_context(|| format!("falha ao remover {}", target.display()))?;
    Ok(())
}

/// Importa uma pasta local contendo `SKILL.md` para `active_root`.
pub fn import_skill_dir(
    dirs: &SkillDirs,
    source_dir: &Path,
    folder_override: Option<&str>,
) -> Result<PathBuf> {
    if !source_dir.join("SKILL.md").is_file() {
        bail!("a pasta selecionada não contém SKILL.md");
    }
    let raw_name = match folder_override {
        Some(n) => n,
        None => source_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(""),
    };
    let folder = validate_skill_folder_name(raw_name)?;
    if has_case_insensitive_entry(&dirs.active_root, &folder)? {
        bail!("já existe uma skill com a pasta '{folder}'");
    }
    let dst = dirs.active_root.join(&folder);
    copy_dir_recursive(source_dir, &dst)?;
    Ok(dst)
}

/// Atualiza diretamente um arquivo `.md` (usado para comandos legados `.claude/commands/*.md`),
/// salvando cópia de segurança antes.
pub fn update_markdown_file(backup_root: &Path, file: &Path, new_content: &str) -> Result<()> {
    if !file.is_file() {
        bail!("arquivo não encontrado: {}", file.display());
    }
    fs::create_dir_all(backup_root)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("command.md");
    fs::copy(file, backup_root.join(format!("{nanos:020}-{stem}")))?;
    let tmp = file.with_extension("md.prumo.tmp");
    fs::write(&tmp, new_content)?;
    fs::rename(&tmp, file).or_else(|_| {
        let res = fs::write(file, new_content);
        let _ = fs::remove_file(&tmp);
        res
    })?;
    Ok(())
}

/// Clona um repositório Git (`--depth 1`) em pasta temporária e importa a skill (`SKILL.md`).
pub fn import_skill_from_git_url(
    dirs: &SkillDirs,
    url: &str,
    subpath: Option<&str>,
    folder_override: Option<&str>,
) -> Result<PathBuf> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("git@")) {
        bail!("URL Git inválida (use https://, http:// ou git@): {url}");
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_root = std::env::temp_dir().join(format!("prumo-skill-git-{nanos}"));
    let mut cmd = std::process::Command::new("git");
    cmd.args(["clone", "--depth", "1", url])
        .arg(&tmp_root)
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .context("falha ao executar git clone (git está no PATH?)")?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp_root);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git clone falhou: {}", stderr.trim());
    }

    let source_dir = match subpath.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sub) => tmp_root.join(sanitize_relative_path(sub)?),
        None => tmp_root.clone(),
    };
    let derived_name = folder_override.or_else(|| {
        url.trim_end_matches('/')
            .trim_end_matches(".git")
            .rsplit('/')
            .next()
    });
    let res = import_skill_dir(dirs, &source_dir, derived_name);
    let _ = fs::remove_dir_all(&tmp_root);
    res
}

/// Salva uma cópia de segurança em `backup_root/<timestamp>-<folder>` e mantém no máximo `MAX_BACKUPS`.
pub fn backup_skill_dir(backup_root: &Path, folder: &str, src: &Path) -> Result<PathBuf> {
    fs::create_dir_all(backup_root)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dst = backup_root.join(format!("{nanos:020}-{folder}"));
    copy_dir_recursive(src, &dst)?;
    prune_backups(backup_root, MAX_BACKUPS)?;
    Ok(dst)
}

fn prune_backups(backup_root: &Path, keep: usize) -> Result<()> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(backup_root)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    while dirs.len() > keep {
        let oldest = dirs.remove(0);
        let _ = fs::remove_dir_all(oldest);
    }
    Ok(())
}

fn move_dir(src: &Path, dst: &Path) -> Result<()> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)?;
    fs::remove_dir_all(src)?;
    Ok(())
}

fn has_case_insensitive_entry(root: &Path, name: &str) -> Result<bool> {
    if !root.exists() {
        return Ok(false);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(name)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sanitize_relative_path(rel: &str) -> Result<PathBuf> {
    let path = Path::new(rel);
    if path.is_absolute() {
        bail!("caminho de anexo não pode ser absoluto: {rel}");
    }
    for comp in path.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            bail!("caminho de anexo não pode subir diretórios: {rel}");
        }
    }
    Ok(path.to_path_buf())
}
