//! Cálculo do ritmo (pace) de uso de uma janela de cota.
//!
//! Mesma fórmula do t7code (`packages/shared/src/usageLimits.ts`): compara a % usada com a % de
//! tempo já decorrida da janela. Mais de 5 pontos acima é "acima do ritmo"; mais de 5 abaixo é
//! "abaixo do ritmo".

use chrono::{DateTime, Utc};

use crate::i18n::Language;
use crate::model::UsageWindow;

const TOLERANCE_POINTS: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceStatus {
    Ahead,
    On,
    Under,
}

impl PaceStatus {
    pub fn label_for(self, lang: Language) -> &'static str {
        match self {
            PaceStatus::Ahead => lang.t("Acima do ritmo", "Ahead of pace"),
            PaceStatus::On => lang.t("No ritmo", "On pace"),
            PaceStatus::Under => lang.t("Abaixo do ritmo", "Under pace"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    pub status: PaceStatus,
    /// Fração da janela já decorrida, de 0 a 1.
    pub elapsed: f64,
}

impl Pace {
    /// % da janela que ainda falta, que também é a posição do tracinho do "ritmo ideal" numa
    /// barra que mostra a cota restante.
    pub fn window_remaining_percent(&self) -> f64 {
        (1.0 - self.elapsed) * 100.0
    }
}

/// Calcula o pace de uma janela. `None` quando não há como saber: janela não iniciada ou sem
/// horário de reset.
pub fn compute(window: &UsageWindow, now: DateTime<Utc>) -> Option<Pace> {
    if window.not_started {
        return None;
    }
    let resets_at = window.resets_at?;
    let duration_ms = window.kind.duration()?.num_milliseconds() as f64;
    let remaining_ms = (resets_at - now).num_milliseconds() as f64;
    let elapsed = ((duration_ms - remaining_ms) / duration_ms).clamp(0.0, 1.0);
    let gap = window.used_percent - elapsed * 100.0;
    let status = if gap > TOLERANCE_POINTS {
        PaceStatus::Ahead
    } else if gap < -TOLERANCE_POINTS {
        PaceStatus::Under
    } else {
        PaceStatus::On
    };
    Some(Pace { status, elapsed })
}

/// Janela sem folga para projetar: antes de 3% do tempo o ritmo médio ainda é ruído.
const MIN_ELAPSED: f64 = 0.03;

/// Projeção linear do uso de uma janela: mantido o ritmo médio desde o início dela, quando a
/// cota chega a 100% (ou com quanto chega ao reset).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    pub used_percent: f64,
    pub elapsed_percent: f64,
    pub window_start: DateTime<Utc>,
    pub resets_at: DateTime<Utc>,
    /// Instante em que chega a 100%; `None` se chega ao reset abaixo disso (ou já passou de 100%).
    pub exhausts_at: Option<DateTime<Utc>>,
    /// % usado no reset, no ritmo médio.
    pub at_reset_percent: f64,
    /// A janela já está em 100% ou mais.
    pub exhausted: bool,
}

/// `None` para janela não iniciada, sem reset, no começo da janela ou sem uso.
pub fn project(window: &UsageWindow, now: DateTime<Utc>) -> Option<Projection> {
    if window.not_started || window.used_percent <= 0.0 {
        return None;
    }
    let resets_at = window.resets_at?;
    let duration = window.kind.duration()?;
    let window_start = resets_at - duration;
    let elapsed = ((now - window_start).num_milliseconds() as f64
        / duration.num_milliseconds() as f64)
        .clamp(0.0, 1.0);
    if elapsed < MIN_ELAPSED {
        return None;
    }
    let used = window.used_percent;
    let exhausted = used >= 100.0;
    // Fração da janela em que o uso chega a 100% mantido o ritmo médio.
    let full_at = 100.0 * elapsed / used;
    let exhausts_at = (!exhausted && full_at < 1.0).then(|| {
        window_start
            + chrono::Duration::milliseconds((duration.num_milliseconds() as f64 * full_at) as i64)
    });
    Some(Projection {
        used_percent: used,
        elapsed_percent: elapsed * 100.0,
        window_start,
        resets_at,
        exhausts_at,
        at_reset_percent: used / elapsed,
        exhausted,
    })
}

/// Previsão em uma linha para os painéis de cota: quando a cota acaba no ritmo médio, ou com
/// quanto ela chega ao reset. `None` quando `project` não tem base.
pub fn forecast(lang: Language, window: &UsageWindow, now: DateTime<Utc>) -> Option<String> {
    use crate::time_fmt::until_for;
    use chrono::{Datelike, Local};
    let p = project(window, now)?;
    Some(if p.exhausted {
        let until = until_for(lang, p.resets_at, now);
        match lang {
            Language::PtBr => format!("Cota esgotada · reseta em {until}"),
            Language::En => format!("Quota used up · resets in {until}"),
        }
    } else if let Some(at) = p.exhausts_at {
        let local = at.with_timezone(&Local).naive_local();
        let day = match local.weekday() {
            chrono::Weekday::Mon => lang.t("Seg", "Mon"),
            chrono::Weekday::Tue => lang.t("Ter", "Tue"),
            chrono::Weekday::Wed => lang.t("Qua", "Wed"),
            chrono::Weekday::Thu => lang.t("Qui", "Thu"),
            chrono::Weekday::Fri => lang.t("Sex", "Fri"),
            chrono::Weekday::Sat => lang.t("Sáb", "Sat"),
            chrono::Weekday::Sun => lang.t("Dom", "Sun"),
        };
        let time = local.format("%H:%M");
        let before = until_for(lang, p.resets_at, at);
        match lang {
            Language::PtBr => format!("Acaba {day} {time} · {before} antes do reset"),
            Language::En => format!("Runs out {day} {time} · {before} before reset"),
        }
    } else {
        match lang {
            Language::PtBr => format!("Chega ao reset com ~{:.0}%", p.at_reset_percent),
            Language::En => format!("Reaches reset at ~{:.0}%", p.at_reset_percent),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;
    use chrono::{Duration, TimeZone};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap()
    }

    fn weekly(used: f64, resets_in: Duration) -> UsageWindow {
        UsageWindow {
            label: "Semanal".into(),
            kind: WindowKind::Weekly,
            used_percent: used,
            resets_at: Some(now() + resets_in),
            not_started: false,
        }
    }

    #[test]
    fn projecao_acha_quando_a_cota_acaba_no_ritmo_medio() {
        // 71% usado com 4 dos 7 dias decorridos (57,1%): chega a 100% em 4/0,71 = 5,63 dias.
        let w = weekly(71.0, Duration::days(3));
        let p = project(&w, now()).unwrap();
        assert!((p.elapsed_percent - 57.14).abs() < 0.01);
        let fim = p.exhausts_at.unwrap();
        let dias = (fim - p.window_start).num_minutes() as f64 / 1440.0;
        assert!((dias - 5.634).abs() < 0.01, "{dias}");
        assert!(fim < p.resets_at);
        assert!((p.at_reset_percent - 124.3).abs() < 0.1);
    }

    #[test]
    fn projecao_sem_estouro_chega_ao_reset_abaixo_de_100() {
        let w = weekly(30.0, Duration::days(3));
        let p = project(&w, now()).unwrap();
        assert_eq!(p.exhausts_at, None);
        assert!((p.at_reset_percent - 52.5).abs() < 0.1);
        assert!(!p.exhausted);
    }

    #[test]
    fn previsao_resumida_cobre_os_tres_casos() {
        let t = now();
        let pt = Language::PtBr;
        let acaba = forecast(pt, &weekly(71.0, Duration::days(3)), t).unwrap();
        assert!(acaba.starts_with("Acaba "), "{acaba}");
        assert!(acaba.ends_with("antes do reset"), "{acaba}");
        let folga = forecast(pt, &weekly(30.0, Duration::days(3)), t).unwrap();
        assert_eq!(folga, "Chega ao reset com ~52%");
        let esgotada = forecast(pt, &weekly(100.0, Duration::days(3)), t).unwrap();
        assert!(esgotada.starts_with("Cota esgotada"), "{esgotada}");
        assert_eq!(forecast(pt, &weekly(0.0, Duration::days(3)), t), None);
    }

    #[test]
    fn previsao_em_ingles() {
        let t = now();
        let en = Language::En;
        let acaba = forecast(en, &weekly(71.0, Duration::days(3)), t).unwrap();
        assert!(acaba.starts_with("Runs out "), "{acaba}");
        assert!(acaba.ends_with("before reset"), "{acaba}");
        let folga = forecast(en, &weekly(30.0, Duration::days(3)), t).unwrap();
        assert_eq!(folga, "Reaches reset at ~52%");
        let esgotada = forecast(en, &weekly(100.0, Duration::days(3)), t).unwrap();
        assert!(
            esgotada.starts_with("Quota used up · resets in 3d"),
            "{esgotada}"
        );
    }

    #[test]
    fn projecao_nao_existe_sem_base_para_calcular() {
        assert_eq!(project(&weekly(0.0, Duration::days(3)), now()), None);
        // Quase no começo da janela.
        assert_eq!(
            project(&weekly(5.0, Duration::days(7) - Duration::hours(1)), now()),
            None
        );
        let mut w = weekly(50.0, Duration::days(3));
        w.not_started = true;
        assert_eq!(project(&w, now()), None);
        w.not_started = false;
        w.resets_at = None;
        assert_eq!(project(&w, now()), None);
    }

    #[test]
    fn projecao_de_janela_ja_esgotada() {
        let p = project(&weekly(100.0, Duration::days(3)), now()).unwrap();
        assert!(p.exhausted);
        assert_eq!(p.exhausts_at, None);
    }

    #[test]
    fn metade_da_janela_com_metade_usada_esta_no_ritmo() {
        let pace = compute(&weekly(50.0, Duration::hours(84)), now()).unwrap();
        assert_eq!(pace.status, PaceStatus::On);
        assert!((pace.elapsed - 0.5).abs() < 1e-9);
        assert!((pace.window_remaining_percent() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn uso_bem_acima_do_tempo_decorrido_esta_acima_do_ritmo() {
        let pace = compute(&weekly(60.0, Duration::hours(84)), now()).unwrap();
        assert_eq!(pace.status, PaceStatus::Ahead);
    }

    #[test]
    fn uso_bem_abaixo_do_tempo_decorrido_esta_abaixo_do_ritmo() {
        // Caso do print do t7code: 32% usado com 61% da semana decorrida.
        let resets_in = Duration::minutes((0.39 * 7.0 * 24.0 * 60.0) as i64);
        let pace = compute(&weekly(32.0, resets_in), now()).unwrap();
        assert_eq!(pace.status, PaceStatus::Under);
        assert!((pace.window_remaining_percent() - 39.0).abs() < 0.1);
    }

    #[test]
    fn tolerancia_de_5_pontos_conta_como_no_ritmo() {
        assert_eq!(
            compute(&weekly(55.0, Duration::hours(84)), now())
                .unwrap()
                .status,
            PaceStatus::On
        );
        assert_eq!(
            compute(&weekly(45.0, Duration::hours(84)), now())
                .unwrap()
                .status,
            PaceStatus::On
        );
    }

    #[test]
    fn reset_no_passado_ou_longe_demais_fica_dentro_de_0_a_1() {
        let passado = compute(&weekly(100.0, Duration::hours(-3)), now()).unwrap();
        assert_eq!(passado.elapsed, 1.0);
        let longe = compute(&weekly(0.0, Duration::days(30)), now()).unwrap();
        assert_eq!(longe.elapsed, 0.0);
    }

    #[test]
    fn janela_nao_iniciada_ou_sem_reset_nao_tem_pace() {
        let mut w = weekly(0.0, Duration::hours(10));
        w.not_started = true;
        assert!(compute(&w, now()).is_none());
        let mut w = weekly(10.0, Duration::hours(10));
        w.resets_at = None;
        assert!(compute(&w, now()).is_none());
    }
}
