//! Chat dentro do app, com camada comum (`backend`, `session`) e um adaptador por provider.

pub mod acp;
pub mod acp_protocol;
pub mod attachment;
pub mod backend;
pub mod cache_ttl;
pub mod claude;
pub mod claude_request;
pub mod codex;
#[allow(dead_code)] // Consumido pelo adaptador de chat nas etapas seguintes.
pub mod codex_protocol;
pub mod form;
pub mod opencode;
pub mod pending;
pub mod process;
pub mod protocol;
pub mod request;
pub mod session;
pub mod tasks;

/// Modelos do seletor: `None` é o padrão do Claude Code (sem `--model`).
pub const MODELS: [(Option<&str>, &str); 5] = [
    (None, "Padrão do Claude Code"),
    (Some("opus"), "Opus"),
    (Some("sonnet"), "Sonnet"),
    (Some("haiku"), "Haiku"),
    (Some("fable"), "Fable"),
];

/// Esforço: `None` não passa `--effort`.
pub const EFFORTS: [(Option<&str>, &str); 6] = [
    (None, "Padrão"),
    (Some("low"), "low"),
    (Some("medium"), "medium"),
    (Some("high"), "high"),
    (Some("xhigh"), "xhigh"),
    (Some("max"), "max"),
];

/// Modos de permissão comuns e o nome na interface.
pub const MODES: [(&str, &str); 4] = [
    ("default", "Supervisionado"),
    ("acceptEdits", "Aceitar edições"),
    ("plan", "Plano"),
    ("bypassPermissions", "Acesso total"),
];

/// Modos de permissão do Claude Code (inclui o modo `auto`, com classificador de segurança).
pub const CLAUDE_MODES: [(&str, &str); 5] = [
    ("default", "Supervisionado"),
    ("acceptEdits", "Aceitar edições"),
    ("auto", "Automático"),
    ("plan", "Plano"),
    ("bypassPermissions", "Acesso total"),
];

pub fn modes_for(provider: crate::model::Provider) -> &'static [(&'static str, &'static str)] {
    match provider {
        crate::model::Provider::Claude => &CLAUDE_MODES,
        _ => &MODES,
    }
}

#[allow(dead_code)]
pub fn mode_label(mode: &str) -> &str {
    CLAUDE_MODES
        .iter()
        .find(|(m, _)| *m == mode)
        .map(|(_, l)| *l)
        .unwrap_or(mode)
}

/// Modelos do Claude para o seletor, com `default_label` no item sem `--model`: os que o `claude`
/// anunciou no `initialize` (`cli_models`) ou, antes de chegarem, a lista fixa `MODELS`.
pub fn claude_model_options(default_label: &str) -> Vec<backend::SelectOption> {
    let live = crate::sources::cli_models::get(crate::model::Provider::Claude);
    let rest: Vec<(String, String)> = if live.is_empty() {
        MODELS
            .iter()
            .filter_map(|(v, l)| Some(((*v)?.to_string(), (*l).to_string())))
            .collect()
    } else {
        live
    };
    std::iter::once(backend::SelectOption {
        value: None,
        label: default_label.to_string(),
    })
    .chain(rest.into_iter().map(|(v, l)| backend::SelectOption {
        value: Some(v),
        label: l,
    }))
    .collect()
}

pub fn model_label(model: Option<&str>) -> &str {
    MODELS
        .iter()
        .find(|(m, _)| *m == model)
        .map(|(_, l)| *l)
        .unwrap_or_else(|| model.unwrap_or("Padrão do Claude Code"))
}

pub fn effort_label(effort: Option<&str>) -> &str {
    EFFORTS
        .iter()
        .find(|(e, _)| *e == effort)
        .map(|(_, l)| *l)
        .unwrap_or_else(|| effort.unwrap_or("Padrão"))
}
