//! Strings de cotas, pace e modal de uso (`src/ui/usage_*`, `src/ui/sidebar_quota.rs`).

use super::Language;

/// "agora" / "now" ou "há 5m" / "5m ago".
pub fn short_ago(lang: Language, ago: &str) -> String {
    if ago == lang.t("agora", "now") {
        ago.to_string()
    } else {
        match lang {
            Language::PtBr => format!("há {ago}"),
            Language::En => format!("{ago} ago"),
        }
    }
}

/// Nome de uma janela de cota para a tela. O `UsageWindow::label` interno ("Sessão", "Semanal",
/// "Semanal · Opus", "Gemini · Semanal") é chave de comparação e fica em português; aqui só as
/// partes conhecidas são traduzidas.
pub fn window_label(lang: Language, label: &str) -> String {
    if lang == Language::PtBr {
        return label.to_string();
    }
    label
        .split(" · ")
        .map(|part| match part {
            "Sessão" => "Session",
            "Semanal" => "Weekly",
            "Mensal" => "Monthly",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// "Semanal: 24% restante" / "Weekly: 24% left".
pub fn window_remaining(lang: Language, name: &str, remaining: f64) -> String {
    match lang {
        Language::PtBr => format!("{name}: {remaining:.0}% restante"),
        Language::En => format!("{name}: {remaining:.0}% left"),
    }
}

/// "No ritmo · 40% da janela restante" / "On pace · 40% of the window left".
pub fn pace_line(lang: Language, status: &str, window_remaining: f64) -> String {
    match lang {
        Language::PtBr => format!("{status} · {window_remaining:.0}% da janela restante"),
        Language::En => format!("{status} · {window_remaining:.0}% of the window left"),
    }
}

pub fn forecast_line(lang: Language, forecast: &str) -> String {
    match lang {
        Language::PtBr => format!("Previsão: {forecast}"),
        Language::En => format!("Forecast: {forecast}"),
    }
}

/// "Reseta em 2d 3h · 04/12 14:00" / "Resets in 2d 3h · 12/04 14:00".
pub fn resets_in(lang: Language, until: &str, at: &str) -> String {
    match lang {
        Language::PtBr => format!("Reseta em {until} · {at}"),
        Language::En => format!("Resets in {until} · {at}"),
    }
}

/// "1 ativo" / "1 active" ou "3 ativos" / "3 active".
pub fn active_count(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "1 ativo".to_string(),
        (Language::PtBr, n) => format!("{n} ativos"),
        (Language::En, n) => format!("{n} active"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotulo_da_janela_traduz_so_as_partes_conhecidas() {
        let en = Language::En;
        assert_eq!(window_label(en, "Semanal · Opus"), "Weekly · Opus");
        assert_eq!(window_label(en, "Gemini · Semanal"), "Gemini · Weekly");
        assert_eq!(window_label(en, "Sessão"), "Session");
        assert_eq!(
            window_label(Language::PtBr, "Semanal · Opus"),
            "Semanal · Opus"
        );
    }
}
