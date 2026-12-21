use super::Language;

pub fn title(lang: Language, name: &str, logout: bool) -> String {
    let prefix = if logout {
        lang.t("Sair de", "Sign out of")
    } else {
        lang.t("Entrar em", "Sign in to")
    };
    format!("{prefix} {name}")
}
pub fn update_title(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Atualizar o CLI do {name}"),
        Language::En => format!("Update the {name} CLI"),
    }
}
pub fn checking_version(l: Language) -> &'static str {
    l.t(
        "Conferindo a versão instalada…",
        "Checking the installed version…",
    )
}
pub fn failed(lang: Language, code: u32) -> String {
    match lang {
        Language::PtBr => format!("O comando falhou (código {code})."),
        Language::En => format!("Command failed (exit code {code})."),
    }
}
pub fn busy(l: Language) -> &'static str {
    l.t(
        "Já há um login em andamento.",
        "A sign-in is already in progress.",
    )
}
pub fn cancel(l: Language) -> &'static str {
    l.t("Cancelar", "Cancel")
}
pub fn close(l: Language) -> &'static str {
    l.t("Fechar", "Close")
}
pub fn cancelled(l: Language) -> &'static str {
    l.t("Operação cancelada.", "Operation cancelled.")
}
pub fn timeout(l: Language) -> &'static str {
    l.t(
        "O prazo de cinco minutos acabou.",
        "The five-minute time limit expired.",
    )
}
pub fn warning(l: Language) -> &'static str {
    l.t(
        "O Claude vai substituir o login atual deste servidor.",
        "Claude will replace the current sign-in for this server.",
    )
}
pub fn proceed(l: Language) -> &'static str {
    l.t("Continuar", "Continue")
}
pub fn reopen(l: Language) -> &'static str {
    l.t("Abrir link de novo", "Reopen link")
}
pub fn checking(l: Language) -> &'static str {
    l.t(
        "Conferindo a conta ou conexão…",
        "Checking account or connection…",
    )
}
pub fn unavailable(l: Language) -> &'static str {
    l.t(
        "Não foi possível iniciar ou conferir a operação.",
        "Could not start or verify the operation.",
    )
}
pub fn not_connected(l: Language) -> &'static str {
    l.t(
        "Não foi possível confirmar a conexão do servidor.",
        "Could not confirm the server connection.",
    )
}
pub fn unverified(l: Language) -> &'static str {
    l.t(
        "Não foi possível confirmar a alteração da conta.",
        "Could not verify the account change.",
    )
}
