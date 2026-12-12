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
            // Formato antigo: a compactação é uma mensagem do usuário com a parte `compaction`.
            if let Some(part) = content.iter().find(|p| p["type"] == "compaction") {
                compact(part, lang, out);
            }
        }
        // Formato antigo: o resumo é uma resposta com `summary: true`, não uma fala do agente.
        "assistant" if data["summary"] == true => {
            let summary = content
                .iter()
                .filter(|p| p["type"] == "text")
                .map(text)
                .collect::<Vec<_>>()
                .join(
                    "
",
                );
            summary_into_notice(summary.trim(), lang, out);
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

/// Aviso de compactação. No formato atual o resumo vem junto (`summary`); `reason: "auto"`
/// (ou `auto: true` no antigo) marca a compactação automática por falta de contexto.
fn compact(data: &Value, lang: Language, out: &mut Vec<Item>) {
    let auto = data["reason"] == "auto" || data["auto"] == true;
    out.push(Item::Notice {
        text: chat::compaction_done(lang, auto).into(),
        detail: data["summary"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned),
    });
}

/// Põe o resumo no aviso de compactação logo antes (sem resumo ainda); senão, um aviso próprio.
fn summary_into_notice(summary: &str, lang: Language, out: &mut Vec<Item>) {
    if summary.is_empty() {
        return;
    }
    let labels = [
        chat::compaction_done(lang, false),
        chat::compaction_done(lang, true),
    ];
    if let Some(Item::Notice { text, detail }) = out.last_mut()
        && detail.is_none()
        && labels.contains(&text.as_str())
    {
        *detail = Some(summary.to_owned());
        return;
    }
    out.push(Item::Notice {
        text: labels[0].into(),
        detail: Some(summary.to_owned()),
    });
}

fn tool(part: &Value, index: usize) -> Tool {
    let state = &part["state"];
    let args = &state["input"];
    let name = part["name"]
        .as_str()
        .or_else(|| part["tool"].as_str())
        .unwrap_or("tool");
    let summary = match tool_arg(name, args) {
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
            .filter(|_| name != "task")
            .map(str::to_owned)
            .unwrap_or_else(|| claude_transcript::format_input(name, args)),
        diff: diff(state),
        result,
        duration,
    }
}

/// O que vai depois do nome da ferramenta no resumo. O `task` (subagente) às vezes traz um
/// `command` de barra, que não descreve a tarefa.
fn tool_arg(name: &str, args: &Value) -> Option<String> {
    let s = |k: &str| args[k].as_str().filter(|v| !v.trim().is_empty());
    match name {
        "task" => match (s("subagent_type"), s("description")) {
            (Some(kind), Some(desc)) => Some(format!("{kind}: {desc}")),
            (kind, desc) => desc.or(kind).map(str::to_owned),
        },
        "question" => args
            .pointer("/questions/0/question")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => ["command", "filePath", "pattern", "url", "query", "name"]
            .into_iter()
            .find_map(s)
            .map(str::to_owned),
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

#[cfg(test)]
mod tests {
    use super::{Item, message, tool};
    use crate::i18n::Language;
    use serde_json::json;

    #[test]
    fn compactacao_antiga_e_atual_viram_aviso_com_resumo() {
        let mut out = Vec::new();
        let lang = Language::PtBr;
        // Antigo: parte `compaction` no usuário e o resumo numa resposta com `summary: true`.
        message(
            "user",
            &json!({"role":"user","content":[{"type":"compaction","auto":true,"overflow":true}]}),
            lang,
            &mut out,
        );
        message(
            "assistant",
            &json!({"role":"assistant","summary":true,"mode":"compaction",
                    "content":[{"type":"text","text":"O que foi feito até aqui."}]}),
            lang,
            &mut out,
        );
        // Atual: linha `compaction` com o resumo e o motivo.
        message(
            "compaction",
            &json!({"status":"completed","reason":"manual","summary":"Resumo novo","recent":""}),
            lang,
            &mut out,
        );
        // Resumo sem aviso antes: vira um aviso próprio, nunca fala do agente.
        message(
            "assistant",
            &json!({"summary":true,"content":[{"type":"text","text":"Solto"}]}),
            lang,
            &mut out,
        );
        let notices: Vec<(&str, Option<&str>)> = out
            .iter()
            .map(|i| match i {
                Item::Notice { text, detail } => (text.as_str(), detail.as_deref()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            notices,
            [
                (
                    "Contexto compactado automaticamente",
                    Some("O que foi feito até aqui.")
                ),
                ("Contexto compactado", Some("Resumo novo")),
                ("Contexto compactado", Some("Solto")),
            ]
        );
    }

    #[test]
    fn resumo_de_subagente_pergunta_e_busca() {
        let part = |name: &str, input: serde_json::Value| json!({"type":"tool","tool":name,"state":{"status":"completed","input":input,"output":"ok"}});
        let task = tool(
            &part(
                "task",
                json!({"command":"/revisar","description":"Revisar o módulo","prompt":"Leia tudo","subagent_type":"general"}),
            ),
            0,
        );
        assert_eq!(task.summary, "task · general: Revisar o módulo");
        assert!(task.input.contains("Leia tudo"), "{}", task.input);
        let question = tool(
            &part(
                "question",
                json!({"questions":[{"header":"Cor","question":"Qual cor usar?","options":[]}]}),
            ),
            1,
        );
        assert_eq!(question.summary, "question · Qual cor usar?");
        let fetch = tool(
            &part(
                "webfetch",
                json!({"url":"https://exemplo.invalid","format":"text"}),
            ),
            2,
        );
        assert_eq!(fetch.summary, "webfetch · https://exemplo.invalid");
        let bash = tool(
            &part("bash", json!({"command":"cargo test\nsegunda linha"})),
            3,
        );
        assert_eq!(bash.summary, "bash · cargo test");
        assert_eq!(
            tool(&part("todowrite", json!({"todos":[]})), 4).summary,
            "todowrite"
        );
    }
}
