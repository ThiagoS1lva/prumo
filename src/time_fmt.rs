//! Formatação de tempos para a UI, em PT-BR.

use chrono::{DateTime, Local, Utc};

/// Tempo compacto da sidebar: "agora", "26m", "21h", "2d".
pub fn compact_since(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - then).num_seconds().max(0);
    if secs < 60 {
        "agora".into()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// Duração até um instante futuro: "2d 17h", "3h 25min", "12min", "menos de 1min".
pub fn until(target: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let mins = (target - now).num_minutes();
    if mins < 1 {
        return "menos de 1min".into();
    }
    let (d, h, m) = (mins / 1440, (mins % 1440) / 60, mins % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}min")
    } else {
        format!("{m}min")
    }
}

/// Data e hora local curtas: "04/12 14:00".
pub fn short_local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%d/%m %H:%M").to_string()
}

/// Data e hora local completas: "04/12/2026 14:00".
pub fn full_local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%d/%m/%Y %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap()
    }

    #[test]
    fn tempo_compacto() {
        assert_eq!(compact_since(now() - Duration::seconds(30), now()), "agora");
        assert_eq!(compact_since(now() - Duration::minutes(26), now()), "26m");
        assert_eq!(compact_since(now() - Duration::hours(21), now()), "21h");
        assert_eq!(compact_since(now() - Duration::days(2), now()), "2d");
        assert_eq!(compact_since(now() + Duration::minutes(5), now()), "agora");
    }

    #[test]
    fn tempo_ate_o_reset() {
        let alvo = now() + Duration::days(2) + Duration::hours(17) + Duration::minutes(3);
        assert_eq!(until(alvo, now()), "2d 17h");
        assert_eq!(until(now() + Duration::minutes(205), now()), "3h 25min");
        assert_eq!(until(now() + Duration::minutes(12), now()), "12min");
        assert_eq!(until(now() - Duration::minutes(1), now()), "menos de 1min");
    }
}
