//! Strings do modal de configurações (`src/ui/settings/`).

use super::Language;

pub const fn title(lang: Language) -> &'static str {
    lang.t("Configurações", "Settings")
}

pub const fn close_esc(lang: Language) -> &'static str {
    lang.t("Fechar (Esc)", "Close (Esc)")
}

pub const fn language_group(lang: Language) -> &'static str {
    lang.t("Idioma", "Language")
}

pub const fn language_label(lang: Language) -> &'static str {
    lang.t("Idioma da interface", "Interface language")
}

pub const fn language_desc(lang: Language) -> &'static str {
    lang.t(
        "Muda os textos do Prumo imediatamente.",
        "Changes Prumo's interface language immediately.",
    )
}

pub const fn account_group(lang: Language) -> &'static str {
    lang.t("Conta", "Account")
}

pub const fn new_conversations_group(lang: Language) -> &'static str {
    lang.t("Conversas novas", "New conversations")
}

pub const fn checking_account(lang: Language) -> &'static str {
    lang.t("Verificando a conta...", "Checking account...")
}

pub const fn session_expired(lang: Language) -> &'static str {
    lang.t("Sessão expirada", "Session expired")
}

pub const fn connected(lang: Language) -> &'static str {
    lang.t("Conectado", "Connected")
}

pub const fn disconnected(lang: Language) -> &'static str {
    lang.t("Desconectado", "Disconnected")
}

pub const fn sign_in_again(lang: Language) -> &'static str {
    lang.t("Entrar de novo", "Sign in again")
}

pub const fn sign_in(lang: Language) -> &'static str {
    lang.t("Entrar", "Sign in")
}

pub const fn sign_out(lang: Language) -> &'static str {
    lang.t("Sair", "Sign out")
}

pub const fn account_read_error(lang: Language) -> &'static str {
    lang.t("Não deu para ler a conta", "Could not read account")
}

pub fn plan_label(lang: Language, plan: &str) -> String {
    match lang {
        Language::PtBr => format!("Plano {plan}"),
        Language::En => format!("{plan} plan"),
    }
}

pub const fn refresh_every(lang: Language) -> &'static str {
    lang.t("Atualizar a cada", "Refresh every")
}

pub const fn complete_login_in_terminal(lang: Language) -> &'static str {
    lang.t(
        "Conclua o login no terminal e no navegador...",
        "Complete sign-in in the terminal and browser...",
    )
}

pub const fn opencode_path(lang: Language) -> &'static str {
    lang.t("Caminho do OpenCode", "OpenCode path")
}

pub const fn opencode_intro(lang: Language) -> &'static str {
    lang.t(
        "Configure o executável para conversar com o OpenCode.",
        "Set up the executable to chat with OpenCode.",
    )
}

pub const fn opencode_hint(lang: Language) -> &'static str {
    lang.t(
        "Informe o caminho completo do .exe ou deixe vazio para buscar no PATH e no npm.",
        "Enter the full .exe path or leave blank to search PATH and npm.",
    )
}

pub const fn opencode_missing(lang: Language) -> &'static str {
    lang.t(
        "OpenCode não encontrado. Selecione o arquivo .exe, não o atalho .cmd.",
        "OpenCode not found. Use the .exe file instead of the .cmd shortcut.",
    )
}

pub const fn opencode_fallback(lang: Language) -> &'static str {
    lang.t(
        "Caminho inválido. Usando a instalação detectada automaticamente.",
        "Invalid path. Using the auto-detected installation.",
    )
}

pub const fn opencode_check(lang: Language) -> &'static str {
    lang.t("Verificar novamente", "Check again")
}

pub const fn opencode_add_account(lang: Language) -> &'static str {
    lang.t("Adicionar conta", "Add account")
}

/// Aviso de `config.toml` lido só em parte (ou nada). `backup` é a cópia do original; sem ela,
/// nada é gravado até o arquivo ser corrigido.
pub fn config_load_problem(
    lang: Language,
    error: &str,
    line: Option<usize>,
    backup: Option<&str>,
    dropped: &[String],
) -> String {
    let error = match (lang, line) {
        (Language::PtBr, Some(n)) => format!("linha {n}: {error}"),
        (Language::En, Some(n)) => format!("line {n}: {error}"),
        (_, None) => error.to_string(),
    };
    let what = match (lang, dropped.is_empty()) {
        (Language::PtBr, true) => {
            format!("A configuração não pôde ser lida ({error}) e o Prumo abriu com os padrões.")
        }
        (Language::En, true) => {
            format!("The configuration could not be read ({error}); Prumo started with defaults.")
        }
        (Language::PtBr, false) => format!(
            "Parte da configuração foi ignorada ({}): {error}.",
            dropped.join(", ")
        ),
        (Language::En, false) => format!(
            "Part of the configuration was ignored ({}): {error}.",
            dropped.join(", ")
        ),
    };
    let saved = match (lang, backup) {
        (Language::PtBr, Some(b)) => format!("O arquivo original foi copiado para {b}."),
        (Language::En, Some(b)) => format!("The original file was copied to {b}."),
        (Language::PtBr, None) => {
            "Não deu para copiar o original: nada será gravado até o arquivo ser corrigido."
                .to_string()
        }
        (Language::En, None) => {
            "The original could not be copied: nothing will be saved until the file is fixed."
                .to_string()
        }
    };
    format!("{what} {saved}")
}

pub fn config_save_failed(lang: Language, error: &impl std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível salvar a configuração: {error}"),
        Language::En => format!("Could not save the configuration: {error}"),
    }
}

pub const fn config_load_problem_title(lang: Language) -> &'static str {
    lang.t("Configuração do Prumo", "Prumo configuration")
}

pub const fn opencode_signed_out(lang: Language) -> &'static str {
    lang.t(
        "Entre em um provedor para conversar com o OpenCode.",
        "Sign in to a provider to chat with OpenCode.",
    )
}

pub const fn cli_update(lang: Language) -> &'static str {
    lang.t("Atualizar CLI", "Update CLI")
}

/// Descrição da linha "Atualizar CLI" antes de uma atualização (`command`: o que vai rodar).
pub fn cli_update_desc(lang: Language, command: &str) -> String {
    match lang {
        Language::PtBr => format!("Roda {command} num terminal e confere a versão no fim."),
        Language::En => format!("Runs {command} in a terminal and checks the version afterwards."),
    }
}

pub const fn available_models(lang: Language) -> &'static str {
    lang.t("Modelos disponíveis", "Available models")
}

/// Descrição da linha "Modelos disponíveis": lendo, erro (vale a lista anterior), quantos e quando.
/// `builtin`: o provider tem uma lista fixa de reserva (Codex e OpenCode não têm).
pub fn models_status(
    lang: Language,
    status: &crate::sources::cli_models::Status,
    builtin: bool,
) -> String {
    if status.loading {
        return lang
            .t(
                "Lendo a lista do CLI...",
                "Reading the list from the CLI...",
            )
            .into();
    }
    if let Some(error) = &status.error {
        return match lang {
            Language::PtBr => format!("Não deu para ler a lista ({error}). Vale a anterior."),
            Language::En => format!("Couldn't read the list ({error}). Keeping the previous one."),
        };
    }
    if status.count == 0 && !builtin {
        return lang
            .t("Nenhum modelo lido ainda.", "No models read yet.")
            .into();
    }
    if status.count == 0 {
        return lang
            .t(
                "Ainda sem leitura do CLI: vale a lista padrão do Prumo.",
                "Not read from the CLI yet: using Prumo's built-in list.",
            )
            .into();
    }
    let n = status.count;
    match (lang, status.at) {
        (Language::PtBr, Some(at)) => format!("{n} modelos, lidos às {}.", at.format("%H:%M")),
        (Language::En, Some(at)) => format!("{n} models, read at {}.", at.format("%H:%M")),
        (Language::PtBr, None) => format!("{n} modelos."),
        (Language::En, None) => format!("{n} models."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn situacao_dos_modelos_nos_dois_idiomas() {
        use crate::sources::cli_models::Status;
        let lendo = Status {
            loading: true,
            ..Default::default()
        };
        assert!(models_status(Language::En, &lendo, true).starts_with("Reading"));
        let erro = Status {
            count: 8,
            error: Some("agy ausente".into()),
            ..Default::default()
        };
        assert!(models_status(Language::PtBr, &erro, true).contains("Vale a anterior"));
        let lidos = Status {
            count: 8,
            ..Default::default()
        };
        assert_eq!(models_status(Language::PtBr, &lidos, false), "8 modelos.");
        assert!(models_status(Language::En, &Status::default(), true).contains("built-in"));
        assert_eq!(
            models_status(Language::En, &Status::default(), false),
            "No models read yet."
        );
    }

    #[test]
    fn aviso_da_config_diz_o_que_saiu_e_onde_ficou_a_copia() {
        let campos = vec!["tool_noise".to_string()];
        let pt = config_load_problem(
            Language::PtBr,
            "valor desconhecido",
            Some(3),
            Some("C:/cfg/config.invalido.toml"),
            &campos,
        );
        assert!(pt.contains("ignorada (tool_noise): linha 3"), "{pt}");
        assert!(pt.contains("C:/cfg/config.invalido.toml"), "{pt}");
        let en = config_load_problem(Language::En, "bad", None, None, &[]);
        assert!(en.contains("started with defaults"), "{en}");
        assert!(en.contains("nothing will be saved"), "{en}");
    }
}
