//! Cálculo do ritmo (pace) de uso de uma janela de cota.
//!
//! Mesma fórmula do t7code (`packages/shared/src/usageLimits.ts`): compara a % usada com a % de
//! tempo já decorrida da janela. Mais de 5 pontos acima é "acima do ritmo"; mais de 5 abaixo é
//! "abaixo do ritmo".

use chrono::{DateTime, Utc};

use crate::model::UsageWindow;

const TOLERANCE_POINTS: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceStatus {
    Ahead,
    On,
    Under,
}

impl PaceStatus {
    pub fn label(self) -> &'static str {
        match self {
            PaceStatus::Ahead => "Acima do ritmo",
            PaceStatus::On => "No ritmo",
            PaceStatus::Under => "Abaixo do ritmo",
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
    let duration_ms = window.kind.duration().num_milliseconds() as f64;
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
