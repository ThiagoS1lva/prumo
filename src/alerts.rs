//! Avisos de ritmo: notificação do Windows quando uma janela de cota passa para "Acima do ritmo"
//! ou fica com 10% ou menos.
//!
//! Cada aviso sai uma vez por janela; quando a janela reseta, volta a valer. A primeira leitura
//! de cada provider depois de abrir o app só serve de referência (não avisa), para não repetir os
//! mesmos avisos a cada vez que o Prumo abre.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};

use crate::model::{Provider, ProviderUsage};
use crate::pace::{self, PaceStatus};
use crate::time_fmt;

/// Restante (%) a partir do qual a janela conta como "quase no fim".
const LOW_REMAINING: f64 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub title: String,
    pub body: String,
}

#[derive(Default)]
pub struct AlertTracker {
    windows: HashMap<String, WindowState>,
    primed: HashSet<Provider>,
}

struct WindowState {
    resets_at: Option<DateTime<Utc>>,
    ahead_sent: bool,
    low_sent: bool,
}

impl AlertTracker {
    /// Registra uma leitura de cota e devolve os avisos novos.
    pub fn observe(
        &mut self,
        provider: Provider,
        usage: &ProviderUsage,
        now: DateTime<Utc>,
    ) -> Vec<Alert> {
        let primed = self.primed.contains(&provider);
        let mut alerts = Vec::new();
        for group in &usage.groups {
            for window in group.windows.iter().filter(|w| !w.not_started) {
                let name = match &group.name {
                    Some(g) => format!("{} {g} · {}", provider.label(), window.label),
                    None => format!("{} · {}", provider.label(), window.label),
                };
                let state = self
                    .windows
                    .entry(format!("{}|{name}", provider.slug()))
                    .or_insert(WindowState {
                        resets_at: window.resets_at,
                        ahead_sent: false,
                        low_sent: false,
                    });
                // Reset que mudou mais de 30 min = janela nova (o texto do Claude arredonda o
                // horário, então pequenas diferenças são a mesma janela).
                let new_window = match (state.resets_at, window.resets_at) {
                    (Some(a), Some(b)) => (a - b).abs() > Duration::minutes(30),
                    (a, b) => a.is_some() != b.is_some(),
                };
                if new_window {
                    *state = WindowState {
                        resets_at: window.resets_at,
                        ahead_sent: false,
                        low_sent: false,
                    };
                }

                let remaining = (100.0 - window.used_percent).max(0.0);
                let pace = pace::compute(window, now);
                let reset_text = window
                    .resets_at
                    .map(|r| {
                        format!(
                            "Reseta em {} ({}).",
                            time_fmt::until(r, now),
                            time_fmt::short_local(r)
                        )
                    })
                    .unwrap_or_default();

                if remaining <= LOW_REMAINING && !state.low_sent {
                    state.low_sent = true;
                    // Quem está quase no fim já está acima do ritmo; um aviso basta.
                    state.ahead_sent = true;
                    if primed {
                        alerts.push(Alert {
                            title: format!("{name}: restam {remaining:.0}%"),
                            body: reset_text.clone(),
                        });
                    }
                }
                if let Some(p) = pace
                    && p.status == PaceStatus::Ahead
                    && !state.ahead_sent
                {
                    state.ahead_sent = true;
                    if primed {
                        alerts.push(Alert {
                            title: format!("{name} acima do ritmo"),
                            body: format!(
                                "Usado {:.0}% com {:.0}% da janela decorrida. {reset_text}",
                                window.used_percent,
                                p.elapsed * 100.0
                            ),
                        });
                    }
                }
            }
        }
        self.primed.insert(provider);
        alerts
    }
}

/// Mostra o aviso como notificação do Windows, sem travar a UI. `app_id` é o AppUserModelID:
/// o do Prumo instalado (atalho do Velopack) ou, fora da instalação, o do PowerShell.
pub fn show(app_id: &str, alert: Alert) {
    let app_id = app_id.to_string();
    std::thread::spawn(move || {
        let _ = tauri_winrt_notification::Toast::new(&app_id)
            .title(&alert.title)
            .text1(&alert.body)
            .show();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{UsageGroup, UsageWindow, WindowKind};
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap()
    }

    /// Semanal com metade da semana decorrida e `used`% usado.
    fn usage(used: f64, resets_in_hours: i64) -> ProviderUsage {
        ProviderUsage {
            groups: vec![UsageGroup {
                name: None,
                windows: vec![UsageWindow {
                    label: "Semanal".into(),
                    kind: WindowKind::Weekly,
                    used_percent: used,
                    resets_at: Some(now() + Duration::hours(resets_in_hours)),
                    not_started: false,
                }],
            }],
            details: None,
        }
    }

    #[test]
    fn primeira_leitura_so_serve_de_referencia() {
        let mut t = AlertTracker::default();
        assert!(
            t.observe(Provider::Claude, &usage(80.0, 84), now())
                .is_empty()
        );
        // Continua acima do ritmo: já foi registrado, não avisa de novo.
        assert!(
            t.observe(Provider::Claude, &usage(81.0, 84), now())
                .is_empty()
        );
    }

    #[test]
    fn avisa_uma_vez_quando_passa_para_acima_do_ritmo() {
        let mut t = AlertTracker::default();
        assert!(
            t.observe(Provider::Claude, &usage(40.0, 84), now())
                .is_empty()
        );
        let a = t.observe(Provider::Claude, &usage(60.0, 84), now());
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].title, "Claude · Semanal acima do ritmo");
        assert!(
            a[0].body
                .starts_with("Usado 60% com 50% da janela decorrida.")
        );
        assert!(
            t.observe(Provider::Claude, &usage(65.0, 84), now())
                .is_empty()
        );
    }

    #[test]
    fn quase_no_fim_avisa_uma_vez_e_substitui_o_de_ritmo() {
        let mut t = AlertTracker::default();
        t.observe(Provider::Claude, &usage(40.0, 84), now());
        let a = t.observe(Provider::Claude, &usage(92.0, 84), now());
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].title, "Claude · Semanal: restam 8%");
        assert!(
            t.observe(Provider::Claude, &usage(95.0, 84), now())
                .is_empty()
        );
    }

    #[test]
    fn janela_nova_volta_a_avisar() {
        let mut t = AlertTracker::default();
        t.observe(Provider::Claude, &usage(40.0, 84), now());
        assert_eq!(
            t.observe(Provider::Claude, &usage(60.0, 84), now()).len(),
            1
        );
        // Reset uma semana depois: janela nova, começa abaixo e depois passa do ritmo.
        let depois = 84 + 7 * 24;
        assert!(
            t.observe(Provider::Claude, &usage(5.0, depois), now())
                .is_empty()
        );
        assert_eq!(
            t.observe(Provider::Claude, &usage(30.0, depois), now())
                .len(),
            1
        );
    }

    /// Envia um aviso de verdade: `cargo test aviso_real -- --ignored`.
    #[test]
    #[ignore]
    fn aviso_real() {
        tauri_winrt_notification::Toast::new(tauri_winrt_notification::Toast::POWERSHELL_APP_ID)
            .title("Prumo · teste")
            .text1("Se você está lendo isto, os avisos funcionam.")
            .show()
            .expect("o Windows recusou a notificação");
    }
}
