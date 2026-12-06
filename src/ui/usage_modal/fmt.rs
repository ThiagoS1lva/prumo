//! Formatação dos números do visualizador de uso, em PT-BR.

use chrono::Weekday;

/// Tokens compactos: "950", "1,5 mil", "12 mil", "227,7 M", "1,2 bi".
pub fn tokens(n: u64) -> String {
    let (value, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=9_999 => (n as f64 / 1e3, " mil"),
        10_000..=999_999 => return format!("{} mil", (n as f64 / 1e3).round() as u64),
        1_000_000..=999_999_999 => (n as f64 / 1e6, " M"),
        _ => (n as f64 / 1e9, " bi"),
    };
    let text = format!("{value:.1}").replace('.', ",");
    format!("{}{unit}", text.strip_suffix(",0").unwrap_or(&text))
}

/// Número inteiro com ponto de milhar: 2530 vira "2.530".
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn weekday_short(w: Weekday) -> &'static str {
    match w {
        Weekday::Mon => "Seg",
        Weekday::Tue => "Ter",
        Weekday::Wed => "Qua",
        Weekday::Thu => "Qui",
        Weekday::Fri => "Sex",
        Weekday::Sat => "Sáb",
        Weekday::Sun => "Dom",
    }
}

/// "+18%" ou "−6%" (com o sinal de menos tipográfico).
pub fn signed_percent(p: f64) -> String {
    let r = p.round() as i64;
    if r > 0 {
        format!("+{r}%")
    } else if r < 0 {
        format!("−{}%", -r)
    } else {
        "0%".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_compactos() {
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(1_500), "1,5 mil");
        assert_eq!(tokens(12_400), "12 mil");
        assert_eq!(tokens(227_700_000), "227,7 M");
        assert_eq!(tokens(400_000_000), "400 M");
        assert_eq!(tokens(2_000), "2 mil");
        assert_eq!(tokens(1_240_000_000), "1,2 bi");
    }

    #[test]
    fn milhar_e_percentual() {
        assert_eq!(thousands(2530), "2.530");
        assert_eq!(thousands(12), "12");
        assert_eq!(thousands(1_234_567), "1.234.567");
        assert_eq!(signed_percent(17.6), "+18%");
        assert_eq!(signed_percent(-6.2), "−6%");
        assert_eq!(signed_percent(0.2), "0%");
    }
}
