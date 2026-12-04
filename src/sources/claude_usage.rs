//! Cota do Claude via `claude -p /usage --output-format json --no-session-persistence
//! --strict-mcp-config`.
//!
//! O campo `result` é texto para humanos, por exemplo:
//! `Current session: 10% used · resets Dec 2, 1:10am (America/Sao_Paulo)`.
//! O horário vem no fuso local da máquina, sem ano. Exemplo real em
//! `tests/fixtures/usage/claude-usage.json`.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use regex::Regex;
use serde::Deserialize;

use super::{SourceError, probe};
use crate::model::{Provider, ProviderUsage, UsageGroup, UsageWindow, WindowKind};

pub fn fetch(probe_dir: &Path) -> Result<ProviderUsage, SourceError> {
    let out = probe::run(
        "claude",
        // Sem `--no-session-persistence`, cada sondagem grava uma sessão em ~/.claude/projects.
        // Sem `--strict-mcp-config`, cada sondagem sobe os servidores MCP do usuário (`cmd /c npx`)
        // e o `taskkill` que os encerra, que piscam consoles no Windows.
        &[
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--no-session-persistence",
            "--strict-mcp-config",
        ],
        probe_dir,
        Duration::from_secs(60),
    )
    .map_err(|e| e.check_login(Provider::Claude))?;
    parse(&out, Local::now())
}

#[derive(Deserialize)]
struct Output {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: String,
}

static WINDOW_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^Current (session|week)(?: \(([^)]*)\))?: (\d+(?:\.\d+)?)% used(?:\s*·\s*resets (.+?)(?: \(([^)]+)\))?)?\s*$",
    )
    .unwrap()
});

static RESET_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]* (\d{1,2}),?\s+(?:at\s+)?)?(\d{1,2})(?::(\d{2}))?\s*(am|pm)$",
    )
    .unwrap()
});

pub fn parse(json: &str, now: DateTime<Local>) -> Result<ProviderUsage, SourceError> {
    let out: Output = serde_json::from_str(json.trim()).map_err(|e| {
        SourceError::with_raw(format!("Resposta inesperada do `claude`: {e}"), json)
    })?;
    let text = out.result.replace("\r\n", "\n");
    if out.is_error {
        return Err(
            SourceError::with_raw("O Claude retornou um erro", text).check_login(Provider::Claude)
        );
    }

    let mut windows = Vec::new();
    for line in text.lines() {
        let Some(c) = WINDOW_LINE.captures(line.trim()) else {
            continue;
        };
        let kind = if &c[1] == "session" {
            WindowKind::Session
        } else {
            WindowKind::Weekly
        };
        let label = match (kind, c.get(2).map(|m| m.as_str())) {
            (WindowKind::Session, _) => "Sessão".to_string(),
            (WindowKind::Weekly, None | Some("all models")) => "Semanal".to_string(),
            (WindowKind::Weekly, Some(scope)) => format!("Semanal · {scope}"),
        };
        let used_percent: f64 = c[3].parse().unwrap_or(0.0);
        let resets_at = c.get(4).and_then(|m| parse_reset(m.as_str(), now));
        windows.push(UsageWindow {
            label,
            kind,
            used_percent,
            resets_at,
            not_started: false,
        });
    }

    if windows.is_empty() {
        return Err(
            SourceError::with_raw("Formato do /usage do Claude mudou", text)
                .check_login(Provider::Claude),
        );
    }

    let details = text
        .find("What's contributing")
        .map(|i| text[i..].trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(ProviderUsage {
        groups: vec![UsageGroup {
            name: None,
            windows,
        }],
        details,
    })
}

/// Interpreta "Dec 2, 1:10am", "Dec 4, 2pm" ou só "5pm" no fuso local.
fn parse_reset(s: &str, now: DateTime<Local>) -> Option<DateTime<Utc>> {
    let c = RESET_TIME.captures(s.trim())?;
    let mut hour: u32 = c[3].parse().ok()?;
    let minute: u32 = c.get(4).map_or(Some(0), |m| m.as_str().parse().ok())?;
    if hour == 0 || hour > 12 || minute > 59 {
        return None;
    }
    let pm = c[5].eq_ignore_ascii_case("pm");
    if hour == 12 {
        hour = 0;
    }
    if pm {
        hour += 12;
    }

    let at = |date: NaiveDate| -> Option<DateTime<Local>> {
        Local
            .from_local_datetime(&date.and_hms_opt(hour, minute, 0)?)
            .earliest()
    };

    let local = match (c.get(1), c.get(2)) {
        (Some(month), Some(day)) => {
            let month = month_number(month.as_str())?;
            let day: u32 = day.as_str().parse().ok()?;
            let this_year = at(NaiveDate::from_ymd_opt(now.year(), month, day)?)?;
            // Sem ano no texto: uma data mais de um dia no passado é do ano que vem.
            if this_year < now - chrono::Duration::days(1) {
                at(NaiveDate::from_ymd_opt(now.year() + 1, month, day)?)?
            } else {
                this_year
            }
        }
        _ => {
            let today = at(now.date_naive())?;
            if today < now {
                at(now.date_naive().succ_opt()?)?
            } else {
                today
            }
        }
    };
    Some(local.with_timezone(&Utc))
}

fn month_number(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let prefix = name.get(..3)?.to_lowercase();
    MONTHS
        .iter()
        .position(|m| *m == prefix)
        .map(|i| i as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    const FIXTURE: &str = include_str!("../../tests/fixtures/usage/claude-usage.json");

    fn now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 1, 22, 0, 0).unwrap()
    }

    fn local(dt: DateTime<Utc>) -> DateTime<Local> {
        dt.with_timezone(&Local)
    }

    #[test]
    fn fixture_real_tem_sessao_e_semanal() {
        let usage = parse(FIXTURE, now()).unwrap();
        let w = &usage.groups[0].windows;
        assert_eq!(w.len(), 2);

        assert_eq!(w[0].label, "Sessão");
        assert_eq!(w[0].kind, WindowKind::Session);
        assert_eq!(w[0].used_percent, 10.0);
        let r = local(w[0].resets_at.unwrap());
        assert_eq!((r.month(), r.day(), r.hour(), r.minute()), (12, 2, 1, 10));

        assert_eq!(w[1].label, "Semanal");
        assert_eq!(w[1].kind, WindowKind::Weekly);
        assert_eq!(w[1].used_percent, 32.0);
        let r = local(w[1].resets_at.unwrap());
        assert_eq!((r.month(), r.day(), r.hour(), r.minute()), (12, 4, 14, 0));

        let details = usage.details.unwrap();
        assert!(details.starts_with("What's contributing"));
        assert!(details.contains("Last 7d"));
    }

    #[test]
    fn reset_em_janeiro_visto_de_dezembro_e_do_ano_seguinte() {
        let r = local(parse_reset("Jan 3, 9am", now()).unwrap());
        assert_eq!((r.year(), r.month(), r.day(), r.hour()), (2027, 1, 3, 9));
    }

    #[test]
    fn reset_so_com_hora_e_hoje_ou_amanha() {
        let r = local(parse_reset("11pm", now()).unwrap());
        assert_eq!((r.day(), r.hour()), (1, 23));
        let r = local(parse_reset("8am", now()).unwrap());
        assert_eq!((r.day(), r.hour()), (2, 8));
    }

    #[test]
    fn meio_dia_e_meia_noite() {
        let r = local(parse_reset("Dec 5, 12pm", now()).unwrap());
        assert_eq!(r.hour(), 12);
        let r = local(parse_reset("Dec 5, 12:30am", now()).unwrap());
        assert_eq!((r.hour(), r.minute()), (0, 30));
    }

    #[test]
    fn janela_semanal_por_modelo_ganha_rotulo_proprio() {
        let json = serde_json::json!({
            "is_error": false,
            "result": "Current week (Opus): 5% used · resets Dec 4, 2pm (America/Sao_Paulo)"
        })
        .to_string();
        let usage = parse(&json, now()).unwrap();
        assert_eq!(usage.groups[0].windows[0].label, "Semanal · Opus");
    }

    #[test]
    fn texto_sem_janelas_vira_erro_com_texto_bruto() {
        let json =
            serde_json::json!({"is_error": false, "result": "Algo novo e diferente"}).to_string();
        let err = parse(&json, now()).unwrap_err();
        assert_eq!(err.message, "Formato do /usage do Claude mudou");
        assert_eq!(err.raw.as_deref(), Some("Algo novo e diferente"));
        assert!(!err.needs_login);
    }

    #[test]
    fn pedido_de_login_vira_mensagem_especifica() {
        let json =
            serde_json::json!({"is_error": false, "result": "Please run /login"}).to_string();
        let err = parse(&json, now()).unwrap_err();
        assert!(err.message.contains("login"));
        assert!(err.needs_login);

        // Sessão OAuth expirada: não tem a palavra "login", e antes virava "Formato mudou".
        let expired = "Failed to authenticate: OAuth session expired and could not be refreshed";
        for is_error in [false, true] {
            let json = serde_json::json!({"is_error": is_error, "result": expired}).to_string();
            let err = parse(&json, now()).unwrap_err();
            assert!(err.needs_login, "{err:?}");
            assert_eq!(err.raw.as_deref(), Some(expired));
        }
    }
}
