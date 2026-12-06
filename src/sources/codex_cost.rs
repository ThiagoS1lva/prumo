//! Custo equivalente em API dos turnos do Codex.
//!
//! É o que o turno custaria pagando por token na API da OpenAI, não o que a assinatura do
//! ChatGPT cobra. Serve para comparar janelas e projetos entre si, como no Claude.
//!
//! Preços em US$ por milhão de tokens, conferidos na página oficial de preços da OpenAI em
//! 06/12/2026 (camada Standard, contexto até 272K). Fica de fora a tarifa maior de contexto
//! longo (acima de 272K de entrada): o US$ sai um pouco baixo nesses turnos. A OpenAI não cobra
//! escrita de cache, então `cache_write` (se aparecer) conta como entrada comum.
//!
//! Modelo sem preço (ex.: `codex-auto-review`, modelos novos) devolve `None`: o turno entra nos
//! tokens, fica fora do custo e é contado em `Sum::unpriced`.

use crate::model::Tokens;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl Price {
    const fn new(input: f64, cache_read: f64, output: f64) -> Self {
        Self {
            input,
            cache_read,
            output,
        }
    }
}

/// Preço pelo nome do modelo. Família `gpt-6*` (sol, astra, luna) e as `gpt-5.x` conhecidas.
pub fn price_for(model: &str) -> Option<Price> {
    let m = model.to_ascii_lowercase();
    if m.starts_with("gpt-6") {
        if m.contains("astra") {
            Some(Price::new(8.0, 0.40, 40.0))
        } else if m.contains("sol") {
            Some(Price::new(2.0, 0.10, 10.0))
        } else if m.contains("luna") {
            Some(Price::new(0.10, 0.01, 0.50))
        } else {
            None
        }
    } else if m.starts_with("gpt-5.4") {
        Some(Price::new(2.5, 0.25, 15.0))
    } else if m.starts_with("gpt-5.3-codex") || m.starts_with("gpt-5.2-codex") {
        // A página lista o `gpt-5.3-codex`; o `gpt-5.2-codex` não tem linha e usa o mesmo preço.
        Some(Price::new(1.75, 0.175, 14.0))
    } else {
        None
    }
}

/// Custo em US$ de um turno; `None` para modelo sem preço conhecido.
pub fn turn_cost(model: &str, tokens: &Tokens) -> Option<f64> {
    let p = price_for(model)?;
    let per = |n: u64, price: f64| n as f64 * price / 1e6;
    Some(
        per(tokens.input + tokens.cache_write, p.input)
            + per(tokens.cache_read, p.cache_read)
            + per(tokens.output, p.output),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn um_milhao_de_cada() -> Tokens {
        Tokens {
            input: 1_000_000,
            output: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 0,
        }
    }

    #[test]
    fn precos_da_pagina_oficial() {
        let t = um_milhao_de_cada();
        let casos = [
            ("gpt-6.2-sol", 2.0 + 0.10 + 10.0),
            ("gpt-6.1-sol", 2.0 + 0.10 + 10.0),
            ("gpt-6.2-astra", 8.0 + 0.40 + 40.0),
            ("gpt-6-luna", 0.10 + 0.01 + 0.50),
            ("gpt-5.4", 2.5 + 0.25 + 15.0),
            ("gpt-5.3-codex", 1.75 + 0.175 + 14.0),
            ("gpt-5.2-codex", 1.75 + 0.175 + 14.0),
        ];
        for (modelo, esperado) in casos {
            let custo = turn_cost(modelo, &t).unwrap_or_else(|| panic!("{modelo} sem preço"));
            assert!((custo - esperado).abs() < 1e-9, "{modelo}: {custo}");
        }
    }

    #[test]
    fn cache_read_custa_menos_que_a_entrada_nova() {
        let so_cache = Tokens {
            cache_read: 1_000_000,
            ..Tokens::default()
        };
        let so_entrada = Tokens {
            input: 1_000_000,
            ..Tokens::default()
        };
        let a = turn_cost("gpt-6.2-sol", &so_cache).unwrap();
        let b = turn_cost("gpt-6.2-sol", &so_entrada).unwrap();
        assert!((a - 0.10).abs() < 1e-9 && (b - 2.0).abs() < 1e-9);
    }

    #[test]
    fn modelo_sem_preco_fica_sem_custo() {
        let t = um_milhao_de_cada();
        assert_eq!(turn_cost("codex-auto-review", &t), None);
        assert_eq!(turn_cost("gpt-6.2-novo", &t), None);
        assert_eq!(turn_cost("", &t), None);
    }
}
