//! Rastreamento do TTL do cache de prompt do Claude Code (5 min ou 1 h) a partir do `usage`
//! retornado nas respostas `assistant` (ao vivo via `stream-json` ou retomado do JSONL).

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::Value;

/// Limite padrão de contexto (em tokens) a partir do qual o aviso de cache expirado aparece.
pub const DEFAULT_CACHE_WARN_TOKENS: u64 = 50_000;

/// Tempo de vida (TTL) do cache efêmero informado pela API da Anthropic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheTtl {
    FiveMin,
    OneHour,
}

impl CacheTtl {
    pub const fn chrono_duration(self) -> chrono::Duration {
        match self {
            Self::FiveMin => chrono::Duration::minutes(5),
            Self::OneHour => chrono::Duration::hours(1),
        }
    }
}

/// Estado do cache de prompt de uma conversa do Claude.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheState {
    pub last_activity: DateTime<Utc>,
    pub ttl: CacheTtl,
}

impl CacheState {
    pub fn expires_at(self) -> DateTime<Utc> {
        self.last_activity + self.ttl.chrono_duration()
    }

    /// Tempo restante até o cache expirar; `Duration::ZERO` se já expirou.
    pub fn remaining(self, now: DateTime<Utc>) -> Duration {
        (self.expires_at() - now).to_std().unwrap_or(Duration::ZERO)
    }

    pub fn is_expired(self, now: DateTime<Utc>) -> bool {
        now >= self.expires_at()
    }

    /// `true` quando o cache expirou e o contexto da conversa atingiu o limite configurado.
    pub fn should_warn(self, now: DateTime<Utc>, context_tokens: u64, threshold: u64) -> bool {
        threshold > 0 && context_tokens >= threshold && self.is_expired(now)
    }

    /// Atualiza o estado a partir de um objeto `usage` do Claude (`message.usage` ou `result.usage`).
    pub fn update_from_usage(
        current: Option<Self>,
        usage: &Value,
        at: DateTime<Utc>,
    ) -> Option<Self> {
        let ephemeral_1h = usage
            .pointer("/cache_creation/ephemeral_1h_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let ephemeral_5m = usage
            .pointer("/cache_creation/ephemeral_5m_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        if ephemeral_1h > 0 {
            Some(Self {
                last_activity: at,
                ttl: CacheTtl::OneHour,
            })
        } else if ephemeral_5m > 0 {
            Some(Self {
                last_activity: at,
                ttl: CacheTtl::FiveMin,
            })
        } else if cache_read > 0 {
            Some(Self {
                last_activity: at,
                ttl: current.map_or(CacheTtl::FiveMin, |c| c.ttl),
            })
        } else {
            current
        }
    }
}

/// Extrai o tamanho do contexto (`input + cache_creation + cache_read`) de um objeto `usage`.
pub fn context_tokens_from_usage(usage: &Value) -> Option<u64> {
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let create = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let read = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = input.saturating_add(create).saturating_add(read);
    (total > 0).then_some(total)
}

/// Janela de contexto estimada do modelo Claude quando ainda não houve `get_context_usage` ao vivo.
pub fn estimated_claude_window(model: Option<&str>, used: u64) -> u64 {
    if used > 200_000 {
        return 1_000_000;
    }
    let Some(m) = model else {
        return 200_000;
    };
    let lower = m.to_ascii_lowercase();
    if lower.contains("[1m]") || lower.contains("5-5") || lower.contains("5.5") {
        1_000_000
    } else {
        200_000
    }
}

/// Lê o JSONL de uma conversa do Claude (somente leitura) para recuperar o estado do cache e o
/// último tamanho de contexto `(usado, janela)`.
pub fn read_claude_jsonl(path: &Path) -> (Option<CacheState>, Option<(u64, u64)>) {
    let Ok(file) = File::open(path) else {
        return (None, None);
    };
    parse_claude_jsonl(BufReader::new(file))
}

pub fn parse_claude_jsonl(reader: impl BufRead) -> (Option<CacheState>, Option<(u64, u64)>) {
    let mut cache: Option<CacheState> = None;
    let mut last_context: Option<(u64, u64)> = None;

    for line in reader.lines().map_while(Result::ok) {
        if !line.contains(r#""type":"assistant""#) && !line.contains(r#""type": "assistant""#) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
            continue;
        }
        let Some(usage) = v.pointer("/message/usage") else {
            continue;
        };
        let model = v.pointer("/message/model").and_then(Value::as_str);
        if let Some(used) = context_tokens_from_usage(usage) {
            last_context = Some((used, estimated_claude_window(model, used)));
        }
        if let Some(at) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
            .map(|dt| dt.with_timezone(&Utc))
        {
            cache = CacheState::update_from_usage(cache, usage, at);
        }
    }

    (cache, last_context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ts(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn ttl_de_5m_e_1h_com_relogio_simulado() {
        let t0 = ts("2026-12-07T12:00:00Z");
        let usage_5m = json!({
            "input_tokens": 10,
            "cache_creation_input_tokens": 500,
            "cache_read_input_tokens": 0,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 500,
                "ephemeral_1h_input_tokens": 0
            }
        });
        let st = CacheState::update_from_usage(None, &usage_5m, t0).unwrap();
        assert_eq!(st.ttl, CacheTtl::FiveMin);
        assert_eq!(
            st.remaining(t0 + chrono::Duration::minutes(2)),
            Duration::from_secs(180)
        );
        assert!(!st.is_expired(t0 + chrono::Duration::seconds(299)));
        assert!(st.is_expired(t0 + chrono::Duration::seconds(300)));
        assert_eq!(
            st.remaining(t0 + chrono::Duration::minutes(6)),
            Duration::ZERO
        );

        let usage_1h = json!({
            "input_tokens": 2,
            "cache_creation_input_tokens": 296,
            "cache_read_input_tokens": 44_976,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 0,
                "ephemeral_1h_input_tokens": 296
            }
        });
        let st = CacheState::update_from_usage(Some(st), &usage_1h, t0).unwrap();
        assert_eq!(st.ttl, CacheTtl::OneHour);
        assert_eq!(
            st.remaining(t0 + chrono::Duration::minutes(18)),
            Duration::from_secs(42 * 60)
        );
        assert!(!st.is_expired(t0 + chrono::Duration::minutes(59)));
        assert!(st.is_expired(t0 + chrono::Duration::minutes(60)));
    }

    #[test]
    fn leitura_de_cache_renova_horario_mantendo_ttl_anterior() {
        let t0 = ts("2026-12-07T12:00:00Z");
        let t1 = ts("2026-12-07T12:20:00Z");
        let st = CacheState {
            last_activity: t0,
            ttl: CacheTtl::OneHour,
        };
        let read_only = json!({
            "input_tokens": 4,
            "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 60_000,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 0,
                "ephemeral_1h_input_tokens": 0
            }
        });
        let updated = CacheState::update_from_usage(Some(st), &read_only, t1).unwrap();
        assert_eq!(updated.ttl, CacheTtl::OneHour);
        assert_eq!(updated.last_activity, t1);
        assert!(!updated.is_expired(t1 + chrono::Duration::minutes(50)));
    }

    #[test]
    fn aviso_respeita_limite_configuravel_e_expiracao() {
        let t0 = ts("2026-12-07T12:00:00Z");
        let st = CacheState {
            last_activity: t0,
            ttl: CacheTtl::FiveMin,
        };
        let before = t0 + chrono::Duration::minutes(4);
        let after = t0 + chrono::Duration::minutes(6);

        assert!(!st.should_warn(before, 180_000, DEFAULT_CACHE_WARN_TOKENS));
        assert!(!st.should_warn(after, 49_999, DEFAULT_CACHE_WARN_TOKENS));
        assert!(st.should_warn(after, 50_000, DEFAULT_CACHE_WARN_TOKENS));
        assert!(!st.should_warn(after, 180_000, 0));
    }

    #[test]
    fn le_jsonl_com_ttl_de_1h_e_de_5m() {
        let jsonl = concat!(
            r#"{"type":"user","timestamp":"2026-12-07T10:00:00Z","message":{"role":"user","content":"oi"}}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-12-07T10:00:05Z","message":{"model":"claude-sonnet-5-5","usage":{"input_tokens":12,"cache_creation_input_tokens":1200,"cache_read_input_tokens":55000,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":1200}}}}"#,
            "\n",
            r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-12-07T10:01:00Z","message":{"model":"claude-haiku-5-5","usage":{"input_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":0}}}}"#,
            "\n"
        );
        let (cache, ctx) = parse_claude_jsonl(jsonl.as_bytes());
        let cache = cache.expect("cache 1h");
        assert_eq!(cache.ttl, CacheTtl::OneHour);
        assert_eq!(cache.last_activity, ts("2026-12-07T10:00:05Z"));
        assert_eq!(ctx, Some((56_212, 1_000_000)));

        let jsonl_5m = concat!(
            r#"{"type":"assistant","timestamp":"2026-12-07T10:05:00Z","message":{"model":"claude-sonnet-4-5","usage":{"input_tokens":20,"cache_creation_input_tokens":800,"cache_read_input_tokens":60000,"cache_creation":{"ephemeral_5m_input_tokens":800,"ephemeral_1h_input_tokens":0}}}}"#,
            "\n"
        );
        let (cache_5m, ctx_5m) = parse_claude_jsonl(jsonl_5m.as_bytes());
        let cache_5m = cache_5m.expect("cache 5m");
        assert_eq!(cache_5m.ttl, CacheTtl::FiveMin);
        assert_eq!(cache_5m.last_activity, ts("2026-12-07T10:05:00Z"));
        assert_eq!(ctx_5m, Some((60_820, 200_000)));
    }

    #[test]
    fn extrai_ttl_da_captura_real_do_claude() {
        let mut cache = None;
        let t0 = ts("2026-12-07T12:00:00Z");
        for line in include_str!("../../tests/fixtures/stream/captura.ndjson").lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if v.get("type").and_then(Value::as_str) == Some("assistant")
                && let Some(usage) = v.pointer("/message/usage")
            {
                cache = CacheState::update_from_usage(cache, usage, t0);
            }
        }
        let cache = cache.expect("captura real tem ephemeral_1h_input_tokens");
        assert_eq!(cache.ttl, CacheTtl::OneHour);
    }
}
