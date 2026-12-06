//! Destaque de Markdown ao vivo e regras de entrada de listas no editor do compositor.

use eframe::egui::{
    Color32, FontFamily, FontId, TextFormat,
    text::{LayoutJob, TextWrapping},
};

use crate::ui::style;

/// Converte bullets visuais (`• `) de volta para Markdown padrão (`- `) antes de enviar ao modelo.
pub fn normalize_bullets_to_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let rest = &line[indent_len..];
        if let Some(after) = rest.strip_prefix("• ") {
            out.push_str(&line[..indent_len]);
            out.push_str("- ");
            out.push_str(after);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Regras de entrada de Markdown ao vivo (estilo T3 Code):
/// - digitar `- ` ou `* ` no começo da linha vira `• ` imediatamente;
/// - `Shift+Enter` numa linha com `• texto` continua a lista com `• ` na nova linha;
/// - `Shift+Enter` numa linha só com `• ` encerra a lista.
pub(super) fn apply_markdown_input_rules(
    text: &mut String,
    cursor_chars: usize,
    shift_enter: bool,
) -> Option<usize> {
    let byte_pos = char_to_byte_index(text, cursor_chars);
    let before = &text[..byte_pos];

    // 1. Shift+Enter: continua ou encerra lista com `• `.
    if shift_enter && before.ends_with('\n') {
        let prev_end = byte_pos - 1;
        let prev_start = before[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        let prev_line = &text[prev_start..prev_end];
        let indent_len = prev_line.len() - prev_line.trim_start_matches([' ', '\t']).len();
        let rest = &prev_line[indent_len..];
        if let Some(content) = rest.strip_prefix("• ") {
            let indent = prev_line[..indent_len].to_string();
            if content.trim().is_empty() {
                // Linha de bullet vazia: remove o bullet e a quebra extra.
                text.replace_range(prev_start..byte_pos, "");
                return Some(text[..prev_start].chars().count());
            }
            let prefix = format!("{indent}• ");
            let added_chars = prefix.chars().count();
            text.insert_str(byte_pos, &prefix);
            return Some(cursor_chars + added_chars);
        }
    }

    // 2. `- ` ou `* ` no início da linha -> `• `.
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line_before = &text[line_start..byte_pos];
    let indent_len = line_before.len() - line_before.trim_start_matches([' ', '\t']).len();
    let trimmed = &line_before[indent_len..];
    if trimmed == "- " || trimmed == "* " {
        let replace_start = line_start + indent_len;
        text.replace_range(replace_start..byte_pos, "• ");
        // `- ` (2 chars) -> `• ` (2 chars): cursor permanece no mesmo índice em caracteres.
        return Some(cursor_chars);
    }

    None
}

pub(super) fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

/// Destaque de Markdown ao vivo para o `TextEdit`, preservando cada caractere 1-para-1 para não
/// deslocar o cursor nem a seleção.
///
/// `slash_anywhere` liga o destaque de `/skill` fora do começo da mensagem (o Antigravity só
/// executa `/comando` no começo, então ali o destaque seria enganoso).
pub(super) fn markdown_layout_job(
    text: &str,
    wrap_width: f32,
    accent_color: Color32,
    slash_anywhere: bool,
) -> LayoutJob {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        ..Default::default()
    };

    let body = TextFormat::simple(
        FontId::new(13.5, FontFamily::Proportional),
        style::TEXT_PRIMARY,
    );
    let muted = TextFormat::simple(
        FontId::new(13.5, FontFamily::Proportional),
        style::TEXT_MUTED,
    );
    let accent = TextFormat::simple(FontId::new(13.5, FontFamily::Proportional), accent_color);
    let bullet_fmt = TextFormat::simple(FontId::new(15.0, style::bold_family()), Color32::WHITE);
    let italic_fmt = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: style::TEXT_PRIMARY,
        italics: true,
        ..Default::default()
    };
    let quote = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: style::TEXT_SECONDARY,
        italics: true,
        ..Default::default()
    };
    let code_block = TextFormat {
        font_id: FontId::new(12.5, FontFamily::Monospace),
        color: style::TEXT_SECONDARY,
        background: style::BG_CODE,
        ..Default::default()
    };
    let inline_code = TextFormat {
        font_id: FontId::new(12.5, FontFamily::Monospace),
        color: style::TEXT_PRIMARY,
        background: style::BG_CODE,
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::new(13.5, style::bold_family()),
        color: Color32::WHITE,
        ..Default::default()
    };

    let slash_fmt = TextFormat::simple(FontId::new(13.5, style::bold_family()), accent_color);
    let formats = InlineFormats {
        body: &body,
        muted: &muted,
        bold: &bold_fmt,
        italic: &italic_fmt,
        inline_code: &inline_code,
        accent: &accent,
        slash: &slash_fmt,
        slash_anywhere,
    };

    let mut in_fence = false;
    let mut first_line = true;
    for chunk in text.split_inclusive('\n') {
        let indent_len = chunk.len() - chunk.trim_start_matches([' ', '\t']).len();
        let trimmed = &chunk[indent_len..];

        // Destaca `/comando` no início do texto (ignorando caminhos como `/usr/bin`).
        if first_line {
            first_line = false;
            if trimmed.starts_with('/') {
                let token_end = trimmed
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(trimmed.len());
                let token = &trimmed[..token_end];
                if token.len() > 1 && !token[1..].contains(['/', '\\', ':']) {
                    if indent_len > 0 {
                        job.append(&chunk[..indent_len], 0.0, body.clone());
                    }
                    job.append(token, 0.0, slash_fmt.clone());
                    append_inline_markdown(&trimmed[token_end..], &mut job, &formats);
                    continue;
                }
            }
        }

        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            job.append(chunk, 0.0, accent.clone());
            continue;
        }
        if in_fence {
            job.append(chunk, 0.0, code_block.clone());
            continue;
        }
        // Títulos `# `, `## `, `### ` em negrito real e tamanho graduado.
        if let Some(hashes) = heading_prefix_len(trimmed) {
            let size = match hashes {
                1 => 18.0,
                2 => 16.0,
                _ => 14.5,
            };
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            let prefix_end = indent_len + hashes + 1;
            let hash_fmt = TextFormat::simple(
                FontId::new(size, FontFamily::Proportional),
                style::TEXT_MUTED,
            );
            let title_fmt =
                TextFormat::simple(FontId::new(size, style::bold_family()), Color32::WHITE);
            job.append(&chunk[indent_len..prefix_end], 0.0, hash_fmt);
            job.append(&chunk[prefix_end..], 0.0, title_fmt);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append("> ", 0.0, accent.clone());
            job.append(rest, 0.0, quote.clone());
            continue;
        }

        let mut slice = chunk;
        if let Some(rest) = trimmed.strip_prefix("• ") {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append("• ", 0.0, bullet_fmt.clone());
            slice = rest;
        } else if let Some(num_end) = ordered_list_prefix_len(trimmed) {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append(&trimmed[..num_end], 0.0, accent.clone());
            slice = &trimmed[num_end..];
        }

        append_inline_markdown(slice, &mut job, &formats);
    }
    job
}

fn heading_prefix_len(s: &str) -> Option<usize> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        Some(hashes)
    } else {
        None
    }
}

fn ordered_list_prefix_len(s: &str) -> Option<usize> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && s.as_bytes().get(digits) == Some(&b'.')
        && s.as_bytes().get(digits + 1) == Some(&b' ')
    {
        Some(digits + 2)
    } else {
        None
    }
}

struct InlineFormats<'a> {
    body: &'a TextFormat,
    muted: &'a TextFormat,
    bold: &'a TextFormat,
    italic: &'a TextFormat,
    inline_code: &'a TextFormat,
    accent: &'a TextFormat,
    slash: &'a TextFormat,
    slash_anywhere: bool,
}

fn append_inline_markdown(chunk: &str, job: &mut LayoutJob, fmt: &InlineFormats<'_>) {
    let bytes = chunk.as_bytes();
    let mut i = 0;
    let mut start = 0;
    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(rel_end) = chunk[i + 1..].find('`')
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let end = i + 1 + rel_end + 1;
            job.append(&chunk[i..end], 0.0, fmt.inline_code.clone());
            i = end;
            start = end;
            continue;
        }
        if bytes[i] == b'@'
            && let Some(end) = mention_highlight_end(chunk, i)
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            job.append(&chunk[i..end], 0.0, fmt.accent.clone());
            i = end;
            start = end;
            continue;
        }
        if bytes[i] == b'/'
            && fmt.slash_anywhere
            && let Some(end) = slash_highlight_end(chunk, i)
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            job.append(&chunk[i..end], 0.0, fmt.slash.clone());
            i = end;
            start = end;
            continue;
        }
        if chunk[i..].starts_with("**")
            && let Some(rel_end) = chunk[i + 2..].find("**")
            && rel_end > 0
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let inner_end = i + 2 + rel_end;
            let end = inner_end + 2;
            job.append("**", 0.0, fmt.muted.clone());
            job.append(&chunk[i + 2..inner_end], 0.0, fmt.bold.clone());
            job.append("**", 0.0, fmt.muted.clone());
            i = end;
            start = end;
            continue;
        }
        if bytes[i] == b'*'
            && !chunk[i..].starts_with("**")
            && let Some(rel_end) = chunk[i + 1..].find('*')
            && rel_end > 0
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let inner_end = i + 1 + rel_end;
            let end = inner_end + 1;
            job.append("*", 0.0, fmt.muted.clone());
            job.append(&chunk[i + 1..inner_end], 0.0, fmt.italic.clone());
            job.append("*", 0.0, fmt.muted.clone());
            i = end;
            start = end;
            continue;
        }
        i += chunk[i..].chars().next().map_or(1, char::len_utf8);
    }
    if start < chunk.len() {
        job.append(&chunk[start..], 0.0, fmt.body.clone());
    }
}

/// Devolve o fim (em bytes) de um `/comando` que começa em `slash_byte`: só depois de espaço ou
/// no começo do trecho, e nunca caminhos (`/usr/bin`, `a/b`, `C:/x`) ou URLs.
fn slash_highlight_end(chunk: &str, slash_byte: usize) -> Option<usize> {
    if chunk[..slash_byte]
        .chars()
        .next_back()
        .is_some_and(|prev| !prev.is_whitespace())
    {
        return None;
    }
    let after = &chunk[slash_byte + 1..];
    let len = after.find(char::is_whitespace).unwrap_or(after.len());
    let name = &after[..len];
    if name.is_empty() || name.contains(['/', '\\', ':', '`', '*']) {
        return None;
    }
    Some(slash_byte + 1 + len)
}

/// Devolve o índice final (em bytes) de uma menção `@caminho` ou `@"caminho com espaco"` em `chunk`.
fn mention_highlight_end(chunk: &str, at_byte: usize) -> Option<usize> {
    let valid_boundary = match chunk[..at_byte].chars().next_back() {
        None => true,
        Some(prev) => prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | '"' | '\''),
    };
    if !valid_boundary {
        return None;
    }
    let after = &chunk[at_byte + 1..];
    if let Some(quoted) = after.strip_prefix('"') {
        let close = quoted.find(['"', '\n', '\r'])?;
        if close == 0 || !quoted[close..].starts_with('"') {
            return None;
        }
        return Some(at_byte + 2 + close + 1);
    }
    let mut len = 0;
    for (idx, ch) in after.char_indices() {
        if ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | '"' | '\'' | ',' | ';') {
            break;
        }
        len = idx + ch.len_utf8();
    }
    if len == 0 {
        None
    } else {
        Some(at_byte + 1 + len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_layouter_preserva_texto_exato() {
        let input = "# Título 😀\n• item com `codigo 🤔`, **negrito 🚀**, *italico*, @src/app.rs, @\"pasta com espaco/x.rs\" e email a@b.com\n```rust\nfn a() {}\n```\n";
        let job = markdown_layout_job(input, 400.0, style::ACCENT_CLAUDE, true);
        assert_eq!(job.text, input);
        assert!(job.sections.len() >= 6);

        let accent_texts: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == style::ACCENT_CLAUDE)
            .map(|s| &job.text[usize::from(s.byte_range.start)..usize::from(s.byte_range.end)])
            .collect();
        assert!(accent_texts.contains(&"@src/app.rs"));
        assert!(accent_texts.contains(&"@\"pasta com espaco/x.rs\""));
        assert!(!accent_texts.iter().any(|t| t.contains("a@b.com")));
    }

    #[test]
    fn destaca_comando_barra_no_meio_do_texto_e_ignora_caminhos() {
        let input = "use /plan agora, veja src/a.rs, /usr/bin e http://x.com\n```\n/clear\n```\n";
        let job = markdown_layout_job(input, 400.0, style::ACCENT_CLAUDE, true);
        assert_eq!(job.text, input);
        let accent_texts: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == style::ACCENT_CLAUDE)
            .map(|s| &job.text[usize::from(s.byte_range.start)..usize::from(s.byte_range.end)])
            .collect();
        let slashes: Vec<_> = accent_texts.iter().filter(|t| t.starts_with('/')).collect();
        assert_eq!(slashes, vec![&"/plan"]);
    }

    #[test]
    fn sem_slash_anywhere_so_destaca_no_comeco() {
        let input = "use /plan agora";
        let job = markdown_layout_job(input, 400.0, style::ACCENT_CLAUDE, false);
        assert!(
            job.sections
                .iter()
                .all(|s| s.format.color != style::ACCENT_CLAUDE)
        );
    }

    #[test]
    fn regra_de_lista_transforma_traco_em_bullet_e_normaliza_ao_enviar() {
        let mut s = "- ".to_string();
        assert_eq!(apply_markdown_input_rules(&mut s, 2, false), Some(2));
        assert_eq!(s, "• ");

        s.push_str("teste\n");
        let cur = s.chars().count();
        assert_eq!(apply_markdown_input_rules(&mut s, cur, true), Some(cur + 2));
        assert_eq!(s, "• teste\n• ");

        assert_eq!(normalize_bullets_to_markdown(&s), "- teste\n- ");
    }
}
