//! Internacionalização (PT-BR e EN) dividida por domínio para respeitar o limite de 800 linhas
//! por arquivo em `src/`.

pub mod alerts;
pub mod chat;
pub mod common;
pub mod git_github;
pub mod login;
pub mod mcp;
pub mod orchestration;
pub mod settings;
pub mod sidebar;
pub mod skills;
pub mod sources;
pub mod usage;

use serde::{Deserialize, Serialize};

/// Idioma da interface do Prumo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    PtBr,
    En,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::PtBr, Self::En];

    /// Nome exibido no seletor de idioma (sempre no próprio idioma).
    pub const fn label(self) -> &'static str {
        match self {
            Self::PtBr => "Português (Brasil)",
            Self::En => "English",
        }
    }

    /// Seleciona o texto estático correspondente ao idioma.
    pub const fn t(self, pt: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::PtBr => pt,
            Self::En => en,
        }
    }
}

/// Atalho de módulo para selecionar uma string estática conforme o idioma.
#[allow(dead_code)]
pub const fn pick(lang: Language, pt: &'static str, en: &'static str) -> &'static str {
    lang.t(pt, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idioma_padrao_e_pt_br() {
        assert_eq!(Language::default(), Language::PtBr);
    }

    #[test]
    fn pick_escolhe_texto_por_idioma() {
        assert_eq!(Language::PtBr.t("Geral", "General"), "Geral");
        assert_eq!(Language::En.t("Geral", "General"), "General");
    }
}
