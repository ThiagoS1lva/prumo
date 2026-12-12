//! Strings da página e sincronização de servidores MCP (`src/ui/mcp_*`, `src/sources/mcp*`).

use super::Language;

pub fn error_prefix(lang: Language, err: &str) -> String {
    match lang {
        Language::PtBr => format!("Erro: {err}"),
        Language::En => format!("Error: {err}"),
    }
}

pub fn connecting_elapsed(lang: Language, secs: u64) -> String {
    match lang {
        Language::PtBr => format!("Conectando… {secs} s"),
        Language::En => format!("Connecting… {secs}s"),
    }
}

pub fn connected_tools(lang: Language, tools: Option<usize>) -> String {
    match (lang, tools) {
        (Language::PtBr, Some(1)) => "Conectado · 1 ferramenta".into(),
        (Language::PtBr, Some(n)) => format!("Conectado · {n} ferramentas"),
        (Language::PtBr, None) => "Conectado".into(),
        (Language::En, Some(1)) => "Connected · 1 tool".into(),
        (Language::En, Some(n)) => format!("Connected · {n} tools"),
        (Language::En, None) => "Connected".into(),
    }
}

pub fn not_tested(lang: Language, reason: &str) -> String {
    match lang {
        Language::PtBr => format!("Não testado: {reason}."),
        Language::En => format!("Not tested: {reason}."),
    }
}

pub fn copy_to(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Copiar para o {provider}"),
        Language::En => format!("Copy to {provider}"),
    }
}

pub fn copy_hint(lang: Language, provider: &str, opens_browser: bool) -> String {
    match (lang, opens_browser) {
        (Language::PtBr, false) => format!("Cadastra uma cópia deste servidor no {provider}"),
        (Language::PtBr, true) => format!(
            "Cadastra uma cópia deste servidor no {provider}. Pode abrir o navegador para o login"
        ),
        (Language::En, false) => format!("Registers a copy of this server in {provider}"),
        (Language::En, true) => {
            format!(
                "Registers a copy of this server in {provider}. May open the browser to sign in"
            )
        }
    }
}

pub fn health_checked(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => format!("Conexões verificadas ({count} servidor(es) no Claude)."),
        Language::En => format!("Connections checked ({count} server(s) in Claude)."),
    }
}

pub fn removing_server(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Removendo `{name}`..."),
        Language::En => format!("Removing `{name}`..."),
    }
}

pub fn server_removed(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Servidor `{name}` removido."),
        Language::En => format!("Server `{name}` removed."),
    }
}

pub fn agy_toggling(lang: Language, name: &str, enabled: bool) -> String {
    match (lang, enabled) {
        (Language::PtBr, true) => format!("Ativando `{name}` no Antigravity..."),
        (Language::PtBr, false) => format!("Desativando `{name}` no Antigravity..."),
        (Language::En, true) => format!("Enabling `{name}` in Antigravity..."),
        (Language::En, false) => format!("Disabling `{name}` in Antigravity..."),
    }
}

pub fn agy_toggled(lang: Language, name: &str, enabled: bool) -> String {
    match (lang, enabled) {
        (Language::PtBr, true) => format!("`{name}` ativado globalmente no Antigravity."),
        (Language::PtBr, false) => format!("`{name}` desativado globalmente no Antigravity."),
        (Language::En, true) => format!("`{name}` enabled globally in Antigravity."),
        (Language::En, false) => format!("`{name}` disabled globally in Antigravity."),
    }
}

pub fn opencode_toggling(lang: Language, name: &str, enabled: bool) -> String {
    match (lang, enabled) {
        (Language::PtBr, true) => format!("Ativando `{name}` no OpenCode..."),
        (Language::PtBr, false) => format!("Desativando `{name}` no OpenCode..."),
        (Language::En, true) => format!("Enabling `{name}` in OpenCode..."),
        (Language::En, false) => format!("Disabling `{name}` in OpenCode..."),
    }
}

pub fn opencode_toggled(lang: Language, name: &str, enabled: bool) -> String {
    match (lang, enabled) {
        (Language::PtBr, true) => format!("`{name}` ativado no OpenCode."),
        (Language::PtBr, false) => format!("`{name}` desativado no OpenCode."),
        (Language::En, true) => format!("`{name}` enabled in OpenCode."),
        (Language::En, false) => format!("`{name}` disabled in OpenCode."),
    }
}

pub fn waiting_claude_auth(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Aguardando autenticação de `{name}`..."),
        Language::En => format!("Waiting for `{name}` authentication..."),
    }
}

pub fn chat_needs_login(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("`{name}` pede login para as ferramentas funcionarem."),
        Language::En => format!("`{name}` needs you to sign in before its tools work."),
    }
}

pub fn chat_login_failed(lang: Language, name: &str, reason: &str) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível autenticar `{name}`: {reason}"),
        Language::En => format!("Could not authenticate `{name}`: {reason}"),
    }
}

pub fn claude_auth_done(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Autenticação concluída para `{name}`."),
        Language::En => format!("Authentication completed for `{name}`."),
    }
}

pub fn waiting_codex_login(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Aguardando o login de `{name}` no Codex..."),
        Language::En => format!("Waiting for `{name}` login in Codex..."),
    }
}

pub fn codex_login_done(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Login de `{name}` concluído no Codex."),
        Language::En => format!("Login completed for `{name}` in Codex."),
    }
}

pub fn disconnecting(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Desconectando `{name}`..."),
        Language::En => format!("Disconnecting `{name}`..."),
    }
}

pub fn credentials_removed(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Credenciais de `{name}` removidas."),
        Language::En => format!("Credentials removed for `{name}`."),
    }
}

pub fn saved_in(lang: Language, names: &str, login_pending: bool) -> String {
    match (lang, login_pending) {
        (Language::PtBr, false) => format!("Salvo em: {names}."),
        (Language::PtBr, true) => {
            format!("Salvo em: {names}. No Codex, o login ficou pendente (`codex mcp login`).")
        }
        (Language::En, false) => format!("Saved to: {names}."),
        (Language::En, true) => {
            format!("Saved to: {names}. Login is still pending in Codex (`codex mcp login`).")
        }
    }
}

pub fn sync_changes(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => format!("Sincronização: {count} alteração(ões)."),
        Language::En => format!("Sync: {count} change(s)."),
    }
}

pub fn sync_login_pending(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => {
            format!(
                "`{name}` foi gravado no Codex, mas o login ficou pendente (`codex mcp login`)."
            )
        }
        Language::En => {
            format!("`{name}` was saved to Codex, but login is still pending (`codex mcp login`).")
        }
    }
}

pub fn sync_copy_title(lang: Language, from: &str, to: &str) -> String {
    match lang {
        Language::PtBr => format!("copiar do {from} para {to}"),
        Language::En => format!("copy from {from} to {to}"),
    }
}

pub fn sync_copy_btn(lang: Language, target: &str) -> String {
    match lang {
        Language::PtBr => format!("Copiar para o {target}"),
        Language::En => format!("Copy to {target}"),
    }
}

/// Provider que entrou depois da aprovação (ex.: o OpenCode).
pub fn sync_waiting(lang: Language, providers: &str) -> String {
    match lang {
        Language::PtBr => format!(
            "{providers} entrou na sincronização: nada é copiado para ele até você aprovar.              Depois, os MCPs novos são copiados sozinhos também para ele."
        ),
        Language::En => format!(
            "{providers} joined the sync: nothing is copied to it until you approve.              After that, new MCPs are copied to it automatically too."
        ),
    }
}

pub fn sync_copy_browser_btn(lang: Language, target: &str) -> String {
    match lang {
        Language::PtBr => format!("Copiar para o {target} (abre o navegador)"),
        Language::En => format!("Copy to {target} (opens browser)"),
    }
}

pub fn sync_diff_in(lang: Language, diff: &str) -> String {
    match lang {
        Language::PtBr => format!("Diferem em: {diff}."),
        Language::En => format!("Differ in: {diff}."),
    }
}

pub fn sync_use_version(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Usar a do {provider}"),
        Language::En => format!("Use {provider}'s"),
    }
}

pub fn sync_changed_in(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("mudou no {provider}"),
        Language::En => format!("changed in {provider}"),
    }
}

pub fn sync_apply_in(lang: Language, targets: &str) -> String {
    match lang {
        Language::PtBr => format!("Aplicar em {targets}"),
        Language::En => format!("Apply to {targets}"),
    }
}

pub fn sync_removed_from(lang: Language, gone: &str) -> String {
    match lang {
        Language::PtBr => format!("foi removido do {gone}"),
        Language::En => format!("was removed from {gone}"),
    }
}

pub fn sync_remains_in(lang: Language, remaining: &str) -> String {
    match lang {
        Language::PtBr => format!("Continua em {remaining}."),
        Language::En => format!("Still in {remaining}."),
    }
}

pub fn sync_dont_sync_item(lang: Language, preview: &str) -> String {
    match lang {
        Language::PtBr => format!("Não sincronizar {preview}"),
        Language::En => format!("Don't sync {preview}"),
    }
}

pub fn sync_unignore_item(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("{name} (voltar)"),
        Language::En => format!("{name} (restore)"),
    }
}
