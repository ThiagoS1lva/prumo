//! Conta dos providers: status, login e logout pelos binários oficiais.
//!
//! O Prumo só dispara `claude auth status|login|logout` e lê o JSON de status. Nunca lê, copia
//! nem guarda token (regra do `CLAUDE.md`): o OAuth acontece todo dentro do `claude`.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{SourceError, probe};

#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// O texto de um erro indica falta de login (sessão expirada, sem conta, token recusado)?
pub fn looks_like_auth_error(text: &str) -> bool {
    const PATTERNS: [&str; 11] = [
        "login",
        "log in",
        "logged in",
        "failed to authenticate",
        "authentication required",
        "authentication_error",
        "oauth",
        "session expired",
        "token expired",
        "invalid api key",
        "unauthorized",
    ];
    let lower = text.to_lowercase();
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// Resultado de `claude auth status --json` (só os campos que a UI mostra).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAuthStatus {
    #[serde(default)]
    pub logged_in: bool,
    #[serde(default)]
    pub email: Option<String>,
    /// "pro", "max"... (assinatura do claude.ai).
    #[serde(default)]
    pub subscription_type: Option<String>,
    /// "claude.ai" ou "console".
    #[serde(default)]
    pub auth_method: Option<String>,
    #[serde(default)]
    pub login_expires_at: Option<DateTime<Utc>>,
}

impl ClaudeAuthStatus {
    /// Rótulo do plano: "Pro", "Max", "Console (API)".
    pub fn plan_label(&self) -> Option<String> {
        if self.auth_method.as_deref() == Some("console") {
            return Some("Console (API)".into());
        }
        let plan = self.subscription_type.as_deref()?.trim();
        let mut chars = plan.chars();
        let first = chars.next()?;
        Some(first.to_uppercase().chain(chars).collect())
    }
}

pub fn parse_claude_status(json: &str) -> Result<ClaudeAuthStatus, SourceError> {
    serde_json::from_str(json.trim()).map_err(|e| {
        SourceError::with_raw(format!("Resposta inesperada do `claude auth`: {e}"), json)
    })
}

/// `claude auth status --json`: não gasta cota nem grava sessão.
pub fn claude_status(cwd: &Path) -> Result<ClaudeAuthStatus, SourceError> {
    let out = probe::run(
        "claude",
        &["auth", "status", "--json"],
        cwd,
        Duration::from_secs(30),
    )?;
    parse_claude_status(&out)
}

/// `claude auth login` num console próprio: o login pode pedir Enter ou colar um código, e o
/// navegador abre a partir dele. Bloqueia até o console fechar; chame numa thread.
pub fn claude_login(cwd: &Path) -> Result<(), SourceError> {
    let mut cmd = Command::new("claude");
    cmd.args(["auth", "login"]).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SourceError::new("`claude` não encontrado no PATH")
        } else {
            SourceError::new(format!("Falha ao abrir o login do Claude: {e}"))
        }
    })?;
    let status = child
        .wait()
        .map_err(|e| SourceError::new(format!("Falha ao aguardar o login do Claude: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new("O login do Claude não foi concluído"))
    }
}

/// `claude auth logout`.
pub fn claude_logout(cwd: &Path) -> Result<(), SourceError> {
    probe::run("claude", &["auth", "logout"], cwd, Duration::from_secs(30))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconhece_erros_de_login() {
        for text in [
            "Failed to authenticate: OAuth session expired and could not be refreshed",
            "Please run /login",
            "Authentication required",
            "Invalid API key · Please run /login",
            "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\"}}",
        ] {
            assert!(looks_like_auth_error(text), "{text}");
        }
        for text in [
            "Formato inesperado",
            "API Error: 529 Overloaded",
            "Prompt is too long",
        ] {
            assert!(!looks_like_auth_error(text), "{text}");
        }
    }

    #[test]
    fn le_o_status_do_claude() {
        // Formato real de `claude auth status --json`, com dados genéricos.
        let json = r#"{
          "loggedIn": true,
          "authMethod": "claude.ai",
          "apiProvider": "firstParty",
          "loginExpiresAt": "2027-01-01T23:58:35.276Z",
          "email": "pessoa@example.com",
          "orgId": "00000000-0000-0000-0000-000000000000",
          "subscriptionType": "pro",
          "planTier": "pro"
        }"#;
        let s = parse_claude_status(json).unwrap();
        assert!(s.logged_in);
        assert_eq!(s.email.as_deref(), Some("pessoa@example.com"));
        assert_eq!(s.plan_label().as_deref(), Some("Pro"));
        assert!(s.login_expires_at.is_some());

        let off = parse_claude_status(r#"{"loggedIn": false}"#).unwrap();
        assert!(!off.logged_in);
        assert_eq!(off.plan_label(), None);
    }
}
