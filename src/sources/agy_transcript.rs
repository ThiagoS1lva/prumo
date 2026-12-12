//! Leitor local de `transcript_full.jsonl` / `transcript.jsonl` do CLI do Antigravity.
//!
//! Serve como atalho rápido ao abrir conversas antigas sem esperar o `session/load` do `agy acp`.
//! O arquivo fica em `~/.gemini/<pasta>/brain/<id>/.system_generated/logs/` (ou na pasta isolada
//! da conta) e é aberto **só para leitura**. Se não existir (conversas do IDE ou antigas), o app
//! cai no `session/load` normalmente.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use chrono::DateTime;
use serde_json::Value;

use crate::chat::attachment::Attachment;
use crate::sources::claude_transcript::{self, DiffLine, Item, Tool, ToolResult};

/// Procura `transcript_full.jsonl` (preferido, sem campos truncados) ou `transcript.jsonl`
/// para uma conversa do Antigravity. Retorna `None` se não existir ou estiver vazio.
pub fn find_transcript_file(conversation_id: &str, account_id: Option<&str>) -> Option<PathBuf> {
    if !is_safe_id(conversation_id) {
        return None;
    }
    let dirs = candidate_brain_dirs(conversation_id, account_id);
    dirs.into_iter().find_map(|dir| find_in_brain_dir(&dir))
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn candidate_brain_dirs(conversation_id: &str, account_id: Option<&str>) -> Vec<PathBuf> {
    if let Some(id) = account_id {
        return vec![super::agy_accounts::account_brain_dir(id).join(conversation_id)];
    }
    let Some(base) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let gemini = base.home_dir().join(".gemini");
    let mut dirs = Vec::new();
    let cli_brain = gemini
        .join(super::agy_accounts::APP_DATA_DIR_NAME)
        .join("brain")
        .join(conversation_id);
    if cli_brain.is_dir() {
        dirs.push(cli_brain);
    }
    let Ok(entries) = std::fs::read_dir(&gemini) else {
        return dirs;
    };
    let mut extra: Vec<PathBuf> = entries
        .flatten()
        .filter(|d| {
            let name = d.file_name();
            let s = name.to_string_lossy();
            s != super::agy_accounts::APP_DATA_DIR_NAME && !s.contains("backup")
        })
        .map(|d| d.path().join("brain").join(conversation_id))
        .filter(|p| p.is_dir())
        .collect();
    extra.sort();
    dirs.extend(extra);
    dirs
}

pub(crate) fn find_in_brain_dir(brain_dir: &Path) -> Option<PathBuf> {
    let logs = brain_dir.join(".system_generated").join("logs");
    for name in ["transcript_full.jsonl", "transcript.jsonl"] {
        let candidate = logs.join(name);
        if candidate.is_file() && std::fs::metadata(&candidate).is_ok_and(|m| m.len() > 0) {
            return Some(candidate);
        }
    }
    None
}

/// Carrega a transcrição local de uma conversa do Antigravity.
pub fn load(path: &Path, cwd: &Path) -> anyhow::Result<Vec<Item>> {
    let file = File::open(path).with_context(|| format!("abrir {}", path.display()))?;
    Ok(parse(BufReader::new(file), cwd))
}

/// Interpreta as linhas JSONL do `transcript_full.jsonl` / `transcript.jsonl` em `Item`s.
pub fn parse(reader: impl BufRead, cwd: &Path) -> Vec<Item> {
    let mut items = Vec::new();
    let mut pending_tools: VecDeque<usize> = VecDeque::new();

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "GENERIC" {
            pending_tools.clear();
        }
        match kind {
            "USER_INPUT" => handle_user_input(&v, &mut items),
            "PLANNER_RESPONSE" => handle_planner_response(&v, cwd, &mut items, &mut pending_tools),
            "GENERIC" => handle_generic(&v, &mut items, &mut pending_tools),
            "CHECKPOINT" => items.push(Item::Notice {
                text: "Conversa compactada".into(),
                detail: None,
            }),
            _ => {}
        }
    }
    items
}

fn handle_user_input(v: &Value, items: &mut Vec<Item>) {
    let raw = v.get("content").and_then(Value::as_str).unwrap_or("");
    let text = extract_user_text(raw);
    let is_skill = text.starts_with("Base directory for this skill:")
        || text.starts_with("<skill>")
        || text.starts_with("<skill_content>");
    let images = load_media_images(v.get("media"));
    if (!text.is_empty() && !is_skill) || !images.is_empty() {
        items.push(Item::User {
            text: if is_skill { String::new() } else { text },
            images,
        });
    }
}

fn extract_user_text(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let after = &raw[start + "<USER_REQUEST>".len()..];
        let body = match after.find("</USER_REQUEST>") {
            Some(end) => &after[..end],
            None => after,
        };
        return body.trim().to_string();
    }
    let cleaned = strip_tag_block(raw, "ADDITIONAL_METADATA");
    let cleaned = strip_tag_block(&cleaned, "USER_SETTINGS_CHANGE");
    cleaned.trim().to_string()
}

fn strip_tag_block(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = text.to_string();
    while let Some(start) = out.find(&open) {
        let end = out[start..]
            .find(&close)
            .map(|rel| start + rel + close.len())
            .unwrap_or(out.len());
        out.replace_range(start..end, "");
    }
    out
}

fn load_media_images(media: Option<&Value>) -> Vec<Attachment> {
    let Some(list) = media.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in list {
        let mime = entry.get("mime_type").and_then(Value::as_str).unwrap_or("");
        if !mime.starts_with("image/") {
            continue;
        }
        let Some(uri) = entry.get("uri").and_then(Value::as_str) else {
            continue;
        };
        let path = uri.strip_prefix("file:///").unwrap_or(uri);
        if let Ok(bytes) = std::fs::read(path)
            && let Some(att) = Attachment::from_bytes(bytes)
        {
            out.push(att);
        }
    }
    out
}

fn handle_planner_response(
    v: &Value,
    cwd: &Path,
    items: &mut Vec<Item>,
    pending_tools: &mut VecDeque<usize>,
) {
    if let Some(thinking) = v.get("thinking").and_then(Value::as_str) {
        let trimmed = thinking.trim();
        if !trimmed.is_empty() {
            items.push(Item::Thinking {
                text: trimmed.to_string(),
            });
        }
    }
    if let Some(content) = v.get("content").and_then(Value::as_str) {
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            items.push(Item::Assistant {
                text: content.to_string(),
            });
        }
    }
    let step = v.get("step_index").and_then(Value::as_u64).unwrap_or(0);
    if let Some(tool_calls) = v.get("tool_calls").and_then(Value::as_array) {
        for (idx, tc) in tool_calls.iter().enumerate() {
            let name = tc.get("name").and_then(Value::as_str).unwrap_or("");
            if name.is_empty() {
                continue;
            }
            let args = tc.get("args").cloned().unwrap_or(Value::Null);
            let summary = summarize_tool(name, &args, cwd);
            let input = format_tool_args(&args);
            let diff = tool_diff(name, &args);
            let item_idx = items.len();
            items.push(Item::Tool(Box::new(Tool {
                id: format!("step-{step}-tc-{idx}"),
                name: name.to_string(),
                summary,
                input,
                diff,
                result: None,
                duration: None,
            })));
            pending_tools.push_back(item_idx);
        }
    }
}

fn handle_generic(v: &Value, items: &mut [Item], pending_tools: &mut VecDeque<usize>) {
    let Some(idx) = pending_tools.pop_front() else {
        return;
    };
    let Some(Item::Tool(tool)) = items.get_mut(idx) else {
        return;
    };
    let status = v.get("status").and_then(Value::as_str).unwrap_or("");
    let error = v
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let raw = v.get("content").and_then(Value::as_str).unwrap_or("");
    let (duration, body) = parse_generic_content(raw);
    if duration.is_some() {
        tool.duration = duration;
    }
    let is_error = status == "ERROR" || error.is_some();
    if is_error {
        let text = if !body.is_empty() {
            body
        } else if let Some(err) = error {
            err.to_string()
        } else {
            "Ferramenta falhou.".into()
        };
        tool.result = Some(ToolResult {
            text,
            is_error: true,
            images: Vec::new(),
        });
    } else if status == "DONE" || !body.is_empty() {
        tool.result = Some(ToolResult {
            text: body,
            is_error: false,
            images: Vec::new(),
        });
    }
}

/// Remove os cabeçalhos `Created At:` / `Completed At:` do início do resultado da ferramenta
/// e calcula a duração quando os dois horários estão presentes.
fn parse_generic_content(raw: &str) -> (Option<Duration>, String) {
    let mut created = None;
    let mut completed = None;
    let mut lines = raw.lines().peekable();
    while let Some(&line) = lines.peek() {
        if let Some(ts) = line.strip_prefix("Created At:") {
            if created.is_none() {
                created = DateTime::parse_from_rfc3339(ts.trim()).ok();
            }
            lines.next();
        } else if let Some(ts) = line.strip_prefix("Completed At:") {
            completed = DateTime::parse_from_rfc3339(ts.trim()).ok();
            lines.next();
        } else {
            break;
        }
    }
    let duration = created
        .zip(completed)
        .and_then(|(start, end)| (end - start).to_std().ok());
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    (duration, body)
}

fn rel_path(path: &str, cwd: &Path) -> String {
    let norm = crate::chat::acp_protocol::normalize_path(path);
    let p = Path::new(&norm);
    p.strip_prefix(cwd)
        .map(|r| r.display().to_string())
        .unwrap_or(norm)
}

fn summarize_tool(name: &str, args: &Value, cwd: &Path) -> String {
    if let Some((server, tool)) = crate::sources::mcp::format_mcp_tool_name(name, Some(args)) {
        return format!("{server} · {tool}");
    }
    let str_arg = |k: &str| args.get(k).and_then(Value::as_str);
    match name {
        "run_command" => {
            let cmd = str_arg("CommandLine").unwrap_or(name);
            format!("Rodar `{cmd}`")
        }
        "write_file" | "write_to_file" => {
            let path = str_arg("Path")
                .or_else(|| str_arg("TargetFile"))
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| name.to_string());
            format!("Escrever `{path}`")
        }
        "edit_file" | "replace_file_content" | "multi_replace_file_content" => {
            let path = str_arg("Path")
                .or_else(|| str_arg("TargetFile"))
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| name.to_string());
            format!("Editar `{path}`")
        }
        "read_file" | "view_file" => {
            let path = str_arg("Path")
                .or_else(|| str_arg("AbsolutePath"))
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| name.to_string());
            format!("Ler `{path}`")
        }
        "search_web" => {
            if let Some(q) = str_arg("query") {
                format!("Pesquisar `{q}`")
            } else {
                name.to_string()
            }
        }
        _ => name.to_string(),
    }
}

fn format_tool_args(args: &Value) -> String {
    if args.is_null() {
        return String::new();
    }
    if let Some(cmd) = args.get("CommandLine").and_then(Value::as_str) {
        return cmd.to_string();
    }
    if args.get("ServerName").is_some()
        && args.get("ToolName").is_some()
        && let Some(inner) = args.get("Arguments")
    {
        return serde_json::to_string_pretty(inner).unwrap_or_default();
    }
    serde_json::to_string_pretty(args).unwrap_or_default()
}

fn tool_diff(name: &str, args: &Value) -> Option<Vec<DiffLine>> {
    match name {
        "edit_file" => {
            if let (Some(old), Some(new)) = (
                args.get("Target").and_then(Value::as_str),
                args.get("Replacement").and_then(Value::as_str),
            ) {
                return Some(claude_transcript::line_diff(old, new));
            }
            if let Some(edits) = args.get("Edits").and_then(Value::as_array) {
                let mut lines = Vec::new();
                for edit in edits {
                    if let (Some(old), Some(new)) = (
                        edit.get("Target").and_then(Value::as_str),
                        edit.get("Replacement").and_then(Value::as_str),
                    ) {
                        lines.extend(claude_transcript::line_diff(old, new));
                    }
                }
                if !lines.is_empty() {
                    return Some(lines);
                }
            }
            None
        }
        "replace_file_content" => {
            let old = args.get("TargetContent").and_then(Value::as_str)?;
            let new = args.get("ReplacementContent").and_then(Value::as_str)?;
            Some(claude_transcript::line_diff(old, new))
        }
        "write_file" | "write_to_file" => {
            let content = args
                .get("Content")
                .or_else(|| args.get("CodeContent"))
                .and_then(Value::as_str)?;
            Some(claude_transcript::line_diff("", content))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::claude_transcript::DiffKind;

    #[test]
    fn interpreta_conversa_com_pensamento_ferramentas_diff_e_erro() {
        let jsonl = concat!(
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\nCorrija o arquivo\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nhora\n</ADDITIONAL_METADATA>"}"#,
            "\n",
            r#"{"step_index":1,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","content":"instrucao interna"}"#,
            "\n",
            r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","thinking":"Vou ler e editar","content":"Verificando o arquivo.","tool_calls":[{"name":"read_file","args":{"Path":"C:\\projetos\\exemplo\\src\\main.rs"}},{"name":"edit_file","args":{"Path":"C:\\projetos\\exemplo\\src\\main.rs","Target":"let a = 1;","Replacement":"let a = 2;"}}]}"#,
            "\n",
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Created At: 2026-12-12T10:00:00-03:00\nCompleted At: 2026-12-12T10:00:02-03:00\n1: let a = 1;"}"#,
            "\n",
            r#"{"step_index":4,"source":"MODEL","type":"GENERIC","status":"ERROR","error":"target not found","content":"Created At: 2026-12-12T10:00:02-03:00\nCompleted At: 2026-12-12T10:00:03-03:00\n"}"#,
            "\n",
            r#"{"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","content":"{{ CHECKPOINT 0 }}"}"#,
            "\n",
            r#"{"step_index":6,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Pronto!"}"#,
            "\n",
        );

        let items = parse(jsonl.as_bytes(), Path::new(r"C:\projetos\exemplo"));
        assert_eq!(items.len(), 7);

        assert_eq!(
            items[0],
            Item::User {
                text: "Corrija o arquivo".into(),
                images: Vec::new(),
            }
        );
        assert_eq!(
            items[1],
            Item::Thinking {
                text: "Vou ler e editar".into()
            }
        );
        assert_eq!(
            items[2],
            Item::Assistant {
                text: "Verificando o arquivo.".into()
            }
        );

        let Item::Tool(read_tool) = &items[3] else {
            panic!("esperava read_file");
        };
        assert_eq!(read_tool.summary, r"Ler `src\main.rs`");
        assert_eq!(read_tool.duration, Some(Duration::from_secs(2)));
        assert_eq!(
            read_tool
                .result
                .as_ref()
                .map(|r| (r.is_error, r.text.as_str())),
            Some((false, "1: let a = 1;"))
        );

        let Item::Tool(edit_tool) = &items[4] else {
            panic!("esperava edit_file");
        };
        assert_eq!(edit_tool.summary, r"Editar `src\main.rs`");
        assert_eq!(edit_tool.duration, Some(Duration::from_secs(1)));
        assert_eq!(
            edit_tool
                .result
                .as_ref()
                .map(|r| (r.is_error, r.text.as_str())),
            Some((true, "target not found"))
        );
        let diff = edit_tool.diff.as_ref().expect("diff do edit_file");
        assert!(
            diff.iter()
                .any(|l| l.kind == DiffKind::Removed && l.text == "let a = 1;")
        );
        assert!(
            diff.iter()
                .any(|l| l.kind == DiffKind::Added && l.text == "let a = 2;")
        );

        assert_eq!(
            items[5],
            Item::Notice {
                text: "Conversa compactada".into(),
                detail: None,
            }
        );
        assert_eq!(
            items[6],
            Item::Assistant {
                text: "Pronto!".into()
            }
        );
    }

    #[test]
    fn extrai_user_request_truncado_e_ignora_skill() {
        assert_eq!(
            extract_user_text("<USER_REQUEST>\nOi tudo bem"),
            "Oi tudo bem"
        );
        assert_eq!(
            extract_user_text("Texto solto\n<ADDITIONAL_METADATA>\nmeta\n</ADDITIONAL_METADATA>"),
            "Texto solto"
        );

        let skill_line = r#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\n<skill>corpo</skill>\n</USER_REQUEST>"}"#;
        assert!(parse(skill_line.as_bytes(), Path::new(".")).is_empty());
    }

    #[test]
    fn prefere_transcript_full_sobre_compacto() {
        let dir = std::env::temp_dir().join(format!("prumo-agy-tr-{}", uuid::Uuid::new_v4()));
        let logs = dir.join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).unwrap();

        let compact = logs.join("transcript.jsonl");
        std::fs::write(&compact, "{}\n").unwrap();
        assert_eq!(find_in_brain_dir(&dir), Some(compact.clone()));

        let full = logs.join("transcript_full.jsonl");
        std::fs::write(&full, "").unwrap();
        // Arquivo vazio é ignorado em favor do compacto com conteúdo.
        assert_eq!(find_in_brain_dir(&dir), Some(compact));

        std::fs::write(&full, "{}\n").unwrap();
        assert_eq!(find_in_brain_dir(&dir), Some(full));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
