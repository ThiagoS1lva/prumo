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
