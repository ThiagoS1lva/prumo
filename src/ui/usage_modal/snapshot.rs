//! Resultado calculado para o modal de uso. Recalculado só quando a consulta, os eventos ou o
//! minuto mudam; o desenho a cada quadro só lê este resumo.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use crate::i18n::Language;
use crate::model::{Provider, UsageEvent, UsageWindow};
use crate::pace::{self, Projection};
use crate::usage_stats::{
    Bucket, Dimension, Filter, Granularity, Heatmap, Options, SessionRank, Sum, breakdown,
    bucketize, heatmap, options, previous_window, top_sessions, total, window,
};

/// Projeção de uma cota semanal e o dia em que mais se gastou nela.
#[derive(Debug, Clone)]
pub struct QuotaProjection {
    pub provider: Provider,
    pub label: String,
    pub projection: Projection,
    /// Dia local mais pesado da janela e a fatia dos tokens dela (0 a 100).
    pub busiest_day: Option<(NaiveDate, f64)>,
}

fn busiest_day<Tz: TimeZone>(
    events: &[UsageEvent],
    (provider, label): (Provider, &str),
    from: DateTime<Utc>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<(NaiveDate, f64)> {
    let group_events;
    let events = if provider == Provider::Antigravity {
        let (group, _) = label.split_once(" · ")?;
        group_events = events
            .iter()
            .filter(|event| {
                event.provider == provider
                    && match group {
                        "Gemini" => event.model.starts_with("gemini-"),
                        "Claude/GPT" => {
                            event.model.starts_with("claude-") || event.model.starts_with("gpt-")
                        }
                        _ => false,
                    }
            })
            .cloned()
            .collect::<Vec<_>>();
        &group_events
    } else {
        events
    };
    let filter = Filter {
        from,
        to: now + chrono::Duration::seconds(1),
        provider: Some(provider),
        project: None,
        model: None,
    };
    let days = bucketize(events, &filter, Granularity::Day, tz);
    let sum: u64 = days.iter().map(|b| b.sum.tokens.total()).sum();
    let best = days.iter().max_by_key(|b| b.sum.tokens.total())?;
    (sum > 0).then(|| {
        (
            best.start.date(),
            best.sum.tokens.total() as f64 / sum as f64 * 100.0,
        )
    })
}

/// Conversas no ranking.
pub const SESSION_RANK_SIZE: usize = 5;

/// O que o usuário escolheu nos controles do cabeçalho.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub granularity: Granularity,
    /// Esconde o cache lido das barras: ele é a maior parte dos tokens e achata o resto.
    pub hide_cache_read: bool,
    /// Sobrepõe o período anterior de mesmo tamanho ao gráfico.
    pub compare_previous: bool,
    /// Quantidade de horas ou dias (conforme a granularidade).
    pub count: u32,
    pub provider: Option<Provider>,
    pub project: Option<String>,
    pub model: Option<String>,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            granularity: Granularity::Day,
            hide_cache_read: false,
            compare_previous: false,
            count: Granularity::Day.default_count(),
            provider: None,
            project: None,
            model: None,
        }
    }
}

impl Query {
    /// Períodos oferecidos para a granularidade, com o rótulo do botão no idioma escolhido.
    pub fn periods_for(granularity: Granularity, lang: Language) -> &'static [(u32, &'static str)] {
        match (granularity, lang) {
            (Granularity::Hour, _) => &[(24, "24 h"), (48, "48 h"), (72, "72 h")],
            (Granularity::Day, Language::PtBr) => {
                &[(7, "7 dias"), (30, "30 dias"), (90, "90 dias")]
            }
            (Granularity::Day, Language::En) => &[(7, "7 days"), (30, "30 days"), (90, "90 days")],
        }
    }

    pub fn set_granularity(&mut self, granularity: Granularity) {
        if self.granularity != granularity {
            self.granularity = granularity;
            self.count = granularity.default_count();
        }
    }

    fn filter(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Filter {
        Filter {
            from,
            to,
            provider: self.provider,
            project: self.project.clone(),
            model: self.model.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub buckets: Vec<Bucket>,
    /// Barras do período anterior de mesmo tamanho, na mesma ordem (a primeira sobre a primeira).
    pub previous_buckets: Vec<Bucket>,
    pub total: Sum,
    pub previous: Sum,
    /// `false` quando o histórico lido não cobre o período anterior inteiro (o Claude Code apaga
    /// transcrições antigas): a variação seria enganosa.
    pub previous_is_complete: bool,
    pub heatmap: Heatmap,
    /// Dias que o mapa de calor cobre (no mínimo 7, mesmo com a janela menor).
    pub heatmap_days: i64,
    /// Quebra por projeto, modelo e agente, na ordem de `Dimension`.
    pub breakdowns: [Vec<(String, Sum)>; 3],
    pub sessions: Vec<SessionRank>,
    pub projections: Vec<QuotaProjection>,
    /// Projetos e modelos para os filtros (sem filtrar por eles, para poder trocar de escolha).
    pub options: Options,
}

/// Todo agente com uso na janela tem histórico que alcança `since` (o início do período anterior)?
fn history_covers(events: &[UsageEvent], filter: &Filter, since: DateTime<Utc>) -> bool {
    let mut first: HashMap<Provider, DateTime<Utc>> = HashMap::new();
    for e in events {
        let slot = first.entry(e.provider).or_insert(e.at);
        *slot = (*slot).min(e.at);
    }
    let active: HashSet<Provider> = events
        .iter()
        .filter(|e| filter.matches(e))
        .map(|e| e.provider)
        .collect();
    !active.is_empty() && active.iter().all(|p| first[p] <= since)
}

impl Snapshot {
    pub fn build<Tz: TimeZone>(
        events: &[UsageEvent],
        query: &Query,
        quotas: &[(Provider, UsageWindow)],
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> Self {
        let (from, to) = window(now, query.granularity, query.count, tz);
        let filter = query.filter(from, to);
        let (pfrom, pto) = previous_window(from, to);
        let heat_from = from.min(to - chrono::Duration::days(7));
        Self {
            heatmap: heatmap(events, &query.filter(heat_from, to), tz),
            heatmap_days: (to - heat_from).num_days(),
            breakdowns: [Dimension::Project, Dimension::Model, Dimension::Provider]
                .map(|d| breakdown(events, &filter, d)),
            sessions: top_sessions(events, &filter, SESSION_RANK_SIZE),
            projections: quotas
                .iter()
                .filter_map(|(provider, window)| {
                    let projection = pace::project(window, now)?;
                    Some(QuotaProjection {
                        provider: *provider,
                        label: window.label.clone(),
                        busiest_day: busiest_day(
                            events,
                            (*provider, &window.label),
                            projection.window_start,
                            now,
                            tz,
                        ),
                        projection,
                    })
                })
                .collect(),
            buckets: bucketize(events, &filter, query.granularity, tz),
            previous_buckets: bucketize(events, &query.filter(pfrom, pto), query.granularity, tz),
            total: total(events, &filter),
            previous: total(events, &query.filter(pfrom, pto)),
            previous_is_complete: history_covers(events, &filter, pfrom),
            options: options(events, from, to, query.provider),
        }
    }

    pub fn breakdown(&self, dimension: Dimension) -> &[(String, Sum)] {
        &self.breakdowns[dimension as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.total.responses == 0
    }
}

/// Resumo guardado com a chave que o gerou.
#[derive(Debug, Clone)]
pub struct Cached {
    pub generation: u64,
    pub query: Query,
    /// Janelas de cota usadas nas projeções.
    pub quotas: Vec<(Provider, UsageWindow)>,
    /// Minuto (UTC) do cálculo: a janela anda com o relógio.
    pub minute: i64,
    pub snapshot: Snapshot,
}

impl Cached {
    pub fn is_fresh(
        &self,
        generation: u64,
        query: &Query,
        quotas: &[(Provider, UsageWindow)],
        now: DateTime<Utc>,
    ) -> bool {
        self.generation == generation
            && self.query == *query
            && self.quotas == quotas
            && self.minute == now.timestamp() / 60
    }

    pub fn compute(
        events: &[UsageEvent],
        generation: u64,
        query: &Query,
        quotas: Vec<(Provider, UsageWindow)>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            generation,
            query: query.clone(),
            minute: now.timestamp() / 60,
            snapshot: Snapshot::build(events, query, &quotas, now, &chrono::Local),
            quotas,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Tokens;
    use chrono::FixedOffset;

    fn brt() -> FixedOffset {
        FixedOffset::west_opt(3 * 3600).unwrap()
    }

    fn evento(at: DateTime<Utc>, provider: Provider, project: &str, out: u64) -> UsageEvent {
        UsageEvent {
            at,
            provider,
            usd: Some(1.0),
            tokens: Tokens {
                output: out,
                ..Default::default()
            },
            model: "m".into(),
            session: "s".into(),
            project: project.into(),
        }
    }

    fn utc(d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, d, h, 0, 0).unwrap()
    }

    #[test]
    fn compara_com_o_periodo_anterior_do_mesmo_tamanho() {
        let eventos = [
            evento(utc(19, 15), Provider::Claude, "a", 100), // dentro de 2 dias
            evento(utc(20, 15), Provider::Claude, "a", 50),
            evento(utc(17, 15), Provider::Claude, "a", 30), // dia anterior à janela
        ];
        let q = Query {
            count: 2,
            ..Query::default()
        };
        let s = Snapshot::build(&eventos, &q, &[], utc(20, 18), &brt());
        assert_eq!(s.buckets.len(), 2);
        assert_eq!(s.total.tokens.output, 150);
        assert_eq!(s.previous.tokens.output, 30);
        // As barras anteriores alinham com as atuais: 17/11 cai na primeira (18/11 na segunda).
        let anteriores: Vec<u64> = s
            .previous_buckets
            .iter()
            .map(|b| b.sum.tokens.output)
            .collect();
        assert_eq!(anteriores, [30, 0]);
    }

    #[test]
    fn projecao_traz_o_dia_mais_pesado_da_janela_semanal() {
        // Semanal que reseta em 23/11 03:00 UTC: começou em 16/11 03:00 UTC (BRT: 16/11 00:00).
        let janela = UsageWindow {
            label: "Semanal".into(),
            kind: crate::model::WindowKind::Weekly,
            used_percent: 50.0,
            resets_at: Some(utc(23, 3)),
            not_started: false,
        };
        let eventos = [
            evento(utc(17, 15), Provider::Claude, "a", 10),
            evento(utc(19, 15), Provider::Claude, "a", 30),
            evento(utc(19, 16), Provider::Claude, "a", 30),
            evento(utc(19, 15), Provider::Codex, "a", 999), // outro agente não conta
        ];
        let s = Snapshot::build(
            &eventos,
            &Query::default(),
            &[(Provider::Claude, janela)],
            utc(20, 18),
            &brt(),
        );
        let [p] = s.projections.as_slice() else {
            panic!("esperava 1 projeção");
        };
        assert_eq!(p.label, "Semanal");
        let (dia, share) = p.busiest_day.unwrap();
        assert_eq!(dia.to_string(), "2026-11-19");
        assert!((share - 85.714).abs() < 0.01, "{share}");
    }

    #[test]
    fn dia_mais_pesado_do_antigravity_respeita_o_grupo_de_cota() {
        let mut gemini = evento(utc(19, 15), Provider::Antigravity, "a", 100);
        gemini.model = "gemini-exemplo".into();
        let mut claude = evento(utc(20, 15), Provider::Antigravity, "a", 900);
        claude.model = "claude-exemplo".into();
        let events = [gemini, claude];
        let from = utc(16, 3);
        let now = utc(22, 18);
        let gemini_day = busiest_day(
            &events,
            (Provider::Antigravity, "Gemini · Semanal"),
            from,
            now,
            &brt(),
        );
        let claude_day = busiest_day(
            &events,
            (Provider::Antigravity, "Claude/GPT · Semanal"),
            from,
            now,
            &brt(),
        );
        assert_eq!(gemini_day, Some((utc(19, 15).date_naive(), 100.0)));
        assert_eq!(claude_day, Some((utc(20, 15).date_naive(), 100.0)));
    }

    #[test]
    fn quebras_ficam_na_ordem_do_enum_dimension() {
        let eventos = [evento(utc(20, 15), Provider::Codex, "D:/proj", 7)];
        let s = Snapshot::build(&eventos, &Query::default(), &[], utc(20, 18), &brt());
        assert_eq!(s.breakdown(Dimension::Project)[0].0, "D:/proj");
        assert_eq!(s.breakdown(Dimension::Model)[0].0, "m");
        assert_eq!(s.breakdown(Dimension::Provider)[0].0, "Codex");
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.heatmap.max, 7);
    }

    #[test]
    fn mapa_de_calor_cobre_pelo_menos_sete_dias() {
        let q = Query {
            granularity: Granularity::Hour,
            count: 24,
            ..Query::default()
        };
        let s = Snapshot::build(&[], &q, &[], utc(20, 18), &brt());
        assert_eq!(s.heatmap_days, 7);
    }

    #[test]
    fn variacao_so_vale_quando_o_historico_cobre_o_periodo_anterior() {
        let q = Query {
            count: 2,
            ..Query::default()
        };
        // Janela de 19/11 a 20/11 (BRT); a anterior começa em 17/11 03:00 UTC.
        let recente = [evento(utc(19, 15), Provider::Claude, "a", 1)];
        let s = Snapshot::build(&recente, &q, &[], utc(20, 18), &brt());
        assert!(!s.previous_is_complete);
        let antigo = [
            evento(utc(10, 15), Provider::Claude, "a", 1),
            evento(utc(19, 15), Provider::Claude, "a", 1),
        ];
        let s = Snapshot::build(&antigo, &q, &[], utc(20, 18), &brt());
        assert!(s.previous_is_complete);
        // O Codex tem histórico antigo, mas o Claude não: o total misto não é comparável.
        let misto = [
            evento(utc(1, 15), Provider::Codex, "b", 1),
            evento(utc(19, 15), Provider::Codex, "b", 1),
            evento(utc(19, 15), Provider::Claude, "a", 1),
        ];
        let s = Snapshot::build(&misto, &q, &[], utc(20, 18), &brt());
        assert!(!s.previous_is_complete);
        let so_codex = Query {
            provider: Some(Provider::Codex),
            ..q
        };
        assert!(Snapshot::build(&misto, &so_codex, &[], utc(20, 18), &brt()).previous_is_complete);
    }

    #[test]
    fn opcoes_respeitam_o_provider_mas_nao_o_projeto() {
        let eventos = [
            evento(utc(20, 15), Provider::Claude, "a", 1),
            evento(utc(20, 15), Provider::Codex, "b", 1),
        ];
        let q = Query {
            provider: Some(Provider::Claude),
            project: Some("a".into()),
            ..Query::default()
        };
        let s = Snapshot::build(&eventos, &q, &[], utc(20, 18), &brt());
        assert_eq!(s.options.projects, ["a"]);
        assert_eq!(s.total.responses, 1);
    }

    #[test]
    fn trocar_a_granularidade_reinicia_o_periodo() {
        let mut q = Query {
            count: 90,
            ..Query::default()
        };
        q.set_granularity(Granularity::Hour);
        assert_eq!((q.granularity, q.count), (Granularity::Hour, 24));
        q.count = 72;
        q.set_granularity(Granularity::Hour);
        assert_eq!(q.count, 72, "mesma granularidade mantém o período");
    }

    #[test]
    fn cache_so_vale_para_a_mesma_chave_e_minuto() {
        let q = Query::default();
        let now = utc(20, 18);
        let c = Cached::compute(&[], 3, &q, vec![], now);
        assert!(c.is_fresh(3, &q, &[], now));
        assert!(!c.is_fresh(4, &q, &[], now));
        assert!(!c.is_fresh(3, &q, &[], now + chrono::Duration::minutes(1)));
        let janela = UsageWindow {
            label: "Semanal".into(),
            kind: crate::model::WindowKind::Weekly,
            used_percent: 10.0,
            resets_at: None,
            not_started: false,
        };
        assert!(!c.is_fresh(3, &q, &[(Provider::Claude, janela)], now));
        let outro = Query {
            provider: Some(Provider::Codex),
            ..q
        };
        assert!(!c.is_fresh(3, &outro, &[], now));
    }
}
