//! Agregação do uso de tokens para o visualizador: buckets por hora ou dia (no fuso pedido),
//! filtros e quebra por provider, projeto e modelo. Código puro, sem I/O, para rodar fora da
//! thread da UI e ser testado com eventos sintéticos.
//!
//! Limite conhecido: a chave do bucket é a hora local "de parede". Numa troca de horário de verão
//! a hora repetida soma num bucket só e a pulada fica vazia (o Brasil não tem mais horário de
//! verão, então não vale complicar).

// Sem consumidor até o modal de uso (docs/tokens.md, fatia 5). Quando passar a ser usado, o
// compilador avisa que a expectativa não se cumpriu: remova esta linha.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "o modal de uso ainda não existe")
)]

use std::collections::HashMap;

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Timelike, Utc};

use crate::model::{Provider, Tokens, UsageEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    Hour,
    Day,
}

impl Granularity {
    fn step(self) -> Duration {
        match self {
            Granularity::Hour => Duration::hours(1),
            Granularity::Day => Duration::days(1),
        }
    }

    fn truncate(self, t: NaiveDateTime) -> NaiveDateTime {
        let t = t.with_minute(0).and_then(|t| t.with_second(0));
        let t = t.and_then(|t| t.with_nanosecond(0)).unwrap_or_default();
        match self {
            Granularity::Hour => t,
            Granularity::Day => t.with_hour(0).unwrap_or(t),
        }
    }
}

/// Janela `[from, to)` e filtros opcionais. Campo `None` não filtra.
#[derive(Debug, Clone)]
pub struct Filter {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub provider: Option<Provider>,
    pub project: Option<String>,
    pub model: Option<String>,
}

impl Filter {
    pub fn new(from: DateTime<Utc>, to: DateTime<Utc>) -> Self {
        Self {
            from,
            to,
            provider: None,
            project: None,
            model: None,
        }
    }

    pub fn matches(&self, e: &UsageEvent) -> bool {
        e.at >= self.from
            && e.at < self.to
            && self.provider.is_none_or(|p| p == e.provider)
            && self.project.as_deref().is_none_or(|p| p == &*e.project)
            && self.model.as_deref().is_none_or(|m| m == &*e.model)
    }
}

/// Soma de um intervalo (um bucket, um grupo ou o total).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sum {
    pub tokens: Tokens,
    pub usd: f64,
    pub responses: u32,
}

impl Sum {
    fn add(&mut self, e: &UsageEvent) {
        self.tokens += e.tokens;
        self.usd += e.usd.unwrap_or(0.0);
        self.responses += 1;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Início do intervalo, em hora local de parede.
    pub start: NaiveDateTime,
    pub sum: Sum,
}

/// Série densa: um bucket por hora/dia entre `from` e `to`, inclusive os vazios, para o gráfico
/// não pular dias sem uso.
pub fn bucketize<Tz: TimeZone>(
    events: &[UsageEvent],
    filter: &Filter,
    granularity: Granularity,
    tz: &Tz,
) -> Vec<Bucket> {
    let local = |t: DateTime<Utc>| granularity.truncate(t.with_timezone(tz).naive_local());
    let mut sums: HashMap<NaiveDateTime, Sum> = HashMap::new();
    for e in events.iter().filter(|e| filter.matches(e)) {
        sums.entry(local(e.at)).or_default().add(e);
    }
    let first = local(filter.from);
    let last = local(filter.to - Duration::nanoseconds(1));
    let mut out = Vec::new();
    let mut cursor = first;
    while cursor <= last {
        out.push(Bucket {
            start: cursor,
            sum: sums.get(&cursor).copied().unwrap_or_default(),
        });
        cursor += granularity.step();
    }
    out
}

pub fn total(events: &[UsageEvent], filter: &Filter) -> Sum {
    let mut sum = Sum::default();
    events
        .iter()
        .filter(|e| filter.matches(e))
        .for_each(|e| sum.add(e));
    sum
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Provider,
    Project,
    Model,
}

/// Soma por provider, projeto ou modelo, do maior consumo de tokens para o menor.
pub fn breakdown(
    events: &[UsageEvent],
    filter: &Filter,
    dimension: Dimension,
) -> Vec<(String, Sum)> {
    let mut groups: HashMap<String, Sum> = HashMap::new();
    for e in events.iter().filter(|e| filter.matches(e)) {
        let key = match dimension {
            Dimension::Provider => e.provider.label().to_string(),
            Dimension::Project => e.project.to_string(),
            Dimension::Model => e.model.to_string(),
        };
        groups.entry(key).or_default().add(e);
    }
    let mut out: Vec<_> = groups.into_iter().collect();
    out.sort_by(|a, b| {
        b.1.tokens
            .total()
            .cmp(&a.1.tokens.total())
            .then_with(|| a.0.cmp(&b.0))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, NaiveDate};

    /// UTC−3 (Brasília), sem horário de verão.
    fn brt() -> FixedOffset {
        FixedOffset::west_opt(3 * 3600).unwrap()
    }

    fn utc(d: u32, h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap()
    }

    fn evento(
        at: DateTime<Utc>,
        provider: Provider,
        projeto: &str,
        modelo: &str,
        out: u64,
    ) -> UsageEvent {
        UsageEvent {
            at,
            provider,
            usd: Some(out as f64 / 1000.0),
            tokens: Tokens {
                output: out,
                ..Default::default()
            },
            model: modelo.into(),
            session: "s".into(),
            project: projeto.into(),
        }
    }

    fn claude(at: DateTime<Utc>, out: u64) -> UsageEvent {
        evento(at, Provider::Claude, "D:/a", "claude-opus-5-5", out)
    }

    fn dia(d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    #[test]
    fn dia_usa_a_hora_local_e_nao_a_utc() {
        // 01:30 UTC do dia 21 ainda é 22:30 do dia 20 em Brasília.
        let eventos = [claude(utc(21, 1, 30), 100), claude(utc(21, 4, 0), 50)];
        let f = Filter::new(utc(20, 3, 0), utc(22, 3, 0));
        let b = bucketize(&eventos, &f, Granularity::Day, &brt());
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].start, dia(20, 0));
        assert_eq!(b[0].sum.tokens.output, 100);
        assert_eq!(b[1].start, dia(21, 0));
        assert_eq!(b[1].sum.tokens.output, 50);
    }

    #[test]
    fn hora_agrupa_por_hora_cheia_e_preenche_os_vazios() {
        let eventos = [
            claude(utc(20, 13, 5), 10),
            claude(utc(20, 13, 59), 20),
            claude(utc(20, 16, 0), 5),
        ];
        let f = Filter::new(utc(20, 13, 0), utc(20, 17, 0));
        let b = bucketize(&eventos, &f, Granularity::Hour, &brt());
        let tokens: Vec<u64> = b.iter().map(|b| b.sum.tokens.output).collect();
        assert_eq!(tokens, [30, 0, 0, 5]);
        assert_eq!(b[0].start, dia(20, 10));
        assert_eq!(b[0].sum.responses, 2);
    }

    #[test]
    fn janela_e_aberta_no_fim() {
        let eventos = [claude(utc(20, 12, 0), 1), claude(utc(20, 13, 0), 2)];
        let f = Filter::new(utc(20, 12, 0), utc(20, 13, 0));
        assert_eq!(total(&eventos, &f).tokens.output, 1);
        assert_eq!(bucketize(&eventos, &f, Granularity::Hour, &brt()).len(), 1);
    }

    #[test]
    fn filtros_de_provider_projeto_e_modelo() {
        let eventos = [
            evento(utc(20, 12, 0), Provider::Claude, "D:/a", "opus", 1),
            evento(utc(20, 12, 0), Provider::Claude, "D:/b", "sonnet", 2),
            evento(utc(20, 12, 0), Provider::Codex, "D:/a", "gpt", 4),
        ];
        let base = Filter::new(utc(20, 0, 0), utc(21, 0, 0));
        assert_eq!(total(&eventos, &base).tokens.output, 7);
        let mut f = base.clone();
        f.provider = Some(Provider::Claude);
        assert_eq!(total(&eventos, &f).tokens.output, 3);
        f.project = Some("D:/b".into());
        assert_eq!(total(&eventos, &f).tokens.output, 2);
        f.model = Some("opus".into());
        assert_eq!(total(&eventos, &f).responses, 0);
    }

    #[test]
    fn quebra_por_dimensao_ordena_do_maior_para_o_menor() {
        let eventos = [
            evento(utc(20, 12, 0), Provider::Claude, "D:/a", "opus", 1),
            evento(utc(20, 12, 0), Provider::Claude, "D:/b", "opus", 5),
            evento(utc(20, 13, 0), Provider::Codex, "D:/b", "gpt", 3),
        ];
        let f = Filter::new(utc(20, 0, 0), utc(21, 0, 0));
        let por_projeto = breakdown(&eventos, &f, Dimension::Project);
        assert_eq!(por_projeto[0].0, "D:/b");
        assert_eq!(por_projeto[0].1.tokens.output, 8);
        assert_eq!(por_projeto[1].0, "D:/a");
        let por_provider = breakdown(&eventos, &f, Dimension::Provider);
        assert_eq!(por_provider[0].0, "Claude");
        assert_eq!(por_provider[1].0, "Codex");
        let por_modelo = breakdown(&eventos, &f, Dimension::Model);
        assert_eq!(por_modelo[0], ("opus".to_string(), por_modelo[0].1));
        assert_eq!(por_modelo[0].1.tokens.output, 6);
    }

    #[test]
    fn evento_sem_preco_conta_tokens_mas_nao_dolar() {
        let mut e = claude(utc(20, 12, 0), 10);
        e.usd = None;
        let f = Filter::new(utc(20, 0, 0), utc(21, 0, 0));
        let t = total(&[e], &f);
        assert_eq!((t.tokens.total(), t.usd), (10, 0.0));
    }
}
