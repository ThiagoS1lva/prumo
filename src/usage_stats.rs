//! Agregação do uso de tokens para o visualizador: buckets por hora ou dia (no fuso pedido),
//! filtros e quebra por provider, projeto e modelo. Código puro, sem I/O, para rodar fora da
//! thread da UI e ser testado com eventos sintéticos.
//!
//! Limite conhecido: a chave do bucket é a hora local "de parede". Numa troca de horário de verão
//! a hora repetida soma num bucket só e a pulada fica vazia (o Brasil não tem mais horário de
//! verão, então não vale complicar).

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration, NaiveDateTime, TimeZone, Timelike, Utc};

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

    /// Unidades por padrão ao escolher a granularidade: 24 horas ou 30 dias.
    pub fn default_count(self) -> u32 {
        match self {
            Granularity::Hour => 24,
            Granularity::Day => 30,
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
    #[cfg(test)]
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
    /// Respostas de modelo sem preço conhecido: entram nos tokens, mas não em `usd`.
    pub unpriced: u32,
}

impl Sum {
    fn add(&mut self, e: &UsageEvent) {
        self.tokens += e.tokens;
        self.usd += e.usd.unwrap_or(0.0);
        self.responses += 1;
        self.unpriced += u32::from(e.usd.is_none() && e.tokens.total() > 0);
    }
}

impl Sum {
    /// Fatia da entrada total (nova + cache) que veio do cache lido. `None` sem entrada.
    pub fn cache_ratio(&self) -> Option<f64> {
        let input = self.tokens.input + self.tokens.cache_read + self.tokens.cache_write;
        (input > 0).then(|| self.tokens.cache_read as f64 / input as f64)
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

fn to_utc<Tz: TimeZone>(tz: &Tz, local: NaiveDateTime) -> DateTime<Utc> {
    tz.from_local_datetime(&local)
        .earliest()
        .map_or_else(|| local.and_utc(), |t| t.to_utc())
}

/// Janela `[from, to)` com `count` horas ou dias terminando na hora (ou dia) local atual, que
/// entra por inteiro: a última barra é a de agora.
pub fn window<Tz: TimeZone>(
    now: DateTime<Utc>,
    granularity: Granularity,
    count: u32,
    tz: &Tz,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let current = granularity.truncate(now.with_timezone(tz).naive_local());
    let end = current + granularity.step();
    let start = end - granularity.step() * count.max(1) as i32;
    (to_utc(tz, start), to_utc(tz, end))
}

/// Janela de mesmo tamanho imediatamente antes de `[from, to)`.
pub fn previous_window(from: DateTime<Utc>, to: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    (from - (to - from), from)
}

/// Variação percentual de `now` sobre `before`; `None` quando não havia nada antes.
pub fn change_percent(now: f64, before: f64) -> Option<f64> {
    (before > 0.0).then(|| (now - before) / before * 100.0)
}

/// Projetos e modelos com uso na janela (e no provider, se escolhido), do que mais consumiu para o que menos, para os filtros.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    pub projects: Vec<String>,
    pub models: Vec<String>,
}

pub fn options(
    events: &[UsageEvent],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    provider: Option<Provider>,
) -> Options {
    let mut projects: HashMap<&str, u64> = HashMap::new();
    let mut models: HashMap<&str, u64> = HashMap::new();
    let in_scope =
        |e: &&UsageEvent| e.at >= from && e.at < to && provider.is_none_or(|p| p == e.provider);
    for e in events.iter().filter(in_scope) {
        let total = e.tokens.total();
        if !e.project.is_empty() {
            *projects.entry(&e.project).or_default() += total;
        }
        if !e.model.is_empty() {
            *models.entry(&e.model).or_default() += total;
        }
    }
    let ranked = |m: HashMap<&str, u64>| {
        let mut v: Vec<_> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        v.into_iter().map(|(k, _)| k.to_string()).collect()
    };
    Options {
        projects: ranked(projects),
        models: ranked(models),
    }
}

pub fn total(events: &[UsageEvent], filter: &Filter) -> Sum {
    let mut sum = Sum::default();
    events
        .iter()
        .filter(|e| filter.matches(e))
        .for_each(|e| sum.add(e));
    sum
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dimension {
    #[default]
    Project,
    Model,
    Provider,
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

/// Os buckets como CSV (vírgula, ponto decimal, hora local): uma linha por hora ou dia.
pub fn to_csv(buckets: &[Bucket]) -> String {
    let mut out =
        String::from("inicio,entrada,saida,cache_escrito,cache_lido,total,respostas,usd\n");
    for b in buckets {
        let t = b.sum.tokens;
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{:.4}\n",
            b.start.format("%Y-%m-%d %H:%M"),
            t.input,
            t.output,
            t.cache_write,
            t.cache_read,
            t.total(),
            b.sum.responses,
            b.sum.usd
        ));
    }
    out
}

/// Tokens por dia da semana (segunda = 0) e hora local, para o mapa de calor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heatmap {
    pub cells: [[u64; 24]; 7],
    pub max: u64,
}

pub fn heatmap<Tz: TimeZone>(events: &[UsageEvent], filter: &Filter, tz: &Tz) -> Heatmap {
    let mut cells = [[0u64; 24]; 7];
    for e in events.iter().filter(|e| filter.matches(e)) {
        let local = e.at.with_timezone(tz);
        cells[local.weekday().num_days_from_monday() as usize][local.hour() as usize] +=
            e.tokens.total();
    }
    let max = cells.iter().flatten().copied().max().unwrap_or(0);
    Heatmap { cells, max }
}

/// Uma conversa no ranking de consumo.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRank {
    pub provider: Provider,
    pub session: Arc<str>,
    pub project: Arc<str>,
    /// Modelo que mais consumiu na conversa.
    pub model: Arc<str>,
    pub sum: Sum,
}

/// As `n` conversas que mais consumiram tokens na janela.
pub fn top_sessions(events: &[UsageEvent], filter: &Filter, n: usize) -> Vec<SessionRank> {
    struct Acc {
        project: Arc<str>,
        sum: Sum,
        by_model: HashMap<Arc<str>, u64>,
    }
    let mut groups: HashMap<(Provider, Arc<str>), Acc> = HashMap::new();
    for e in events.iter().filter(|e| filter.matches(e)) {
        let acc = groups
            .entry((e.provider, e.session.clone()))
            .or_insert_with(|| Acc {
                project: e.project.clone(),
                sum: Sum::default(),
                by_model: HashMap::new(),
            });
        acc.sum.add(e);
        *acc.by_model.entry(e.model.clone()).or_default() += e.tokens.total();
    }
    let mut ranked: Vec<SessionRank> = groups
        .into_iter()
        .map(|((provider, session), acc)| SessionRank {
            provider,
            session,
            project: acc.project,
            model: acc
                .by_model
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                .map(|(m, _)| m)
                .unwrap_or_else(|| Arc::from("")),
            sum: acc.sum,
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.sum
            .tokens
            .total()
            .cmp(&a.sum.tokens.total())
            .then_with(|| a.session.cmp(&b.session))
    });
    ranked.truncate(n);
    ranked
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

    #[test]
    fn resposta_sem_preco_entra_nos_tokens_e_fica_fora_do_custo() {
        let mut sem_preco = claude(utc(10, 9, 0), 500);
        sem_preco.usd = None;
        let eventos = [claude(utc(10, 8, 0), 1000), sem_preco];
        let soma = total(&eventos, &Filter::new(utc(10, 0, 0), utc(11, 0, 0)));
        assert_eq!(soma.tokens.output, 1500);
        assert!((soma.usd - 1.0).abs() < 1e-9);
        assert_eq!(soma.unpriced, 1);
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
    fn janela_de_dias_termina_no_dia_local_de_hoje() {
        // 02:00 UTC de 21/11 ainda é 23:00 de 20/11 em Brasília.
        let (from, to) = window(utc(21, 2, 0), Granularity::Day, 3, &brt());
        assert_eq!(from, utc(18, 3, 0));
        assert_eq!(to, utc(21, 3, 0));
    }

    #[test]
    fn janela_de_horas_inclui_a_hora_atual_inteira() {
        let (from, to) = window(utc(20, 15, 40), Granularity::Hour, 24, &brt());
        assert_eq!(to, utc(20, 16, 0));
        assert_eq!(from, utc(19, 16, 0));
    }

    #[test]
    fn periodo_anterior_tem_o_mesmo_tamanho() {
        let (from, to) = (utc(10, 3, 0), utc(20, 3, 0));
        assert_eq!(previous_window(from, to), (from - Duration::days(10), from));
    }

    #[test]
    fn variacao_percentual_e_none_sem_base() {
        assert_eq!(change_percent(150.0, 100.0), Some(50.0));
        assert_eq!(change_percent(50.0, 100.0), Some(-50.0));
        assert_eq!(change_percent(10.0, 0.0), None);
    }

    #[test]
    fn opcoes_listam_projetos_e_modelos_por_consumo_ignorando_vazios() {
        let eventos = [
            evento(utc(20, 12, 0), Provider::Claude, "D:/a", "opus", 1),
            evento(utc(20, 12, 0), Provider::Claude, "D:/b", "sonnet", 5),
            evento(utc(20, 12, 0), Provider::Codex, "", "gpt", 3),
            evento(utc(25, 12, 0), Provider::Claude, "D:/fora", "x", 99),
        ];
        let o = options(&eventos, utc(20, 0, 0), utc(21, 0, 0), None);
        assert_eq!(o.projects, ["D:/b", "D:/a"]);
        assert_eq!(o.models, ["sonnet", "gpt", "opus"]);
    }

    #[test]
    fn razao_de_cache_e_none_sem_entrada() {
        assert_eq!(Sum::default().cache_ratio(), None);
        let mut e = claude(utc(20, 12, 0), 10);
        e.tokens.cache_read = 90;
        e.tokens.input = 10;
        let t = total(&[e], &Filter::new(utc(20, 0, 0), utc(21, 0, 0)));
        assert_eq!(t.cache_ratio(), Some(0.9));
    }

    #[test]
    fn csv_traz_cabecalho_e_uma_linha_por_bucket() {
        let mut e = claude(utc(20, 15, 0), 7);
        e.tokens.input = 1;
        e.tokens.cache_read = 100;
        e.tokens.cache_write = 2;
        e.usd = Some(1.5);
        let f = Filter::new(utc(20, 3, 0), utc(21, 3, 0));
        let b = bucketize(&[e], &f, Granularity::Day, &brt());
        assert_eq!(
            to_csv(&b),
            "inicio,entrada,saida,cache_escrito,cache_lido,total,respostas,usd\n\
             2026-11-20 00:00,1,7,2,100,110,1,1.5000\n"
        );
    }

    #[test]
    fn mapa_de_calor_usa_dia_da_semana_e_hora_locais() {
        // 20/11/2026 é sexta. 01:30 UTC do dia 21 é 22:30 de sexta em Brasília.
        let eventos = [
            claude(utc(21, 1, 30), 7),
            claude(utc(21, 1, 59), 3),
            claude(utc(21, 15, 0), 5), // sábado 12h
        ];
        let f = Filter::new(utc(20, 0, 0), utc(22, 0, 0));
        let h = heatmap(&eventos, &f, &brt());
        assert_eq!(h.cells[4][22], 10, "sexta, 22h");
        assert_eq!(h.cells[5][12], 5, "sábado, 12h");
        assert_eq!(h.max, 10);
        assert_eq!(heatmap(&[], &f, &brt()).max, 0);
    }

    #[test]
    fn ranking_agrupa_por_conversa_e_traz_o_modelo_dominante() {
        let mut a1 = evento(utc(20, 12, 0), Provider::Claude, "D:/a", "opus", 5);
        a1.session = "conversa-a".into();
        let mut a2 = evento(utc(20, 13, 0), Provider::Claude, "D:/a", "haiku", 1);
        a2.session = "conversa-a".into();
        let mut b = evento(utc(20, 14, 0), Provider::Codex, "D:/b", "gpt", 20);
        b.session = "conversa-b".into();
        let mut c = evento(utc(20, 14, 0), Provider::Claude, "D:/c", "opus", 2);
        c.session = "conversa-c".into();
        let f = Filter::new(utc(20, 0, 0), utc(21, 0, 0));
        let r = top_sessions(&[a1, a2, b, c], &f, 2);
        assert_eq!(r.len(), 2);
        assert_eq!(&*r[0].session, "conversa-b");
        assert_eq!(r[0].provider, Provider::Codex);
        assert_eq!(&*r[1].session, "conversa-a");
        assert_eq!(&*r[1].model, "opus");
        assert_eq!(r[1].sum.responses, 2);
        assert_eq!(r[1].sum.tokens.output, 6);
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
