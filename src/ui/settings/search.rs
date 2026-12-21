//! Busca nas configurações: um índice com os títulos de grupos e linhas de cada página. Uma linha
//! nova numa página entra aqui também, senão a busca não a encontra.

use super::{NAV, SettingsPage};
use crate::i18n::{self, Language};

type Label = fn(Language) -> &'static str;

/// `(página, título)`, na ordem em que aparecem na página.
const ENTRIES: &[(SettingsPage, Label)] = &[
    (SettingsPage::Geral, i18n::settings::language_label),
    (SettingsPage::Geral, |l| {
        l.t("Mostrar o raciocínio", "Show reasoning")
    }),
    (SettingsPage::Geral, |l| {
        l.t("Ferramentas na conversa", "Tool calls in chat")
    }),
    (SettingsPage::Geral, |l| {
        l.t("Encerrar chat parado após", "Stop idle chat after")
    }),
    (SettingsPage::Geral, |l| {
        l.t(
            "Excluir conversas arquivadas",
            "Delete archived conversations",
        )
    }),
    (SettingsPage::Avisos, |l| {
        l.t("Avisos do Windows", "Windows notifications")
    }),
    (SettingsPage::Avisos, |l| {
        l.t("Testar aviso", "Test notification")
    }),
    (SettingsPage::Cotas, |l| {
        l.t("Atualizar as cotas a cada", "Refresh quotas every")
    }),
    (SettingsPage::Claude, i18n::settings::account_group),
    (SettingsPage::Claude, |l| {
        l.t("Modelo padrão", "Default model")
    }),
    (SettingsPage::Claude, |l| {
        l.t("Esforço padrão", "Default effort")
    }),
    (SettingsPage::Claude, |l| {
        l.t("Permissões padrão", "Default permissions")
    }),
    (SettingsPage::Claude, |l| {
        l.t("Aviso de cache expirado", "Expired cache warning")
    }),
    (SettingsPage::Claude, |l| {
        l.t("MCPs com menos processos", "MCPs with fewer processes")
    }),
    (SettingsPage::Claude, |l| {
        l.t(
            "Compartilhar MCPs entre conversas",
            "Share MCPs across conversations",
        )
    }),
    (SettingsPage::Antigravity, i18n::settings::account_group),
    (SettingsPage::Antigravity, |l| {
        l.t("Adicionar conta", "Add account")
    }),
    (SettingsPage::Antigravity, |l| {
        l.t("Conta padrão", "Default account")
    }),
    (SettingsPage::Claude, i18n::settings::available_models),
    (SettingsPage::Antigravity, i18n::settings::available_models),
    (SettingsPage::Claude, i18n::settings::cli_update),
    (SettingsPage::Antigravity, i18n::settings::cli_update),
    (SettingsPage::Antigravity, |l| {
        l.t("Modelo padrão", "Default model")
    }),
    (SettingsPage::Antigravity, |l| {
        l.t("Esforço padrão", "Default effort")
    }),
    (SettingsPage::Antigravity, |l| {
        l.t("Permissões padrão", "Default permissions")
    }),
    (SettingsPage::Opencode, i18n::settings::opencode_path),
    (SettingsPage::Opencode, i18n::settings::available_models),
    (SettingsPage::Codex, i18n::settings::available_models),
    (SettingsPage::Opencode, i18n::settings::cli_update),
    (SettingsPage::Codex, i18n::settings::cli_update),
    (SettingsPage::Codex, i18n::settings::account_group),
    (SettingsPage::Codex, |l| {
        l.t("Caminho do codex", "Codex path")
    }),
    (SettingsPage::Codex, |l| {
        l.t("Modelo padrão", "Default model")
    }),
    (SettingsPage::Codex, |l| {
        l.t("Esforço padrão", "Default effort")
    }),
    (SettingsPage::Codex, |l| {
        l.t("Permissões padrão", "Default permissions")
    }),
    (SettingsPage::Mcp, |l| {
        l.t("Adicionar servidor MCP", "Add MCP server")
    }),
    (SettingsPage::Mcp, |l| {
        l.t("Conectar e testar MCPs", "Connect and test MCPs")
    }),
    (SettingsPage::Skills, |l| {
        l.t("Adicionar skill", "Add skill")
    }),
    (SettingsPage::Github, |l| {
        l.t("Integrar com o GitHub", "Integrate with GitHub")
    }),
    (SettingsPage::Github, |l| {
        l.t("Atualizar o GitHub a cada", "Refresh GitHub every")
    }),
    (SettingsPage::Sobre, |l| l.t("Versão", "Version")),
    (SettingsPage::Sobre, |l| l.t("Atualizações", "Updates")),
    (SettingsPage::Sobre, |l| {
        l.t("Pasta de configuração", "Config folder")
    }),
    (SettingsPage::Sobre, |l| {
        l.t("Pasta de dados locais", "Local data folder")
    }),
];

/// Uma página que bate com a busca e os títulos dela que bateram (vazio quando só o nome da
/// página bateu).
#[derive(Debug, PartialEq)]
pub(super) struct Hit {
    pub page: SettingsPage,
    pub labels: Vec<&'static str>,
}

/// Páginas que batem com `query`, na ordem da navegação. Cada palavra da busca precisa aparecer
/// no título (sem diferenciar maiúsculas nem acentos); o nome da página conta para todos os
/// títulos dela, então "claude modelo" acha o modelo padrão do Claude.
pub(super) fn search(query: &str, lang: Language) -> Vec<Hit> {
    let words: Vec<String> = normalize(query)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let all = |text: &str| {
        let text = normalize(text);
        words.iter().all(|w| text.contains(w.as_str()))
    };
    let mut hits = Vec::new();
    for page in NAV.iter().flat_map(|(_, _, pages)| pages.iter().copied()) {
        let name = page.label(lang);
        let labels: Vec<&'static str> = ENTRIES
            .iter()
            .filter(|(p, _)| *p == page)
            .map(|(_, label)| label(lang))
            .filter(|label| all(&format!("{name} {label}")))
            .collect();
        if !labels.is_empty() || all(name) {
            hits.push(Hit { page, labels });
        }
    }
    hits
}

/// Minúsculas e sem acentos, para "raciocinio" achar "raciocínio".
fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(hits: &[Hit]) -> Vec<SettingsPage> {
        hits.iter().map(|h| h.page).collect()
    }

    #[test]
    fn busca_ignora_acentos_e_maiusculas() {
        let hits = search("RACIOCINIO", Language::PtBr);
        assert_eq!(
            hits,
            [Hit {
                page: SettingsPage::Geral,
                labels: vec!["Mostrar o raciocínio"],
            }]
        );
    }

    #[test]
    fn nome_da_pagina_combina_com_os_titulos_dela() {
        let hits = search("claude modelo", Language::PtBr);
        assert_eq!(
            hits,
            [Hit {
                page: SettingsPage::Claude,
                labels: vec!["Modelo padrão", "Modelos disponíveis"],
            }]
        );
        // Só o nome da página: ela aparece sem títulos.
        let hits = search("github", Language::PtBr);
        assert_eq!(pages(&hits), [SettingsPage::Github]);
        assert_eq!(hits[0].labels.len(), 2);
    }

    #[test]
    fn titulo_em_varias_paginas_aparece_em_todas_na_ordem_da_navegacao() {
        let hits = search("permissões", Language::PtBr);
        assert_eq!(
            pages(&hits),
            [
                SettingsPage::Claude,
                SettingsPage::Antigravity,
                SettingsPage::Codex,
            ]
        );
    }

    #[test]
    fn busca_usa_o_idioma_da_interface() {
        assert_eq!(
            pages(&search("notifications", Language::En)),
            [SettingsPage::Avisos]
        );
        assert!(search("notifications", Language::PtBr).is_empty());
    }

    #[test]
    fn busca_vazia_ou_sem_resultado_nao_traz_nada() {
        assert!(search("   ", Language::PtBr).is_empty());
        assert!(search("xyzzy", Language::PtBr).is_empty());
    }

    #[test]
    fn toda_pagina_da_navegacao_tem_entradas_no_indice() {
        for page in NAV.iter().flat_map(|(_, _, pages)| pages.iter()) {
            assert!(
                ENTRIES.iter().any(|(p, _)| p == page),
                "{page:?} sem entradas na busca"
            );
        }
    }
}
