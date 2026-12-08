//! Transcrição de uma sessão do Claude Code, lida do JSONL para mostrar no painel principal.
//!
//! O arquivo é uma árvore: cada linha aponta para a anterior por `parentUuid` (e, depois de uma
//! compactação, por `logicalParentUuid`). Voltar uma mensagem ("rewind") cria um ramo novo, então
//! a transcrição é o caminho da última mensagem até a raiz, não a ordem das linhas.
//!
//! Cada linha `assistant` traz um bloco só (texto, raciocínio ou ferramenta). Os resultados das
//! ferramentas chegam em linhas `user` com `tool_result` e são ligados à ferramenta pelo ID, não
//! pela árvore: em chamadas paralelas, cada resultado sai num galho próprio, fora do caminho.

mod format;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::chat::attachment::Attachment;

use format::{between, first_line, result_text, str_field, strip_ansi, truncate};
pub use format::{diff_for, format_input, line_diff, patch_diff, summarize};

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Mensagem do usuário (comandos viram "/nome args"), com as imagens anexadas.
    User {
        text: String,
        images: Vec<Attachment>,
    },
    /// Resposta em markdown.
    Assistant {
        text: String,
    },
    Thinking {
        text: String,
    },
    Tool(Box<Tool>),
    /// Início de um turno explícito do Codex, inclusive revisões sem mensagem do usuário.
    TurnBoundary,
    /// Aviso de uma linha (interrupção, compactação, saída de comando local).
    Notice {
        text: String,
        detail: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    /// Uma linha em PT-BR: "Leu `src/app.rs`", "Rodou `cargo test`".
    pub summary: String,
    /// Entrada formatada para mostrar quando não há diff (comando, JSON).
    pub input: String,
    pub diff: Option<Vec<DiffLine>>,
    pub result: Option<ToolResult>,
    /// Do pedido ao resultado: pelos `timestamp` do JSONL ou medido ao vivo. `None` enquanto
    /// roda ou quando a linha não traz o horário.
    pub duration: Option<std::time::Duration>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
    pub images: Vec<Attachment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Same,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    /// Número da linha no arquivo (o novo para adicionadas e iguais, o antigo para removidas).
    /// Só existe quando o diff vem do `structuredPatch` do Claude.
    pub line: Option<u32>,
}

/// Procura `<id>.jsonl` nas pastas de projeto do Claude.
pub fn find_session_file(projects_dir: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.jsonl");
    std::fs::read_dir(projects_dir)
        .ok()?
        .flatten()
        .map(|e| e.path().join(&name))
        .find(|p| p.is_file())
}

pub fn load(path: &Path, cwd: &Path) -> anyhow::Result<Vec<Item>> {
    let file = File::open(path).with_context(|| format!("abrir {}", path.display()))?;
    Ok(parse(BufReader::new(file), cwd))
}

struct Node {
    parent: Option<String>,
    value: Option<Value>,
}

pub fn parse(reader: impl BufRead, cwd: &Path) -> Vec<Item> {
    let mut nodes: HashMap<String, Node> = HashMap::new();
    let mut leaf: Option<String> = None;
    let mut results: HashMap<String, ToolResult> = HashMap::new();
    let mut finished: HashMap<String, DateTime<Utc>> = HashMap::new();
    let mut patches: HashMap<String, Vec<DiffLine>> = HashMap::new();
    for line in reader.lines().map_while(Result::ok) {
        // Filtro barato antes do JSON: as linhas de request (enormes) não interessam.
        let relevant = line.contains("\"type\":\"user\"")
            || line.contains("\"type\":\"assistant\"")
            || line.contains("\"type\":\"system\"");
        let has_uuid = line.contains("\"uuid\":");
        if !has_uuid {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(uuid) = v.get("uuid").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let parent = ["parentUuid", "logicalParentUuid"]
            .iter()
            .find_map(|k| v.get(*k).and_then(Value::as_str))
            .map(str::to_string);
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let sidechain = v.get("isSidechain").and_then(Value::as_bool) == Some(true);
        let message = relevant && matches!(kind, "user" | "assistant" | "system");
        if message && !sidechain && kind != "system" {
            leaf = Some(uuid.clone());
        }
        if message && !sidechain && kind == "user" {
            collect_results(&v, &mut results);
            let ids = result_ids(&v);
            if let Some(at) = line_time(&v) {
                for id in &ids {
                    finished.insert(id.clone(), at);
                }
            }
            // O `toolUseResult` é da linha; só dá para ligar quando ela responde uma ferramenta.
            if let ([id], Some(diff)) = (ids.as_slice(), patch_diff(&v)) {
                patches.insert(id.clone(), diff);
            }
        }
        nodes.insert(
            uuid,
            Node {
                parent,
                value: message.then_some(v),
            },
        );
    }

    // Caminho da última mensagem até a raiz.
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = leaf;
    while let Some(id) = cur {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(node) = nodes.remove(&id) else {
            break;
        };
        cur = node.parent;
        if let Some(v) = node.value {
            chain.push(v);
        }
    }
    chain.reverse();

    let mut items = Vec::new();
    for v in &chain {
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                let start = items.len();
                assistant_line(v, cwd, &mut items, &mut results);
                // Duração: do horário da resposta que pediu a ferramenta ao do resultado.
                for item in &mut items[start..] {
                    if let Item::Tool(t) = item
                        && let Some(diff) = patches.remove(&t.id)
                    {
                        t.diff = Some(diff);
                    }
                }
                if let Some(at) = line_time(v) {
                    for item in &mut items[start..] {
                        if let Item::Tool(t) = item
                            && let Some(end) = finished.get(&t.id)
                        {
                            t.duration = (*end - at).to_std().ok();
                        }
                    }
                }
            }
            Some("user") => user_line(v, &mut items),
            Some("system")
                if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary") =>
            {
                items.push(Item::Notice {
                    text: "Conversa compactada".into(),
                    detail: None,
                });
            }
            _ => {}
        }
    }
    items
}

fn assistant_line(
    v: &Value,
    cwd: &Path,
    items: &mut Vec<Item>,
    results: &mut HashMap<String, ToolResult>,
) {
    let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    for b in blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = str_field(b, "text").trim();
                if !text.is_empty() {
                    items.push(Item::Assistant { text: text.into() });
                }
            }
            Some("thinking") => {
                let text = str_field(b, "thinking").trim();
                if !text.is_empty() {
                    items.push(Item::Thinking { text: text.into() });
                }
            }
            Some("tool_use") => {
                let id = str_field(b, "id").to_string();
                let name = str_field(b, "name").to_string();
                let input = b.get("input").cloned().unwrap_or(Value::Null);
                items.push(Item::Tool(Box::new(Tool {
                    summary: summarize(&name, &input, cwd),
                    diff: diff_for(&name, &input),
                    input: format_input(&name, &input),
                    result: results.remove(&id),
                    id,
                    name,
                    duration: None,
                })));
            }
            _ => {}
        }
    }
}

/// Transcrição montada linha a linha, na ordem em que chegam do chat ao vivo. As linhas do
/// `stream-json` têm o mesmo formato das do JSONL.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub items: Vec<Item>,
    tools: HashMap<String, usize>,
    /// Quando cada ferramenta foi pedida ao vivo, para medir a duração.
    started: HashMap<String, std::time::Instant>,
    cwd: PathBuf,
}

impl Live {
    pub fn new(items: Vec<Item>, cwd: &Path) -> Self {
        let tools = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| match item {
                Item::Tool(t) => Some((t.id.clone(), i)),
                _ => None,
            })
            .collect();
        Self {
            items,
            tools,
            started: HashMap::new(),
            cwd: cwd.to_path_buf(),
        }
    }

    pub fn push(&mut self, v: &Value) {
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                let start = self.items.len();
                assistant_line(v, &self.cwd, &mut self.items, &mut HashMap::new());
                for (i, item) in self.items.iter().enumerate().skip(start) {
                    if let Item::Tool(t) = item {
                        self.tools.insert(t.id.clone(), i);
                        self.started.insert(t.id.clone(), std::time::Instant::now());
                    }
                }
            }
            Some("user") => {
                let mut results = HashMap::new();
                collect_results(v, &mut results);
                let patch = (results.len() == 1).then(|| patch_diff(v)).flatten();
                for (id, result) in results {
                    if let Some(diff) = &patch
                        && let Some(Item::Tool(t)) =
                            self.tools.get(&id).and_then(|&i| self.items.get_mut(i))
                    {
                        t.diff = Some(diff.clone());
                    }
                    if let Some(Item::Tool(t)) =
                        self.tools.get(&id).and_then(|&i| self.items.get_mut(i))
                    {
                        t.result = Some(result);
                        t.duration = self.started.remove(&id).map(|s| s.elapsed());
                    }
                }
                user_line(v, &mut self.items);
            }
            _ => {}
        }
    }
}

/// Horário da linha do JSONL (`timestamp`, RFC 3339). As linhas do `stream-json` não têm.
fn line_time(v: &Value) -> Option<DateTime<Utc>> {
    let raw = v.get("timestamp").and_then(Value::as_str)?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// IDs das ferramentas respondidas na linha (`tool_result`).
fn result_ids(v: &Value) -> Vec<String> {
    v.pointer("/message/content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                .map(|b| str_field(b, "tool_use_id").to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Guarda os `tool_result` da linha, pelo ID da ferramenta.
fn collect_results(v: &Value, results: &mut HashMap<String, ToolResult>) {
    let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    let tool_results = blocks
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"));
    // O resultado estruturado vale para a linha toda: só serve quando ela tem um resultado só.
    let extra = (tool_results.clone().count() == 1)
        .then(|| v.get("toolUseResult").or_else(|| v.get("tool_use_result")))
        .flatten();
    for b in tool_results {
        let is_error = b.get("is_error").and_then(Value::as_bool) == Some(true);
        let friendly = extra
            .filter(|_| !is_error)
            .and_then(format::interaction_result);
        results.insert(
            str_field(b, "tool_use_id").to_string(),
            ToolResult {
                text: friendly
                    .unwrap_or_else(|| truncate(strip_ansi(&result_text(b.get("content"))))),
                is_error,
                images: result_images(b.get("content")),
            },
        );
    }
}

fn user_line(v: &Value, items: &mut Vec<Item>) {
    if v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isSynthetic").and_then(Value::as_bool) == Some(true)
        || v.get("sourceToolUseID").and_then(Value::as_str).is_some()
    {
        return;
    }
    if v.get("isCompactSummary").and_then(Value::as_bool) == Some(true) {
        let detail = v
            .pointer("/message/content")
            .and_then(Value::as_str)
            .map(str::to_string);
        items.push(Item::Notice {
            text: "Resumo da compactação".into(),
            detail,
        });
        return;
    }
    let Some(content) = v.pointer("/message/content") else {
        return;
    };
    let mut texts = Vec::new();
    let mut images = Vec::new();
    match content {
        Value::String(s) => texts.push(s.as_str()),
        Value::Array(blocks) => {
            for b in blocks {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => texts.push(str_field(b, "text")),
                    // Decodificar o base64 aqui (thread de leitura) poupa a UI.
                    Some("image") => images.extend(image_block(b)),
                    _ => {}
                }
            }
        }
        _ => {}
    }

    let mut shown = Vec::new();
    for text in texts {
        match classify_user_text(text) {
            UserText::Show(t) => shown.push(t),
            UserText::Notice(text, detail) => items.push(Item::Notice { text, detail }),
            UserText::Hide => {}
        }
    }
    if !shown.is_empty() || !images.is_empty() {
        items.push(Item::User {
            text: shown.join("\n\n"),
            images,
        });
    }
}

/// Bloco de imagem em formato Anthropic (`source.type == "base64"`) ou MCP (`data` + `mimeType`).
pub(crate) fn image_block(b: &Value) -> Option<Attachment> {
    if let Some(source) = b.get("source")
        && source.get("type").and_then(Value::as_str) == Some("base64")
    {
        return Attachment::from_base64(
            source.get("media_type")?.as_str()?,
            source.get("data")?.as_str()?,
        );
    }
    let data = b.get("data").and_then(Value::as_str)?;
    let mime = b
        .get("mimeType")
        .or_else(|| b.get("mime_type"))
        .or_else(|| b.get("media_type"))
        .and_then(Value::as_str)?;
    Attachment::from_base64(mime, data)
}

/// Extrai imagens de um `content` de `tool_result` (array de blocos).
pub(crate) fn result_images(content: Option<&Value>) -> Vec<Attachment> {
    let Some(blocks) = content.and_then(Value::as_array) else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(image_block)
        .collect()
}

enum UserText {
    Show(String),
    Notice(String, Option<String>),
    Hide,
}

fn classify_user_text(text: &str) -> UserText {
    let t = text.trim();
    if t.is_empty() {
        return UserText::Hide;
    }
    if t.starts_with("[Request interrupted by user") {
        return UserText::Notice("Interrompido".into(), None);
    }
    if t.starts_with("<command-name>") || t.starts_with("<command-message>") {
        let name = between(t, "<command-name>", "</command-name>").unwrap_or("");
        let args = between(t, "<command-args>", "</command-args>").unwrap_or("");
        return UserText::Show(format!("{name} {args}").trim().to_string());
    }
    if let Some(out) = between(t, "<local-command-stdout>", "</local-command-stdout>") {
        let out = strip_ansi(out);
        return if out.trim().is_empty() {
            UserText::Hide
        } else {
            UserText::Notice(first_line(&out, 120), Some(out))
        };
    }
    if t.starts_with("<task-notification>") {
        let summary = between(t, "<summary>", "</summary>")
            .unwrap_or("Tarefa em segundo plano terminou")
            .to_string();
        return UserText::Notice(summary, Some(t.to_string()));
    }
    // Contexto injetado pelo IDE, pelo harness ou por uma skill: não é o que o usuário digitou.
    for prefix in [
        "Base directory for this skill:",
        "<skill>",
        "<skill_content>",
        "<ide_opened_file>",
        "<ide_selection>",
        "<system-reminder>",
        "<local-command-caveat>",
    ] {
        if t.starts_with(prefix) {
            return UserText::Hide;
        }
    }
    UserText::Show(t.to_string())
}
