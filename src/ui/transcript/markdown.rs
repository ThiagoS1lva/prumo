//! Pré-processamento de Markdown da conversa antes da renderização.

/// Converte quebras simples (`\n`) entre linhas de texto em quebras reais de Markdown (`  \n`),
/// preservando blocos de código cercados, tabelas, títulos, listas e linhas em branco.
pub(crate) fn preserve_chat_line_breaks(md: &str) -> String {
    let normalized = md.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out = String::with_capacity(normalized.len() + lines.len() * 2);
    let mut fence: Option<char> = None;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some(ch) = fence {
            if trimmed.starts_with(ch)
                && trimmed.bytes().take_while(|&b| b == ch as u8).count() >= 3
            {
                fence = None;
            }
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some('`');
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some('~');
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }

        out.push_str(line);
        if i + 1 < lines.len() {
            let next = lines[i + 1].trim_start();
            let add_hard_break = !trimmed.is_empty()
                && !next.is_empty()
                && !line.ends_with("  ")
                && !line.ends_with('\\')
                && !is_block_line(trimmed)
                && !is_block_line(next);
            if add_hard_break {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}

fn is_block_line(trimmed: &str) -> bool {
    trimmed.starts_with('#')
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || trimmed.starts_with('|')
        || trimmed.starts_with('>')
        || trimmed == "---"
        || trimmed == "***"
        || trimmed == "___"
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || is_ordered_item(trimmed)
}

fn is_ordered_item(trimmed: &str) -> bool {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0
        && matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')'))
        && trimmed.as_bytes().get(digits + 1) == Some(&b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserva_quebras_de_linha_em_prosa_sem_estragar_codigo_e_tabelas() {
        let input = "Linha 1\nLinha 2\n\n```rust\nfn a() {}\nfn b() {}\n```\n\n| A | B |\n| - | - |\n| 1 | 2 |";
        let out = preserve_chat_line_breaks(input);
        assert!(out.contains("Linha 1  \nLinha 2\n\n"));
        assert!(out.contains("fn a() {}\nfn b() {}"));
        assert!(out.contains("| A | B |\n| - | - |\n| 1 | 2 |"));
    }
}
