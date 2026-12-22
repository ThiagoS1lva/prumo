//! Strings de transcrição, compositor, chat e comandos (`src/ui/transcript/`, `src/ui/composer/`,
//! `src/ui/md_viewer.rs`, `src/ui/images.rs`).

use crate::i18n::Language;

pub fn copy_reply(lang: Language, copied: bool) -> &'static str {
    if copied {
        lang.t("Resposta copiada", "Reply copied")
    } else {
        lang.t("Copiar resposta", "Copy reply")
    }
}

/// Nome localizado de um modo de permissão (`"default"`, `"acceptEdits"`, `"auto"`, `"plan"`,
/// `"bypassPermissions"`).
pub fn mode_label(lang: Language, mode: &str) -> &str {
    match mode {
        "default" => lang.t("Supervisionado", "Supervised"),
        "acceptEdits" => lang.t("Aceitar edições", "Accept edits"),
        "auto" => lang.t("Automático", "Auto"),
        "plan" => lang.t("Plano", "Plan"),
        "bypassPermissions" => lang.t("Acesso total", "Full access"),
        other => other,
    }
}

/// Rótulo de contagem de arquivos: "1 arquivo" / "3 arquivos" (PT-BR) ou "1 file" / "3 files" (EN).
pub fn files_label(lang: Language, count: u32) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "1 arquivo".into(),
        (Language::PtBr, n) => format!("{n} arquivos"),
        (Language::En, 1) => "1 file".into(),
        (Language::En, n) => format!("{n} files"),
    }
}

/// "+1 imagem" / "+N imagens" (PT-BR) ou "+1 image" / "+N images" (EN).
pub fn plus_images(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::PtBr, 1) => "+1 imagem".into(),
        (Language::PtBr, n) => format!("+{n} imagens"),
        (Language::En, 1) => "+1 image".into(),
        (Language::En, n) => format!("+{n} images"),
    }
}

/// "Mostrar N anteriores" / "Show N earlier".
pub fn show_earlier(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => format!("Mostrar {count} anteriores"),
        Language::En => format!("Show {count} earlier"),
    }
}

/// "Escreva para o {provider}…" / "Message {provider}…".
pub fn write_to_provider(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Escreva para o {provider}…"),
        Language::En => format!("Message {provider}…"),
    }
}

/// "Entrar no {provider}" / "Sign in to {provider}".
pub fn sign_in_to(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Entrar no {provider}"),
        Language::En => format!("Sign in to {provider}"),
    }
}

/// "atualizado agora" / "atualizado há {ago}" (PT-BR) ou "updated now" / "updated {ago} ago" (EN).
pub fn updated_ago(lang: Language, ago: &str) -> String {
    match lang {
        Language::PtBr if ago == "agora" => "atualizado agora".into(),
        Language::PtBr => format!("atualizado há {ago}"),
        Language::En if ago == "now" => "updated now".into(),
        Language::En => format!("updated {ago} ago"),
    }
}

/// "Voltar para {file}" / "Back to {file}".
pub fn back_to_file(lang: Language, name: &str) -> String {
    match lang {
        Language::PtBr => format!("Voltar para {name}"),
        Language::En => format!("Back to {name}"),
    }
}

pub fn cannot_read_file(lang: Language, path: &str, reason: &str) -> String {
    match lang {
        Language::PtBr => format!("Não foi possível ler {path}: {reason}"),
        Language::En => format!("Couldn't read {path}: {reason}"),
    }
}

/// Aviso do leitor quando o arquivo passa do limite.
pub fn file_truncated(lang: Language, megabytes: usize) -> String {
    match lang {
        Language::PtBr => format!("Arquivo grande: mostrando só os primeiros {megabytes} MB."),
        Language::En => format!("Large file: showing only the first {megabytes} MB."),
    }
}

/// "Contexto: {used} de {max} · abre Cotas" / "Context: {used} of {max} · opens Usage".
pub fn context_hover(lang: Language, used: &str, max: &str) -> String {
    match lang {
        Language::PtBr => format!("Contexto: {used} de {max} · abre Cotas"),
        Language::En => format!("Context: {used} of {max} · opens Usage"),
    }
}

/// "Comandos e skills do {provider}" / "{provider} commands and skills".
pub fn commands_and_skills_of(lang: Language, provider: &str) -> String {
    match lang {
        Language::PtBr => format!("Comandos e skills do {provider}"),
        Language::En => format!("{provider} commands and skills"),
    }
}

/// Mensagem de erro ao carregar skills do Codex.
pub const fn codex_skills_failed(lang: Language) -> &'static str {
    lang.t(
        "Falha ao carregar skills. Reabra o menu para tentar novamente.",
        "Failed to load skills. Reopen the menu to try again.",
    )
}

/// "Arquivos em {project}" / "Files in {project}".
pub fn files_in_project(lang: Language, project: &str) -> String {
    match lang {
        Language::PtBr => format!("Arquivos em {project}"),
        Language::En => format!("Files in {project}"),
    }
}

/// Rótulo do chip de cache no rodapé do Claude.
pub fn cache_chip_label(lang: Language, remaining: std::time::Duration) -> String {
    if remaining.is_zero() {
        return lang.t("Cache expirado", "Cache expired").into();
    }
    let secs = remaining.as_secs();
    if secs < 60 {
        return lang.t("Cache · <1 min", "Cache · <1 min").into();
    }
    let mins = secs.div_ceil(60);
    format!("Cache · {mins} min")
}

/// Tooltip do chip de cache no rodapé do Claude.
pub fn cache_chip_hover(lang: Language, is_1h: bool, expired: bool) -> &'static str {
    match (is_1h, expired) {
        (true, false) => lang.t(
            "Cache do Claude ativo (janela de 1 h). Quando acaba, a próxima mensagem reenvia o contexto inteiro.",
            "Claude prompt cache active (1 h window). When it expires, the next message resends the full context.",
        ),
        (false, false) => lang.t(
            "Cache do Claude ativo (janela de 5 min). Quando acaba, a próxima mensagem reenvia o contexto inteiro.",
            "Claude prompt cache active (5 min window). When it expires, the next message resends the full context.",
        ),
        (_, true) => lang.t(
            "O cache do Claude expirou. A próxima mensagem reenvia o contexto inteiro.",
            "Claude prompt cache expired. The next message will resend the full context.",
        ),
    }
}

/// Texto do banner de aviso quando o cache expirou e o contexto é grande.
pub fn cache_expired_warning(lang: Language, tokens: &str) -> String {
    match lang {
        Language::PtBr => {
            format!("O cache expirou. A próxima mensagem reenvia ~{tokens} tokens do contexto.")
        }
        Language::En => {
            format!("Cache expired. The next message will resend ~{tokens} context tokens.")
        }
    }
}

/// "  … mais N linhas" / "  … N more lines".
pub fn more_diff_lines(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => format!("  … mais {count} linhas"),
        Language::En => format!("  … {count} more lines"),
    }
}

/// " · N falhou/falharam" / " · N failed".
pub fn failed_count(lang: Language, count: usize) -> String {
    match lang {
        Language::PtBr => {
            let word = if count == 1 { "falhou" } else { "falharam" };
            format!(" · {count} {word}")
        }
        Language::En => format!(" · {count} failed"),
    }
}

/// Formatação de tamanho em bytes para o visualizador de imagens.
pub fn human_size(lang: Language, bytes: usize) -> String {
    if bytes >= 1_000_000 {
        let s = format!("{:.1} MB", bytes as f32 / 1_000_000.0);
        match lang {
            Language::PtBr => s.replace('.', ","),
            Language::En => s,
        }
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// Formatação de duração de ferramenta: "< 0,1 s" / "< 0.1 s", "0,4 s" / "0.4 s", etc.
pub fn format_duration(lang: Language, d: std::time::Duration) -> String {
    let secs = d.as_secs_f32();
    if secs < 0.1 {
        lang.t("< 0,1 s", "< 0.1 s").into()
    } else if secs < 10.0 {
        let s = format!("{secs:.1} s");
        match lang {
            Language::PtBr => s.replace('.', ","),
            Language::En => s,
        }
    } else if secs < 60.0 {
        format!("{} s", secs.round() as u32)
    } else if secs < 3600.0 {
        format!("{} min", (secs / 60.0).round() as u32)
    } else {
        let mins = (secs / 60.0).round() as u32;
        format!("{} h {} min", mins / 60, mins % 60)
    }
}

pub fn slash_menu_heading(lang: Language, skills_only: bool, provider: &str) -> String {
    if skills_only {
        lang.t("Skills do Codex", "Codex skills").to_owned()
    } else {
        commands_and_skills_of(lang, provider)
    }
}

pub fn opencode_read_only(lang: Language) -> &'static str {
    lang.t(
        "Histórico do OpenCode · Somente leitura",
        "OpenCode history · Read only",
    )
}

/// Aviso de compactação concluída; `auto` quando o OpenCode compactou por falta de contexto.
pub fn compaction_done(lang: Language, auto: bool) -> &'static str {
    if auto {
        lang.t(
            "Contexto compactado automaticamente",
            "Context compacted automatically",
        )
    } else {
        lang.t("Contexto compactado", "Context compacted")
    }
}

pub fn opencode_invalid(lang: Language) -> &'static str {
    lang.t(
        "Não foi possível ler parte da conversa.",
        "Part of the conversation could not be read.",
    )
}

pub fn opencode_unavailable(lang: Language) -> &'static str {
    lang.t(
        "Não foi possível ler o histórico do OpenCode.",
        "Could not read OpenCode history.",
    )
}

pub fn compaction_status(lang: Language, status: &str, auto: bool) -> &'static str {
    match status {
        "started" => lang.t("Compactando contexto…", "Compacting context…"),
        "failed" => lang.t("Falha ao compactar o contexto", "Context compaction failed"),
        _ => compaction_done(lang, auto),
    }
}

pub fn retry_at(lang: Language, attempt: u64, next: &str) -> String {
    format!("{} {attempt} · {next}", lang.t("Nova tentativa", "Retry"))
}

pub fn turn_tokens(lang: Language, (input, output, total): (u64, u64, u64)) -> String {
    format!(
        "{total} tokens · {input} {} · {output} {}",
        lang.t("entrada", "in"),
        lang.t("saída", "out")
    )
}

pub fn catalog_status(lang: Language, loading: bool) -> &'static str {
    if loading {
        lang.t("Carregando modelos…", "Loading models…")
    } else {
        lang.t(
            "Catálogo indisponível. Tentar novamente",
            "Catalog unavailable. Retry",
        )
    }
}

pub fn opencode_default(lang: Language) -> &'static str {
    lang.t("Padrão do OpenCode", "OpenCode default")
}

pub fn opencode_needs_login(lang: Language) -> &'static str {
    lang.t(
        "O OpenCode precisa de login. Ao concluir, a mensagem é reenviada.",
        "OpenCode needs you to sign in. Your message is sent again afterwards.",
    )
}
