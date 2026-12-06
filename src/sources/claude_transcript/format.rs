//! Formatação de resumos de ferramentas, diffs e limpeza de saída ANSI.

use std::path::Path;

use serde_json::Value;

use super::{DiffKind, DiffLine};

/// Resultados de ferramenta maiores que isso são cortados na tela.
const MAX_RESULT_CHARS: usize = 20_000;

/// Resumo em PT-BR de uma chamada de ferramenta.
pub fn summarize(name: &str, input: &Value, cwd: &Path) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    let path = |k: &str| relative(s(k), cwd);
    match name {
        "Read" => format!("Leu `{}`", path("file_path")),
        "Write" => format!("Escreveu `{}`", path("file_path")),
        "Edit" | "MultiEdit" => format!("Editou `{}`", path("file_path")),
        "NotebookEdit" => format!("Editou `{}`", path("notebook_path")),
        "Bash" | "PowerShell" => format!("Rodou `{}`", first_line(s("command"), 80)),
        "Grep" => format!("Buscou `{}`", first_line(s("pattern"), 60)),
        "Glob" => format!("Procurou arquivos `{}`", s("pattern")),
        "WebSearch" => format!("Pesquisou \"{}\"", first_line(s("query"), 80)),
        "WebFetch" => format!("Abriu {}", s("url")),
        "Agent" | "Task" => format!("Subagente: {}", first_line(s("description"), 80)),
        "TodoWrite" => "Atualizou a lista de tarefas".into(),
        "AskUserQuestion" => {
            let questions = input.get("questions").and_then(Value::as_array);
            let first = questions
                .and_then(|q| q.first())
                .and_then(|q| q.get("question"))
                .and_then(Value::as_str)
                .unwrap_or("");
            match questions.map_or(0, Vec::len) {
                0 => "Fez uma pergunta".into(),
                1 => format!("Perguntou: {}", first_line(first, 80)),
                n => format!("Perguntou: {} (+{})", first_line(first, 70), n - 1),
            }
        }
        "ExitPlanMode" => "Propôs um plano".into(),
        "Skill" => format!("Usou a skill `{}`", s("skill")),
        _ => match name.strip_prefix("mcp__") {
            Some(rest) => match rest.rsplit_once("__") {
                Some((server, tool)) => format!("{server} · {tool}"),
                None => rest.to_string(),
            },
            None => name.to_string(),
        },
    }
}

/// Texto da entrada para mostrar ao expandir (quando não é uma edição com diff).
pub fn format_input(name: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str);
    match name {
        "Bash" | "PowerShell" => s("command").unwrap_or_default().to_string(),
        "Agent" | "Task" => s("prompt").unwrap_or_default().to_string(),
        "ExitPlanMode" => s("plan").unwrap_or_default().trim_end().to_string(),
        "AskUserQuestion" => format_questions(input)
            .unwrap_or_else(|| serde_json::to_string_pretty(input).unwrap_or_default()),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
}

/// Perguntas do `AskUserQuestion` em texto: a pergunta e as opções em lista.
fn format_questions(input: &Value) -> Option<String> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let blocks: Vec<String> = input
        .get("questions")?
        .as_array()?
        .iter()
        .map(|q| {
            let mut out = s(q, "question");
            if q.get("multiSelect").and_then(Value::as_bool) == Some(true) {
                out.push_str(" (várias)");
            }
            for o in q
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let desc = s(o, "description");
                out.push_str(&format!(
                    "
  - {}",
                    s(o, "label")
                ));
                if !desc.is_empty() {
                    out.push_str(&format!(" — {desc}"));
                }
            }
            out
        })
        .collect();
    (!blocks.is_empty()).then(|| {
        blocks.join(
            "

",
        )
    })
}

/// Resultado legível do `toolUseResult` (JSONL) ou `tool_use_result` (stream) das ferramentas
/// de interação: as respostas do `AskUserQuestion` e a aprovação do `ExitPlanMode`.
pub(super) fn interaction_result(extra: &Value) -> Option<String> {
    if let Some(answers) = extra.get("answers").and_then(Value::as_object) {
        let lines: Vec<String> = answers
            .iter()
            .map(|(q, a)| format!("{q} → {}", a.as_str().unwrap_or("")))
            .collect();
        return Some(format!(
            "Você respondeu:
{}",
            lines.join(
                "
"
            )
        ));
    }
    extra
        .get("plan")
        .is_some_and(Value::is_string)
        .then(|| "Plano aprovado".to_string())
}

pub fn diff_for(name: &str, input: &Value) -> Option<Vec<DiffLine>> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    match name {
        "Edit" => Some(line_diff(
            &s(input, "old_string")?,
            &s(input, "new_string")?,
        )),
        "MultiEdit" => {
            let mut out = Vec::new();
            for (i, e) in input.get("edits")?.as_array()?.iter().enumerate() {
                if i > 0 {
                    out.push(DiffLine {
                        kind: DiffKind::Same,
                        text: "…".into(),
                        line: None,
                    });
                }
                out.extend(line_diff(&s(e, "old_string")?, &s(e, "new_string")?));
            }
            Some(out)
        }
        "Write" => Some(line_diff("", &s(input, "content")?)),
        _ => None,
    }
}

pub fn line_diff(old: &str, new: &str) -> Vec<DiffLine> {
    similar::TextDiff::from_lines(old, new)
        .iter_all_changes()
        .map(|c| DiffLine {
            kind: match c.tag() {
                similar::ChangeTag::Equal => DiffKind::Same,
                similar::ChangeTag::Insert => DiffKind::Added,
                similar::ChangeTag::Delete => DiffKind::Removed,
            },
            text: c.value().trim_end_matches(['\r', '\n']).to_string(),
            line: None,
        })
        .collect()
}

/// Diff com números de linha a partir do `toolUseResult.structuredPatch` de uma edição do
/// Claude (hunks com `oldStart`/`newStart` e linhas prefixadas por ` `, `+` ou `-`). `None` sem
/// hunks (criação de arquivo, edição ainda não aplicada).
pub fn patch_diff(v: &Value) -> Option<Vec<DiffLine>> {
    let result = v
        .get("toolUseResult")
        .or_else(|| v.get("tool_use_result"))?;
    let hunks = result.get("structuredPatch")?.as_array()?;
    if hunks.is_empty() {
        return None;
    }
    let num = |h: &Value, k: &str| h.get(k).and_then(Value::as_u64).map(|n| n as u32);
    let mut out = Vec::new();
    for (i, h) in hunks.iter().enumerate() {
        if i > 0 {
            out.push(DiffLine {
                kind: DiffKind::Same,
                text: "…".into(),
                line: None,
            });
        }
        let (mut old, mut new) = (num(h, "oldStart")?, num(h, "newStart")?);
        for raw in h.get("lines")?.as_array()?.iter().filter_map(Value::as_str) {
            let (kind, line) = match raw.chars().next() {
                Some('+') => {
                    new += 1;
                    (DiffKind::Added, new - 1)
                }
                Some('-') => {
                    old += 1;
                    (DiffKind::Removed, old - 1)
                }
                Some(' ') | None => {
                    old += 1;
                    new += 1;
                    (DiffKind::Same, new - 1)
                }
                // "\ No newline at end of file" e afins.
                _ => continue,
            };
            out.push(DiffLine {
                kind,
                text: raw.get(1..).unwrap_or_default().to_string(),
                line: Some(line),
            });
        }
    }
    Some(out)
}

pub(super) fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| match b.get("type").and_then(Value::as_str) {
                Some("text") => str_field(b, "text").to_string(),
                Some("image") => "[imagem]".to_string(),
                _ => String::new(),
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn truncate(text: String) -> String {
    if text.len() <= MAX_RESULT_CHARS {
        return text;
    }
    let mut cut = MAX_RESULT_CHARS;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n… (cortado)", &text[..cut])
}

/// Caminho relativo à pasta da conversa, quando está dentro dela.
fn relative(path: &str, cwd: &Path) -> String {
    let p = Path::new(path);
    match p.strip_prefix(cwd) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string().replace('\\', "/"),
        _ => path.to_string(),
    }
}

pub(super) fn first_line(text: &str, max: usize) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else if text.trim().lines().nth(1).is_some() {
        format!("{line} …")
    } else {
        line.to_string()
    }
}

pub(super) fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let s = text.find(start)? + start.len();
    let e = text[s..].find(end)? + s;
    Some(text[s..e].trim())
}

/// Tira as sequências de cor do terminal (`ESC[...m`) da saída de comandos locais.
pub(super) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}
