//! Conversas do Codex lidas pelo protocolo público `thread/read`.

use serde_json::{Value, json};

use super::SourceError;
use super::claude_transcript::{DiffKind, DiffLine, Item, Tool, ToolResult};

pub fn load(
    rpc: &mut super::codex_rpc::CodexRpc,
    thread_id: &str,
) -> Result<Vec<Item>, SourceError> {
    let response = rpc
        .request(
            "thread/read",
            json!({ "threadId": thread_id, "includeTurns": true }),
            std::time::Duration::from_secs(20),
        )
        .map_err(|error| SourceError::new(error.to_string()))?;
    parse(response)
}

pub fn parse(value: Value) -> Result<Vec<Item>, SourceError> {
    let thread = value.get("thread").unwrap_or(&value);
    let turns = thread
        .get("turns")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::new("A resposta thread/read do Codex não contém turns"))?;
    let mut items = Vec::new();
    for turn in turns {
        let Some(entries) = turn.get("items").and_then(Value::as_array) else {
            continue;
        };
        let mut parsed = entries.iter().filter_map(parse_item).peekable();
        if parsed.peek().is_some() {
            items.push(Item::TurnBoundary);
        }
        items.extend(parsed);
    }
    Ok(items)
}

pub fn parse_item(value: &Value) -> Option<Item> {
    let kind = value.get("type")?.as_str()?;
    let text = || {
        value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match kind {
        "userMessage" => {
            let content: String = value["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .filter(|part| !is_injected_skill_text(part))
                .collect();
            let final_text = if content.is_empty() {
                let t = text();
                if is_injected_skill_text(&t) {
                    return None;
                }
                t
            } else {
                content
            };
            if final_text.trim().is_empty() {
                return None;
            }
            Some(Item::User {
                text: final_text,
                images: Vec::new(),
            })
        }
        "agentMessage" => Some(Item::Assistant { text: text() }),
        "exitedReviewMode" => value["review"]
            .as_str()
            .filter(|review| !review.trim().is_empty())
            .map(|review| Item::Assistant {
                text: review.into(),
            }),
        "reasoning" => {
            let summary = value
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let content = value
                .get("content")
                .and_then(Value::as_array)
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            let joined = if summary.is_empty() {
                content
            } else {
                summary.to_owned()
            };
            (!joined.is_empty()).then_some(Item::Thinking { text: joined })
        }
        "commandExecution" => {
            let command = value
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("comando");
            let output = value
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let status = value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let failed = status == "failed"
                || value
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .is_some_and(|code| code != 0);
            Some(Item::Tool(Box::new(Tool {
                id,
                name: "commandExecution".into(),
                summary: format!("Rodou `{}`", command.trim()),
                input: command.into(),
                diff: None,
                result: (!output.is_empty() || failed).then(|| ToolResult {
                    text: output.into(),
                    is_error: failed,
                    images: Vec::new(),
                }),
                duration: None,
            })))
        }
        "fileChange" => {
            let changes = value
                .get("changes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let paths = changes
                .iter()
                .filter_map(|change| change.get("path").and_then(Value::as_str))
                .collect::<Vec<_>>();
            let diffs = changes
                .iter()
                .filter_map(|change| change.get("diff").and_then(Value::as_str))
                .collect::<Vec<_>>();
            let diff = (!diffs.is_empty()).then(|| diffs.join("\n")).map(|text| {
                text.lines()
                    .map(|line| DiffLine {
                        kind: if line.starts_with('+') {
                            DiffKind::Added
                        } else if line.starts_with('-') {
                            DiffKind::Removed
                        } else {
                            DiffKind::Same
                        },
                        text: line.trim_start_matches(['+', '-', ' ']).to_owned(),
                        line: None,
                    })
                    .collect()
            });
            Some(Item::Tool(Box::new(Tool {
                id,
                name: "fileChange".into(),
                summary: if paths.is_empty() {
                    "Editou arquivos".into()
                } else {
                    format!("Editou `{}`", paths.join("`, `"))
                },
                input: paths.join("\n"),
                diff,
                result: None,
                duration: None,
            })))
        }
        "mcpToolCall" | "webSearch" => {
            let name = value
                .get("tool")
                .or_else(|| value.get("server"))
                .or_else(|| value.get("query"))
                .and_then(Value::as_str)
                .unwrap_or(if kind == "webSearch" {
                    "busca"
                } else {
                    "ferramenta MCP"
                });
            let result = value.get("result").map(|result| ToolResult {
                text: if let Some(s) = result.as_str() {
                    s.to_owned()
                } else {
                    result.to_string()
                },
                is_error: value.get("error").is_some_and(|e| !e.is_null()),
                images: crate::sources::claude_transcript::result_images(
                    result.get("content").or(Some(result)),
                ),
            });
            Some(Item::Tool(Box::new(Tool {
                id,
                name: kind.into(),
                summary: format!(
                    "{} `{name}`",
                    if kind == "webSearch" {
                        "Pesquisou"
                    } else {
                        "Usou"
                    }
                ),
                input: value
                    .get("arguments")
                    .map(Value::to_string)
                    .unwrap_or_default(),
                diff: None,
                result,
                duration: None,
            })))
        }
        "contextCompaction" => Some(Item::Notice {
            text: "Conversa compactada".into(),
            detail: value
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        "error" => Some(Item::Notice {
            text: "Erro no Codex".into(),
            detail: value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        _ => None,
    }
}

fn is_injected_skill_text(text: &str) -> bool {
    let t = text.trim();
    t.starts_with("Base directory for this skill:")
        || t.starts_with("<skill>")
        || t.starts_with("<skill_content>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_read_mapeia_itens_conhecidos_e_ignora_variantes_futuras() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/codex/thread-read.json"))
                .unwrap();
        let items = parse(fixture["result"].clone()).unwrap();
        let [Item::TurnBoundary, user, thinking, tool, reply, notice] = items.as_slice() else {
            panic!("itens inesperados: {items:?}");
        };
        assert!(matches!(user, Item::User { text, .. } if text == "Olá!\nConfira os testes."));
        assert!(matches!(thinking, Item::Thinking { text } if text == "Vou verificar"));
        assert!(matches!(tool, Item::Tool(tool) if tool.summary == "Rodou `cargo test`"));
        assert!(matches!(reply, Item::Assistant { text } if text == "Pronto."));
        assert!(matches!(notice, Item::Notice { text, .. } if text == "Conversa compactada"));
    }

    #[test]
    fn mensagem_antiga_com_texto_na_raiz_ainda_aparece() {
        let item = parse_item(&json!({ "type": "userMessage", "text": "Olá" }));
        assert!(matches!(item, Some(Item::User { text, .. }) if text == "Olá"));
    }

    #[test]
    fn ignora_conteudo_de_skill_injetado_como_mensagem_do_usuario() {
        let only_skill = parse_item(&json!({
            "type": "userMessage",
            "content": [{"type": "text", "text": "<skill>\n<name>grilling</name>\n</skill>"}]
        }));
        assert!(only_skill.is_none());

        let mixed = parse_item(&json!({
            "type": "userMessage",
            "content": [
                {"type": "text", "text": "Base directory for this skill: /tmp/s\n# Skill"},
                {"type": "text", "text": "usa a skill"}
            ]
        }));
        assert!(matches!(mixed, Some(Item::User { text, .. }) if text == "usa a skill"));
    }
}
