//! Cota e gasto do OpenCode. A rota oficial de limites (`/api/experimental/usage/limits`) vale
//! quando existir e tiver o formato esperado; senão, o gasto local em US$ das mensagens deste
//! PC, com o rótulo "estimado". Gasto nunca vira percentual (veja `model::Spend`).
use super::opencode_sessions::{columns, open};
use super::{SourceError, probe};
use crate::model::{
    Provider, ProviderUsage, Spend, Tokens, UsageEvent, UsageGroup, UsageWindow, WindowKind,
};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// `go.rolling/weekly/monthly` com `percent`, `limited` e `resetsAt`. Qualquer outra forma é
/// tratada como ausente (a rota é experimental e respondia 404 na v2.0.28).
pub fn parse_limits(v: &Value) -> Option<ProviderUsage> {
    let go = v.get("go")?.as_object()?;
    let mut windows = Vec::new();
    for (key, kind, label) in [
        ("rolling", WindowKind::Session, "Sessão"),
        ("weekly", WindowKind::Weekly, "Semanal"),
        ("monthly", WindowKind::Monthly, "Mensal"),
    ] {
        let Some(w) = go.get(key) else { continue };
        let percent = w.get("percent")?.as_f64()?;
        let resets_at = match w.get("resetsAt") {
            Some(Value::String(s)) => Some(DateTime::parse_from_rfc3339(s).ok()?.to_utc()),
            Some(Value::Number(n)) => Some(DateTime::from_timestamp_millis(n.as_i64()?)?),
            None | Some(Value::Null) => None,
            Some(_) => return None,
        };
        // `limited` é o bloqueio de verdade: acende o vermelho mesmo com percentual menor.
        let limited = w.get("limited").and_then(Value::as_bool) == Some(true);
        windows.push(UsageWindow {
            label: label.into(),
            kind,
            used_percent: if limited {
                100.0
            } else {
                percent.clamp(0.0, 100.0)
            },
            resets_at,
            not_started: false,
        });
    }
    if windows.is_empty() {
        return None;
    }
    let details = v
        .pointer("/workspace/name")
        .and_then(Value::as_str)
        .map(|name| format!("Workspace: {name}"));
    Some(ProviderUsage {
        groups: vec![UsageGroup {
            name: None,
            windows,
        }],
        details,
        spend: None,
    })
}

/// Uma linha por mensagem `assistant`. A mesma mensagem pode estar nos dois esquemas (a migração
/// copia `message` para `session_message` com o mesmo id): vale a de `session_message`.
pub fn read_events(path: &Path) -> Result<Vec<UsageEvent>> {
    let db = open(path)?;
    let sessions = session_tree(&db)?;
    let mut parts = Vec::new();
    let current = columns(&db, "session_message")?;
    let legacy = columns(&db, "message")?;
    let has = |cols: &std::collections::HashSet<String>, names: &[&str]| {
        names.iter().all(|n| cols.contains(*n))
    };
    let time = |cols: &std::collections::HashSet<String>| {
        if cols.contains("time_created") {
            "COALESCE(m.time_created, json_extract(m.data,'$.time.created'))"
        } else {
            "json_extract(m.data,'$.time.created')"
        }
    };
    let fields = "json_extract(m.data,'$.cost'), json_extract(m.data,'$.tokens.input'), \
        json_extract(m.data,'$.tokens.output'), json_extract(m.data,'$.tokens.reasoning'), \
        json_extract(m.data,'$.tokens.cache.read'), json_extract(m.data,'$.tokens.cache.write')";
    let v2 = has(&current, &["id", "session_id", "type", "data"]);
    if v2 {
        parts.push(format!(
            "SELECT m.session_id, {}, {fields}, json_extract(m.data,'$.model.providerID'), \
             json_extract(m.data,'$.model.id') FROM session_message m \
             WHERE m.type='assistant' AND json_valid(m.data)",
            time(&current)
        ));
    }
    if has(&legacy, &["id", "session_id", "data"]) {
        let shadow = if v2 {
            "AND NOT EXISTS (SELECT 1 FROM session_message s WHERE s.id=m.id)"
        } else {
            ""
        };
        parts.push(format!(
            "SELECT m.session_id, {}, {fields}, json_extract(m.data,'$.providerID'), \
             json_extract(m.data,'$.modelID') FROM message m WHERE json_valid(m.data) \
             AND json_extract(m.data,'$.role')='assistant' {shadow}",
            time(&legacy)
        ));
    }
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare(&parts.join(" UNION ALL "))?;
    let rows = stmt.query_map([], |r| {
        let num = |i: usize| r.get::<_, Option<f64>>(i).map(|v| v.unwrap_or(0.0));
        let count = |i: usize| num(i).map(|v| v.max(0.0) as u64);
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<i64>>(1)?,
            num(2)?,
            Tokens {
                input: count(3)?,
                // O raciocínio é cobrado como saída.
                output: count(4)? + count(5)?,
                cache_read: count(6)?,
                cache_write: count(7)?,
            },
            r.get::<_, Option<String>>(8)?,
            r.get::<_, Option<String>>(9)?,
        ))
    })?;
    let mut names: HashMap<String, Arc<str>> = HashMap::new();
    let mut intern = |s: &str| {
        names
            .entry(s.to_owned())
            .or_insert_with(|| s.into())
            .clone()
    };
    let mut events = Vec::new();
    for row in rows {
        let (session, at, cost, tokens, provider, model) = row?;
        let Some(at) = at.and_then(DateTime::from_timestamp_millis) else {
            continue;
        };
        let (root, project) = root_of(&sessions, &session);
        let model = match (provider, model) {
            (Some(p), Some(m)) => format!("{p}/{m}"),
            (_, Some(m)) => m,
            _ => String::new(),
        };
        events.push(UsageEvent {
            at,
            provider: Provider::Opencode,
            usd: Some(cost.max(0.0)),
            tokens,
            model: intern(&model),
            session: intern(root),
            project: intern(project),
        });
    }
    Ok(events)
}

/// `id → (parent_id, directory)` das duas tabelas de sessão (a atual prevalece).
fn session_tree(db: &Connection) -> Result<HashMap<String, (Option<String>, String)>> {
    let mut map = HashMap::new();
    for table in ["session", "session_v2"] {
        let cols = columns(db, table)?;
        if !cols.contains("id") {
            continue;
        }
        let pick = |c: &'static str| if cols.contains(c) { c } else { "NULL" };
        let sql = format!(
            "SELECT id, {}, {} FROM {table}",
            pick("parent_id"),
            pick("directory")
        );
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?;
        for row in rows {
            let (id, parent, dir) = row?;
            map.insert(id, (parent.filter(|p| !p.is_empty()), dir));
        }
    }
    Ok(map)
}

/// Sessão-mãe (subagentes somam na conversa de origem) e a pasta dela.
fn root_of<'a>(
    map: &'a HashMap<String, (Option<String>, String)>,
    id: &'a str,
) -> (&'a str, &'a str) {
    let mut current = id;
    // Limite contra ciclos num banco corrompido.
    for _ in 0..16 {
        match map.get(current) {
            Some((Some(parent), _)) if map.contains_key(parent) => current = parent,
            _ => break,
        }
    }
    let dir = map.get(current).map_or("", |(_, d)| d.as_str());
    (current, dir)
}

/// Gasto das janelas móveis de 5 h, 7 dias e 30 dias até `now`.
pub fn spend(events: &[UsageEvent], now: DateTime<Utc>) -> Spend {
    let sum = |d: Duration| {
        events
            .iter()
            .filter(|e| e.at >= now - d && e.at <= now)
            .filter_map(|e| e.usd)
            // `sum` de f64 vazio dá -0,0 ("-US$ 0,00" na tela).
            .fold(0.0, |total, usd| total + usd)
    };
    Spend {
        session: sum(Duration::hours(5)),
        weekly: sum(Duration::days(7)),
        monthly: sum(Duration::days(30)),
    }
}

/// Rota oficial pelo CLI; na falta dela, o gasto estimado do banco local. Sem banco legível,
/// devolve gasto vazio ("sem dados") com o motivo no tooltip.
pub fn fetch(binary: &Path, cwd: &Path) -> Result<ProviderUsage, SourceError> {
    if let Some(usage) = official(binary, cwd) {
        return Ok(usage);
    }
    let Some(path) = super::opencode_sessions::db_path().filter(|p| p.is_file()) else {
        return Ok(estimated(Spend::default(), None));
    };
    match read_events(&path) {
        Ok(events) => Ok(estimated(spend(&events, Utc::now()), None)),
        Err(e) => Ok(estimated(Spend::default(), Some(e.to_string()))),
    }
}

fn estimated(spend: Spend, details: Option<String>) -> ProviderUsage {
    ProviderUsage {
        groups: Vec::new(),
        details,
        spend: Some(spend),
    }
}

fn official(binary: &Path, cwd: &Path) -> Option<ProviderUsage> {
    let header = format!("x-opencode-directory:{}", cwd.to_str()?);
    let out = probe::run_raw(
        binary.to_str()?,
        &[
            "api",
            "get",
            "/api/experimental/usage/limits",
            "-H",
            &header,
        ],
        cwd,
        std::time::Duration::from_secs(12),
    )
    .ok()?;
    if !out.success {
        return None;
    }
    parse_limits(&serde_json::from_str(&out.stdout).ok()?)
}

#[cfg(test)]
mod tests;
