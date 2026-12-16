//! Pedidos do app-server do Codex ao usuário (`item/*/requestApproval`, `requestUserInput`)
//! convertidos em cartões, e as respostas de volta, no formato do schema gerado por
//! `codex app-server generate-json-schema`.

use serde_json::{Value, json};

use crate::chat::backend::{Answer, Approval};
use crate::chat::form::Form;
use crate::chat::request::{Question, QuestionOption, RequestKind};
use crate::i18n::{Language, sources as i18n};
use crate::sources::claude_transcript::Item;

/// Pedido do servidor esperando a resposta do usuário.
pub(super) struct PendingRequest {
    pub id: Value,
    pub method: String,
    pub params: Value,
}

/// Cartão para o pedido; `None` quando o Prumo não sabe responder a este método.
pub(super) fn to_approval(
    key: String,
    method: &str,
    params: &Value,
    items: &[Item],
) -> Option<Approval> {
    to_approval_for(Language::PtBr, key, method, params, items)
}

/// Cartão para o pedido no idioma informado.
pub(super) fn to_approval_for(
    lang: Language,
    key: String,
    method: &str,
    params: &Value,
    items: &[Item],
) -> Option<Approval> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Some(tool_approval(lang, key, method, params, items))
        }
        "item/permissions/requestApproval" => Some(permissions_approval(lang, key, params)),
        "mcpServer/elicitation/request" => Some(elicitation_approval(key, params)),
        "item/tool/requestUserInput" => {
            let questions = parse_questions(params);
            if questions.is_empty() {
                return None;
            }
            let summary = i18n::questions_summary(lang, questions.len());
            Some(Approval::request(
                key,
                RequestKind::Questions(questions),
                summary,
            ))
        }
        _ => None,
    }
}

/// Resultado JSON-RPC da resposta do usuário.
pub(super) fn response(pending: &PendingRequest, approval: &Approval, answer: Answer) -> Value {
    match pending.method.as_str() {
        "item/permissions/requestApproval" => match answer {
            Answer::Allow | Answer::Submit => {
                json!({ "permissions": pending.params["permissions"], "scope": "turn" })
            }
            Answer::AllowAlways => {
                json!({ "permissions": pending.params["permissions"], "scope": "session" })
            }
            Answer::Deny | Answer::Cancel => json!({ "permissions": {} }),
        },
        "mcpServer/elicitation/request" => match (&approval.kind, answer) {
            (_, Answer::Deny) => json!({ "action": "decline" }),
            (_, Answer::Cancel) => json!({ "action": "cancel" }),
            (RequestKind::Form(form), _) => match form.content() {
                Ok(content) => json!({ "action": "accept", "content": content }),
                Err(_) => json!({ "action": "decline" }),
            },
            _ => json!({ "action": "accept" }),
        },
        "item/tool/requestUserInput" => {
            let RequestKind::Questions(questions) = &approval.kind else {
                return json!({ "answers": {} });
            };
            let refuse = matches!(answer, Answer::Deny | Answer::Cancel);
            let answers: serde_json::Map<String, Value> = questions
                .iter()
                .map(|q| {
                    let list = if refuse { Vec::new() } else { q.answers() };
                    (q.id.clone(), json!({ "answers": list }))
                })
                .collect();
            json!({ "answers": answers })
        }
        _ => {
            // Servidor real (captura): `availableDecisions` só traz `accept`, a emenda de política
            // e `cancel`. Sem `acceptForSession` na lista, "sempre" vira um `accept` simples.
            let answer = match answer {
                Answer::AllowAlways if !offers_session(&pending.params) => Answer::Allow,
                other => other,
            };
            json!({ "decision": decision(answer) })
        }
    }
}

/// O servidor aceita `acceptForSession`? Sem a lista (versões antigas), assume que sim.
fn offers_session(params: &Value) -> bool {
    params
        .get("availableDecisions")
        .and_then(Value::as_array)
        .is_none_or(|list| list.iter().any(|d| d.as_str() == Some("acceptForSession")))
}

fn decision(answer: Answer) -> &'static str {
    match answer {
        Answer::Allow | Answer::Submit => "accept",
        Answer::AllowAlways => "acceptForSession",
        Answer::Deny | Answer::Cancel => "decline",
    }
}

// Só na apresentação de caminhos de unidade escapados. Preserva UNC e argumentos literais.
fn display_command(command: &str) -> String {
    static DRIVE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"[A-Za-z]:\\\\[^\s"'`]*"#).unwrap());
    DRIVE
        .replace_all(command, |m: &regex::Captures<'_>| m[0].replace(r"\\", r"\"))
        .into_owned()
}

#[test]
fn comando_exibido_preserva_unc_e_argumentos() {
    assert_eq!(
        display_command(r"C:\\Windows\\pwsh.exe \\host\share \\d"),
        r"C:\Windows\pwsh.exe \\host\share \\d"
    );
}

fn tool_approval(
    lang: Language,
    key: String,
    method: &str,
    params: &Value,
    items: &[Item],
) -> Approval {
    let item_id = params
        .get("itemId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tool = items.iter().find_map(|item| match item {
        Item::Tool(tool) if tool.id == item_id => Some(tool.as_ref()),
        _ => None,
    });
    let (summary, detail, diff) = if let Some(tool) = tool {
        (tool.summary.clone(), tool.input.clone(), tool.diff.clone())
    } else if method.contains("commandExecution") {
        let command = params
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or(lang.t("comando", "command"));
        (
            i18n::run_command_summary(lang, command.trim()),
            command.to_owned(),
            None,
        )
    } else {
        (
            i18n::edit_files_summary(lang).into(),
            str_of(params, "reason").to_owned(),
            None,
        )
    };
    let (summary, detail) = if method.contains("commandExecution") {
        (display_command(&summary), display_command(&detail))
    } else {
        (summary, detail)
    };
    Approval::permission(key, summary, detail, diff, offers_session(params), false)
}

/// Pedido de permissões extras do sandbox: pastas para ler ou gravar e acesso à rede.
fn permissions_approval(lang: Language, key: String, params: &Value) -> Approval {
    let perms = &params["permissions"];
    let mut lines = Vec::new();
    let fs = &perms["fileSystem"];
    for (field, label) in [
        ("read", i18n::sandbox_read_label(lang)),
        ("write", i18n::sandbox_write_label(lang)),
    ] {
        for path in fs[field].as_array().into_iter().flatten() {
            if let Some(path) = path.as_str() {
                lines.push(format!("{label} {path}"));
            }
        }
    }
    for entry in fs["entries"].as_array().into_iter().flatten() {
        let access = match str_of(entry, "access") {
            "read" => i18n::sandbox_read_label(lang),
            "write" => i18n::sandbox_write_label(lang),
            "deny" => i18n::sandbox_deny_label(lang),
            other => other,
        };
        let path = &entry["path"];
        let target = match str_of(path, "type") {
            "path" => str_of(path, "path").to_owned(),
            "glob_pattern" => str_of(path, "pattern").to_owned(),
            _ => path["value"]["kind"]
                .as_str()
                .unwrap_or("?")
                .replace('_', " "),
        };
        lines.push(format!("{access} {target}"));
    }
    if perms["network"]["enabled"].as_bool() == Some(true) {
        lines.push(i18n::sandbox_network_label(lang).into());
    }
    let summary = i18n::sandbox_permissions_summary(lang, str_of(params, "reason"));
    Approval::permission(key, summary, lines.join("\n"), None, true, false)
}

/// Elicitação de um servidor MCP: formulário (`form` e variantes da OpenAI) ou link (`url`).
fn elicitation_approval(key: String, params: &Value) -> Approval {
    let kind = if str_of(params, "mode") == "url" {
        RequestKind::Link(str_of(params, "url").to_owned())
    } else {
        RequestKind::Form(Form::from_schema(&params["requestedSchema"]))
    };
    let mut approval = Approval::request(key, kind, str_of(params, "message").to_owned());
    approval.detail = str_of(params, "serverName").to_owned();
    approval
}

fn parse_questions(params: &Value) -> Vec<Question> {
    params["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let id = q.get("id")?.as_str()?.to_string();
            let options: Vec<QuestionOption> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    Some(QuestionOption {
                        label: o.get("label")?.as_str()?.to_string(),
                        description: str_of(o, "description").to_string(),
                    })
                })
                .collect();
            let mut question = Question::new(
                id,
                str_of(q, "header").to_string(),
                str_of(q, "question").to_string(),
                options,
            );
            question.allow_other =
                q["isOther"].as_bool() == Some(true) || question.options.is_empty();
            question.secret = q["isSecret"].as_bool() == Some(true);
            Some(question)
        })
        .collect()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(method: &str, params: Value) -> PendingRequest {
        PendingRequest {
            id: json!(7),
            method: method.into(),
            params,
        }
    }

    fn user_input_params() -> Value {
        json!({
            "threadId": "t", "turnId": "u", "itemId": "i", "isBlocking": true,
            "questions": [
                {"id": "banco", "header": "Banco", "question": "Qual banco?", "isOther": true,
                 "options": [{"label": "PostgreSQL", "description": "Relacional"},
                             {"label": "SQLite", "description": "Arquivo local"}]},
                {"id": "chave", "header": "Chave", "question": "Qual a chave da API?",
                 "isSecret": true, "options": null},
            ],
        })
    }

    #[test]
    fn request_user_input_vira_perguntas_e_responde_por_id() {
        let p = pending("item/tool/requestUserInput", user_input_params());
        let mut approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        let RequestKind::Questions(qs) = &mut approval.kind else {
            panic!("esperava perguntas");
        };
        assert_eq!(approval.summary, "2 perguntas para você");
        assert!(qs[0].allow_other && !qs[0].multi);
        assert!(qs[1].allow_other && qs[1].secret && qs[1].options.is_empty());
        qs[0].toggle(1);
        qs[1].other = "abc123".into();
        assert_eq!(
            response(&p, &approval, Answer::Submit),
            json!({"answers": {"banco": {"answers": ["SQLite"]}, "chave": {"answers": ["abc123"]}}})
        );
        assert_eq!(
            response(&p, &approval, Answer::Deny),
            json!({"answers": {"banco": {"answers": []}, "chave": {"answers": []}}})
        );
    }

    #[test]
    fn permissoes_extras_listam_pastas_e_rede() {
        let p = pending(
            "item/permissions/requestApproval",
            json!({
                "itemId": "i", "threadId": "t", "turnId": "u", "cwd": "C:/projeto",
                "startedAtMs": 0, "reason": "instalar dependências",
                "permissions": {
                    "fileSystem": {"entries": [
                        {"access": "write", "path": {"type": "path", "path": "C:/cache"}},
                        {"access": "read", "path": {"type": "special", "value": {"kind": "project_roots"}}},
                    ]},
                    "network": {"enabled": true},
                },
            }),
        );
        let approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        assert_eq!(approval.kind, RequestKind::Permission);
        assert_eq!(
            approval.summary,
            "Pede permissões extras: instalar dependências"
        );
        assert_eq!(
            approval.detail,
            "Gravar C:/cache\nLer project roots\nAcessar a rede"
        );
        assert_eq!(
            response(&p, &approval, Answer::Allow),
            json!({"permissions": p.params["permissions"], "scope": "turn"})
        );
        assert_eq!(
            response(&p, &approval, Answer::AllowAlways)["scope"],
            "session"
        );
        assert_eq!(
            response(&p, &approval, Answer::Deny),
            json!({"permissions": {}})
        );
    }

    #[test]
    fn comando_continua_com_decisao() {
        let p = pending(
            "item/commandExecution/requestApproval",
            json!({"itemId": "x", "command": " cargo test "}),
        );
        let approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        assert_eq!(approval.summary, "Rodar `cargo test`");
        assert_eq!(
            response(&p, &approval, Answer::AllowAlways),
            json!({"decision": "acceptForSession"})
        );
        assert_eq!(
            response(&p, &approval, Answer::Deny),
            json!({"decision": "decline"})
        );
    }

    /// Pedidos reais do `codex app-server` 0.173 (`scripts/codex_captura.py`, anonimizados): o
    /// que o servidor mandou e a resposta que ele aceitou (o comando recusado fecha como
    /// `declined`, a pergunta chega ao modelo).
    fn pedidos_reais() -> Vec<Value> {
        include_str!("../../../tests/fixtures/codex/pedidos.ndjson")
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn real(nome: &str) -> (PendingRequest, Value) {
        let r = pedidos_reais()
            .into_iter()
            .find(|r| r["nome"] == nome)
            .unwrap();
        let p = PendingRequest {
            id: json!(0),
            method: r["method"].as_str().unwrap().into(),
            params: r["params"].clone(),
        };
        (p, r["resposta_aceita"].clone())
    }

    #[test]
    fn comando_real_nao_oferece_sempre_e_responde_como_o_servidor_aceitou() {
        for nome in ["comando", "edicao-por-comando"] {
            let (p, aceita) = real(nome);
            let approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
            assert!(approval.summary.starts_with("Rodar `"), "{nome}");
            assert!(
                !approval.can_allow_always,
                "{nome}: acceptForSession não é oferecido"
            );
            assert_eq!(response(&p, &approval, Answer::Allow), aceita, "{nome}");
            // Mesmo se a interface mandasse "sempre", cai em `accept`.
            assert_eq!(
                response(&p, &approval, Answer::AllowAlways),
                aceita,
                "{nome}"
            );
            assert_eq!(
                response(&p, &approval, Answer::Deny),
                json!({"decision": "decline"})
            );
        }
    }

    #[test]
    fn pergunta_real_vira_cartao_e_responde_no_formato_aceito() {
        let (p, aceita) = real("pergunta");
        let mut approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        assert_eq!(approval.summary, "Uma pergunta para você");
        let RequestKind::Questions(qs) = &mut approval.kind else {
            panic!("esperava perguntas");
        };
        assert_eq!(qs[0].options.len(), 2);
        assert!(qs[0].allow_other, "isOther: true na captura");
        qs[0].toggle(0);
        assert_eq!(response(&p, &approval, Answer::Submit), aceita);
    }

    #[test]
    fn elicitacao_de_formulario_aceita_com_o_conteudo() {
        let p = pending(
            "mcpServer/elicitation/request",
            json!({
                "serverName": "supabase-app", "threadId": "t", "mode": "form",
                "message": "Qual projeto usar?",
                "requestedSchema": {"type": "object", "required": ["projeto"], "properties": {
                    "projeto": {"type": "string", "enum": ["loja", "blog"]}}},
            }),
        );
        let mut approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        assert_eq!(approval.summary, "Qual projeto usar?");
        assert_eq!(approval.detail, "supabase-app");
        assert!(matches!(approval.kind, RequestKind::Form(_)));
        assert_eq!(
            response(&p, &approval, Answer::Submit),
            json!({"action": "decline"}),
            "sem o obrigatório não aceita"
        );
        if let RequestKind::Form(form) = &mut approval.kind {
            form.fields[0].toggle(1);
        }
        assert_eq!(
            response(&p, &approval, Answer::Submit),
            json!({"action": "accept", "content": {"projeto": "blog"}})
        );
        assert_eq!(
            response(&p, &approval, Answer::Deny),
            json!({"action": "decline"})
        );
    }

    #[test]
    fn elicitacao_por_url_vira_link() {
        let p = pending(
            "mcpServer/elicitation/request",
            json!({"serverName": "github-app", "threadId": "t", "mode": "url",
                   "elicitationId": "e1", "message": "Autorize o acesso",
                   "url": "https://exemplo.com/autorizar"}),
        );
        let approval = to_approval("k".into(), &p.method, &p.params, &[]).unwrap();
        assert_eq!(
            approval.kind,
            RequestKind::Link("https://exemplo.com/autorizar".into())
        );
        assert_eq!(
            response(&p, &approval, Answer::Submit),
            json!({"action": "accept"})
        );
    }

    #[test]
    fn metodo_desconhecido_nao_vira_cartao() {
        assert!(to_approval("k".into(), "item/tool/call", &json!({}), &[]).is_none());
    }
}
