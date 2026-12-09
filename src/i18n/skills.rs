//! Strings PT-BR e EN da página "Skills" nas Configurações.

use super::Language;

pub fn title(lang: Language) -> &'static str {
    lang.t("Skills", "Skills")
}

pub fn subtitle(lang: Language) -> &'static str {
    lang.t(
        "Visualize, edite, desative e sincronize skills entre Claude, Antigravity e Codex.",
        "View, edit, disable, and sync skills across Claude, Antigravity, and Codex.",
    )
}

pub fn refresh(lang: Language) -> &'static str {
    lang.t("Atualizar", "Refresh")
}

pub fn import_folder(lang: Language) -> &'static str {
    lang.t("Importar pasta", "Import folder")
}

pub fn new_skill(lang: Language) -> &'static str {
    lang.t("+ Nova", "+ New")
}

pub fn all(lang: Language) -> &'static str {
    lang.t("Todos", "All")
}

pub fn scope_global(lang: Language) -> &'static str {
    lang.t("Global", "Global")
}

pub fn scope_project(lang: Language) -> &'static str {
    lang.t("Projeto", "Project")
}

pub fn scope_builtin(lang: Language) -> &'static str {
    lang.t("Built-in", "Built-in")
}

pub fn search_hint(lang: Language) -> &'static str {
    lang.t("Buscar skill...", "Search skill...")
}

pub fn empty_list(lang: Language) -> &'static str {
    lang.t(
        "Nenhuma skill encontrada para este filtro.",
        "No skills found for this filter.",
    )
}

pub fn disabled_badge(lang: Language) -> &'static str {
    lang.t("desativada", "disabled")
}

pub fn readonly_badge(lang: Language) -> &'static str {
    lang.t("somente leitura", "read-only")
}

pub fn edit(lang: Language) -> &'static str {
    lang.t("Editar", "Edit")
}

pub fn disable(lang: Language) -> &'static str {
    lang.t("Desativar", "Disable")
}

pub fn enable(lang: Language) -> &'static str {
    lang.t("Ativar", "Enable")
}

pub fn open_folder(lang: Language) -> &'static str {
    lang.t("Abrir pasta", "Open folder")
}

pub fn remove(lang: Language) -> &'static str {
    lang.t("Remover", "Remove")
}

pub fn confirm_remove(lang: Language) -> &'static str {
    lang.t("Confirmar remoção", "Confirm removal")
}

pub fn cancel(lang: Language) -> &'static str {
    lang.t("Cancelar", "Cancel")
}

pub fn save(lang: Language) -> &'static str {
    lang.t("Salvar", "Save")
}

pub fn copy_to(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Copiar para {provider}"),
        Language::En => format!("Copy to {provider}"),
    }
}

pub fn extra_files_badge(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => {
            if count == 1 {
                "1 anexo".to_string()
            } else {
                format!("{count} anexos")
            }
        }
        Language::En => {
            if count == 1 {
                "1 attachment".to_string()
            } else {
                format!("{count} attachments")
            }
        }
    }
}

pub fn sync_title(lang: Language) -> &'static str {
    lang.t("Sincronização entre providers", "Cross-provider sync")
}

pub fn approve_sync(lang: Language) -> &'static str {
    lang.t("Sincronizar agora", "Sync now")
}

pub fn apply_update(lang: Language) -> &'static str {
    lang.t("Propagar atualização", "Propagate update")
}

pub fn editor_new_title(lang: Language) -> &'static str {
    lang.t("Nova skill", "New skill")
}

pub fn editor_edit_title(lang: Language) -> &'static str {
    lang.t("Editar skill", "Edit skill")
}

pub fn folder_label(lang: Language) -> &'static str {
    lang.t("Pasta:", "Folder:")
}

pub fn target_label(lang: Language) -> &'static str {
    lang.t("Destino:", "Target:")
}

pub fn all_providers(lang: Language) -> &'static str {
    lang.t("Todos os providers", "All providers")
}

pub fn import_git(lang: Language) -> &'static str {
    lang.t("Importar Git", "Import Git")
}

pub fn git_url_hint(lang: Language) -> &'static str {
    lang.t(
        "https://github.com/usuario/repo-skill.git",
        "https://github.com/user/skill-repo.git",
    )
}

pub fn disable_in_project(lang: Language) -> &'static str {
    lang.t("Desativar no projeto", "Disable in project")
}

pub fn enable_in_project(lang: Language) -> &'static str {
    lang.t("Ativar no projeto", "Enable in project")
}
