//! Strings compartilhadas entre várias telas (botões, ações e estados comuns).

#![allow(dead_code)]

use super::Language;

pub const fn save(lang: Language) -> &'static str {
    lang.t("Salvar", "Save")
}

pub const fn cancel(lang: Language) -> &'static str {
    lang.t("Cancelar", "Cancel")
}

pub const fn close(lang: Language) -> &'static str {
    lang.t("Fechar", "Close")
}

pub const fn copy(lang: Language) -> &'static str {
    lang.t("Copiar", "Copy")
}

pub const fn refresh(lang: Language) -> &'static str {
    lang.t("Atualizar", "Refresh")
}

pub const fn delete(lang: Language) -> &'static str {
    lang.t("Excluir", "Delete")
}

pub const fn dismiss(lang: Language) -> &'static str {
    lang.t("Dispensar", "Dismiss")
}

pub const fn default_label(lang: Language) -> &'static str {
    lang.t("Padrão", "Default")
}

pub const fn claude_default_model(lang: Language) -> &'static str {
    lang.t("Padrão do Claude Code", "Claude Code default")
}

pub const fn agy_default_model(lang: Language) -> &'static str {
    lang.t("Padrão do Antigravity", "Antigravity default")
}

pub const fn codex_default_model(lang: Language) -> &'static str {
    lang.t("Padrão do Codex", "Codex default")
}

pub fn permission_mode_label(lang: Language, mode: &str) -> &str {
    match mode {
        "default" => lang.t("Supervisionado", "Supervised"),
        "acceptEdits" => lang.t("Aceitar edições", "Accept edits"),
        "auto" => lang.t("Automático", "Auto"),
        "plan" => lang.t("Plano", "Plan"),
        "bypassPermissions" => lang.t("Acesso total", "Full access"),
        other => other,
    }
}

pub const fn new_conversation(lang: Language) -> &'static str {
    lang.t("Nova conversa", "New conversation")
}

/// Conversa sem título nem primeira mensagem (as fontes deixam o título vazio).
pub const fn untitled(lang: Language) -> &'static str {
    lang.t("(sem título)", "(untitled)")
}

pub const fn effort(lang: Language) -> &'static str {
    lang.t("Esforço", "Effort")
}

pub const fn model(lang: Language) -> &'static str {
    lang.t("Modelo", "Model")
}

pub const fn permissions(lang: Language) -> &'static str {
    lang.t("Permissões", "Permissions")
}
