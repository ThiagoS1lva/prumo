//! Strings de notificações do Windows e atualizador (`src/alerts.rs`, `src/updater.rs`).

use super::Language;

pub fn reset_in(lang: Language, until: &str, short_local: &str) -> String {
    match lang {
        Language::PtBr => format!("Reseta em {until} ({short_local})."),
        Language::En => format!("Resets in {until} ({short_local})."),
    }
}

pub fn remaining_title(lang: Language, name: &str, remaining: f64) -> String {
    match lang {
        Language::PtBr => format!("{name}: restam {remaining:.0}%"),
        Language::En => format!("{name}: {remaining:.0}% remaining"),
    }
}

pub fn ahead_title(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("{name} acima do ritmo"),
        Language::En => format!("{name} ahead of pace"),
    }
}

pub fn ahead_body(
    lang: Language,
    used_percent: f64,
    elapsed_percent: f64,
    reset_text: &str,
) -> String {
    match lang {
        Language::PtBr => {
            format!(
                "Usado {used_percent:.0}% com {elapsed_percent:.0}% da janela decorrida. {reset_text}"
            )
        }
        Language::En => {
            format!(
                "Used {used_percent:.0}% with {elapsed_percent:.0}% of window elapsed. {reset_text}"
            )
        }
    }
}

pub fn ci_failed_title(lang: Language, project_name: &str) -> String {
    match lang {
        Language::PtBr => format!("CI falhou em {project_name}"),
        Language::En => format!("CI failed in {project_name}"),
    }
}

pub fn ci_failed_body(lang: Language, workflow_name: &str, head_branch: &str) -> String {
    match lang {
        Language::PtBr => format!("{workflow_name} na branch {head_branch}"),
        Language::En => format!("{workflow_name} on branch {head_branch}"),
    }
}

pub fn pr_approved_title(lang: Language, number: u64, project_name: &str) -> String {
    match lang {
        Language::PtBr => format!("PR #{number} aprovado em {project_name}"),
        Language::En => format!("PR #{number} approved in {project_name}"),
    }
}

pub fn pr_changes_requested_title(lang: Language, number: u64, project_name: &str) -> String {
    match lang {
        Language::PtBr => format!("PR #{number} pediu mudanças em {project_name}"),
        Language::En => format!("PR #{number} changes requested in {project_name}"),
    }
}

pub const fn updater_unavailable(lang: Language) -> &'static str {
    lang.t(
        "Atualização indisponível fora do instalador",
        "Updates are unavailable outside the installer",
    )
}

pub fn updater_apply_failed(lang: Language, err: &impl std::fmt::Display) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível aplicar a atualização: {err}"),
        Language::En => format!("Could not apply the update: {err}"),
    }
}
