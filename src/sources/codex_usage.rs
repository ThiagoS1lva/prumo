//! Leitura de cotas do Codex pelo método oficial `account/rateLimits/read`.

use chrono::DateTime;
use serde::Deserialize;
use serde_json::Value;

use crate::model::{Provider, ProviderUsage, UsageGroup, UsageWindow, WindowKind};
use crate::sources::SourceError;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RateLimits {
    limit_id: String,
    primary: Option<LimitWindow>,
    secondary: Option<LimitWindow>,
    plan_type: Option<String>,
    rate_limit_reached_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LimitWindow {
    used_percent: f64,
    window_duration_mins: u64,
    resets_at: Option<i64>,
}

impl Default for LimitWindow {
    fn default() -> Self {
        Self {
            used_percent: 0.0,
            window_duration_mins: 0,
            resets_at: None,
        }
    }
}

pub fn parse(raw: &str) -> Result<ProviderUsage, SourceError> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        SourceError::with_raw("Resposta de cota do Codex inválida", error.to_string())
    })?;
    parse_value(value)
}

fn parse_value(value: Value) -> Result<ProviderUsage, SourceError> {
    let root = value.get("rateLimits").ok_or_else(|| {
        SourceError::with_raw(
            "A resposta do Codex não trouxe rateLimits",
            value.to_string(),
        )
    })?;
    let mut limits = Vec::new();
    if let Some(by_id) = value.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (id, value) in by_id {
            let mut limit: RateLimits = serde_json::from_value(value.clone()).map_err(|error| {
                SourceError::with_raw("Formato de cota do Codex inválido", error.to_string())
            })?;
            if limit.limit_id.is_empty() {
                limit.limit_id.clone_from(id);
            }
            limits.push(limit);
        }
    }
    if limits.is_empty() {
        let mut limit: RateLimits = serde_json::from_value(root.clone()).map_err(|error| {
            SourceError::with_raw("Formato de cota do Codex inválido", error.to_string())
        })?;
        if limit.limit_id.is_empty() {
            limit.limit_id = "codex".into();
        }
        limits.push(limit);
    }

    let mut groups = Vec::new();
    for limit in limits {
        let mut windows = Vec::new();
        for window in [limit.primary, limit.secondary].into_iter().flatten() {
            let kind = if window.window_duration_mins <= 300 {
                WindowKind::Session
            } else {
                WindowKind::Weekly
            };
            let label = match kind {
                WindowKind::Session => "Sessão".to_string(),
                WindowKind::Weekly | WindowKind::Monthly => "Semanal".to_string(),
            };
            windows.push(UsageWindow {
                label,
                kind,
                used_percent: window.used_percent.clamp(0.0, 100.0),
                resets_at: window
                    .resets_at
                    .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0)),
                not_started: false,
            });
        }
        if !windows.is_empty() {
            groups.push(UsageGroup {
                name: (!groups.is_empty() || limit.limit_id != "codex").then_some(limit.limit_id),
                windows,
            });
        }
    }
    if groups.is_empty() {
        return Err(SourceError::with_raw(
            "O Codex não informou janelas de cota",
            value.to_string(),
        ));
    }

    let plan = root.get("planType").and_then(Value::as_str);
    let reached = root.get("rateLimitReachedType").and_then(Value::as_str);
    let mut details = Vec::new();
    if let Some(plan) = plan {
        details.push(format!("Plano: {plan}"));
    }
    if let Some(reached) = reached {
        details.push(format!("Limite atingido: {reached}"));
    }
    Ok(ProviderUsage {
        groups,
        details: (!details.is_empty()).then(|| details.join(" · ")),
        spend: None,
    })
}

pub fn read(rpc: &mut crate::sources::codex_rpc::CodexRpc) -> Result<ProviderUsage, SourceError> {
    let value = rpc
        .request(
            "account/rateLimits/read",
            serde_json::json!({}),
            std::time::Duration::from_secs(10),
        )
        .map_err(|error| SourceError::new(error.to_string()).check_login(Provider::Codex))?;
    let raw = serde_json::to_string(&value).map_err(|error| {
        SourceError::new(format!("Não foi possível ler a cota do Codex: {error}"))
    })?;
    parse(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_tem_sessao_semanal_e_plano() {
        let raw = include_str!("../../tests/fixtures/usage/codex-ratelimits.json");
        let usage = parse(raw).unwrap();
        assert_eq!(usage.groups.len(), 1);
        assert_eq!(usage.groups[0].windows.len(), 2);
        assert_eq!(usage.groups[0].windows[0].kind, WindowKind::Session);
        assert_eq!(usage.groups[0].windows[0].used_percent, 56.0);
        assert_eq!(usage.groups[0].windows[1].kind, WindowKind::Weekly);
        assert_eq!(usage.groups[0].windows[1].used_percent, 9.0);
        assert_eq!(usage.details.as_deref(), Some("Plano: plus"));
    }

    #[test]
    fn multiplo_limit_id_vira_grupos_nomeados() {
        let raw = r#"{"rateLimits":{"limitId":"codex","primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":1796353430}},"rateLimitsByLimitId":{"codex":{"limitId":"codex","primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":1796353430}},"codex-extra":{"primary":{"usedPercent":35,"windowDurationMins":10080,"resetsAt":1796940230}}}}"#;
        let usage = parse(raw).unwrap();
        assert_eq!(usage.groups.len(), 2);
        assert_eq!(usage.groups[1].name.as_deref(), Some("codex-extra"));
        assert_eq!(usage.groups[1].windows[0].kind, WindowKind::Weekly);
    }
}
