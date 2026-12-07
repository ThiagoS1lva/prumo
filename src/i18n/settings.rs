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
        "Conclua o login na janela do terminal e no navegador...",
        "Complete sign-in in the terminal window and browser...",
    )
}
