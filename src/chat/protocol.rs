//! Protocolo `stream-json` do `claude -p`: eventos que chegam pelo stdout e mensagens que vão
//! pelo stdin. Capturado com o haiku em `tests/fixtures/stream/captura.ndjson`.
//!
//! - Aprovações chegam como `control_request` / `can_use_tool` e são respondidas com
//!   `control_response` (`behavior: allow` com `updatedInput`, ou `deny` com `message`).
//! - Pedidos nossos (`interrupt`, `set_permission_mode`, `set_model`, `get_context_usage`) vão
//!   como `control_request` com um `request_id` nosso.
//! - Com `--include-partial-messages`, o texto chega aos pedaços em `stream_event`
//!   (`text_delta`); a linha `assistant` com o bloco completo vem depois.

use serde_json::{Value, json};

use super::attachment::Attachment;
use super::tasks::{BackgroundTask, TaskKind, TaskStatus};

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Início de cada turno: sessão, modelo e modo em vigor.
    Init {
        session_id: String,
        model: String,
        permission_mode: String,
    },
    /// O modo de permissão mudou (por pedido nosso ou por "Permitir sempre").
    PermissionMode(String),
    /// Estado ao vivo da sessão (`idle`, `running`, `requires_action`).
    SessionState(String),
    /// `/clear` trocou o ID da conversa.
    ConversationReset(String),
    /// O CLI avisou que não conseguiu gravar a transcrição em disco (ex.: disco cheio).
    SessionWritesLost,
    /// Atualização de uma tarefa ou subagente em background.
    TaskUpsert(Box<BackgroundTask>),
    /// Snapshot autoritativo das tarefas em background vivas (`background_tasks_changed`).
    TasksSnapshot(Vec<BackgroundTask>),
    /// Começou um bloco de texto da resposta (zera o texto parcial).
    TextStart,
    /// Pedaço de texto da resposta em andamento.
    TextDelta(String),
    /// Linha `assistant` completa (um bloco), no mesmo formato do JSONL.
    Assistant(Value),
    /// Linha `user` (resultado de ferramenta ou aviso de interrupção), no formato do JSONL.
    User(Value),
    Permission(PermissionRequest),
    /// Pedido de elicitação MCP (formulário ou URL OAuth).
    Elicitation(ElicitationRequest),
    /// Resposta a um pedido de controle nosso.
    ControlResponse {
        request_id: String,
        response: Value,
    },
    RateLimit(RateLimit),
    /// Fim do turno.
    Result {
        is_error: bool,
        subtype: String,
        errors: Vec<String>,
        /// Texto final do turno; num erro de conta (`subtype` "success" e `errors` vazio) é ele
        /// que diz o motivo, ex.: "Failed to authenticate: OAuth session expired...".
        result: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool_name: String,
    pub tool_use_id: String,
    pub input: Value,
    pub description: String,
    /// Regras sugeridas pelo Claude Code para "Permitir sempre".
    pub suggestions: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElicitationRequest {
    pub request_id: String,
    pub server_name: String,
    pub message: String,
    pub mode: String,
    pub requested_schema: Value,
    pub url: String,
}

/// Utilização (0 a 1) e reset (segundos Unix) das janelas de cota.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateLimit {
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

pub fn parse(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match v.get("type")?.as_str()? {
        "system" => match v.get("subtype")?.as_str()? {
            "init" => Some(Event::Init {
                session_id: s(&v, "session_id"),
                model: s(&v, "model"),
                permission_mode: s(&v, "permissionMode"),
            }),
            "status" => v
                .get("permissionMode")
                .and_then(Value::as_str)
                .map(|m| Event::PermissionMode(m.to_string())),
            "session_state_changed" => v
                .get("state")
                .and_then(Value::as_str)
                .map(|st| Event::SessionState(st.to_string())),
            "conversation_reset" => v
                .get("new_conversation_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| Event::ConversationReset(id.to_string())),
            "session_writes_lost" => Some(Event::SessionWritesLost),
            "task_started" | "task_progress" | "task_updated" | "task_notification" => {
                parse_task_event(&v).map(|t| Event::TaskUpsert(Box::new(t)))
            }
            "background_tasks_changed" => {
                let list = v
                    .get("tasks")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_task_event).collect())
                    .unwrap_or_default();
                Some(Event::TasksSnapshot(list))
            }
            _ => None,
        },
        "stream_event" => {
            // Só o texto da conversa principal; subagentes têm `parent_tool_use_id`.
            if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
                return None;
            }
            let ev = v.get("event")?;
            match ev.get("type")?.as_str()? {
                "content_block_start"
                    if ev.pointer("/content_block/type").and_then(Value::as_str)
                        == Some("text") =>
                {
                    Some(Event::TextStart)
                }
                "content_block_delta"
                    if ev.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta") =>
                {
                    Some(Event::TextDelta(
                        ev.pointer("/delta/text")?.as_str()?.to_string(),
                    ))
                }
                _ => None,
            }
        }
        "assistant" | "user" => {
            if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
                return None;
            }
            Some(if v["type"] == "assistant" {
                Event::Assistant(v)
            } else {
                Event::User(v)
            })
        }
        "control_request" => {
            let req = v.get("request")?;
            match req.get("subtype")?.as_str()? {
                "can_use_tool" => Some(Event::Permission(PermissionRequest {
                    request_id: s(&v, "request_id"),
                    tool_name: s(req, "tool_name"),
                    tool_use_id: s(req, "tool_use_id"),
                    input: req.get("input").cloned().unwrap_or(Value::Null),
                    description: s(req, "description"),
                    suggestions: req
                        .get("permission_suggestions")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                })),
                "elicitation" | "elicitation/create" => {
                    Some(Event::Elicitation(ElicitationRequest {
                        request_id: s(&v, "request_id"),
                        server_name: req
                            .get("mcp_server_name")
                            .or_else(|| req.get("server_name"))
                            .or_else(|| req.get("serverName"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        message: s(req, "message"),
                        mode: req
                            .get("mode")
                            .and_then(Value::as_str)
                            .unwrap_or("form")
                            .to_string(),
                        requested_schema: req
                            .get("requested_schema")
                            .or_else(|| req.get("requestedSchema"))
                            .cloned()
                            .unwrap_or(Value::Null),
                        url: s(req, "url"),
                    }))
                }
                _ => None,
            }
        }
        "control_response" => {
            let r = v.get("response")?;
            Some(Event::ControlResponse {
                request_id: s(r, "request_id"),
                response: r.get("response").cloned().unwrap_or(Value::Null),
            })
        }
        "rate_limit_event" => {
            let w = v.pointer("/rate_limit_info/unifiedWindows")?;
            let window = |k: &str| {
                let w = w.get(k)?;
                Some((
                    w.get("utilization")?.as_f64()?,
                    w.get("resetsAt")?.as_i64()?,
                ))
            };
            Some(Event::RateLimit(RateLimit {
                five_hour: window("five_hour"),
                seven_day: window("seven_day"),
            }))
        }
        "tool_progress" => parse_tool_progress(&v).map(|t| Event::TaskUpsert(Box::new(t))),
        "result" => Some(Event::Result {
            is_error: v.get("is_error").and_then(Value::as_bool) == Some(true),
            subtype: s(&v, "subtype"),
            errors: v
                .get("errors")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|e| e.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            result: s(&v, "result"),
        }),
        _ => None,
    }
}

/// Mensagem do usuário. Sem imagens, `content` é a string (como sempre foi); com imagens, vira a
/// lista de blocos da API, imagens antes do texto (`tests/fixtures/stream/imagem.ndjson`).
pub fn user_message(text: &str, images: &[Attachment]) -> String {
    let content = if images.is_empty() {
        json!(text)
    } else {
        let mut blocks: Vec<Value> = images
            .iter()
            .map(|img| {
                json!({
                    "type": "image",
                    "source": { "type": "base64", "media_type": img.mime, "data": img.base64() },
                })
            })
            .collect();
        if !text.is_empty() {
            blocks.push(json!({ "type": "text", "text": text }));
        }
        Value::Array(blocks)
    };
    json!({
        "type": "user",
        "message": { "role": "user", "content": content },
        "parent_tool_use_id": null,
        "session_id": "",
        "origin": { "kind": "human" },
    })
    .to_string()
}

pub fn set_model_request(model: Option<&str>) -> Value {
    json!({
        "subtype": "set_model",
        "model": model,
    })
}

pub fn set_effort_request(effort: Option<&str>) -> Value {
    json!({
        "subtype": "apply_flag_settings",
        "settings": { "effortLevel": effort },
    })
}

#[allow(dead_code)]
pub fn mcp_reconnect_request(server_name: &str) -> Value {
    json!({
        "subtype": "mcp_reconnect",
        "serverName": server_name,
    })
}

pub fn interrupt_request(cancel_queued: bool) -> Value {
    json!({
        "subtype": "interrupt",
        "cancel_queued": cancel_queued,
    })
}

pub fn stop_task_request(task_id: &str) -> Value {
    json!({
        "subtype": "stop_task",
        "task_id": task_id,
    })
}

pub fn elicitation_response(request_id: &str, action: &str, content: Option<Value>) -> String {
    let mut response = json!({ "action": action });
    if let Some(c) = content {
        response["content"] = c;
    }
    control_response(request_id, response)
}

fn parse_task_event(v: &Value) -> Option<BackgroundTask> {
    let id = v
        .get("task_id")
        .or_else(|| v.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_string();
    let task_type = v
        .get("task_type")
        .or_else(|| v.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let subagent_type = v
        .get("subagent_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    let kind =
        if task_type.contains("shell") || task_type.contains("bash") || task_type == "local_bash" {
            TaskKind::Shell
        } else if task_type.contains("hook") {
            TaskKind::Hook
        } else {
            TaskKind::Subagent {
                agent_type: subagent_type,
            }
        };
    let description = v
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut task = BackgroundTask::new(id, kind, description);
    task.parent_id = v
        .get("parent_task_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    task.last_tool = v
        .get("last_tool_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    task.summary = v
        .get("summary")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    task.duration_ms = v.get("duration_ms").and_then(Value::as_u64);
    task.tokens = v
        .pointer("/usage/total_tokens")
        .or_else(|| v.pointer("/usage/output_tokens"))
        .and_then(Value::as_u64);
    task.output_file = v
        .get("output_file")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    task.status = match v.get("status").and_then(Value::as_str).unwrap_or("running") {
        "completed" | "done" | "success" => TaskStatus::Done,
        "failed" | "error" => TaskStatus::Failed,
        "stopped" | "cancelled" | "killed" => TaskStatus::Stopped,
        "retrying" => TaskStatus::Retrying,
        _ => TaskStatus::Running,
    };
    task.can_stop = task.status.is_active();
    Some(task)
}

fn parse_tool_progress(v: &Value) -> Option<BackgroundTask> {
    let id = v
        .get("tool_use_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_string();
    let is_hook = id.starts_with("hook-");
    let subagent_type = v
        .get("subagent_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    if !is_hook && subagent_type.is_none() && v.get("subagent_retry").is_none() {
        return None;
    }
    let kind = if is_hook {
        TaskKind::Hook
    } else {
        TaskKind::Subagent {
            agent_type: subagent_type,
        }
    };
    let description = v
        .get("description")
        .or_else(|| v.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut task = BackgroundTask::new(id, kind, description);
    if v.get("subagent_retry").is_some_and(|r| !r.is_null()) {
        task.status = TaskStatus::Retrying;
    }
    task.can_stop = !is_hook;
    Some(task)
}

pub fn control_request(request_id: &str, request: Value) -> String {
    json!({ "type": "control_request", "request_id": request_id, "request": request }).to_string()
}

/// Aprova a ferramenta. `always` aplica as sugestões do Claude Code, mas só nesta conversa:
/// regras que iriam para os arquivos de configuração do projeto ficam na sessão.
pub fn allow(req: &PermissionRequest, always: bool) -> String {
    let mut response = json!({ "behavior": "allow", "updatedInput": req.input });
    if always {
        let rules: Vec<Value> = req
            .suggestions
            .iter()
            .cloned()
            .map(|mut s| {
                if let Some(obj) = s.as_object_mut() {
                    obj.insert("destination".into(), json!("session"));
                }
                s
            })
            .collect();
        response["updatedPermissions"] = Value::Array(rules);
    }
    control_response(&req.request_id, response)
}

pub fn deny(req: &PermissionRequest, reason: &str) -> String {
    let message = if reason.trim().is_empty() {
        "O usuário negou o uso desta ferramenta.".to_string()
    } else {
        format!("O usuário negou o uso desta ferramenta: {}", reason.trim())
    };
    deny_with_message(req, &message)
}

/// Aprova com a entrada trocada (ex.: `AskUserQuestion` com as `answers`).
pub fn allow_with_input(req: &PermissionRequest, input: Value) -> String {
    control_response(
        &req.request_id,
        json!({ "behavior": "allow", "updatedInput": input }),
    )
}

/// Aprova sem mudar a entrada e aplica as regras dadas (ex.: `setMode` ao aprovar um plano).
pub fn allow_with(req: &PermissionRequest, permissions: Value) -> String {
    control_response(
        &req.request_id,
        json!({ "behavior": "allow", "updatedInput": req.input, "updatedPermissions": permissions }),
    )
}

/// Nega com a mensagem exata que o agente vai ler.
pub fn deny_with_message(req: &PermissionRequest, message: &str) -> String {
    control_response(
        &req.request_id,
        json!({ "behavior": "deny", "message": message }),
    )
}

fn control_response(request_id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captura() -> Vec<Event> {
        include_str!("../../tests/fixtures/stream/captura.ndjson")
            .lines()
            .filter_map(parse)
            .collect()
    }

    #[test]
    fn le_a_captura_real() {
        let events = captura();
        let inits = events
            .iter()
            .filter(|e| matches!(e, Event::Init { .. }))
            .count();
        assert!(inits >= 4, "um init por turno: {inits}");
        let Some(Event::Init {
            model,
            permission_mode,
            ..
        }) = events.iter().find(|e| matches!(e, Event::Init { .. }))
        else {
            unreachable!()
        };
        assert_eq!(model, "claude-haiku-5-5");
        assert_eq!(permission_mode, "default");

        let perms: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Permission(p) => Some(p),
                _ => None,
            })
            .collect();
        let names: Vec<_> = perms.iter().map(|p| p.tool_name.as_str()).collect();
        assert_eq!(names, ["Write", "Bash", "Edit"]);
        assert_eq!(perms[1].input["command"], "mkdir pasta-teste");
        assert!(!perms[1].suggestions.is_empty());

        let results: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Result {
                    is_error, subtype, ..
                } => Some((*is_error, subtype.as_str())),
                _ => None,
            })
            .collect();
        assert!(
            results.contains(&(true, "error_during_execution")),
            "{results:?}"
        );
        assert!(results.iter().filter(|r| !r.0).count() >= 3);

        let Some(Event::RateLimit(rl)) = events.iter().find(|e| matches!(e, Event::RateLimit(_)))
        else {
            panic!("sem rate limit");
        };
        assert!(rl.five_hour.is_some() && rl.seven_day.is_some());

        assert!(events.contains(&Event::PermissionMode("acceptEdits".into())));
        let deltas: String = events
            .iter()
            .filter_map(|e| match e {
                Event::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(deltas.contains("pasta-teste"), "{deltas}");
    }

    #[test]
    fn contexto_vem_na_resposta_de_controle() {
        let usage = captura().into_iter().find_map(|e| match e {
            Event::ControlResponse { response, .. } if response.get("maxTokens").is_some() => {
                Some(response)
            }
            _ => None,
        });
        let usage = usage.expect("get_context_usage");
        assert_eq!(usage["maxTokens"], 1_000_000);
        assert!(usage["totalTokens"].as_u64().unwrap() > 0);
    }

    #[test]
    fn permitir_sempre_fica_so_nesta_conversa() {
        let req = PermissionRequest {
            request_id: "r1".into(),
            tool_name: "Bash".into(),
            tool_use_id: "t1".into(),
            input: json!({"command": "mkdir x"}),
            description: String::new(),
            suggestions: vec![json!({
                "type": "addRules",
                "rules": [{"toolName": "Bash", "ruleContent": "mkdir x *"}],
                "behavior": "allow",
                "destination": "localSettings"
            })],
        };
        let v: Value = serde_json::from_str(&allow(&req, true)).unwrap();
        let r = &v["response"]["response"];
        assert_eq!(v["response"]["request_id"], "r1");
        assert_eq!(r["behavior"], "allow");
        assert_eq!(r["updatedInput"]["command"], "mkdir x");
        assert_eq!(r["updatedPermissions"][0]["destination"], "session");

        let v: Value = serde_json::from_str(&allow(&req, false)).unwrap();
        assert!(
            v["response"]["response"]
                .get("updatedPermissions")
                .is_none()
        );

        let v: Value = serde_json::from_str(&deny(&req, "use o PowerShell")).unwrap();
        assert_eq!(v["response"]["response"]["behavior"], "deny");
        assert!(
            v["response"]["response"]["message"]
                .as_str()
                .unwrap()
                .ends_with("use o PowerShell")
        );
    }

    #[test]
    fn mensagem_com_imagem_igual_a_captura_real() {
        let fixture = include_str!("../../tests/fixtures/stream/imagem.ndjson");
        let mut lines = fixture.lines();
        let sent: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        let block = &sent["message"]["content"][0];
        let img = Attachment::from_base64(
            block["source"]["media_type"].as_str().unwrap(),
            block["source"]["data"].as_str().unwrap(),
        )
        .unwrap();
        let text = sent["message"]["content"][1]["text"].as_str().unwrap();
        let ours: Value = serde_json::from_str(&user_message(text, &[img])).unwrap();
        assert_eq!(ours["message"], sent["message"]);

        // O Claude respondeu sobre a imagem e o turno fechou sem erro.
        let events: Vec<Event> = lines.filter_map(parse).collect();
        assert!(events.iter().any(|e| matches!(e, Event::Assistant(v)
            if v.pointer("/message/content/0/text").and_then(Value::as_str) == Some("Vermelho"))));
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Result {
                is_error: false,
                ..
            }
        )));

        // Sem imagem, `content` continua string e traz `origin: human` para o modo `auto`.
        let plain: Value = serde_json::from_str(&user_message("oi", &[])).unwrap();
        assert_eq!(plain["message"]["content"], "oi");
        assert_eq!(plain["origin"]["kind"], "human");
    }

    #[test]
    fn eventos_de_sessao_e_controles_ao_vivo() {
        assert_eq!(
            parse(
                r#"{"type":"system","subtype":"session_state_changed","state":"requires_action"}"#
            ),
            Some(Event::SessionState("requires_action".into()))
        );
        assert_eq!(
            parse(
                r#"{"type":"system","subtype":"conversation_reset","new_conversation_id":"abc-123"}"#
            ),
            Some(Event::ConversationReset("abc-123".into()))
        );
        assert_eq!(
            parse(r#"{"type":"system","subtype":"session_writes_lost"}"#),
            Some(Event::SessionWritesLost)
        );
        assert_eq!(
            set_model_request(Some("sonnet")),
            json!({ "subtype": "set_model", "model": "sonnet" })
        );
        assert_eq!(
            set_effort_request(Some("high")),
            json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": "high" } })
        );
        assert_eq!(
            mcp_reconnect_request("supabase"),
            json!({ "subtype": "mcp_reconnect", "serverName": "supabase" })
        );
        assert_eq!(
            interrupt_request(true),
            json!({ "subtype": "interrupt", "cancel_queued": true })
        );
        assert_eq!(
            stop_task_request("t-1"),
            json!({ "subtype": "stop_task", "task_id": "t-1" })
        );

        let started = parse(
            r#"{"type":"system","subtype":"task_started","task_id":"t-1","parent_task_id":"p-0","task_type":"subagent","subagent_type":"research","description":"Explorar repo"}"#,
        );
        assert!(matches!(
            started,
            Some(Event::TaskUpsert(t))
                if t.id == "t-1" && t.parent_id.as_deref() == Some("p-0") && t.can_stop
        ));

        let snap = parse(
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"t-2","task_type":"local_bash","description":"cargo test","status":"running"}]}"#,
        );
        assert!(matches!(snap, Some(Event::TasksSnapshot(list)) if list.len() == 1));

        let retry = parse(
            r#"{"type":"tool_progress","tool_use_id":"tu-1","subagent_type":"research","description":"Aguardando cota","subagent_retry":{"attempt":1}}"#,
        );
        assert!(matches!(
            retry,
            Some(Event::TaskUpsert(t)) if t.status == TaskStatus::Retrying
        ));
    }
}
