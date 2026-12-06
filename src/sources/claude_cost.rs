//! Gasto estimado do Claude a partir do `message.usage` de cada resposta nos JSONL.
//!
//! É o custo **equivalente em API** (o que essas respostas custariam pagando por token), não o
//! que a assinatura cobra. Serve para comparar janelas e projetos entre si.
//!
//! Preços em US$ por milhão de tokens, **calibrados pelo próprio Claude Code**: o registro
//! `cost-state` traz tokens e `costUSD` por modelo, e os valores abaixo reproduzem esse custo
//! (Opus 5.5 em 68 amostras, Sonnet 5.5 em 32, Fable 5.2 em 1). Onde a referência oficial
//! divergia (leitura de cache do Sonnet 5.5: US$ 0,20 na referência, US$ 0,10 no Claude Code),
//! vale o Claude Code. Escrita de cache: 1,25× a entrada (TTL de 5 min) e 2× (TTL de 1 h).

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
}

impl Price {
    const fn new(input: f64, output: f64, cache_read: f64) -> Self {
        Self {
            input,
            output,
            cache_read,
        }
    }
}

/// Preço pelo nome do modelo e pelo tamanho do prompt (o Haiku 5.5 tem uma faixa mais cara acima
/// de 100K tokens). Modelos novos da mesma família caem no preço atual dela.
pub fn price_for(model: &str, prompt_tokens: u64) -> Option<Price> {
    let m = model.to_ascii_lowercase();
    if m.contains("opus") {
        Some(Price::new(4.0, 20.0, 0.20))
    } else if m.contains("sonnet") {
        Some(Price::new(2.0, 10.0, 0.10))
    } else if m.contains("haiku") {
        if prompt_tokens > 100_000 {
            Some(Price::new(0.50, 2.50, 0.05))
        } else {
            Some(Price::new(0.10, 0.50, 0.01))
        }
    } else if m.contains("fable-5-2") {
        Some(Price::new(8.0, 40.0, 0.20))
    } else if m.contains("fable") || m.contains("mythos") {
        Some(Price::new(10.0, 50.0, 0.25))
    } else {
        None
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_creation: Option<CacheCreation>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CacheCreation {
    pub ephemeral_5m_input_tokens: u64,
    pub ephemeral_1h_input_tokens: u64,
}

impl Usage {
    /// Escrita de cache em dois TTLs (5 min, 1 h); sem o detalhe, tudo conta como 5 min.
    fn cache_writes(&self) -> (u64, u64) {
        match &self.cache_creation {
            Some(c) => (c.ephemeral_5m_input_tokens, c.ephemeral_1h_input_tokens),
            None => (self.cache_creation_input_tokens, 0),
        }
    }

    /// Tokens por tipo de cobrança.
    pub fn tokens(&self) -> crate::model::Tokens {
        let (w5, w1) = self.cache_writes();
        crate::model::Tokens {
            input: self.input_tokens,
            output: self.output_tokens,
            cache_read: self.cache_read_input_tokens,
            cache_write: w5 + w1,
        }
    }
}

/// Custo em US$ de uma resposta. `None` para modelos sem preço conhecido (ex.: `<synthetic>`).
pub fn message_cost(model: &str, usage: &Usage) -> Option<f64> {
    let (write_5m, write_1h) = usage.cache_writes();
    let prompt = usage.input_tokens + usage.cache_read_input_tokens + write_5m + write_1h;
    let p = price_for(model, prompt)?;
    let per_token = |tokens: u64, price_per_mtok: f64| tokens as f64 * price_per_mtok / 1e6;
    Some(
        per_token(usage.input_tokens, p.input)
            + per_token(usage.output_tokens, p.output)
            + per_token(usage.cache_read_input_tokens, p.cache_read)
            + per_token(write_5m, p.input * 1.25)
            + per_token(write_1h, p.input * 2.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custo_de_uma_resposta_do_opus() {
        let usage: Usage = serde_json::from_str(
            r#"{"input_tokens":1000,"output_tokens":2000,"cache_read_input_tokens":100000,
                "cache_creation_input_tokens":20000,
                "cache_creation":{"ephemeral_1h_input_tokens":10000,"ephemeral_5m_input_tokens":10000}}"#,
        )
        .unwrap();
        // 1000×4 + 2000×20 + 100000×0,20 + 10000×5 + 10000×8 = 4000+40000+20000+50000+80000
        let esperado = 194_000.0 / 1e6;
        let custo = message_cost("claude-opus-5-5", &usage).unwrap();
        assert!((custo - esperado).abs() < 1e-9, "{custo}");
    }

    #[test]
    fn reproduz_o_cost_state_do_claude_code() {
        // Totais reais de um `cost-state` (Sonnet 5.5): o Claude Code calculou US$ 9,0675143.
        let usage = Usage {
            input_tokens: 474,
            output_tokens: 232_192,
            cache_read_input_tokens: 47_530_893,
            cache_creation: Some(CacheCreation {
                ephemeral_5m_input_tokens: 218_354,
                ephemeral_1h_input_tokens: 361_418,
            }),
            ..Default::default()
        };
        let custo = message_cost("claude-sonnet-5-5", &usage).unwrap();
        assert!((custo - 9.067_514_3).abs() < 1e-6, "{custo}");

        // Fable 5.2: o Claude Code calculou US$ 3,5835974.
        let usage = Usage {
            input_tokens: 548,
            output_tokens: 29_526,
            cache_read_input_tokens: 2_915_827,
            cache_creation: Some(CacheCreation {
                ephemeral_5m_input_tokens: 0,
                ephemeral_1h_input_tokens: 113_438,
            }),
            ..Default::default()
        };
        let custo = message_cost("claude-fable-5-2", &usage).unwrap();
        assert!((custo - 3.583_597_4).abs() < 1e-6, "{custo}");
    }

    #[test]
    fn haiku_acima_de_100k_tokens_usa_a_faixa_mais_cara() {
        let curto = price_for("claude-haiku-5-5", 50_000).unwrap();
        let longo = price_for("claude-haiku-5-5", 150_000).unwrap();
        assert_eq!((curto.input, longo.input), (0.10, 0.50));
    }

    #[test]
    fn sem_detalhe_do_cache_conta_escrita_como_5_minutos() {
        let usage = Usage {
            cache_creation_input_tokens: 1_000_000,
            ..Default::default()
        };
        assert_eq!(message_cost("claude-sonnet-5-5", &usage), Some(2.5));
    }

    #[test]
    fn modelo_desconhecido_nao_tem_preco() {
        assert!(message_cost("<synthetic>", &Usage::default()).is_none());
        assert!(price_for("claude-opus-6", 0).is_some());
    }
}
