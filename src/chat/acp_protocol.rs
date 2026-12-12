//! Protocolo ACP (Antigravity e OpenCode, JSON-RPC 2.0 por stdio): parser de entrada, construtores de saída
//! e tradução de modos/caminhos. Validado contra a captura real em
//! `tests/fixtures/acp/captura.ndjson`.

use serde_json::{Value, json};

use super::attachment::Attachment;
use crate::sources::commands::{CommandKind, SlashCommand, dedupe_commands};

/// Mensagem JSON-RPC recebida do stdout do servidor ACP.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Response {
        id: Value,
        result: Option<Value>,
        error: Option<RpcError>,
    },
    PermissionRequest(PermissionRequest),
    /// `elicitation/create` (pergunta em formulário do OpenCode): `params` como chegou.
    Elicitation {
        id: Value,
        params: Value,
    },
    Update(Update),
    /// Pedido JSON-RPC do servidor que o Prumo não implementa (ex.: fs/terminal).
    UnsupportedRequest {
        id: Value,
        method: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// No `agy` chega como string (`"1"`), mas JSON-RPC permite número.
    pub rpc_id: Value,
    pub tool_call: ToolCall,
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once`, `reject_always`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpDiff {
    pub path: String,
    pub old_text: String,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub args: Value,
    pub raw_output: Option<Value>,
    pub diff: Option<AcpDiff>,
    pub text_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigOption {
    pub id: String,
    pub current_value: String,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    UserChunk(String),
    /// Imagem de uma mensagem do usuário, já decodificada. Formato do schema ACP; o `agy` atual
    /// não manda no `session/load` (só o texto, ver `tests/fixtures/acp/imagem.ndjson`).
    UserImage(Attachment),
    ThoughtChunk(String),
    AgentChunk(String),
    ToolCall(ToolCall),
    ToolUpdated(ToolCall),
    Usage {
        used: u64,
        size: u64,
        cost_usd: Option<f64>,
    },
    OpenCode(Value),
    Title(String),
    Mode(String),
    ConfigOptions(Vec<ConfigOption>),
    AvailableCommands(Vec<SlashCommand>),
}

/// Faz o parse de uma linha JSON-RPC vinda do `agy acp`.
pub fn parse(line: &str) -> Option<Message> {
    let v: Value = serde_json::from_str(line).ok()?;
    let method = v.get("method").and_then(Value::as_str);
    let id = v.get("id").cloned();

    match (method, id) {
        // Resposta a um pedido nosso.
        (None, Some(id)) => {
            let error = v.get("error").map(|e| RpcError {
                code: e.get("code").and_then(Value::as_i64).unwrap_or(-1),
                message: e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("erro desconhecido")
                    .to_string(),
            });
            let result = v.get("result").cloned();
            Some(Message::Response { id, result, error })
        }
        // Pedido do servidor para o cliente.
        (Some("session/request_permission"), Some(rpc_id)) => {
            let params = v.get("params")?;
            let tool_call = parse_tool_call(params.get("toolCall")?)?;
            let options = params
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|o| {
                            let mut name = o
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            if let Some(warn) = o
                                .get("_meta")
                                .and_then(|m| m.get("agy.security.warning"))
                                .and_then(Value::as_str)
                                .filter(|w| !w.trim().is_empty())
                            {
                                name = format!("{name} ({})", warn.trim());
                            }
                            Some(PermissionOption {
                                option_id: o.get("optionId")?.as_str()?.to_string(),
                                name,
                                kind: o
                                    .get("kind")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Message::PermissionRequest(PermissionRequest {
                rpc_id,
                tool_call,
                options,
            }))
        }
        (Some("elicitation/create"), Some(id)) => Some(Message::Elicitation {
            id,
            params: v.get("params").cloned().unwrap_or(Value::Null),
        }),
        (Some(other), Some(id)) => Some(Message::UnsupportedRequest {
            id,
            method: other.to_string(),
        }),
        // Notificação do servidor.
        (Some("session/update"), None) => {
            let upd = v.pointer("/params/update")?;
            let meta = &upd["_meta"];
            if meta.get("opencode/child-session").is_some()
                || meta.get("opencode/retry").is_some()
                || meta.get("opencode/compaction").is_some()
                || matches!(
                    upd["sessionUpdate"].as_str(),
                    Some("compaction_update" | "compaction_summary_chunk")
                )
            {
                return Some(Message::Update(Update::OpenCode(upd.clone())));
            }
            parse_update(upd).map(Message::Update)
        }
        _ => None,
    }
}

pub(super) fn parse_update(u: &Value) -> Option<Update> {
    match u.get("sessionUpdate")?.as_str()? {
        // O parse roda na thread de leitura: decodificar o base64 aqui poupa a UI.
        "user_message_chunk"
            if u.pointer("/content/type").and_then(Value::as_str) == Some("image") =>
        {
            let c = u.get("content")?;
            Attachment::from_base64(c.get("mimeType")?.as_str()?, c.get("data")?.as_str()?)
                .map(Update::UserImage)
        }
        "user_message_chunk" => Some(Update::UserChunk(chunk_text(u)?)),
        "agent_thought_chunk" => Some(Update::ThoughtChunk(chunk_text(u)?)),
        "agent_message_chunk" => Some(Update::AgentChunk(chunk_text(u)?)),
        "tool_call" => parse_tool_call(u).map(Update::ToolCall),
        "tool_call_update" => parse_tool_call(u).map(Update::ToolUpdated),
        "usage_update" => Some(Update::Usage {
            used: u.get("used")?.as_u64()?,
            size: u.get("size")?.as_u64()?,
            cost_usd: u["cost"]["amount"]
                .as_f64()
                .filter(|v| *v >= 0. && u["cost"]["currency"] == "USD"),
        }),
        "session_info_update" => u
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .map(|t| Update::Title(t.to_string())),
        "current_mode_update" => u
            .get("currentModeId")
            .and_then(Value::as_str)
            .map(|m| Update::Mode(m.to_string())),
        "config_option_update" => Some(Update::ConfigOptions(parse_config_options(
            u.get("configOptions")?,
        ))),
        "available_commands_update" => Some(Update::AvailableCommands(parse_available_commands(
            u.get("availableCommands")?,
        ))),
        _ => None,
    }
}

fn chunk_text(u: &Value) -> Option<String> {
    u.pointer("/content/text")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn parse_tool_call(u: &Value) -> Option<ToolCall> {
    let str_field = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let id = str_field("toolCallId");
    if id.is_empty() {
        return None;
    }
    let args = u
        .get("args")
        .or_else(|| u.get("rawInput"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut diff = None;
    let mut text_parts = Vec::new();
    if let Some(items) = u.get("content").and_then(Value::as_array) {
        for c in items {
            match c.get("type").and_then(Value::as_str) {
                Some("diff") => {
                    let path = c
                        .get("path")
                        .and_then(Value::as_str)
                        .map(normalize_path)
                        .unwrap_or_default();
                    let old_text = c
                        .get("oldText")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let new_text = c
                        .get("newText")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    diff = Some(AcpDiff {
                        path,
                        old_text,
                        new_text,
                    });
                }
                Some("content") => {
                    if let Some(t) = c.pointer("/content/text").and_then(Value::as_str)
                        && !t.is_empty()
                    {
                        text_parts.push(t.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let text_output = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join("\n"))
    };
    Some(ToolCall {
        id,
        name: str_field("name"),
        title: str_field("title"),
        kind: str_field("kind"),
        status: str_field("status"),
        args,
        raw_output: u.get("rawOutput").cloned(),
        diff,
        text_output,
    })
}

/// Extrai `configOptions` de `session/new`, `session/load`, `set_config_option` ou update.
pub fn parse_config_options(v: &Value) -> Vec<ConfigOption> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let id = o.get("id")?.as_str()?.to_string();
            let current_value = o
                .get("currentValue")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let options = o
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .flat_map(|opt| {
                            opt["options"]
                                .as_array()
                                .map(Vec::as_slice)
                                .unwrap_or_else(|| std::slice::from_ref(opt))
                        })
                        .filter_map(|opt| {
                            let val = opt.get("value")?.as_str()?.to_string();
                            let name = opt
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(&val)
                                .to_string();
                            Some((val, name))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ConfigOption {
                id,
                current_value,
                options,
            })
        })
        .collect()
}

/// Extrai `availableCommands` de `available_commands_update`.
pub fn parse_available_commands(v: &Value) -> Vec<SlashCommand> {
    const BUILTINS: [&str; 10] = [
        "goal", "compact", "schedule", "browser", "plan", "grill-me", "teamwork", "learn", "boost",
        "swarm",
    ];
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let parsed: Vec<SlashCommand> = arr
        .iter()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let description = c
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let argument_hint = c
                .pointer("/input/hint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let kind = if BUILTINS.iter().any(|b| b.eq_ignore_ascii_case(name)) {
                CommandKind::Builtin
            } else {
                CommandKind::Skill
            };
            Some(SlashCommand {
                name: name.to_string(),
                description,
                argument_hint,
                aliases: Vec::new(),
                kind,
            })
        })
        .collect();
    dedupe_commands(parsed)
}

/// Normaliza caminhos estilo URI que o `agy` emite (`/C:/Users/...` → `C:\Users\...`).
pub fn normalize_path(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        path[1..].replace('/', "\\")
    } else {
        path.to_string()
    }
}

/// Traduz o modo canônico do Prumo para o `modeId` do ACP.
/// `bypassPermissions` usa flag de processo (`--dangerously-skip-permissions`) com modo `default`.
pub fn to_acp_mode(prumo_mode: &str) -> &'static str {
    match prumo_mode {
        "acceptEdits" => "accept-edits",
        "plan" => "plan",
        _ => "default",
    }
}

/// Traduz o `modeId` do ACP para o modo canônico do Prumo.
pub fn from_acp_mode(acp_mode: &str) -> &'static str {
    match acp_mode {
        "accept-edits" => "acceptEdits",
        "plan" => "plan",
        _ => "default",
    }
}

// --- Construtores de mensagens de saída ---

pub fn request(id: u64, method: &str, params: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
    .to_string()
}

pub fn notify(method: &str, params: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    })
    .to_string()
}

/// Parâmetros do `session/prompt`: imagens antes do texto, como no Claude. Mensagem só com
/// imagem vai sem o bloco de texto.
pub fn prompt_params(session_id: &str, text: &str, images: &[Attachment]) -> Value {
    let mut prompt: Vec<Value> = images
        .iter()
        .map(|img| json!({ "type": "image", "mimeType": img.mime, "data": img.base64() }))
        .collect();
    if !text.is_empty() || images.is_empty() {
        prompt.push(json!({ "type": "text", "text": text }));
    }
    json!({ "sessionId": session_id, "prompt": prompt })
}

/// Contexto já fornecido pelo cliente. Nunca abre o arquivo apontado pela URI.
#[derive(Clone)]
pub struct TextResource {
    pub uri: String,
    pub mime: String,
    pub text: String,
}

pub fn prompt_with_resources(
    session: &str,
    text: &str,
    images: &[Attachment],
    resources: Vec<TextResource>,
) -> Value {
    let mut params = prompt_params(session, text, images);
    if let Some(blocks) = params["prompt"].as_array_mut() {
        if text.is_empty() && images.is_empty() && !resources.is_empty() {
            blocks.clear();
        }
        blocks.extend(resources.into_iter().map(
            |r| json!({"type":"resource","resource":{"uri":r.uri,"mimeType":r.mime,"text":r.text}}),
        ));
    }
    params
}

pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        },
        "clientInfo": {
            "name": "prumo",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

pub fn permission_selected(rpc_id: &Value, option_id: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        }
    })
    .to_string()
}

pub fn permission_cancelled(rpc_id: &Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "outcome": {
                "outcome": "cancelled",
            }
        }
    })
    .to_string()
}

/// Resposta a `elicitation/create`: `accept` (com `content`), `decline` ou `cancel`.
pub fn elicitation_result(rpc_id: &Value, action: &str, content: Option<Value>) -> String {
    let mut result = json!({ "action": action });
    if let Some(content) = content {
        result["content"] = content;
    }
    json!({ "jsonrpc": "2.0", "id": rpc_id, "result": result }).to_string()
}

pub fn method_not_found(rpc_id: &Value, method: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "error": {
            "code": -32601,
            "message": format!("não suportado: {method}"),
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captura() -> Vec<Message> {
        include_str!("../../tests/fixtures/acp/captura.ndjson")
            .lines()
            .filter_map(parse)
            .collect()
    }

    #[test]
    fn le_a_captura_real_do_acp() {
        let msgs = captura();
        assert!(
            msgs.len() > 80,
            "esperava dezenas de eventos, veio {}",
            msgs.len()
        );

        // Handshake initialize + session/new com configOptions (8 modelos e 4 thought_levels).
        let session_new = msgs
            .iter()
            .find_map(|m| match m {
                Message::Response {
                    result: Some(r), ..
                } if r.get("sessionId").is_some() => Some(r),
                _ => None,
            })
            .expect("resposta de session/new");
        let opts = parse_config_options(&session_new["configOptions"]);
        let models = opts.iter().find(|o| o.id == "model").expect("config model");
        let thoughts = opts
            .iter()
            .find(|o| o.id == "thought_level")
            .expect("config thought_level");
        assert_eq!(models.options.len(), 8);
        assert_eq!(thoughts.options.len(), 4);

        // 3 pedidos de aprovação: comando permitir, comando negar, edição.
        let perms: Vec<_> = msgs
            .iter()
            .filter_map(|m| match m {
                Message::PermissionRequest(p) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(perms.len(), 3);
        assert_eq!(perms[0].rpc_id, json!("1"));
        assert_eq!(perms[0].tool_call.name, "run_command");
        assert_eq!(perms[0].options.len(), 2);
        assert_eq!(perms[2].tool_call.name, "write_file");
        assert!(perms[2].tool_call.diff.is_some());

        // Cancelamento (`stopReason: "cancelled"`).
        let cancelled = msgs.iter().any(|m| match m {
            Message::Response {
                result: Some(r), ..
            } => r.get("stopReason").and_then(Value::as_str) == Some("cancelled"),
            _ => false,
        });
        assert!(cancelled, "faltou stopReason=cancelled");

        // Diff de edição com oldText e newText.
        let edit_diff = msgs.iter().find_map(|m| match m {
            Message::Update(Update::ToolUpdated(tc)) => tc
                .diff
                .as_ref()
                .filter(|d| !d.old_text.is_empty() && !d.new_text.is_empty()),
            _ => None,
        });
        let edit_diff = edit_diff.expect("diff com oldText e newText");
        assert_eq!(edit_diff.old_text, "oi");
        assert_eq!(edit_diff.new_text, "oi de novo");
        assert!(
            edit_diff.path.starts_with("C:\\"),
            "caminho normalizado: {}",
            edit_diff.path
        );

        // Negação (`status: "failed"` com rawOutput em string).
        let failed = msgs.iter().any(|m| match m {
            Message::Update(Update::ToolUpdated(tc)) => {
                tc.status == "failed" && tc.raw_output.as_ref().is_some_and(Value::is_string)
            }
            _ => false,
        });
        assert!(failed, "faltou tool_call_update failed");

        // Título, uso de contexto, modo e raciocínio.
        assert!(msgs.iter().any(
            |m| matches!(m, Message::Update(Update::Title(t)) if t == "Criar Arquivo Ola.txt")
        ));
        assert!(msgs
            .iter()
            .any(|m| matches!(m, Message::Update(Update::Usage { used, size, .. }) if *used > 0 && *size == 1_048_576)));
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Update(Update::Mode(mode)) if mode == "plan"))
        );
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Update(Update::ThoughtChunk(t)) if !t.is_empty()))
        );
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Update(Update::UserChunk(t)) if !t.is_empty()))
        );

        // Lista de comandos e skills enviada em available_commands_update (sem duplicatas).
        let cmds = msgs
            .iter()
            .find_map(|m| match m {
                Message::Update(Update::AvailableCommands(c)) => Some(c),
                _ => None,
            })
            .expect("available_commands_update");
        assert!(cmds.iter().any(|c| c.name == "plan"));
        assert!(cmds.iter().any(|c| c.name == "compact"));
        assert!(cmds.iter().any(|c| c.name == "agy-customizations"));
        assert_eq!(
            cmds.iter().filter(|c| c.name == "grill-me").count(),
            1,
            "duplicatas devem ser removidas"
        );
    }

    #[test]
    fn normaliza_caminhos_windows_e_modos() {
        assert_eq!(
            normalize_path("/C:/Users/usuario/ola.txt"),
            "C:\\Users\\usuario\\ola.txt"
        );
        assert_eq!(
            normalize_path("C:\\Users\\usuario\\ola.txt"),
            "C:\\Users\\usuario\\ola.txt"
        );
        assert_eq!(to_acp_mode("acceptEdits"), "accept-edits");
        assert_eq!(from_acp_mode("accept-edits"), "acceptEdits");
        assert_eq!(to_acp_mode("bypassPermissions"), "default");
    }

    #[test]
    fn prompt_com_imagem_e_imagem_no_historico() {
        // PNG 1x1 vermelho.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let img = Attachment::from_base64("image/png", png).unwrap();
        let p = prompt_params("s1", "o que é?", std::slice::from_ref(&img));
        assert_eq!(p["prompt"][0]["type"], "image");
        assert_eq!(p["prompt"][0]["mimeType"], "image/png");
        assert_eq!(p["prompt"][0]["data"], png);
        assert_eq!(p["prompt"][1]["text"], "o que é?");
        // Só imagem: sem bloco de texto vazio. Só texto: igual ao de sempre.
        assert_eq!(
            prompt_params("s1", "", std::slice::from_ref(&img))["prompt"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            prompt_params("s1", "oi", &[])["prompt"],
            json!([{"type": "text", "text": "oi"}])
        );

        let line = format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"image","mimeType":"image/png","data":"{png}"}}}}}}}}"#
        );
        match parse(&line) {
            Some(Message::Update(Update::UserImage(got))) => assert_eq!(got, img),
            other => panic!("{other:?}"),
        }
    }

    /// Captura real (`scripts/acp_captura.py imagem`): o `agy` aceita o prompt com imagem e
    /// responde sobre ela, mas o `session/load` devolve só o texto da mensagem, sem a imagem.
    #[test]
    fn imagem_na_captura_real_do_acp() {
        let fixture = include_str!("../../tests/fixtures/acp/imagem.ndjson");
        let mut lines = fixture.lines();
        let sent: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        let params = &sent["params"];
        let block = &params["prompt"][0];
        let img = Attachment::from_base64(
            block["mimeType"].as_str().unwrap(),
            block["data"].as_str().unwrap(),
        )
        .unwrap();
        let text = params["prompt"][1]["text"].as_str().unwrap();
        let ours = prompt_params(params["sessionId"].as_str().unwrap(), text, &[img]);
        assert_eq!(&ours, params);

        let msgs: Vec<Message> = lines.filter_map(parse).collect();
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Update(Update::AgentChunk(t)) if t == "Vermelho"))
        );
        assert!(
            msgs.iter()
                .any(|m| matches!(m, Message::Update(Update::UserChunk(t)) if t == text))
        );
        assert!(
            !msgs
                .iter()
                .any(|m| matches!(m, Message::Update(Update::UserImage(_)))),
            "o session/load do agy não repete a imagem"
        );
    }
}
