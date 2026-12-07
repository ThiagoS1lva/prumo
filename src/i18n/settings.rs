//! Strings do modal de configurações (`src/ui/settings/`).

use super::Language;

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
