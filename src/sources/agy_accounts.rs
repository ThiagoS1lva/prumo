//! Contas isoladas do Antigravity (`agy`).
//!
//! A conta padrão (`None`) usa o login nativo do Windows (Credential Manager) e `~/.gemini/`.
//! Contas extras (`Some(id)`) vivem em `%LOCALAPPDATA%\prumo\agy-accounts\<id>\.gemini\antigravity-cli`,
//! usando `SSH_CONNECTION` + `--gemini-dir`/`--app-data-dir` no `agy acp` (preservando o
//! `USERPROFILE` real para `git`/`ssh`/`cargo`) e `SSH_CONNECTION` + `USERPROFILE`/`HOME` no
//! `agy -p /usage`. O Prumo nunca lê, copia nem manipula tokens OAuth (regra do `CLAUDE.md`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{SourceError, probe};
use crate::i18n::Language;

/// Valor sintético de `SSH_CONNECTION` que faz o `agy` usar armazenamento isolado por pasta
/// em vez do slot global do Windows Credential Manager.
pub const SSH_ISOLATION_VALUE: &str = "127.0.0.1 12345 127.0.0.1 22";

/// Nome do diretório de dados do CLI dentro de `.gemini/`.
pub const APP_DATA_DIR_NAME: &str = "antigravity-cli";

#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Pasta raiz isolada de uma conta extra: `%LOCALAPPDATA%\prumo\agy-accounts\<id>`.
pub fn account_root(id: &str) -> PathBuf {
    let base =
        crate::config::data_dir().unwrap_or_else(|| std::env::temp_dir().join("prumo-dados"));
    base.join("agy-accounts").join(id)
}

/// Pasta `.gemini` isolada de uma conta extra.
pub fn account_gemini_dir(id: &str) -> PathBuf {
    account_root(id).join(".gemini")
}

/// Banco `conversation_summaries.db` de uma conta extra.
pub fn account_db_path(id: &str) -> PathBuf {
    account_gemini_dir(id)
        .join(APP_DATA_DIR_NAME)
        .join("conversation_summaries.db")
}

/// Pasta `brain/` de uma conta extra (para artefatos `.md`).
pub fn account_brain_dir(id: &str) -> PathBuf {
    account_gemini_dir(id).join(APP_DATA_DIR_NAME).join("brain")
}

/// Argumentos do `agy acp` para uma conta (padrão ou extra).
pub fn acp_args(account_id: Option<&str>, skip_permissions: bool) -> Vec<String> {
    let mut args = vec!["acp".to_string()];
    if let Some(id) = account_id {
        args.push("--gemini-dir".to_string());
        args.push(account_gemini_dir(id).to_string_lossy().into_owned());
        args.push("--app-data-dir".to_string());
        args.push(APP_DATA_DIR_NAME.to_string());
    }
    if skip_permissions {
        args.push("--dangerously-skip-permissions".to_string());
    }
    args
}

/// Argumentos do `agy acp --login` para autenticar uma conta.
pub fn login_args(account_id: Option<&str>) -> Vec<String> {
    let mut args = vec!["acp".to_string(), "--login".to_string()];
    if let Some(id) = account_id {
        args.push("--gemini-dir".to_string());
        args.push(account_gemini_dir(id).to_string_lossy().into_owned());
        args.push("--app-data-dir".to_string());
        args.push(APP_DATA_DIR_NAME.to_string());
    }
    args
}

/// Variáveis de ambiente para `agy -p /usage --output-format json`.
pub fn usage_envs(account_id: Option<&str>) -> Vec<(&'static str, OsString)> {
    let mut envs = vec![("AGY_CLI_DISABLE_AUTO_UPDATE", OsString::from("true"))];
    if let Some(id) = account_id {
        let root = account_root(id);
        envs.push(("SSH_CONNECTION", OsString::from(SSH_ISOLATION_VALUE)));
        envs.push(("USERPROFILE", root.as_os_str().to_os_string()));
        envs.push(("HOME", root.into_os_string()));
    }
    envs
}

/// Remove variáveis `ANTIGRAVITY_*` e `SSH_*` herdadas do ambiente no `Command` e aplica
/// `SSH_CONNECTION` quando `account_id` é `Some`. Mantém `USERPROFILE` real no `agy acp`.
pub fn configure_acp_env(cmd: &mut Command, account_id: Option<&str>) {
    for (k, _) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if upper == "AGY_CLI_DISABLE_AUTO_UPDATE"
            || upper.starts_with("ANTIGRAVITY_")
            || (account_id.is_some() && upper.starts_with("SSH_"))
        {
            cmd.env_remove(&k);
        }
    }
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
    if let Some(id) = account_id {
        let _ = std::fs::create_dir_all(account_gemini_dir(id));
        cmd.env("SSH_CONNECTION", SSH_ISOLATION_VALUE);
    }
}

/// Abre `agy acp --login` em console próprio para autenticar a conta no fluxo oficial do Google.
/// Bloqueia até o console fechar; chame em thread dedicada.
pub fn login(lang: Language, account_id: Option<&str>, cwd: &Path) -> Result<(), SourceError> {
    if let Some(id) = account_id {
        let _ = std::fs::create_dir_all(account_gemini_dir(id));
    }
    let binary = probe::resolve_binary("agy");
    let mut cmd = Command::new(&binary);
    cmd.args(login_args(account_id)).current_dir(cwd);
    configure_acp_env(&mut cmd, account_id);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SourceError::new(crate::i18n::sources::agy_not_found_in_path(lang))
        } else {
            SourceError::new(crate::i18n::sources::agy_login_spawn_failed(lang, &e))
        }
    })?;
    let status = child
        .wait()
        .map_err(|e| SourceError::new(crate::i18n::sources::agy_login_wait_failed(lang, &e)))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new(
            crate::i18n::sources::agy_login_incomplete(lang),
        ))
    }
}

/// Apaga a pasta isolada de uma conta extra (`%LOCALAPPDATA%\prumo\agy-accounts\<id>`).
pub fn delete_account_dir(id: &str) -> std::io::Result<()> {
    let root = account_root(id);
    if root.exists() {
        std::fs::remove_dir_all(&root)?;
    }
    Ok(())
}

/// Gera um slug estável e seguro para pasta (`a-z0-9-`), sem colidir com `existing`.
pub fn slugify_account_id(label: &str, existing: &[String]) -> String {
    let mut base = String::new();
    let mut prev_dash = false;
    for ch in label.trim().chars() {
        let mapped = match ch.to_ascii_lowercase() {
            'a'..='z' | '0'..='9' => Some(ch.to_ascii_lowercase()),
            'á' | 'à' | 'â' | 'ã' => Some('a'),
            'é' | 'ê' => Some('e'),
            'í' => Some('i'),
            'ó' | 'ô' | 'õ' => Some('o'),
            'ú' => Some('u'),
            'ç' => Some('c'),
            _ => None,
        };
        if let Some(c) = mapped {
            base.push(c);
            prev_dash = false;
        } else if !base.is_empty() && !prev_dash {
            base.push('-');
            prev_dash = true;
        }
    }
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() || base == "default" || base == "padrao" {
        "conta".to_string()
    } else {
        base
    };
    if !existing.iter().any(|e| e == &base) {
        return base;
    }
    for n in 2..=999 {
        let candidate = format!("{base}-{n}");
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", uuid::Uuid::new_v4().simple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_args_padrao_e_isolado() {
        assert_eq!(acp_args(None, false), vec!["acp"]);
        assert_eq!(
            acp_args(None, true),
            vec!["acp", "--dangerously-skip-permissions"]
        );

        let args = acp_args(Some("trabalho"), true);
        assert_eq!(args[0], "acp");
        assert_eq!(args[1], "--gemini-dir");
        assert!(args[2].ends_with(r"agy-accounts\trabalho\.gemini"));
        assert_eq!(args[3], "--app-data-dir");
        assert_eq!(args[4], APP_DATA_DIR_NAME);
        assert_eq!(args[5], "--dangerously-skip-permissions");
    }

    #[test]
    fn usage_envs_padrao_e_isolado() {
        let def = usage_envs(None);
        assert_eq!(def.len(), 1);
        assert_eq!(def[0].0, "AGY_CLI_DISABLE_AUTO_UPDATE");

        let iso = usage_envs(Some("trabalho"));
        assert!(
            iso.iter()
                .any(|(k, v)| *k == "SSH_CONNECTION" && v == SSH_ISOLATION_VALUE)
        );
        assert!(iso.iter().any(|(k, v)| {
            *k == "USERPROFILE" && v.to_string_lossy().ends_with(r"agy-accounts\trabalho")
        }));
        assert!(iso.iter().any(|(k, v)| {
            *k == "HOME" && v.to_string_lossy().ends_with(r"agy-accounts\trabalho")
        }));
    }

    #[test]
    fn slugify_gera_id_seguro_e_unico() {
        assert_eq!(
            slugify_account_id("Trabalho Principal!", &[]),
            "trabalho-principal"
        );
        assert_eq!(slugify_account_id("Padrão", &[]), "conta");
        assert_eq!(
            slugify_account_id("Trabalho", &["trabalho".into()]),
            "trabalho-2"
        );
        assert_eq!(
            slugify_account_id("Trabalho", &["trabalho".into(), "trabalho-2".into()]),
            "trabalho-3"
        );
    }
}
