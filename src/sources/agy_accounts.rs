//! Contas isoladas do Antigravity (`agy`).
//!
//! A conta padrão (`None`) usa o login nativo do Windows (Credential Manager) e `~/.gemini/`.
//! Contas extras (`Some(id)`) vivem em `%LOCALAPPDATA%\prumo\agy-accounts\<id>\.gemini\antigravity-cli`,
//! usando `SSH_CONNECTION` + `--gemini-dir`/`--app-data-dir` no `agy acp` (preservando o
//! `USERPROFILE` real para `git`/`ssh`/`cargo`) e `SSH_CONNECTION` + `USERPROFILE`/`HOME` no
//! `agy -p /usage`. O Prumo nunca lê, copia nem manipula tokens OAuth (regra do `CLAUDE.md`).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

/// Valor sintético de `SSH_CONNECTION` que faz o `agy` usar armazenamento isolado por pasta
/// em vez do slot global do Windows Credential Manager.
pub const SSH_ISOLATION_VALUE: &str = "127.0.0.1 12345 127.0.0.1 22";

/// Nome do diretório de dados do CLI dentro de `.gemini/`.
pub const APP_DATA_DIR_NAME: &str = "antigravity-cli";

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
    fn login_preserva_isolamento() {
        assert_eq!(login_args(None), ["acp", "--login"]);
        let args = login_args(Some("projeto-exemplo"));
        assert_eq!(&args[..3], ["acp", "--login", "--gemini-dir"]);
        assert_eq!(&args[3..], &acp_args(Some("projeto-exemplo"), false)[2..]);
        let mut cmd = Command::new("agy");
        configure_acp_env(&mut cmd, Some("projeto-exemplo"));
        assert!(
            cmd.get_envs().any(|(k, v)| k == "SSH_CONNECTION"
                && v == Some(std::ffi::OsStr::new(SSH_ISOLATION_VALUE)))
        );
    }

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
