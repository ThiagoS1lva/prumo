//! Consumo, deduplicação e comparação de modelos na orquestração (seção 8 do plano).
//!
//! Nunca converte ausência de medição em zero, nunca soma duas vezes eventos já incluídos em
//! subagentes nativos e nunca promove um modelo automaticamente a partir de uma única amostra.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::Provider;

/// Medição registrada por tentativa (inclui coordenação e retrabalho).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptMetric {
    /// Identificador único para deduplicação ao retomar ou importar histórico.
    pub event_id: String,
    pub run_id: String,
    pub project_id: String,
    pub team_id: String,
    pub provider: Provider,
    pub effective_model: String,
    pub effort: Option<String>,
    pub role: String,
    pub task_class: String,
    pub wait_ms: u64,
    pub active_ms: u64,
    pub approvals: u32,
    pub tokens: Option<u64>,
    /// Custo equivalente em API (não confundir com cobrança da assinatura).
    pub equivalent_cost_usd: Option<f64>,
    pub measurement_source: String,
    /// Se `true`, representa subagente nativo já incluído no total do pai (não somar de novo).
    pub already_included_in_parent: bool,
    pub failed: bool,
    pub corrections: u32,
    pub accepted_first_review: Option<bool>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageTotals {
    pub attempts: usize,
    pub known_tokens: u64,
    pub missing_tokens_count: usize,
    /// `None` quando nenhuma amostra trouxe preço conhecido (nunca vira 0.0 falso).
    pub equivalent_cost_usd: Option<f64>,
    pub missing_cost_count: usize,
    pub total_active_ms: u64,
    pub total_wait_ms: u64,
    pub coverage_pct: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelComparison {
    pub role: String,
    pub task_class: String,
    pub provider: Provider,
    pub effective_model: String,
    pub samples: usize,
    pub first_review_accept_rate: Option<f64>,
    pub median_active_ms: u64,
    pub cost_per_accepted_delivery: Option<f64>,
    /// Nunca promove automaticamente por uma única amostra (exige >= 3 amostras).
    pub promotable: bool,
}

#[derive(Default, Clone)]
pub struct MetricsLedger {
    seen_ids: BTreeSet<String>,
    events: Vec<AttemptMetric>,
}

impl MetricsLedger {
    /// Histórico gravado em `metrics.jsonl` (uma medição por linha). Linha ilegível (arquivo
    /// cortado, versão mais nova) é pulada; repetida é deduplicada pelo `event_id`.
    pub fn load(path: &std::path::Path) -> Self {
        let mut ledger = Self::default();
        let Ok(text) = std::fs::read_to_string(path) else {
            return ledger;
        };
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(metric) = serde_json::from_str::<AttemptMetric>(line) {
                ledger.record(metric);
            }
        }
        ledger
    }

    /// Acrescenta medições novas ao arquivo. Roda no fim de um turno (raro), não por quadro.
    pub fn append(path: &std::path::Path, metrics: &[AttemptMetric]) -> std::io::Result<()> {
        use std::io::Write;
        if metrics.is_empty() {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let mut buf = String::new();
        for m in metrics {
            buf.push_str(&serde_json::to_string(m).map_err(std::io::Error::other)?);
            buf.push('\n');
        }
        file.write_all(buf.as_bytes())
    }

    /// Regrava o arquivo inteiro (depois de trocar o ID de uma execução), por temporário.
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let tmp = path.with_extension("jsonl.tmp");
        let _ = std::fs::remove_file(&tmp);
        Self::append(&tmp, &self.events)?;
        if self.events.is_empty() {
            std::fs::write(&tmp, "")?;
        }
        std::fs::rename(&tmp, path)
    }

    /// A conversa raiz ganhou o ID real (ACP): as tentativas passam para o ID novo.
    /// Devolve se alguma medição mudou.
    pub fn rekey_run(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for event in &mut self.events {
            if event.run_id == old {
                event.run_id = new.to_string();
                changed = true;
            }
        }
        changed
    }

    /// Registra só o primeiro parecer de cada contribuição. Uma revalidação após
    /// correções não transforma uma reprovação em aceite na primeira revisão.
    pub fn record_first_review(&mut self, ids: &[String], accepted: bool) -> bool {
        let mut changed = false;
        for event in &mut self.events {
            if !event.failed
                && event.accepted_first_review.is_none()
                && ids.contains(&event.event_id)
            {
                event.accepted_first_review = Some(accepted);
                changed = true;
            }
        }
        changed
    }

    /// Registra uma medição deduplicando por `event_id`. Retorna `true` se era nova.
    pub fn record(&mut self, metric: AttemptMetric) -> bool {
        if !self.seen_ids.insert(metric.event_id.clone()) {
            return false;
        }
        self.events.push(metric);
        true
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn totals_where(&self, pred: impl Fn(&AttemptMetric) -> bool) -> UsageTotals {
        let mut attempts = 0usize;
        let mut known_tokens = 0u64;
        let mut missing_tokens_count = 0usize;
        let mut cost_sum = 0.0f64;
        let mut cost_count = 0usize;
        let mut missing_cost_count = 0usize;
        let mut total_active_ms = 0u64;
        let mut total_wait_ms = 0u64;

        for e in self.events.iter().filter(|e| pred(e)) {
            if e.already_included_in_parent {
                continue;
            }
            attempts += 1;
            total_active_ms += e.active_ms;
            total_wait_ms += e.wait_ms;
            match e.tokens {
                Some(t) => known_tokens += t,
                None => missing_tokens_count += 1,
            }
            match e.equivalent_cost_usd {
                Some(c) => {
                    cost_sum += c;
                    cost_count += 1;
                }
                None => missing_cost_count += 1,
            }
        }

        let coverage_pct = if attempts == 0 {
            0.0
        } else {
            ((attempts - missing_tokens_count) as f64 / attempts as f64) * 100.0
        };

        UsageTotals {
            attempts,
            known_tokens,
            missing_tokens_count,
            equivalent_cost_usd: (cost_count > 0).then_some(cost_sum),
            missing_cost_count,
            total_active_ms,
            total_wait_ms,
            coverage_pct,
        }
    }

    pub fn totals_for_run(&self, run_id: &str) -> UsageTotals {
        self.totals_where(|e| e.run_id == run_id)
    }

    pub fn totals_for_project(&self, project_id: &str) -> UsageTotals {
        self.totals_where(|e| e.project_id == project_id)
    }

    pub fn totals_for_team(&self, team_id: &str) -> UsageTotals {
        self.totals_where(|e| e.team_id == team_id)
    }

    /// Compara modelos no mesmo papel e classe de tarefa.
    pub fn compare_models(&self, role: &str, task_class: &str) -> Vec<ModelComparison> {
        let mut groups: BTreeMap<(Provider, String), Vec<&AttemptMetric>> = BTreeMap::new();
        for e in &self.events {
            if e.already_included_in_parent || e.role != role || e.task_class != task_class {
                continue;
            }
            groups
                .entry((e.provider, e.effective_model.clone()))
                .or_default()
                .push(e);
        }

        groups
            .into_iter()
            .map(|((provider, effective_model), list)| {
                let samples = list.len();
                let mut durations: Vec<u64> = list.iter().map(|e| e.active_ms).collect();
                durations.sort_unstable();
                let median_active_ms = durations[durations.len() / 2];

                let reviewed: Vec<bool> = list
                    .iter()
                    .filter(|e| !e.failed)
                    .filter_map(|e| e.accepted_first_review)
                    .collect();
                let accepted_count = reviewed.iter().filter(|&&ok| ok).count();
                let first_review_accept_rate =
                    (!reviewed.is_empty()).then_some(accepted_count as f64 / reviewed.len() as f64);

                let known_costs: Vec<f64> =
                    list.iter().filter_map(|e| e.equivalent_cost_usd).collect();
                let cost_per_accepted_delivery =
                    if accepted_count > 0 && known_costs.len() == samples {
                        let total = known_costs.into_iter().fold(0.0, |acc, v| acc + v);
                        Some(total / accepted_count as f64)
                    } else {
                        None
                    };

                ModelComparison {
                    role: role.to_string(),
                    task_class: task_class.to_string(),
                    provider,
                    effective_model,
                    samples,
                    first_review_accept_rate,
                    median_active_ms,
                    cost_per_accepted_delivery,
                    promotable: samples >= 3,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, run: &str, tokens: Option<u64>, cost: Option<f64>) -> AttemptMetric {
        AttemptMetric {
            event_id: id.into(),
            run_id: run.into(),
            project_id: "proj-1".into(),
            team_id: "desenvolvimento".into(),
            provider: Provider::Claude,
            effective_model: "sonnet".into(),
            effort: Some("medium".into()),
            role: "implementacao".into(),
            task_class: "feature".into(),
            wait_ms: 100,
            active_ms: 1200,
            approvals: 0,
            tokens,
            equivalent_cost_usd: cost,
            measurement_source: "oficial".into(),
            already_included_in_parent: false,
            failed: false,
            corrections: 0,
            accepted_first_review: Some(true),
            timestamp_ms: 1000,
        }
    }

    #[test]
    fn primeira_revisao_nao_muda_ao_revalidar_e_so_conta_contribuicoes() {
        let mut ledger = MetricsLedger::default();
        for id in ["a", "b", "fora"] {
            let mut m = sample(id, "run", None, None);
            m.accepted_first_review = None;
            ledger.record(m);
        }
        assert!(ledger.record_first_review(&["a".into()], false));
        assert!(!ledger.record_first_review(&["a".into()], true));
        assert!(ledger.record_first_review(&["b".into()], true));
        ledger.events[2].failed = true;
        assert!(!ledger.record_first_review(&["fora".into()], true));
        assert_eq!(ledger.events[2].accepted_first_review, None);
        ledger.events[2].accepted_first_review = Some(true); // Histórico anterior à correção.
        let path = std::env::temp_dir().join(format!("{}.jsonl", uuid::Uuid::new_v4()));
        ledger.save(&path).unwrap();
        let loaded = MetricsLedger::load(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            loaded.compare_models("implementacao", "feature")[0].first_review_accept_rate,
            Some(0.5)
        );
    }

    #[test]
    fn deduplica_ao_reabrir_ignora_subagente_duplicado_e_nao_zera_ausencia() {
        let mut ledger = MetricsLedger::default();
        let e1 = sample("ev-1", "run-1", Some(1000), None);
        assert!(ledger.record(e1.clone()));
        // Reimportação na reabertura não duplica.
        assert!(!ledger.record(e1));

        let mut native_child = sample("ev-2", "run-1", Some(400), Some(0.10));
        native_child.already_included_in_parent = true;
        ledger.record(native_child);

        let totals = ledger.totals_for_run("run-1");
        assert_eq!(totals.attempts, 1);
        assert_eq!(totals.known_tokens, 1000);
        // Custo ausente permanece None (nunca vira 0.0).
        assert_eq!(totals.equivalent_cost_usd, None);
        assert_eq!(totals.missing_cost_count, 1);

        // Uma amostra única nunca promove modelo automaticamente.
        let cmp = ledger.compare_models("implementacao", "feature");
        assert_eq!(cmp.len(), 1);
        assert!(!cmp[0].promotable);
    }

    #[test]
    fn historico_persiste_entre_aberturas_e_acompanha_a_troca_de_id() {
        let path = std::env::temp_dir()
            .join(format!("prumo-metricas-{}", uuid::Uuid::new_v4()))
            .join("metrics.jsonl");
        let a = sample("e1", "nova", Some(10), None);
        let b = sample("e2", "nova", None, None);
        MetricsLedger::append(&path, &[a.clone(), b]).unwrap();
        // Linha cortada e repetida não estragam a leitura.
        MetricsLedger::append(&path, &[a]).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"{\"event_id\":"))
            .unwrap();
        let mut ledger = MetricsLedger::load(&path);
        assert_eq!(ledger.len(), 2);
        assert!(ledger.rekey_run("nova", "sessao-real"));
        ledger.save(&path).unwrap();
        let reread = MetricsLedger::load(&path);
        assert_eq!(reread.totals_for_run("sessao-real").attempts, 2);
        assert_eq!(reread.totals_for_run("nova").attempts, 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
