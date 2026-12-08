//! Strings da sidebar e lista de projetos/conversas (`src/ui/sidebar/`).

use super::Language;

/// "atualizado agora" / "updated now" ou "atualizado há 5m" / "updated 5m ago".
pub fn updated_ago(lang: Language, since: &str) -> String {
    if since == lang.t("agora", "now") {
        lang.t("atualizado agora", "updated now").to_string()
    } else {
        match lang {
            Language::PtBr => format!("atualizado há {since}"),
            Language::En => format!("updated {since} ago"),
        }
    }
}

/// "1 selecionada" / "1 selected" ou "3 selecionadas" / "3 selected".
pub fn selected_count(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "1 selecionada".to_string(),
        (Language::PtBr, n) => format!("{n} selecionadas"),
        (Language::En, n) => format!("{n} selected"),
    }
}

/// "1 conversa" / "1 conversation" ou "3 conversas" / "3 conversations".
#[allow(dead_code)]
pub fn conversation_count(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "1 conversa".to_string(),
        (Language::PtBr, n) => format!("{n} conversas"),
        (Language::En, 1) => "1 conversation".to_string(),
        (Language::En, n) => format!("{n} conversations"),
    }
}

/// Resumo da coluna compacta: "2 respondendo · 1 aguardando você" (vazio sem nenhum dos dois).
pub fn compact_summary(lang: Language, running: usize, waiting: usize) -> Option<String> {
    let mut parts = Vec::new();
    if running > 0 {
        parts.push(match lang {
            Language::PtBr => format!("{running} respondendo"),
            Language::En => format!("{running} responding"),
        });
    }
    if waiting > 0 {
        parts.push(match lang {
            Language::PtBr => format!("{waiting} aguardando você"),
            Language::En => format!("{waiting} waiting for you"),
        });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
