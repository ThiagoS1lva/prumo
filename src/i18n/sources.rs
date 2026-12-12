//! Strings de chat core e fontes (`src/chat/*`, `src/sources/*`, `src/app/chats.rs`).

use super::Language;

pub fn no_artifacts_yet(lang: Language) -> &'static str {
    lang.t(
        "Esta conversa ainda não tem artefatos .md.",
        "This conversation doesn't have .md artifacts yet.",
    )
}

pub fn command_without_args(lang: Language, command: &str) -> String {
    match lang {
        Language::PtBr => format!("Use {command} sem argumentos."),
        Language::En => format!("Use {command} without arguments."),
    }
}

pub fn max_attachments_notice(lang: Language, max: usize) -> String {
    match lang {
        Language::PtBr => format!("Até {max} anexos por mensagem"),
        Language::En => format!("Up to {max} attachments per message"),
    }
}

pub fn model_no_images_notice(lang: Language) -> &'static str {
    lang.t(
        "Este modelo não aceita imagens",
        "This model does not accept images",
    )
}

pub fn files_only_notice(lang: Language, refused: &str) -> String {
    match lang {
        Language::PtBr => format!("{refused}: só arquivos podem ser anexados (pastas não)"),
        Language::En => format!("{refused}: only files can be attached (not folders)"),
    }
}

pub fn form_required_field(lang: Language, label: &str) -> String {
    match lang {
        Language::PtBr => format!("Preencha \"{label}\"."),
        Language::En => format!("Fill in \"{label}\"."),
    }
}

pub fn form_length_out_of_range(lang: Language, label: &str) -> String {
    match lang {
        Language::PtBr => format!("\"{label}\" está fora do tamanho pedido."),
        Language::En => format!("\"{label}\" is outside the requested length."),
    }
}

pub fn form_must_be_number(lang: Language, label: &str) -> String {
    match lang {
        Language::PtBr => format!("\"{label}\" precisa ser um número."),
        Language::En => format!("\"{label}\" must be a number."),
    }
}

pub fn form_must_be_integer(lang: Language, label: &str) -> String {
    match lang {
        Language::PtBr => format!("\"{label}\" precisa ser um número inteiro."),
        Language::En => format!("\"{label}\" must be an integer."),
    }
}

pub fn form_number_out_of_range(lang: Language, label: &str) -> String {
    match lang {
        Language::PtBr => format!("\"{label}\" está fora do intervalo pedido."),
        Language::En => format!("\"{label}\" is outside the requested range."),
    }
}

pub fn questions_summary(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "Uma pergunta para você".to_string(),
        (Language::PtBr, n) => format!("{n} perguntas para você"),
        (Language::En, 1) => "A question for you".to_string(),
        (Language::En, n) => format!("{n} questions for you"),
    }
}

pub fn plan_ready_summary(lang: Language) -> &'static str {
    lang.t("Plano pronto para revisar", "Plan ready for review")
}

pub fn run_command_summary(lang: Language, command: &str) -> String {
    match lang {
        Language::PtBr => format!("Rodar `{command}`"),
        Language::En => format!("Run `{command}`"),
    }
}

pub fn edit_files_summary(lang: Language) -> &'static str {
    lang.t("Editar arquivos", "Edit files")
}

pub fn sandbox_read_label(lang: Language) -> &'static str {
    lang.t("Ler", "Read")
}

pub fn sandbox_write_label(lang: Language) -> &'static str {
    lang.t("Gravar", "Write")
}

pub fn sandbox_deny_label(lang: Language) -> &'static str {
    lang.t("Bloquear", "Deny")
}

pub fn sandbox_network_label(lang: Language) -> &'static str {
    lang.t("Acessar a rede", "Access network")
}

pub fn sandbox_permissions_summary(lang: Language, reason: &str) -> String {
    let reason = reason.trim();
    match (lang, reason) {
        (Language::PtBr, "") => "Pede permissões extras do sandbox".to_string(),
        (Language::PtBr, r) => format!("Pede permissões extras: {r}"),
        (Language::En, "") => "Requests extra sandbox permissions".to_string(),
        (Language::En, r) => format!("Requests extra permissions: {r}"),
    }
}

pub fn claude_auth_unexpected_response(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Resposta inesperada do `claude auth`: {err}"),
        Language::En => format!("Unexpected response from `claude auth`: {err}"),
    }
}

pub fn claude_not_found_in_path(lang: Language) -> &'static str {
    lang.t(
        "`claude` não encontrado no PATH",
        "`claude` not found in PATH",
    )
}

pub fn claude_login_spawn_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Falha ao abrir o login do Claude: {err}"),
        Language::En => format!("Failed to open Claude login: {err}"),
    }
}

pub fn claude_login_wait_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Falha ao aguardar o login do Claude: {err}"),
        Language::En => format!("Failed to wait for Claude login: {err}"),
    }
}

pub fn claude_login_incomplete(lang: Language) -> &'static str {
    lang.t(
        "O login do Claude não foi concluído",
        "Claude login was not completed",
    )
}

pub fn agy_not_found_in_path(lang: Language) -> &'static str {
    lang.t("`agy` não encontrado no PATH", "`agy` not found in PATH")
}

pub fn agy_login_spawn_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Falha ao abrir o login do Antigravity: {err}"),
        Language::En => format!("Failed to open Antigravity login: {err}"),
    }
}

pub fn agy_login_wait_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Falha ao aguardar o login do Antigravity: {err}"),
        Language::En => format!("Failed to wait for Antigravity login: {err}"),
    }
}

pub fn agy_login_incomplete(lang: Language) -> &'static str {
    lang.t(
        "O login do Antigravity não foi concluído",
        "Antigravity login was not completed",
    )
}

pub fn codex_not_found(lang: Language) -> &'static str {
    lang.t(
        "`codex` não encontrado; informe o caminho do executável nas configurações",
        "`codex` not found; set the executable path in settings",
    )
}

pub fn codex_console_spawn_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível abrir o console do Codex: {err}"),
        Language::En => format!("Could not open Codex console: {err}"),
    }
}

pub fn codex_action_wait_failed(
    lang: Language,
    action: &str,
    err: &dyn std::fmt::Display,
) -> String {
    match lang {
        Language::PtBr => format!("Falha ao aguardar `codex {action}`: {err}"),
        Language::En => format!("Failed to wait for `codex {action}`: {err}"),
    }
}

pub fn codex_action_incomplete(lang: Language, action: &str) -> String {
    match lang {
        Language::PtBr => format!("`codex {action}` não foi concluído"),
        Language::En => format!("`codex {action}` was not completed"),
    }
}

pub fn opencode_auth_unexpected(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Resposta inesperada de `opencode auth list`: {err}"),
        Language::En => format!("Unexpected `opencode auth list` response: {err}"),
    }
}

pub fn opencode_console_failed(lang: Language, err: &dyn std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível abrir o console do OpenCode: {err}"),
        Language::En => format!("Could not open OpenCode console: {err}"),
    }
}

pub fn opencode_action_incomplete(lang: Language, action: &str) -> String {
    match lang {
        Language::PtBr => format!("`opencode {action}` não foi concluído"),
        Language::En => format!("`opencode {action}` was not completed"),
    }
}
