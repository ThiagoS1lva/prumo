//! Protocolo MCP da ponte: lista das ferramentas, leitura das chamadas e formato das respostas.
//! Não guarda estado; quem executa a chamada é o núcleo, pelo condutor. Contrato da seção 3 do
//! `docs/orquestracao.md`, sobre a especificação de ferramentas do MCP.

use serde_json::{Value, json};

use super::domain::{
    AgentInfo, AttemptId, DelegateRequest, Receipt, Recipient, SessionKey, Submission, TaskId,
    TaskState, TaskStatus, ToolError,
};
use crate::model::Provider;

/// Nome do servidor na configuração da sessão (as ferramentas viram `mcp__<nome>__<ferramenta>`).
pub const SERVER_NAME: &str = "prumo_orquestracao";
pub const TOOLS: [&str; 7] = [
    "list_agents",
    "delegate_task",
    "get_status",
    "get_result",
    "send_message",
    "submit_result",
    "cancel_task",
];

/// Ferramentas de um executor que não delega: falar com a equipe e entregar o resultado.
pub const CHILD_TOOLS: [&str; 2] = ["send_message", "submit_result"];

/// Ferramentas da raiz: ela não executa tarefa, então não envia resultado de tarefa.
pub const ROOT_TOOLS: [&str; 6] = [
    "list_agents",
    "delegate_task",
    "get_status",
    "get_result",
    "send_message",
    "cancel_task",
];

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Lembrete devolvido com o recibo: o resultado chega sozinho, sem consultar em laço.
pub const AFTER_DELEGATE: &str = "Encerre o turno agora. O Prumo envia o resultado numa nova \
     mensagem quando a tarefa terminar; não chame get_status em laço para esperar.";

/// Chamada de ferramenta com os argumentos já conferidos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    ListAgents,
    Delegate(Box<DelegateRequest>),
    Status(TaskId),
    Result(TaskId),
    SendMessage {
        recipient: Recipient,
        topic: String,
        body: String,
        references: Vec<String>,
    },
    SubmitResult {
        attempt: AttemptId,
        submission: Submission,
    },
    Cancel {
        task: TaskId,
        reason: String,
    },
}

/// O que fazer com uma mensagem JSON-RPC recebida.
#[derive(Debug, PartialEq)]
pub enum Handled {
    /// Resposta pronta (initialize, tools/list, ping, erro de método).
    Reply(Value),
    /// Notificação ou resposta do cliente: nada a devolver.
    NoReply,
    /// `tools/call` a executar no núcleo; a resposta sai de `call_response`.
    Call {
        id: Value,
        call: Result<ToolCall, ToolError>,
    },
}

pub fn handle(msg: &Value) -> Handled {
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return Handled::NoReply;
    };
    let Some(id) = msg.get("id").cloned() else {
        return Handled::NoReply;
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[1]);
            Handled::Reply(ok(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Delegue tarefas a outros agentes pelo Prumo. Depois de \
                        delegar, encerre o turno: o resultado chega numa nova mensagem.",
                }),
            ))
        }
        "ping" => Handled::Reply(ok(&id, json!({}))),
        "tools/list" => Handled::Reply(ok(&id, json!({ "tools": tools() }))),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Handled::Call {
                id,
                call: parse_call(name, &args),
            }
        }
        _ => Handled::Reply(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("método desconhecido: {method}") },
        })),
    }
}

fn ok(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Resposta de um `tools/call`: o conteúdo em JSON, com `isError` nas recusas.
pub fn call_response(id: &Value, result: Result<Value, ToolError>) -> Value {
    let (payload, is_error) = match result {
        Ok(v) => (v, false),
        Err(e) => (error_json(&e), true),
    };
    ok(
        id,
        json!({
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": is_error,
        }),
    )
}

pub fn error_json(e: &ToolError) -> Value {
    let message = match e {
        ToolError::InvalidRequest(m)
        | ToolError::Forbidden(m)
        | ToolError::Cycle(m)
        | ToolError::LimitReached(m)
        | ToolError::Unavailable(m)
        | ToolError::StaleAttempt(m)
        | ToolError::Conflict(m) => m,
    };
    json!({ "error": e.code(), "message": message, "retryable": e.retryable() })
}

fn tools() -> Value {
    let providers: Vec<&str> = ["claude", "codex", "antigravity", "opencode"].to_vec();
    json!([
        {
            "name": "list_agents",
            "description": "Lista os agentes que podem receber tarefas nesta execução.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        },
        {
            "name": "delegate_task",
            "description": "Delega uma tarefa a outro agente, numa sessão nova. Responde na hora \
                com o ID da tarefa; o resultado chega depois numa nova mensagem. Depois de \
                delegar, encerre o turno.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Chave única deste pedido. Repetir a mesma chave não cria outra tarefa." },
                    "target": { "type": "string", "enum": providers },
                    "role": { "type": "string", "description": "Nome exato de um papel executor da equipe, ex.: Implementação. Papel desconhecido é recusado com a lista dos válidos." },
                    "objective": { "type": "string" },
                    "context": { "type": "string", "description": "Fatos e limites que o executor precisa." },
                    "deadline_seconds": { "type": "integer", "minimum": 1 },
                    "paths": {"type":"array","items":{"type":"string"},"description":"Arquivos ou diretórios relativos exclusivos para escrita. Ausente ou vazio = somente leitura."},
                    "depends_on": { "type": "array", "items": { "type": "string" }, "description": "IDs de tarefas delegadas por esta conversa (ex.: t2) que precisam terminar antes desta começar. O resultado delas segue junto." },
                },
                "required": ["request_id", "target", "role", "objective"],
                "additionalProperties": false,
            },
        },
        {
            "name": "get_status",
            "description": "Estado e motivo de bloqueio de uma tarefa delegada por esta conversa.",
            "inputSchema": {
                "type": "object",
                "properties": { "task_id": { "type": "string" } },
                "required": ["task_id"],
                "additionalProperties": false,
            },
        },
        {
            "name": "get_result",
            "description": "Resumo, evidências e referências de uma tarefa autorizada.",
            "inputSchema": {
                "type": "object",
                "properties": { "task_id": { "type": "string" } },
                "required": ["task_id"],
                "additionalProperties": false,
            },
        },
        {
            "name": "send_message",
            "description": "Envia mensagem lateral limitada a outro membro autorizado da execução.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "recipient": { "type": "string", "description": "Tarefa (ex.: t2) ou sessão (ex.: s1) que recebe a mensagem no próximo turno livre." },
                    "topic": { "type": "string" },
                    "text": { "type": "string" },
                    "references": { "type": "array", "items": { "type": "string" } },
                },
                "required": ["recipient", "topic", "text"],
                "additionalProperties": false,
            },
        },
        {
            "name": "submit_result",
            "description": "Registra o resultado estruturado da tentativa ativa do executor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "attempt_id": { "type": "string", "description": "Identificador da tentativa, ex.: a3." },
                    "accepted": { "type": "boolean" },
                    "summary": { "type": "string" },
                    "tests": { "type": "array", "items": { "type": "string" } },
                    "files": { "type": "array", "items": { "type": "string" } },
                    "pending": { "type": "array", "items": { "type": "string" } },
                },
                "required": ["attempt_id", "accepted", "summary"],
                "additionalProperties": false,
            },
        },
        {
            "name": "cancel_task",
            "description": "Pede o cancelamento de uma tarefa delegada por esta conversa.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "reason": { "type": "string" },
                },
                "required": ["task_id"],
                "additionalProperties": false,
            },
        },
    ])
}

fn invalid(msg: impl Into<String>) -> ToolError {
    ToolError::InvalidRequest(msg.into())
}

fn text_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(invalid(format!("{key} deve ser texto"))),
    }
}

fn str_list_arg(args: &Value, key: &str) -> Result<Vec<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| invalid(format!("{key} deve conter apenas textos")))
            })
            .collect(),
        Some(_) => Err(invalid(format!("{key} deve ser lista de textos"))),
    }
}

fn prefixed_id(args: &Value, key: &str, prefix: char) -> Result<u64, ToolError> {
    let raw = text_arg(args, key)?;
    raw.trim()
        .strip_prefix(prefix)
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| invalid(format!("{key} inválido: {raw:?}")))
}

fn task_arg(args: &Value) -> Result<TaskId, ToolError> {
    prefixed_id(args, "task_id", 't').map(TaskId)
}

pub fn parse_call(name: &str, args: &Value) -> Result<ToolCall, ToolError> {
    if !args.is_object() {
        return Err(invalid("os argumentos devem ser um objeto"));
    }
    match name {
        "list_agents" => Ok(ToolCall::ListAgents),
        "get_status" => task_arg(args).map(ToolCall::Status),
        "get_result" => task_arg(args).map(ToolCall::Result),
        "send_message" => {
            let raw = text_arg(args, "recipient")?;
            let recipient = if raw.trim().starts_with('t') {
                Recipient::Task(TaskId(prefixed_id(args, "recipient", 't')?))
            } else {
                Recipient::Session(SessionKey(prefixed_id(args, "recipient", 's')?))
            };
            let topic = text_arg(args, "topic")?;
            let body = text_arg(args, "text")?;
            if topic.trim().is_empty() || body.trim().is_empty() || body.chars().count() > 4000 {
                return Err(invalid("tópico vazio ou texto fora do limite (4000 chars)"));
            }
            Ok(ToolCall::SendMessage {
                recipient,
                topic,
                body,
                references: str_list_arg(args, "references")?,
            })
        }
        "submit_result" => {
            let attempt = AttemptId(prefixed_id(args, "attempt_id", 'a')?);
            let accepted = args
                .get("accepted")
                .and_then(Value::as_bool)
                .ok_or_else(|| invalid("accepted deve ser booleano"))?;
            let summary = text_arg(args, "summary")?;
            if summary.trim().is_empty() {
                return Err(invalid("summary é obrigatório"));
            }
            Ok(ToolCall::SubmitResult {
                attempt,
                submission: Submission {
                    accepted,
                    summary,
                    tests: str_list_arg(args, "tests")?,
                    files: str_list_arg(args, "files")?,
                    pending: str_list_arg(args, "pending")?,
                },
            })
        }
        "cancel_task" => Ok(ToolCall::Cancel {
            task: task_arg(args)?,
            reason: text_arg(args, "reason")?,
        }),
        "delegate_task" => {
            let target = text_arg(args, "target")?;
            let target: Provider = serde_json::from_value(json!(target.trim().to_lowercase()))
                .map_err(|_| invalid(format!("target desconhecido: {target:?}")))?;
            let deadline_ms = match args.get("deadline_seconds") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .filter(|s| *s > 0)
                        .ok_or_else(|| invalid("deadline_seconds deve ser inteiro positivo"))?
                        .saturating_mul(1000),
                ),
            };
            let role = text_arg(args, "role")?;
            if role.trim().is_empty() {
                return Err(invalid(
                    "role é obrigatório (nome de um papel executor da equipe)",
                ));
            }
            Ok(ToolCall::Delegate(Box::new(DelegateRequest {
                request_id: text_arg(args, "request_id")?,
                target,
                role,
                objective: text_arg(args, "objective")?,
                context: text_arg(args, "context")?,
                deadline_ms,
                role_instructions: String::new(),
                paths: str_list_arg(args, "paths")?,
                depends_on: str_list_arg(args, "depends_on")?
                    .iter()
                    .map(|raw| {
                        raw.trim()
                            .strip_prefix('t')
                            .and_then(|n| n.parse().ok())
                            .map(TaskId)
                            .ok_or_else(|| invalid(format!("depends_on inválido: {raw:?}")))
                    })
                    .collect::<Result<_, _>>()?,
                can_delegate: false,
                account: String::new(),
            })))
        }
        other => Err(invalid(format!("ferramenta desconhecida: {other}"))),
    }
}

fn provider_key(p: Provider) -> Value {
    serde_json::to_value(p).unwrap_or(Value::Null)
}

pub fn state_json(state: &TaskState) -> Value {
    match state {
        TaskState::Waiting => json!("waiting"),
        TaskState::Uncertain(reason) => json!({ "uncertain": reason }),
        TaskState::Running => json!("running"),
        TaskState::Done => json!("done"),
        TaskState::Failed(reason) => json!({ "failed": reason }),
        TaskState::Canceling => json!("canceling"),
        TaskState::Canceled => json!("canceled"),
    }
}

pub fn agents_json(agents: &[AgentInfo]) -> Value {
    let list: Vec<Value> = agents
        .iter()
        .map(|a| json!({ "target": provider_key(a.provider), "model": a.model }))
        .collect();
    json!({ "agents": list })
}

pub fn receipt_json(r: &Receipt) -> Value {
    json!({
        "task_id": r.task.to_string(),
        "target": provider_key(r.target),
        "state": state_json(&r.state),
        "next": AFTER_DELEGATE,
    })
}

pub fn status_json(s: &TaskStatus) -> Value {
    json!({
        "task_id": s.task.to_string(),
        "target": provider_key(s.target),
        "attempt": s.attempt.to_string(),
        "state": state_json(&s.state),
        "result": s.result,
        "reason": s.reason,
        "submission": s.submission.as_ref().map(|sub| json!({
            "accepted": sub.accepted,
            "summary": sub.summary,
            "tests": sub.tests,
            "files": sub.files,
            "pending": sub.pending,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": name, "arguments": args } })
    }

    #[test]
    fn initialize_aceita_versao_conhecida_e_cai_na_padrao() {
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                          "params": { "protocolVersion": "2025-11-25" } });
        let Handled::Reply(r) = handle(&msg) else {
            panic!("initialize responde na hora")
        };
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(r["result"]["serverInfo"]["name"], SERVER_NAME);

        let old = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                          "params": { "protocolVersion": "1999-01-01" } });
        let Handled::Reply(r) = handle(&old) else {
            panic!()
        };
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    }

    #[test]
    fn lista_as_quatro_ferramentas_e_ignora_notificacoes() {
        let msg = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        let Handled::Reply(r) = handle(&msg) else {
            panic!()
        };
        let names: Vec<&str> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, TOOLS);
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(handle(&note), Handled::NoReply);
        let unknown = json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" });
        let Handled::Reply(r) = handle(&unknown) else {
            panic!()
        };
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn le_delegacao_completa() {
        let msg = call(
            "delegate_task",
            json!({ "request_id": "r1", "target": "codex", "role": "Implementação",
                    "objective": "Ler o valor", "context": "pasta descartável",
                    "deadline_seconds": 90 }),
        );
        let Handled::Call { id, call } = handle(&msg) else {
            panic!()
        };
        assert_eq!(id, json!(7));
        assert_eq!(
            call,
            Ok(ToolCall::Delegate(Box::new(DelegateRequest {
                request_id: "r1".into(),
                target: Provider::Codex,
                role: "Implementação".into(),
                objective: "Ler o valor".into(),
                context: "pasta descartável".into(),
                deadline_ms: Some(90_000),
                role_instructions: String::new(),
                paths: vec![],
                depends_on: Vec::new(),
                can_delegate: false,
                account: String::new(),
            })))
        );
    }

    #[test]
    fn recusa_argumentos_fora_do_formato() {
        let cases = [
            call(
                "delegate_task",
                json!({ "request_id": "r", "target": "gpt", "objective": "x" }),
            ),
            call(
                "delegate_task",
                json!({ "request_id": 3, "target": "codex", "objective": "x" }),
            ),
            call(
                "delegate_task",
                json!({ "request_id": "r", "target": "codex", "objective": "x",
                                          "deadline_seconds": -1 }),
            ),
            call("get_status", json!({ "task_id": "12" })),
            call("get_status", json!([])),
            call("apagar_tudo", json!({})),
        ];
        for msg in cases {
            let Handled::Call { call, .. } = handle(&msg) else {
                panic!()
            };
            assert!(matches!(call, Err(ToolError::InvalidRequest(_))), "{msg}");
        }
        let Handled::Call { call: parsed, .. } =
            handle(&call("cancel_task", json!({ "task_id": "t4" })))
        else {
            panic!()
        };
        assert_eq!(
            parsed,
            Ok(ToolCall::Cancel {
                task: TaskId(4),
                reason: String::new(),
            })
        );

        let Handled::Call { call: parsed, .. } =
            handle(&call("get_result", json!({ "task_id": "t9" })))
        else {
            panic!()
        };
        assert_eq!(parsed, Ok(ToolCall::Result(TaskId(9))));

        let Handled::Call { call: parsed, .. } = handle(&call(
            "send_message",
            json!({ "recipient": "s2", "topic": "contrato", "text": "ok", "references": ["a.rs"] }),
        )) else {
            panic!()
        };
        assert_eq!(
            parsed,
            Ok(ToolCall::SendMessage {
                recipient: Recipient::Session(SessionKey(2)),
                topic: "contrato".into(),
                body: "ok".into(),
                references: vec!["a.rs".into()],
            })
        );

        let Handled::Call { call: parsed, .. } = handle(&call(
            "submit_result",
            json!({ "attempt_id": "a5", "accepted": true, "summary": "concluido", "files": ["src/x.rs"] }),
        )) else {
            panic!()
        };
        assert_eq!(
            parsed,
            Ok(ToolCall::SubmitResult {
                attempt: AttemptId(5),
                submission: Submission {
                    accepted: true,
                    summary: "concluido".into(),
                    tests: vec![],
                    files: vec!["src/x.rs".into()],
                    pending: vec![],
                },
            })
        );
    }

    #[test]
    fn alvo_sem_caixa_motivo_do_cancelamento_destino_por_tarefa_e_dependencias() {
        let parse = |name: &str, args: Value| {
            let Handled::Call { call, .. } = handle(&call(name, args)) else {
                panic!()
            };
            call
        };
        let Ok(ToolCall::Delegate(req)) = parse(
            "delegate_task",
            json!({ "request_id": "r", "target": "Codex", "role": "Testes", "objective": "x",
                    "depends_on": ["t2", "t3"] }),
        ) else {
            panic!("Codex com maiúscula é aceito")
        };
        assert_eq!(req.target, Provider::Codex);
        assert_eq!(req.depends_on, vec![TaskId(2), TaskId(3)]);
        assert!(matches!(
            parse(
                "delegate_task",
                json!({ "request_id": "r", "target": "codex", "role": "Testes", "objective": "x",
                        "depends_on": ["2"] }),
            ),
            Err(ToolError::InvalidRequest(_))
        ));
        assert_eq!(
            parse(
                "cancel_task",
                json!({ "task_id": "t4", "reason": "escopo mudou" })
            ),
            Ok(ToolCall::Cancel {
                task: TaskId(4),
                reason: "escopo mudou".into(),
            })
        );
        assert!(matches!(
            parse(
                "send_message",
                json!({ "recipient": "t7", "topic": "contrato", "text": "ok" })
            ),
            Ok(ToolCall::SendMessage {
                recipient: Recipient::Task(TaskId(7)),
                ..
            })
        ));
    }

    #[test]
    fn resposta_de_recusa_traz_codigo_e_marca_erro() {
        let r = call_response(&json!(7), Err(ToolError::LimitReached("teto".into())));
        assert_eq!(r["result"]["isError"], true);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["error"], "limit_reached");
        assert_eq!(payload["retryable"], true);

        let receipt = Receipt {
            task: TaskId(2),
            target: Provider::Codex,
            state: TaskState::Running,
        };
        let r = call_response(&json!(7), Ok(receipt_json(&receipt)));
        assert_eq!(r["result"]["isError"], false);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"task_id\":\"t2\"") && text.contains("\"target\":\"codex\""));
    }
}
