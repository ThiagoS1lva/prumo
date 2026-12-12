//! Cota do Claude pelo pedido de controle `get_usage` do `stream-json`.
//!
//! É o mesmo dado do `/usage`, mas estruturado: janelas com percentual e reset em ISO 8601, sem
//! depender do texto para humanos (que mudou e quebrou o parser em 12/2026). A API é marcada como
//! experimental pelo Claude Code, então `claude_usage::fetch` volta ao `/usage` de texto quando
//! este pedido falha ou não traz janelas. Nenhuma mensagem é enviada: nenhum turno roda e não há
//! gasto de cota. Exemplo real em `tests/fixtures/usage/claude-get-usage.ndjson`.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{SourceError, probe};
use crate::model::{ProviderUsage, UsageGroup, UsageWindow, WindowKind};

const REQUEST_ID: &str = "prumo-1";

pub fn fetch(probe_dir: &Path) -> Result<ProviderUsage, SourceError> {
    let request = json!({
        "type": "control_request",
        "request_id": REQUEST_ID,
        "request": { "subtype": "get_usage" },
    });
    let out = probe::run_input(
        "claude",
        // As mesmas proteções da sondagem de texto: sem sessão gravada e sem os MCPs do usuário.
        &[
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
        ],
        probe_dir,
        &format!("{request}\n"),
        Duration::from_secs(60),
    )?;
    parse(&out)
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    rate_limits: Option<RateLimits>,
    #[serde(default)]
    behaviors: Option<Behaviors>,
}

#[derive(Deserialize)]
struct RateLimits {
    #[serde(default)]
    five_hour: Option<Window>,
    #[serde(default)]
    seven_day: Option<Window>,
    #[serde(default)]
    seven_day_opus: Option<Window>,
    #[serde(default)]
    seven_day_sonnet: Option<Window>,
    #[serde(default)]
    model_scoped: Vec<ScopedWindow>,
}

#[derive(Deserialize)]
struct Window {
    utilization: Option<f64>,
    #[serde(default)]
    utilization_precise: Option<f64>,
    resets_at: Option<String>,
}

#[derive(Deserialize)]
struct ScopedWindow {
    display_name: String,
    #[serde(flatten)]
    window: Window,
}

#[derive(Deserialize)]
struct Behaviors {
    day: Option<Period>,
    week: Option<Period>,
}

#[derive(Deserialize)]
struct Period {
    #[serde(default)]
    request_count: u64,
    #[serde(default)]
    session_count: u64,
    #[serde(default)]
    recommendations: Vec<Recommendation>,
    #[serde(default)]
    agents: Vec<Named>,
    #[serde(default)]
    skills: Vec<Named>,
    #[serde(default)]
    mcp_servers: Vec<Named>,
}

#[derive(Deserialize)]
struct Recommendation {
    pct: f64,
    title: String,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
    pct: f64,
}

/// Lê a saída do `claude` (uma linha JSON por evento) e acha a resposta do pedido.
pub fn parse(stdout: &str) -> Result<ProviderUsage, SourceError> {
    let response = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["type"] == "control_response" && v["response"]["request_id"] == REQUEST_ID)
        .ok_or_else(|| SourceError::with_raw("Sem resposta do get_usage do Claude", stdout))?;
    let response = &response["response"];
    if response["subtype"] != "success" {
        let error = response["error"].as_str().unwrap_or("erro sem mensagem");
        return Err(SourceError::with_raw(
            format!("O get_usage do Claude falhou: {error}"),
            stdout,
        ));
    }
    let usage: Usage = serde_json::from_value(response["response"].clone()).map_err(|e| {
        SourceError::with_raw(format!("Resposta inesperada do get_usage: {e}"), stdout)
    })?;
    // Sem assinatura ou sem login vem `rate_limits: null`: quem chama cai no `/usage` de texto,
    // que sabe distinguir os dois casos.
    let limits = usage
        .rate_limits
        .ok_or_else(|| SourceError::with_raw("O get_usage do Claude não trouxe cotas", stdout))?;

    let mut windows = Vec::new();
    let mut push = |label: String, kind, window: Option<&Window>| {
        let Some(w) = window else { return };
        let Some(used_percent) = used_percent(w) else {
            return;
        };
        if windows.iter().any(|x: &UsageWindow| x.label == label) {
            return;
        }
        windows.push(UsageWindow {
            label,
            kind,
            used_percent,
            resets_at: w.resets_at.as_deref().and_then(parse_time),
            not_started: false,
        });
    };
    push(
        "Sessão".into(),
        WindowKind::Session,
        limits.five_hour.as_ref(),
    );
    push(
        "Semanal".into(),
        WindowKind::Weekly,
        limits.seven_day.as_ref(),
    );
    push(
        "Semanal · Opus".into(),
        WindowKind::Weekly,
        limits.seven_day_opus.as_ref(),
    );
    push(
        "Semanal · Sonnet".into(),
        WindowKind::Weekly,
        limits.seven_day_sonnet.as_ref(),
    );
    for scoped in &limits.model_scoped {
        push(
            format!("Semanal · {}", scoped.display_name),
            WindowKind::Weekly,
            Some(&scoped.window),
        );
    }
    if windows.is_empty() {
        return Err(SourceError::with_raw(
            "O get_usage do Claude não trouxe janelas de cota",
            stdout,
        ));
    }

    Ok(ProviderUsage {
        groups: vec![UsageGroup {
            name: None,
            windows,
        }],
        details: usage.behaviors.as_ref().and_then(details),
        spend: None,
    })
}

/// O valor com uma casa é o de exibir; o inteiro é o que diz se o limite foi atingido (uma conta
/// bloqueada pode ler 99,8 no preciso).
fn used_percent(w: &Window) -> Option<f64> {
    match (w.utilization, w.utilization_precise) {
        (Some(u), _) if u >= 100.0 => Some(u),
        (_, Some(p)) => Some(p),
        (u, None) => u,
    }
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Texto do tooltip no formato do "What's contributing" do `/usage`.
fn details(b: &Behaviors) -> Option<String> {
    let mut out = String::new();
    for (name, period) in [("Last 24h", &b.day), ("Last 7d", &b.week)] {
        let Some(p) = period else { continue };
        if p.request_count == 0 {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "{name} · {} requests · {} {}",
            p.request_count,
            p.session_count,
            if p.session_count == 1 {
                "session"
            } else {
                "sessions"
            }
        );
        for r in &p.recommendations {
            let _ = write!(out, "  {:.0}%  {}", r.pct, r.title);
            if let Some(d) = r.detail.as_deref().filter(|d| !d.is_empty()) {
                let _ = write!(out, " · {d}");
            }
            out.push('\n');
        }
        // Como no texto do `/usage`: skills com a barra do comando.
        for (label, prefix, items) in [
            ("Top skills", "/", &p.skills),
            ("Top subagents", "", &p.agents),
            ("Top MCP servers", "", &p.mcp_servers),
        ] {
            if let Some(top) = items.first() {
                let _ = writeln!(out, "  {label}: {prefix}{} {:.0}%", top.name, top.pct);
            }
        }
    }
    let out = out.trim_end().to_string();
    (!out.is_empty()).then(|| {
        format!(
            "What's contributing to your usage?\n\
             Approximate · sessions on this machine only · shares overlap\n\n{out}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Timelike};

    const FIXTURE: &str = include_str!("../../tests/fixtures/usage/claude-get-usage.ndjson");

    fn response(inner: Value) -> String {
        json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": REQUEST_ID, "response": inner },
        })
        .to_string()
    }

    #[test]
    fn fixture_real_traz_sessao_e_semana() {
        let usage = parse(FIXTURE).unwrap();
        let w = &usage.groups[0].windows;
        assert_eq!(w.len(), 2);

        assert_eq!(
            (w[0].label.as_str(), w[0].kind),
            ("Sessão", WindowKind::Session)
        );
        assert_eq!(w[0].used_percent, 11.4);
        let r = w[0].resets_at.unwrap();
        assert_eq!((r.month(), r.day(), r.hour(), r.minute()), (12, 12, 15, 49));

        assert_eq!(
            (w[1].label.as_str(), w[1].kind),
            ("Semanal", WindowKind::Weekly)
        );
        assert_eq!(w[1].used_percent, 8.0);
        let r = w[1].resets_at.unwrap();
        assert_eq!((r.month(), r.day(), r.hour(), r.minute()), (12, 18, 16, 59));

        let details = usage.details.unwrap();
        assert!(details.starts_with("What's contributing"), "{details}");
        assert!(
            details.contains("Last 24h · 51 requests · 1 session"),
            "{details}"
        );
        assert!(details.contains("Turn off MCP servers you don't use · 33k tokens"));
        assert!(
            details.contains("Top skills: /skill-exemplo 3%"),
            "{details}"
        );
    }

    #[test]
    fn semanais_por_modelo_viram_janelas_proprias_sem_repetir() {
        let w = |u: f64| json!({ "utilization": u, "resets_at": "2026-12-18T16:59:59+00:00" });
        let out = response(json!({
            "rate_limits": {
                "five_hour": w(10.0),
                "seven_day": w(20.0),
                "seven_day_opus": w(30.0),
                "model_scoped": [
                    { "display_name": "Opus", "utilization": 30.0, "resets_at": null },
                    { "display_name": "Fable", "utilization": 40.0, "resets_at": null },
                ],
            },
        }));
        let usage = parse(&out).unwrap();
        let labels: Vec<_> = usage.groups[0]
            .windows
            .iter()
            .map(|w| (w.label.as_str(), w.used_percent))
            .collect();
        assert_eq!(
            labels,
            [
                ("Sessão", 10.0),
                ("Semanal", 20.0),
                ("Semanal · Opus", 30.0),
                ("Semanal · Fable", 40.0),
            ]
        );
        assert!(usage.details.is_none());
    }

    #[test]
    fn limite_atingido_usa_o_inteiro_e_nao_o_preciso() {
        let out = response(json!({
            "rate_limits": {
                "five_hour": { "utilization": 100, "utilization_precise": 99.8, "resets_at": null },
            },
        }));
        assert_eq!(
            parse(&out).unwrap().groups[0].windows[0].used_percent,
            100.0
        );
    }

    #[test]
    fn sem_login_ou_sem_assinatura_e_erro_para_cair_no_texto() {
        // Capturado com uma `CLAUDE_CONFIG_DIR` vazia (sem login).
        let out = response(json!({
            "subscription_type": null,
            "rate_limits_available": false,
            "rate_limits": null,
            "behaviors": null,
        }));
        assert!(parse(&out).is_err());
    }

    #[test]
    fn pedido_desconhecido_ou_saida_sem_resposta_e_erro() {
        let failed = json!({
            "type": "control_response",
            "response": { "subtype": "error", "request_id": REQUEST_ID, "error": "Unknown subtype" },
        })
        .to_string();
        let err = parse(&failed).unwrap_err();
        assert!(err.message.contains("Unknown subtype"), "{}", err.message);
        assert!(parse("").is_err());
        assert!(parse("{\"type\":\"system\"}").is_err());
    }
}
