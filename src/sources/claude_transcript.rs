//! Transcrição de uma sessão do Claude Code, lida do JSONL para mostrar no painel principal.
//!
//! O arquivo é uma árvore: cada linha aponta para a anterior por `parentUuid` (e, depois de uma
//! compactação, por `logicalParentUuid`). Voltar uma mensagem ("rewind") cria um ramo novo, então
//! a transcrição é o caminho da última mensagem até a raiz, não a ordem das linhas.
//!
//! Cada linha `assistant` traz um bloco só (texto, raciocínio ou ferramenta). Os resultados das
//! ferramentas chegam em linhas `user` com `tool_result` e são ligados à ferramenta pelo ID, não
//! pela árvore: em chamadas paralelas, cada resultado sai num galho próprio, fora do caminho.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::chat::attachment::Attachment;

/// Resultados de ferramenta maiores que isso são cortados na tela.
const MAX_RESULT_CHARS: usize = 20_000;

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
    for b in blocks {
        if b.get("type").and_then(Value::as_str) == Some("tool_result") {
            results.insert(
                str_field(b, "tool_use_id").to_string(),
                ToolResult {
                    text: truncate(strip_ansi(&result_text(b.get("content")))),
                    is_error: b.get("is_error").and_then(Value::as_bool) == Some(true),
                },
            );
        }
    }
}

fn user_line(v: &Value, items: &mut Vec<Item>) {
    if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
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

/// Bloco `{"type":"image","source":{"type":"base64","media_type":...,"data":...}}`.
fn image_block(b: &Value) -> Option<Attachment> {
    let source = b.get("source")?;
    if source.get("type").and_then(Value::as_str) != Some("base64") {
        return None;
    }
    Attachment::from_base64(
        source.get("media_type")?.as_str()?,
        source.get("data")?.as_str()?,
    )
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
    // Contexto injetado pelo IDE ou pelo harness: não é o que o usuário digitou.
    for tag in [
        "<ide_opened_file>",
        "<ide_selection>",
        "<system-reminder>",
        "<local-command-caveat>",
    ] {
        if t.starts_with(tag) {
            return UserText::Hide;
        }
    }
    UserText::Show(t.to_string())
}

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
        "AskUserQuestion" => "Fez uma pergunta".into(),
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
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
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

fn result_text(content: Option<&Value>) -> String {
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

fn truncate(text: String) -> String {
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

fn first_line(text: &str, max: usize) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else if text.trim().lines().nth(1).is_some() {
        format!("{line} …")
    } else {
        line.to_string()
    }
}

fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let s = text.find(start)? + start.len();
    let e = text[s..].find(end)? + s;
    Some(text[s..e].trim())
}

/// Tira as sequências de cor do terminal (`ESC[...m`) da saída de comandos locais.
fn strip_ansi(text: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    const CWD: &str = r"D:\proj";

    fn parse_str(s: &str) -> Vec<Item> {
        parse(s.as_bytes(), Path::new(CWD))
    }

    #[test]
    fn mensagens_ferramentas_e_resultados() {
        let jsonl = concat!(
            r#"{"type":"queue-operation","content":"oi"}"#,
            "\n",
            r#"{"uuid":"u1","parentUuid":null,"isSidechain":false,"type":"user","message":{"role":"user","content":"conserta o login"}}"#,
            "\n",
            r#"{"uuid":"a","parentUuid":"u1","type":"attachment"}"#,
            "\n",
            r#"{"uuid":"a1","parentUuid":"a","isSidechain":false,"type":"assistant","message":{"content":[{"type":"thinking","thinking":"vou ler"}]}}"#,
            "\n",
            r#"{"uuid":"a2","parentUuid":"a1","isSidechain":false,"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"D:\\proj\\src\\app.rs","old_string":"a\nb\n","new_string":"a\nc\n"}}]}}"#,
            "\n",
            r#"{"uuid":"u2","parentUuid":"a2","isSidechain":false,"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
            "\n",
            r#"{"uuid":"a3","parentUuid":"u2","isSidechain":false,"type":"assistant","message":{"content":[{"type":"text","text":"Pronto, **corrigido**."}]}}"#,
            "\n",
        );
        let items = parse_str(jsonl);
        assert_eq!(items.len(), 4, "{items:#?}");
        assert_eq!(
            items[0],
            Item::User {
                text: "conserta o login".into(),
                images: Vec::new()
            }
        );
        assert!(matches!(&items[1], Item::Thinking { text } if text == "vou ler"));
        let Item::Tool(tool) = &items[2] else {
            panic!("{:?}", items[2]);
        };
        assert_eq!(tool.summary, "Editou `src/app.rs`");
        assert_eq!(tool.result.as_ref().unwrap().text, "ok");
        let kinds: Vec<_> = tool.diff.as_ref().unwrap().iter().map(|d| d.kind).collect();
        assert_eq!(
            kinds,
            [DiffKind::Same, DiffKind::Removed, DiffKind::Added],
            "{:?}",
            tool.diff
        );
        assert!(matches!(&items[3], Item::Assistant { text } if text == "Pronto, **corrigido**."));
    }

    #[test]
    fn diff_com_numeros_de_linha_pelo_structured_patch() {
        let jsonl = concat!(
            r#"{"uuid":"a1","parentUuid":null,"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"C:/p/a.rs","old_string":"b","new_string":"B"}}]}}"#,
            "\n",
            r#"{"uuid":"u1","parentUuid":"a1","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"toolUseResult":{"filePath":"C:/p/a.rs","structuredPatch":[{"oldStart":10,"oldLines":3,"newStart":10,"newLines":3,"lines":[" a","-b","+B"," c"]}]}}"#,
            "\n",
        );
        let items = parse(jsonl.as_bytes(), Path::new("C:/p"));
        let Some(Item::Tool(t)) = items.first() else {
            panic!("sem ferramenta");
        };
        let lines: Vec<_> = t
            .diff
            .as_ref()
            .unwrap()
            .iter()
            .map(|l| (l.kind, l.text.as_str(), l.line))
            .collect();
        assert_eq!(
            lines,
            vec![
                (DiffKind::Same, "a", Some(10)),
                (DiffKind::Removed, "b", Some(11)),
                (DiffKind::Added, "B", Some(11)),
                (DiffKind::Same, "c", Some(12)),
            ]
        );
    }

    #[test]
    fn duracao_da_ferramenta_pelos_horarios() {
        let jsonl = concat!(
            r#"{"uuid":"u1","parentUuid":null,"type":"user","timestamp":"2026-12-02T10:00:00.000Z","message":{"content":"roda"}}"#,
            "\n",
            r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","timestamp":"2026-12-02T10:00:01.500Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}}"#,
            "\n",
            r#"{"uuid":"u2","parentUuid":"a1","type":"user","timestamp":"2026-12-02T10:00:13.700Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
            "\n",
            r#"{"uuid":"a2","parentUuid":"u2","type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}}"#,
            "\n",
        );
        let items = parse(jsonl.as_bytes(), Path::new("C:/p"));
        let tools: Vec<_> = items
            .iter()
            .filter_map(|i| match i {
                Item::Tool(t) => Some(t.duration),
                _ => None,
            })
            .collect();
        assert_eq!(
            tools,
            vec![Some(std::time::Duration::from_millis(12_200)), None]
        );
    }

    #[test]
    fn resultados_de_chamadas_paralelas_ficam_fora_do_caminho() {
        let jsonl = concat!(
            r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"lê os dois"}}"#,
            "
",
            r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}]}}"#,
            "
",
            r#"{"uuid":"a2","parentUuid":"a1","type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"b"}}]}}"#,
            "
",
            r#"{"uuid":"r1","parentUuid":"a1","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"A"}]}}"#,
            "
",
            r#"{"uuid":"r2","parentUuid":"a2","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"B"}],"is_error":true}]}}"#,
            "
",
            r#"{"uuid":"a3","parentUuid":"r2","type":"assistant","message":{"content":[{"type":"text","text":"feito"}]}}"#,
            "
",
        );
        let items = parse_str(jsonl);
        let results: Vec<_> = items
            .iter()
            .filter_map(|i| match i {
                Item::Tool(t) => t.result.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(
            results,
            [
                ToolResult {
                    text: "A".into(),
                    is_error: false
                },
                ToolResult {
                    text: "B".into(),
                    is_error: true
                }
            ]
        );
        assert_eq!(items.len(), 4, "{items:#?}");
    }

    #[test]
    fn segue_o_ramo_mais_recente_depois_de_voltar_uma_mensagem() {
        let jsonl = concat!(
            r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"primeira"}}"#,
            "\n",
            r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","message":{"content":[{"type":"text","text":"ramo velho"}]}}"#,
            "\n",
            r#"{"uuid":"u2","parentUuid":"u1","type":"user","message":{"content":"editada"}}"#,
            "\n",
            r#"{"uuid":"a2","parentUuid":"u2","type":"assistant","message":{"content":[{"type":"text","text":"ramo novo"}]}}"#,
            "\n",
        );
        let texts: Vec<String> = parse_str(jsonl)
            .into_iter()
            .map(|i| match i {
                Item::User { text, .. } | Item::Assistant { text } => text,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["primeira", "editada", "ramo novo"]);
    }

    #[test]
    fn compactacao_liga_pelo_pai_logico_e_vira_aviso() {
        let jsonl = concat!(
            r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"antes"}}"#,
            "\n",
            r#"{"uuid":"s1","parentUuid":null,"logicalParentUuid":"u1","type":"system","subtype":"compact_boundary"}"#,
            "\n",
            r#"{"uuid":"u2","parentUuid":"s1","type":"user","isCompactSummary":true,"message":{"content":"resumo"}}"#,
            "\n",
            r#"{"uuid":"u3","parentUuid":"u2","type":"user","message":{"content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"}}"#,
            "\n",
            r#"{"uuid":"u4","parentUuid":"u3","type":"user","message":{"content":"<local-command-stdout>\u001b[2mCompacted\u001b[22m</local-command-stdout>"}}"#,
            "\n",
            r#"{"uuid":"u5","parentUuid":"u4","type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
            "\n",
        );
        let items = parse_str(jsonl);
        assert_eq!(items.len(), 6, "{items:#?}");
        assert!(matches!(&items[0], Item::User { text, .. } if text == "antes"));
        assert!(matches!(&items[1], Item::Notice { text, .. } if text == "Conversa compactada"));
        assert!(
            matches!(&items[2], Item::Notice { text, detail: Some(d) } if text == "Resumo da compactação" && d == "resumo")
        );
        assert!(matches!(&items[3], Item::User { text, .. } if text == "/compact"));
        assert!(matches!(&items[4], Item::Notice { text, .. } if text == "Compacted"));
        assert!(matches!(&items[5], Item::Notice { text, .. } if text == "Interrompido"));
    }

    #[test]
    fn esconde_meta_contexto_do_ide_e_subagentes() {
        let jsonl = concat!(
            r#"{"uuid":"u1","parentUuid":null,"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x</local-command-caveat>"}}"#,
            "\n",
            r#"{"uuid":"u2","parentUuid":"u1","type":"user","message":{"content":[{"type":"text","text":"<ide_opened_file>a.rs</ide_opened_file>"},{"type":"text","text":"olha isso"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}}]}}"#,
            "\n",
            r#"{"uuid":"x","parentUuid":"u2","isSidechain":true,"type":"assistant","message":{"content":[{"type":"text","text":"do subagente"}]}}"#,
            "\n",
        );
        let items = parse_str(jsonl);
        assert_eq!(items.len(), 1, "{items:?}");
        let Item::User { text, images } = &items[0] else {
            panic!("{items:?}");
        };
        assert_eq!(text, "olha isso");
        assert_eq!(images.len(), 1);
        assert_eq!((images[0].width, images[0].height), (1, 1));
    }

    #[test]
    fn ao_vivo_liga_resultado_a_ferramenta_e_marca_interrupcao() {
        let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
        let mut live = Live::new(
            vec![Item::User {
                text: "oi".into(),
                images: Vec::new(),
            }],
            Path::new(CWD),
        );
        live.push(&v(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"D:\\proj\\a.txt","content":"x"}}]}}"#));
        live.push(&v(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#));
        live.push(&v(r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#));
        assert_eq!(live.items.len(), 3, "{:#?}", live.items);
        let Item::Tool(tool) = &live.items[1] else {
            panic!("{:?}", live.items[1]);
        };
        assert_eq!(tool.summary, "Escreveu `a.txt`");
        assert_eq!(tool.result.as_ref().unwrap().text, "ok");
        assert!(matches!(&live.items[2], Item::Notice { text, .. } if text == "Interrompido"));
    }

    #[test]
    fn resumos_das_ferramentas() {
        let cwd = Path::new(CWD);
        let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
        assert_eq!(
            summarize("Bash", &v(r#"{"command":"cargo test\ncargo fmt"}"#), cwd),
            "Rodou `cargo test …`"
        );
        assert_eq!(
            summarize("Read", &v(r#"{"file_path":"C:\\fora\\x.rs"}"#), cwd),
            r"Leu `C:\fora\x.rs`"
        );
        assert_eq!(
            summarize("mcp__supabase__execute_sql", &v("{}"), cwd),
            "supabase · execute_sql"
        );
        assert_eq!(
            summarize("Agent", &v(r#"{"description":"Revisar o diff"}"#), cwd),
            "Subagente: Revisar o diff"
        );
    }

    /// Lê todas as sessões desta máquina e mostra contagens e tempos:
    /// `cargo test transcricoes_reais --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn transcricoes_reais() {
        let dir = crate::sources::claude_sessions::claude_dir()
            .unwrap()
            .join("projects");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .collect();
        files
            .sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
        for path in files.iter().take(8) {
            let start = std::time::Instant::now();
            let items = load(path, Path::new("")).unwrap();
            let tools = items.iter().filter(|i| matches!(i, Item::Tool(_))).count();
            let sem_resultado = items
                .iter()
                .filter(|i| matches!(i, Item::Tool(t) if t.result.is_none()))
                .count();
            println!(
                "{:>7.1} MB  {:>5} itens  {:>4} ferramentas ({} sem resultado)  {:?}",
                std::fs::metadata(path).unwrap().len() as f64 / 1e6,
                items.len(),
                tools,
                sem_resultado,
                start.elapsed()
            );
        }
        let vazias = files
            .iter()
            .filter(|p| load(p, Path::new("")).unwrap().is_empty())
            .count();
        println!("{} sessões, {vazias} sem itens", files.len());
    }
}
