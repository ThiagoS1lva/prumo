//! Reconstrói o histórico sem iniciar o CLI ou abrir arquivos referenciados pelas mensagens.
use super::claude_transcript::{self, DiffKind, DiffLine, Item, Tool, ToolResult};
use super::opencode_sessions::{self, Format};
use crate::chat::attachment::Attachment;
use crate::i18n::{Language, chat};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub fn load(path: &Path, id: &str, lang: Language) -> Result<Vec<Item>> {
    let db = opencode_sessions::open(path)?;
    let mut out = Vec::new();
    if Format::Current.owns(&db, id)? {
        let mut stmt =
            db.prepare("SELECT type,data FROM session_message WHERE session_id=?1 ORDER BY seq")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let role = row.get_ref(0)?.as_str()?;
            let Ok(data) = serde_json::from_slice::<Value>(row.get_ref(1)?.as_bytes()?) else {
                invalid(lang, &mut out);
                continue;
            };
            message(role, &data, lang, &mut out);
        }
    } else {
        anyhow::ensure!(Format::Legacy.owns(&db, id)?, "Sessão do OpenCode ausente");
        legacy(&db, id, lang, &mut out)?;
    }
    Ok(out)
}

fn legacy(db: &Connection, id: &str, lang: Language, out: &mut Vec<Item>) -> Result<()> {
    let mut messages =
        db.prepare("SELECT id,data FROM message WHERE session_id=?1 ORDER BY time_created,id")?;
    let mut parts = db.prepare("SELECT data FROM part WHERE message_id=?1 ORDER BY id")?;
    let mut rows = messages.query([id])?;
    while let Some(row) = rows.next()? {
        let Ok(mut data) = serde_json::from_slice::<Value>(row.get_ref(1)?.as_bytes()?) else {
            invalid(lang, out);
            continue;
        };
        if !data.is_object() {
            continue;
        }
        let mut content = Vec::new();
        let mut entries = parts.query([row.get_ref(0)?.as_str()?])?;
        while let Some(part) = entries.next()? {
            if let Ok(value) = serde_json::from_slice::<Value>(part.get_ref(0)?.as_bytes()?) {
                content.push(value);
            } else {
                invalid(lang, out);
            }
        }
        if !content.is_empty() {
            data["content"] = Value::Array(content);
        }
        message(data["role"].as_str().unwrap_or(""), &data, lang, out);
    }
    Ok(())
}

fn invalid(lang: Language, out: &mut Vec<Item>) {
    out.push(Item::Notice {
        text: chat::opencode_invalid(lang).into(),
        detail: None,
    });
}

fn blocks(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> &str {
    v.as_str()
        .or_else(|| v["text"].as_str())
        .unwrap_or_default()
}

fn image(v: &Value) -> Option<Attachment> {
    let mime = v["mime"].as_str().or_else(|| v["mimeType"].as_str())?;
    let data = if let Some(url) = v["url"].as_str() {
        url.strip_prefix("data:")?.split_once(";base64,")?.1
    } else {
        v["data"].as_str()?
    };
    Attachment::from_base64(mime, data)
}

fn message(role: &str, data: &Value, lang: Language, out: &mut Vec<Item>) {
    let content = blocks(&data["content"]);
    match role {
        "user" => {
            let mut body = data["text"]
                .as_str()
                .or_else(|| data["content"].as_str())
                .unwrap_or_default()
                .to_owned();
            if body.is_empty() {
                body = content
                    .iter()
                    .filter(|p| p["type"] == "text" && p["synthetic"] != true)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            let mut images = Vec::new();
            for file in blocks(&data["files"]).iter().chain(
                content
                    .iter()
                    .filter(|p| p["type"] == "file" || p["type"] == "image"),
            ) {
                if let Some(img) = image(file) {
                    images.push(img);
                } else if let Some(name) =
                    file["name"].as_str().or_else(|| file["filename"].as_str())
                {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(name);
                }
            }
            if !body.is_empty() || !images.is_empty() {
                out.push(Item::User { text: body, images });
            }
        }
        "assistant" => {
            if content.is_empty()
                && let Some(body) = data["text"].as_str().or_else(|| data["content"].as_str())
            {
                out.push(Item::Assistant { text: body.into() });
            }
            for part in content {
                let body = text(part);
                match part["type"].as_str().unwrap_or_default() {
                    "text" if !body.is_empty() => out.push(Item::Assistant { text: body.into() }),
                    "reasoning" if !body.is_empty() => {
                        out.push(Item::Thinking { text: body.into() })
                    }
                    "tool" => out.push(Item::Tool(Box::new(tool(part, out.len())))),
                    "compaction" => compact(part, lang, out),
                    _ => {}
                }
            }
            if let Some(error) = data
                .pointer("/error/data/message")
                .and_then(Value::as_str)
                .or_else(|| data["error"].as_str())
            {
                out.push(Item::Notice {
                    text: error.into(),
                    detail: None,
                });
            }
        }
        "compaction" => compact(data, lang, out),
        "system" if !text(data).is_empty() => out.push(Item::Notice {
            text: text(data).into(),
            detail: None,
        }),
        _ => {}
    }
}

fn compact(data: &Value, lang: Language, out: &mut Vec<Item>) {
    out.push(Item::Notice {
        text: chat::opencode_compaction(lang).into(),
        detail: data["summary"].as_str().map(str::to_owned),
    });
}

fn tool(part: &Value, index: usize) -> Tool {
    let state = &part["state"];
    let args = &state["input"];
    let name = part["name"]
        .as_str()
        .or_else(|| part["tool"].as_str())
        .unwrap_or("tool");
    let arg = args["command"]
        .as_str()
        .or_else(|| args["filePath"].as_str())
        .or_else(|| args["pattern"].as_str());
    let summary = match arg {
        Some(v) => format!(
            "{name} · {}",
            v.lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(120)
                .collect::<String>()
        ),
        None => name.to_owned(),
    };
    let result = match state["status"].as_str() {
        Some("running" | "pending") => None,
        _ => {
            let content = blocks(&state["content"]);
            let output = state["error"]
                .as_str()
                .or_else(|| state["error"]["message"].as_str())
                .or_else(|| state["output"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| content.iter().map(text).collect::<Vec<_>>().join("\n"));
            Some(ToolResult {
                text: output.chars().take(20000).collect(),
                is_error: state["status"] == "error" || !state["error"].is_null(),
                images: content.iter().filter_map(image).collect(),
            })
        }
    };
    let time = part.get("time").unwrap_or(&state["time"]);
    let duration = time["completed"]
        .as_u64()
        .or_else(|| time["end"].as_u64())
        .zip(time["created"].as_u64().or_else(|| time["start"].as_u64()))
        .and_then(|(end, start)| end.checked_sub(start))
        .map(Duration::from_millis);
    Tool {
        id: part["id"]
            .as_str()
            .or_else(|| part["callID"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("oc-{index}")),
        name: name.into(),
        summary,
        input: args["command"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| claude_transcript::format_input(name, args)),
        diff: diff(state),
        result,
        duration,
    }
}

fn diff(state: &Value) -> Option<Vec<DiffLine>> {
    if let Some(patch) = state
        .pointer("/metadata/diff")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(
            patch
                .lines()
                .map(|line| {
                    let (kind, text) = if line.starts_with("+++ ") || line.starts_with("--- ") {
                        (DiffKind::Same, line)
                    } else if let Some(t) = line.strip_prefix('+') {
                        (DiffKind::Added, t)
                    } else if let Some(t) = line.strip_prefix('-') {
                        (DiffKind::Removed, t)
                    } else {
                        (DiffKind::Same, line)
                    };
                    DiffLine {
                        kind,
                        text: text.into(),
                        line: None,
                    }
                })
                .collect(),
        );
    }
    let args = &state["input"];
    Some(claude_transcript::line_diff(
        args["oldString"].as_str()?,
        args["newString"].as_str()?,
    ))
}
