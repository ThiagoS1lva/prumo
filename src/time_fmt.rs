//! Formatação de tempos para a UI (PT-BR e EN).

use chrono::{DateTime, Local, Utc};

use crate::i18n::Language;

/// Tempo compacto da sidebar: "agora"/"now", "26m", "21h", "2d".
pub fn compact_since(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    compact_since_for(Language::PtBr, then, now)
}

/// Tempo compacto da sidebar no idioma escolhido.
pub fn compact_since_for(lang: Language, then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - then).num_seconds().max(0);
    if secs < 60 {
        lang.t("agora", "now").into()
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
    until_for(Language::PtBr, target, now)
}

/// Duração até um instante futuro no idioma escolhido.
pub fn until_for(lang: Language, target: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let mins = (target - now).num_minutes();
    if mins < 1 {
        return lang.t("menos de 1min", "< 1 min").into();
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

/// Data e hora local curtas: "04/12 14:00" (PT-BR) ou "12/04 14:00" (EN).
pub fn short_local(at: DateTime<Utc>) -> String {
    short_local_for(Language::PtBr, at)
}

/// Data e hora local curtas no idioma escolhido.
#[allow(dead_code)]
pub fn short_local_for(lang: Language, at: DateTime<Utc>) -> String {
    let fmt = lang.t("%d/%m %H:%M", "%m/%d %H:%M");
    at.with_timezone(&Local).format(fmt).to_string()
}

/// Data e hora local completas: "04/12/2026 14:00" (PT-BR) ou "12/04/2026 14:00" (EN).
#[allow(dead_code)]
pub fn full_local(at: DateTime<Utc>) -> String {
    full_local_for(Language::PtBr, at)
}

/// Data e hora local completas no idioma escolhido.
#[allow(dead_code)]
pub fn full_local_for(lang: Language, at: DateTime<Utc>) -> String {
    let fmt = lang.t("%d/%m/%Y %H:%M", "%m/%d/%Y %H:%M");
    at.with_timezone(&Local).format(fmt).to_string()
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

    #[test]
    fn tempo_em_ingles() {
        assert_eq!(
            compact_since_for(Language::En, now() - Duration::seconds(30), now()),
            "now"
        );
        assert_eq!(
            until_for(Language::En, now() - Duration::minutes(1), now()),
            "< 1 min"
        );
    }
}
