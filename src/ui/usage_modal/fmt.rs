//! Formatação dos números do visualizador de uso (PT-BR e EN).

use chrono::Weekday;

use crate::i18n::Language;

/// Tokens compactos em PT-BR: "950", "1,5 mil", "12 mil", "227,7 M", "1,2 bi".
#[allow(dead_code)]
pub fn tokens(n: u64) -> String {
    tokens_for(Language::PtBr, n)
}

/// Tokens compactos no idioma escolhido.
pub fn tokens_for(lang: Language, n: u64) -> String {
    let (value, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=9_999 => (n as f64 / 1e3, lang.t(" mil", "K")),
        10_000..=999_999 => {
            return format!("{}{}", (n as f64 / 1e3).round() as u64, lang.t(" mil", "K"));
        }
        1_000_000..=999_999_999 => (n as f64 / 1e6, lang.t(" M", "M")),
        _ => (n as f64 / 1e9, lang.t(" bi", "B")),
    };
    let text = match lang {
        Language::PtBr => format!("{value:.1}").replace('.', ","),
        Language::En => format!("{value:.1}"),
    };
    let zero_suffix = lang.t(",0", ".0");
    format!("{}{unit}", text.strip_suffix(zero_suffix).unwrap_or(&text))
}

/// Número inteiro com ponto de milhar: 2530 vira "2.530".
#[allow(dead_code)]
pub fn thousands(n: u64) -> String {
    thousands_for(Language::PtBr, n)
}

/// Número inteiro com separador de milhar no idioma escolhido.
pub fn thousands_for(lang: Language, n: u64) -> String {
    let sep = match lang {
        Language::PtBr => '.',
        Language::En => ',',
    };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

#[allow(dead_code)]
pub fn weekday_short(w: Weekday) -> &'static str {
    weekday_short_for(Language::PtBr, w)
}

pub fn weekday_short_for(lang: Language, w: Weekday) -> &'static str {
    match (lang, w) {
        (Language::PtBr, Weekday::Mon) => "Seg",
        (Language::PtBr, Weekday::Tue) => "Ter",
        (Language::PtBr, Weekday::Wed) => "Qua",
        (Language::PtBr, Weekday::Thu) => "Qui",
        (Language::PtBr, Weekday::Fri) => "Sex",
        (Language::PtBr, Weekday::Sat) => "Sáb",
        (Language::PtBr, Weekday::Sun) => "Dom",
        (Language::En, Weekday::Mon) => "Mon",
        (Language::En, Weekday::Tue) => "Tue",
        (Language::En, Weekday::Wed) => "Wed",
        (Language::En, Weekday::Thu) => "Thu",
        (Language::En, Weekday::Fri) => "Fri",
        (Language::En, Weekday::Sat) => "Sat",
        (Language::En, Weekday::Sun) => "Sun",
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
