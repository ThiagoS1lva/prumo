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
use crate::i18n::{Language, sources as i18n};

#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// O texto de um erro indica falta de login (sessão expirada, sem conta, token recusado)?
pub fn looks_like_auth_error(text: &str) -> bool {
    const PATTERNS: [&str; 16] = [
        "login",
        "log in",
        "logged in",
        "sign in",
        "signed in",
        "failed to authenticate",
        "authentication required",
        "authentication_error",
        "oauth",
        "session expired",
        "token expired",
        "invalid api key",
        "unauthorized",
        "requiresopenai",
        "account authentication required",
        "not authenticated",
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

#[allow(dead_code)]
pub fn parse_claude_status(json: &str) -> Result<ClaudeAuthStatus, SourceError> {
    parse_claude_status_for(Language::PtBr, json)
}

pub fn parse_claude_status_for(
    lang: Language,
    json: &str,
) -> Result<ClaudeAuthStatus, SourceError> {
    serde_json::from_str(json.trim())
        .map_err(|e| SourceError::with_raw(i18n::claude_auth_unexpected_response(lang, &e), json))
}

/// `claude auth status --json`: não gasta cota nem grava sessão.
pub fn claude_status(cwd: &Path) -> Result<ClaudeAuthStatus, SourceError> {
    claude_status_for(Language::PtBr, cwd)
}

pub fn claude_status_for(lang: Language, cwd: &Path) -> Result<ClaudeAuthStatus, SourceError> {
    let out = probe::run(
        "claude",
        &["auth", "status", "--json"],
        cwd,
        Duration::from_secs(30),
    )?;
    parse_claude_status_for(lang, &out)
}

/// `claude auth login` num console próprio: o login pode pedir Enter ou colar um código, e o
/// navegador abre a partir dele. Bloqueia até o console fechar; chame numa thread.
pub fn claude_login(cwd: &Path) -> Result<(), SourceError> {
    claude_login_for(Language::PtBr, cwd)
}

pub fn claude_login_for(lang: Language, cwd: &Path) -> Result<(), SourceError> {
    let mut cmd = Command::new(probe::resolve_binary("claude"));
    cmd.args(["auth", "login"]).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SourceError::new(i18n::claude_not_found_in_path(lang))
        } else {
            SourceError::new(i18n::claude_login_spawn_failed(lang, &e))
        }
    })?;
    let status = child
        .wait()
        .map_err(|e| SourceError::new(i18n::claude_login_wait_failed(lang, &e)))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new(i18n::claude_login_incomplete(lang)))
    }
}

/// `claude auth logout`.
pub fn claude_logout(cwd: &Path) -> Result<(), SourceError> {
    probe::run("claude", &["auth", "logout"], cwd, Duration::from_secs(30))?;
    Ok(())
}

/// `agy acp --login` num console próprio: abre o login oficial do Google no navegador e encerra ao
/// concluir. Bloqueia até o console fechar; chame numa thread.
#[allow(dead_code)]
pub fn agy_login_for(lang: Language, cwd: &Path) -> Result<(), SourceError> {
    let mut cmd = Command::new(probe::resolve_binary("agy"));
    cmd.args(["acp", "--login"]).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SourceError::new(i18n::agy_not_found_in_path(lang))
        } else {
            SourceError::new(i18n::agy_login_spawn_failed(lang, &e))
        }
    })?;
    let status = child
        .wait()
        .map_err(|e| SourceError::new(i18n::agy_login_wait_failed(lang, &e)))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new(i18n::agy_login_incomplete(lang)))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexAuthStatus {
    pub logged_in: bool,
    pub email: Option<String>,
    pub plan_type: Option<String>,
    pub workspace_name: Option<String>,
    pub requires_openai_auth: bool,
}

pub fn parse_codex_status(value: serde_json::Value) -> Result<CodexAuthStatus, SourceError> {
    let account = value.get("account").filter(|account| !account.is_null());
    let Some(account) = account else {
        return Ok(CodexAuthStatus {
            logged_in: false,
            email: None,
            plan_type: None,
            workspace_name: None,
            requires_openai_auth: value
                .get("requiresOpenaiAuth")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        });
    };
    Ok(CodexAuthStatus {
        logged_in: true,
        email: account
            .get("email")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        plan_type: account
            .get("planType")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        workspace_name: account
            .get("workspaceName")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        requires_openai_auth: value
            .get("requiresOpenaiAuth")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}

pub fn codex_status(binary: Option<&Path>, cwd: &Path) -> Result<CodexAuthStatus, SourceError> {
    let mut rpc =
        crate::sources::codex_rpc::CodexRpc::spawn(binary, cwd, &eframe::egui::Context::default())
            .map_err(|error| SourceError::new(error.to_string()))?;
    rpc.initialize(
        "prumo",
        "Prumo",
        env!("CARGO_PKG_VERSION"),
        Duration::from_secs(10),
    )
    .map_err(|error| {
        SourceError::new(error.to_string()).check_login(crate::model::Provider::Codex)
    })?;
    let account = rpc
        .request(
            "account/read",
            serde_json::json!({}),
            Duration::from_secs(10),
        )
        .map_err(|error| {
            SourceError::new(error.to_string()).check_login(crate::model::Provider::Codex)
        })?;
    parse_codex_status(account)
}

pub fn codex_login(binary: Option<&Path>, cwd: &Path) -> Result<(), SourceError> {
    codex_login_for(Language::PtBr, binary, cwd)
}

pub fn codex_login_for(
    lang: Language,
    binary: Option<&Path>,
    cwd: &Path,
) -> Result<(), SourceError> {
    codex_cli_action(lang, binary, cwd, "login")
}

pub fn codex_logout(binary: Option<&Path>, cwd: &Path) -> Result<(), SourceError> {
    codex_logout_for(Language::PtBr, binary, cwd)
}

pub fn codex_logout_for(
    lang: Language,
    binary: Option<&Path>,
    cwd: &Path,
) -> Result<(), SourceError> {
    codex_cli_action(lang, binary, cwd, "logout")
}

fn codex_cli_action(
    lang: Language,
    binary: Option<&Path>,
    cwd: &Path,
    action: &str,
) -> Result<(), SourceError> {
    let binary = crate::sources::codex_bin::find(binary)
        .ok_or_else(|| SourceError::new(i18n::codex_not_found(lang)))?;
    let mut command = Command::new(binary);
    command.arg(action).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    let mut child = command
        .spawn()
        .map_err(|error| SourceError::new(i18n::codex_console_spawn_failed(lang, &error)))?;
    let status = child
        .wait()
        .map_err(|error| SourceError::new(i18n::codex_action_wait_failed(lang, action, &error)))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new(i18n::codex_action_incomplete(
            lang, action,
        )))
    }
}

/// Integração do OpenCode com conta salva. Só nome e quantidade: rótulos e IDs de credencial
/// não saem de `opencode auth list`.
#[derive(Debug, Clone, PartialEq)]
pub struct OpencodeIntegration {
    pub id: String,
    pub name: String,
    pub connections: usize,
}

/// `opencode auth list --format json`, sem as entradas de OAuth de MCP (`mcp_*`).
pub fn parse_opencode_status(
    lang: Language,
    json: &str,
) -> Result<Vec<OpencodeIntegration>, SourceError> {
    let rows: Vec<serde_json::Value> = serde_json::from_str(json.trim())
        .map_err(|e| SourceError::with_raw(i18n::opencode_auth_unexpected(lang, &e), json))?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?.trim();
            let connections = row["connections"].as_array().map_or(0, Vec::len);
            if id.is_empty() || id.starts_with("mcp_") || connections == 0 {
                return None;
            }
            let name = row["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            Some(OpencodeIntegration {
                id: id.into(),
                name: name.unwrap_or(id).into(),
                connections,
            })
        })
        .collect())
}

/// Não abre sessão nem gasta cota; nunca chama `auth export`.
pub fn opencode_status(
    lang: Language,
    binary: &Path,
    cwd: &Path,
) -> Result<Vec<OpencodeIntegration>, SourceError> {
    let bin = binary.to_string_lossy();
    let out = probe::run_raw(
        &bin,
        &["auth", "list", "--format", "json"],
        cwd,
        Duration::from_secs(30),
    )
    .map_err(|e| e.into_source_error("opencode"))?;
    if !out.success {
        return Err(SourceError::with_raw(
            i18n::opencode_action_incomplete(lang, "auth list"),
            out.stderr,
        )
        .check_login(crate::model::Provider::Opencode));
    }
    parse_opencode_status(lang, &out.stdout)
}

/// Login e logout interativos num console próprio. Bloqueia até o console fechar.
pub fn opencode_console(
    lang: Language,
    binary: &Path,
    args: &[&str],
    cwd: &Path,
) -> Result<(), SourceError> {
    debug_assert!(!args.contains(&"export"));
    let mut cmd = Command::new(binary);
    cmd.args(args).current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NEW_CONSOLE);
    }
    let action = args.join(" ");
    let status = cmd
        .spawn()
        .and_then(|mut child| child.wait())
        .map_err(|e| SourceError::new(i18n::opencode_console_failed(lang, &e)))?;
    if status.success() {
        Ok(())
    } else {
        Err(SourceError::new(i18n::opencode_action_incomplete(
            lang, &action,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "roda `opencode auth list` instalado; imprime só a contagem"]
    fn dados_reais_opencode_conta() {
        let bin = crate::sources::opencode_bin::find(None).unwrap();
        let cwd = std::env::current_dir().unwrap();
        let list = opencode_status(Language::PtBr, &bin, &cwd).unwrap();
        println!("{} integrações com conta", list.len());
    }

    #[test]
    fn le_status_do_opencode_sem_credenciais_nem_mcp() {
        // Formato de `opencode auth list --format json` (v2.0.28), com valores genéricos.
        let json = r#"[
          {"id":"provedor-a","name":"Provedor A","connections":[
            {"type":"credential","id":"cred_exemplo","label":"padrao","method":"key"},
            {"type":"env"}]},
          {"id":"provedor-b","name":"","connections":[{"type":"credential","method":"oauth"}]},
          {"id":"sem-conta","name":"Sem conta","connections":[]},
          {"id":"mcp_0000","name":"supabase-app","connections":[{"type":"credential"}]}
        ]"#;
        let list = parse_opencode_status(Language::PtBr, json).unwrap();
        assert_eq!(
            list,
            [
                OpencodeIntegration {
                    id: "provedor-a".into(),
                    name: "Provedor A".into(),
                    connections: 2,
                },
                OpencodeIntegration {
                    id: "provedor-b".into(),
                    name: "provedor-b".into(),
                    connections: 1,
                },
            ]
        );
        assert!(
            parse_opencode_status(Language::PtBr, "[]")
                .unwrap()
                .is_empty()
        );
        assert!(parse_opencode_status(Language::En, "Usage: opencode").is_err());
    }

    #[test]
    fn reconhece_erros_de_login() {
        for text in [
            "Failed to authenticate: OAuth session expired and could not be refreshed",
            "Please run /login",
            "Authentication required",
            "Invalid API key · Please run /login",
            "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\"}}",
            "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.",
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

    #[test]
    fn le_status_de_conta_codex_sem_expor_credenciais() {
        let logged_in = parse_codex_status(serde_json::json!({"account":{"type":"chatgpt","email":"pessoa@example.com","planType":"plus","workspaceName":"Personal"},"requiresOpenaiAuth":false})).unwrap();
        assert!(logged_in.logged_in);
        assert_eq!(logged_in.email.as_deref(), Some("pessoa@example.com"));
        assert_eq!(logged_in.plan_type.as_deref(), Some("plus"));
        let logged_out =
            parse_codex_status(serde_json::json!({"account":null,"requiresOpenaiAuth":true}))
                .unwrap();
        assert!(!logged_out.logged_in);
        assert!(logged_out.requires_openai_auth);
    }
}
