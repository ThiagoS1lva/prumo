//! Custo equivalente pela tarifa Standard de texto do Gemini API em 06/12/2026.
//! https://ai.google.dev/gemini-api/docs/pricing

use chrono::{DateTime, Datelike, Utc};

use crate::model::Tokens;

pub fn request_cost(model: &str, at: DateTime<Utc>, tokens: &Tokens) -> Option<f64> {
    // O preço de saída já inclui raciocínio. O cache é cobrado por leitura; o banco
    // não traz tempo de armazenamento nem dados para precificar modalidades separadamente.
    let (input, cached, output) = match model {
        "gemini-4-carbon" | "gemini-4-argon" => (4.0, 0.20, 20.0),
        "gemini-4-neon" | "gemini-4-neon-h" => (3.0, 0.15, 15.0),
        "gemini-4-hydrogen" | "gemini-4-hydrogen-tiered-high" => (1.50, 0.075, 7.50),
        "gemini-3.8-flash" | "gemini-3.8-flash-n" | "gemini-3.6-flash" => {
            if at.year() < 2027 {
                (0.75, 0.075, 3.75)
            } else {
                (1.50, 0.15, 7.50)
            }
        }
        "gemini-3.1-pro-preview" | "gemini-3.1-pro-preview-customtools" => {
            if tokens.input + tokens.cache_read > 200_000 {
                (4.0, 0.40, 18.0)
            } else {
                (2.0, 0.20, 12.0)
            }
        }
        _ => return None,
    };
    Some(
        (tokens.input as f64 * input
            + tokens.cache_read as f64 * cached
            + tokens.output as f64 * output)
            / 1_000_000.0,
    )
}
