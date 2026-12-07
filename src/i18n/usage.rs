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

/// "1 ativo" / "1 active" ou "3 ativos" / "3 active".
pub fn active_count(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "1 ativo".to_string(),
        (Language::PtBr, n) => format!("{n} ativos"),
        (Language::En, n) => format!("{n} active"),
    }
}
