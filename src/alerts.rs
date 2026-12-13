//! Avisos de ritmo: notificação do Windows quando uma janela de cota passa para "Acima do ritmo"
//! ou fica com 10% ou menos.
//!
//! Cada aviso sai uma vez por janela; quando a janela reseta, volta a valer. A primeira leitura
//! de cada provider depois de abrir o app só serve de referência (não avisa), para não repetir os
//! mesmos avisos a cada vez que o Prumo abre.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};

use crate::i18n::{Language, alerts as i18n_alerts, usage as i18n_usage};
use crate::model::{Provider, ProviderUsage};
use crate::pace::{self, PaceStatus};
use crate::sources::github::{GithubSnapshot, ReviewDecision};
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
    #[allow(dead_code)]
    pub fn observe(
        &mut self,
        provider: Provider,
        usage: &ProviderUsage,
        now: DateTime<Utc>,
    ) -> Vec<Alert> {
        self.observe_for(Language::PtBr, provider, usage, now)
    }

    /// Registra uma leitura de cota e devolve os avisos novos no idioma escolhido.
    pub fn observe_for(
        &mut self,
        lang: Language,
        provider: Provider,
        usage: &ProviderUsage,
        now: DateTime<Utc>,
    ) -> Vec<Alert> {
        let primed = self.primed.contains(&provider);
        let mut alerts = Vec::new();
        for group in &usage.groups {
            for window in group.windows.iter().filter(|w| !w.not_started) {
                let label = i18n_usage::window_label(lang, &window.label);
                let name = match &group.name {
                    Some(g) => format!("{} {g} · {label}", provider.label()),
                    None => format!("{} · {label}", provider.label()),
                };
                // Chave pelo rótulo interno: trocar o idioma não esquece os avisos já dados.
                let group_name = group.name.as_deref().unwrap_or("");
                let state = self
                    .windows
                    .entry(format!("{}|{group_name}|{}", provider.slug(), window.label))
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
                        i18n_alerts::reset_in(
                            lang,
                            &time_fmt::until_for(lang, r, now),
                            &time_fmt::short_local_for(lang, r),
                        )
                    })
                    .unwrap_or_default();

                if remaining <= LOW_REMAINING && !state.low_sent {
                    state.low_sent = true;
                    // Quem está quase no fim já está acima do ritmo; um aviso basta.
                    state.ahead_sent = true;
                    if primed {
                        alerts.push(Alert {
                            title: i18n_alerts::remaining_title(lang, &name, remaining),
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
                            title: i18n_alerts::ahead_title(lang, &name),
                            body: i18n_alerts::ahead_body(
                                lang,
                                window.used_percent,
                                p.elapsed * 100.0,
                                &reset_text,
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

/// Avisos do GitHub: CI que falhou na branch ou PR que recebeu aprovação / pedido de mudanças.
/// A primeira leitura de cada projeto só serve de referência (não dispara avisos antigos ao abrir).
#[derive(Default)]
pub struct GithubAlertTracker {
    primed: HashSet<PathBuf>,
    seen_failed_runs: HashSet<u64>,
    pr_reviews: HashMap<(PathBuf, u64), Option<ReviewDecision>>,
}

impl GithubAlertTracker {
    #[allow(dead_code)]
    pub fn observe(
        &mut self,
        project_path: &Path,
        project_name: &str,
        snap: &GithubSnapshot,
    ) -> Vec<Alert> {
        self.observe_for(Language::PtBr, project_path, project_name, snap)
    }

    pub fn observe_for(
        &mut self,
        lang: Language,
        project_path: &Path,
        project_name: &str,
        snap: &GithubSnapshot,
    ) -> Vec<Alert> {
        let key = project_path.to_path_buf();
        let primed = self.primed.contains(&key);
        let mut alerts = Vec::new();

        for run in snap.branch_runs() {
            if run.is_failed() && self.seen_failed_runs.insert(run.id) && primed {
                alerts.push(Alert {
                    title: i18n_alerts::ci_failed_title(lang, project_name),
                    body: i18n_alerts::ci_failed_body(lang, &run.workflow_name, &run.head_branch),
                });
            }
        }

        if let Some(pr) = &snap.pr {
            let pr_key = (key.clone(), pr.number);
            let prev = self.pr_reviews.insert(pr_key, pr.review_decision);
            if primed && prev.flatten() != pr.review_decision {
                match pr.review_decision {
                    Some(ReviewDecision::Approved) => alerts.push(Alert {
                        title: i18n_alerts::pr_approved_title(lang, pr.number, project_name),
                        body: pr.title.clone(),
                    }),
                    Some(ReviewDecision::ChangesRequested) => alerts.push(Alert {
                        title: i18n_alerts::pr_changes_requested_title(
                            lang,
                            pr.number,
                            project_name,
                        ),
                        body: pr.title.clone(),
                    }),
                    _ => {}
                }
            }
        }

        self.primed.insert(key);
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
            spend: None,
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
    fn aviso_em_ingles_traduz_a_janela_e_nao_repete_ao_trocar_idioma() {
        let mut t = AlertTracker::default();
        t.observe_for(Language::En, Provider::Claude, &usage(40.0, 84), now());
        let a = t.observe_for(Language::En, Provider::Claude, &usage(60.0, 84), now());
        assert_eq!(a[0].title, "Claude · Weekly ahead of pace");
        let de_novo = t.observe_for(Language::PtBr, Provider::Claude, &usage(61.0, 84), now());
        assert!(de_novo.is_empty(), "{de_novo:?}");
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

    #[test]
    fn github_primeira_leitura_nao_avisa_e_falha_nova_ou_review_avisa() {
        use crate::sources::github::{
            CheckSummary, GithubRepo, PullRequest, RunConclusion, RunStatus, WorkflowRun,
        };

        let mut tracker = GithubAlertTracker::default();
        let path = Path::new("C:/proj");
        let base_snap = |runs: Vec<WorkflowRun>, review: Option<ReviewDecision>| GithubSnapshot {
            repo: GithubRepo {
                owner: "o".into(),
                name: "r".into(),
            },
            branch: Some("main".into()),
            pr: Some(PullRequest {
                number: 7,
                title: "Ajuste CI".into(),
                state: "OPEN".into(),
                head_ref: "main".into(),
                is_draft: false,
                review_decision: review,
                checks: CheckSummary::default(),
                url: "https://github.com/o/r/pull/7".into(),
                updated_at: None,
            }),
            runs,
            issues: Vec::new(),
        };
        let failed_run = |id: u64| WorkflowRun {
            id,
            workflow_name: "CI".into(),
            display_title: "build".into(),
            status: RunStatus::Completed,
            conclusion: Some(RunConclusion::Failure),
            head_branch: "main".into(),
            head_sha: "abc".into(),
            event: "push".into(),
            url: format!("https://github.com/o/r/actions/runs/{id}"),
            created_at: None,
        };

        // 1ª leitura: referência silenciosa mesmo já tendo run falho e PR aprovado.
        assert!(
            tracker
                .observe(
                    path,
                    "prumo",
                    &base_snap(vec![failed_run(1)], Some(ReviewDecision::ReviewRequired))
                )
                .is_empty()
        );
        // 2ª leitura: run falho novo + PR aprovado -> 2 avisos.
        let alerts = tracker.observe(
            path,
            "prumo",
            &base_snap(
                vec![failed_run(2), failed_run(1)],
                Some(ReviewDecision::Approved),
            ),
        );
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].title, "CI falhou em prumo");
        assert_eq!(alerts[1].title, "PR #7 aprovado em prumo");
        // 3ª leitura igual: não repete.
        assert!(
            tracker
                .observe(
                    path,
                    "prumo",
                    &base_snap(
                        vec![failed_run(2), failed_run(1)],
                        Some(ReviewDecision::Approved),
                    )
                )
                .is_empty()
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
