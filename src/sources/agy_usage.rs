//! Cota do Antigravity via `agy usage --json`.
//!
//! Resposta estruturada em `command.data.groups[].buckets[]`, com `window` ("5h" ou "weekly"),
//! `remaining_fraction` e `reset_time`. Exemplo real em `tests/fixtures/usage/agy-usage.json`.
//!
//! Usa o subcomando `agy usage --json` em vez de `agy -p /usage`: sem login, o `-p` abre um fluxo
//! OAuth interativo e trava por 60 s até o timeout, enquanto `agy usage --json` falha na hora com
//! `Please sign in to view account usage`.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use serde::Deserialize;

use super::{SourceError, probe};
use crate::model::{Provider, ProviderUsage, UsageGroup, UsageWindow, WindowKind};

#[allow(dead_code)]
pub fn fetch(probe_dir: &Path) -> Result<ProviderUsage, SourceError> {
    fetch_for_account(probe_dir, None)
}

/// Sonda a cota do Antigravity para a conta padrão (`None`) ou para uma conta extra (`Some(id)`).
pub fn fetch_for_account(
    probe_dir: &Path,
    account_id: Option<&str>,
) -> Result<ProviderUsage, SourceError> {
    // O atualizador em segundo plano do `agy` (`--bg-updater` → `agy --version`) cria um console
    // novo, que o Windows abre como Windows Terminal e pisca. Desligá-lo evita o filho.
    // Roda na desktop invisível: os consoles dos MCPs do usuário nascem onde ninguém vê.
    let owned_envs = super::agy_accounts::usage_envs(account_id);
    let env_refs: Vec<(&str, &std::ffi::OsStr)> = owned_envs
        .iter()
        .map(|(k, v)| (*k, v.as_os_str()))
        .collect();
    let out = probe::run_hidden(
        "agy",
        &["usage", "--json"],
        probe_dir,
        &env_refs,
        Duration::from_secs(60),
    )
    .map_err(|e| e.check_login(Provider::Antigravity))?;
    parse(&out).map_err(|e| e.check_login(Provider::Antigravity))
}

#[derive(Deserialize)]
struct Output {
    command: Option<Command>,
    #[serde(default)]
    response: String,
}

#[derive(Deserialize)]
struct Command {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    #[serde(default)]
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    name: String,
    #[serde(default)]
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
struct Bucket {
    window: String,
    remaining_fraction: f64,
    reset_time: Option<DateTime<Utc>>,
}

pub fn parse(json: &str) -> Result<ProviderUsage, SourceError> {
    let out: Output = serde_json::from_str(json.trim())
        .map_err(|e| SourceError::with_raw(format!("Resposta inesperada do `agy`: {e}"), json))?;
    let Some(command) = out.command else {
        // Sem `command`, o `agy` não reconheceu o /usage e pode ter rodado um turno.
        return Err(SourceError::with_raw(
            "O `agy` não reconheceu o /usage",
            out.response,
        ));
    };

    let groups: Vec<UsageGroup> = command
        .data
        .groups
        .into_iter()
        .map(|g| {
            let mut windows: Vec<UsageWindow> = g
                .buckets
                .into_iter()
                .filter_map(|b| {
                    let (kind, label) = match b.window.as_str() {
                        "5h" => (WindowKind::Session, "Sessão"),
                        "weekly" => (WindowKind::Weekly, "Semanal"),
                        _ => return None,
                    };
                    // Reset em 1970 = janela que ainda não começou a contar.
                    let not_started = b.reset_time.is_none_or(|t| t.year() < 2000);
                    Some(UsageWindow {
                        label: label.to_string(),
                        kind,
                        used_percent: ((1.0 - b.remaining_fraction) * 100.0).clamp(0.0, 100.0),
                        resets_at: if not_started { None } else { b.reset_time },
                        not_started,
                    })
                })
                .collect();
            windows.sort_by_key(|w| w.kind == WindowKind::Weekly);
            UsageGroup {
                name: Some(group_label(&g.name)),
                windows,
            }
        })
        .filter(|g| !g.windows.is_empty())
        .collect();

    if groups.is_empty() {
        return Err(SourceError::with_raw(
            "Formato do /usage do Antigravity mudou",
            json,
        ));
    }
    Ok(ProviderUsage {
        groups,
        details: None,
        spend: None,
    })
}

fn group_label(name: &str) -> String {
    match name {
        "Gemini Models" => "Gemini".into(),
        "Claude and GPT models" => "Claude/GPT".into(),
        other => other.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/usage/agy-usage.json");

    #[test]
    #[ignore = "consulta a cota da conta padrão pelo agy instalado"]
    fn dados_reais_cota_agy() {
        let usage = fetch(&crate::config::probe_dir()).unwrap_or_else(|e| panic!("{}", e.message));
        assert!(!usage.groups.is_empty());
    }

    #[test]
    fn fixture_real_tem_dois_grupos_com_sessao_e_semanal() {
        let usage = parse(FIXTURE).unwrap();
        assert_eq!(usage.groups.len(), 2);

        let gemini = &usage.groups[0];
        assert_eq!(gemini.name.as_deref(), Some("Gemini"));
        assert_eq!(gemini.windows[0].kind, WindowKind::Session);
        assert_eq!(gemini.windows[1].kind, WindowKind::Weekly);
        assert!((gemini.windows[1].used_percent - 12.52).abs() < 0.01);
        assert_eq!(
            gemini.windows[1].resets_at.unwrap().to_rfc3339(),
            "2026-12-08T16:05:08+00:00"
        );

        let terceiros = &usage.groups[1];
        assert_eq!(terceiros.name.as_deref(), Some("Claude/GPT"));
        let sessao = &terceiros.windows[0];
        assert!(sessao.not_started);
        assert!(sessao.resets_at.is_none());
        assert_eq!(sessao.used_percent, 0.0);
    }

    #[test]
    fn sem_command_e_erro_explicito() {
        let err = parse(r#"{"response":"texto do modelo"}"#).unwrap_err();
        assert!(err.message.contains("não reconheceu"));
    }

    #[test]
    fn erro_sign_in_do_agy_usage_marca_needs_login() {
        let err = SourceError::with_raw(
            "`agy` terminou com erro (exit code: 1)",
            "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.",
        )
        .check_login(Provider::Antigravity);
        assert!(err.needs_login, "{err:?}");
        assert!(err.message.contains("Sem login no Antigravity"));
    }
}
