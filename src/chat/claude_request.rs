//! Pedidos `can_use_tool` do Claude convertidos em cartões, e as respostas de volta.
//!
//! `AskUserQuestion` vira pergunta; a resposta é o `allow` com `updatedInput.answers` mapeando o
//! texto de cada pergunta para os rótulos escolhidos, juntos por ", " na escolha múltipla
//! (`tests/fixtures/stream/pergunta.ndjson`). `ExitPlanMode` vira plano: aprovar é o `allow`
//! (com `setMode` para `acceptEdits` em "aceitar edições") e continuar planejando é o `deny` com o
//! comentário (`plano*.ndjson`). As demais ferramentas seguem como permissão.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::backend::{Answer, Approval};
use super::form::Form;
use super::protocol::{self, ElicitationRequest, PermissionRequest};
use super::request::{Question, QuestionOption, RequestKind};
use crate::i18n::{Language, sources as i18n};
use crate::sources::claude_transcript;

/// Cartão para o pedido do Claude.
pub fn to_approval(req: &PermissionRequest, cwd: &Path) -> Approval {
    to_approval_for(Language::PtBr, req, cwd)
}

/// Cartão para o pedido do Claude no idioma informado.
pub fn to_approval_for(lang: Language, req: &PermissionRequest, cwd: &Path) -> Approval {
    let id = req.request_id.clone();
    if req.tool_name == "AskUserQuestion"
        && let Some(questions) = parse_questions(&req.input)
    {
        let summary = i18n::questions_summary(lang, questions.len());
        return Approval::request(id, RequestKind::Questions(questions), summary);
    }
    if req.tool_name == "ExitPlanMode"
        && let Some(plan) = req.input.get("plan").and_then(Value::as_str)
    {
        let kind = RequestKind::Plan(plan.to_string());
        return Approval::request(id, kind, i18n::plan_ready_summary(lang).into());
    }
    Approval::permission(
        id,
        claude_transcript::summarize(&req.tool_name, &req.input, cwd),
        claude_transcript::format_input(&req.tool_name, &req.input),
        claude_transcript::diff_for(&req.tool_name, &req.input),
        true,
        true,
    )
}

/// Cartão para um pedido de elicitação MCP do Claude (formulário ou link OAuth).
pub fn elicitation_to_approval(req: &ElicitationRequest) -> Approval {
    let summary = if req.message.trim().is_empty() {
        format!("MCP {}", req.server_name)
    } else {
        req.message.clone()
    };
    let kind = if req.mode == "url" && !req.url.trim().is_empty() {
        RequestKind::Link(req.url.clone())
    } else {
        RequestKind::Form(Form::from_schema(&req.requested_schema))
    };
    let mut approval = Approval::request(req.request_id.clone(), kind, summary);
    approval.detail = req.server_name.clone();
    approval
}

/// Linha `control_response` para uma elicitação MCP do Claude.
pub fn elicitation_answer_line(
    req: &ElicitationRequest,
    approval: &Approval,
    answer: Answer,
) -> String {
    match (&approval.kind, answer) {
        (RequestKind::Form(form), Answer::Submit | Answer::Allow) => match form.content() {
            Ok(content) => protocol::elicitation_response(&req.request_id, "accept", Some(content)),
            Err(_) => protocol::elicitation_response(&req.request_id, "decline", None),
        },
        (RequestKind::Link(_), Answer::Allow | Answer::Submit) => {
            protocol::elicitation_response(&req.request_id, "accept", None)
        }
        (_, Answer::Deny) => protocol::elicitation_response(&req.request_id, "decline", None),
        _ => protocol::elicitation_response(&req.request_id, "cancel", None),
    }
}

/// Linha `control_response` com a resposta do usuário.
pub fn answer_line(req: &PermissionRequest, approval: &Approval, answer: Answer) -> String {
    match (&approval.kind, answer) {
        (RequestKind::Questions(questions), Answer::Submit | Answer::Allow) => {
            protocol::allow_with_input(req, with_answers(&req.input, questions))
        }
        (RequestKind::Questions(_), _) => protocol::deny_with_message(
            req,
            &refusal("O usuário preferiu não responder", &approval.reason),
        ),
        (RequestKind::Plan(_), Answer::Allow | Answer::Submit) => {
            protocol::allow_with_input(req, req.input.clone())
        }
        (RequestKind::Plan(_), Answer::AllowAlways) => protocol::allow_with(
            req,
            json!([{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }]),
        ),
        (RequestKind::Plan(_), Answer::Deny | Answer::Cancel) => protocol::deny_with_message(
            req,
            &refusal("O usuário quer continuar planejando", &approval.reason),
        ),
        (_, Answer::Allow | Answer::Submit) => protocol::allow(req, false),
        (_, Answer::AllowAlways) => protocol::allow(req, true),
        (_, Answer::Deny | Answer::Cancel) => protocol::deny(req, &approval.reason),
    }
}

fn refusal(base: &str, reason: &str) -> String {
    match reason.trim() {
        "" => format!("{base}."),
        r => format!("{base}: {r}"),
    }
}

fn parse_questions(input: &Value) -> Option<Vec<Question>> {
    let list = input.get("questions")?.as_array()?;
    let questions: Vec<Question> = list
        .iter()
        .filter_map(|q| {
            let text = q.get("question")?.as_str()?.to_string();
            let s = |k: &str| q.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let options = q
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            Some(QuestionOption {
                                label: o.get("label")?.as_str()?.to_string(),
                                description: o
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut question = Question::new(text.clone(), s("header"), text, options);
            question.multi = q.get("multiSelect").and_then(Value::as_bool) == Some(true);
            // O Claude Code sempre oferece "Outra" com texto livre.
            question.allow_other = true;
            Some(question)
        })
        .collect();
    (!questions.is_empty()).then_some(questions)
}

fn with_answers(input: &Value, questions: &[Question]) -> Value {
    let answers: Map<String, Value> = questions
        .iter()
        .map(|q| (q.id.clone(), json!(q.answers().join(", "))))
        .collect();
    let mut updated = input.clone();
    if let Some(obj) = updated.as_object_mut() {
        obj.insert("answers".into(), Value::Object(answers));
    }
    updated
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pedidos `can_use_tool` de uma fixture real, na ordem.
    pub(crate) fn fixture_requests(name: &str) -> Vec<PermissionRequest> {
        let path = format!(
            "{}/tests/fixtures/stream/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(protocol::parse)
            .filter_map(|e| match e {
                protocol::Event::Permission(req) => Some(req),
                _ => None,
            })
            .collect()
    }

    /// Respostas que o `claude` aceitou na captura (linhas `control_response` nossas).
    fn fixture_answers(name: &str) -> Vec<Value> {
        let path = format!(
            "{}/tests/fixtures/stream/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["type"] == "control_response" && v["response"]["request_id"] != "init-1")
            .collect()
    }

    #[test]
    fn pergunta_real_vira_cartao_de_perguntas() {
        let req = &fixture_requests("pergunta.ndjson")[0];
        let approval = to_approval(req, Path::new("C:/projeto"));
        let RequestKind::Questions(qs) = &approval.kind else {
            panic!("esperava perguntas");
        };
        assert_eq!(approval.summary, "2 perguntas para você");
        assert_eq!(qs[0].text, "Qual cor?");
        assert_eq!(qs[0].header, "Cor");
        assert!(!qs[0].multi);
        assert_eq!(qs[0].options[1].label, "Verde");
        assert_eq!(qs[0].options[1].description, "Escolher a cor verde");
        assert!(qs[1].multi);
        assert_eq!(qs[1].options.len(), 3);
    }

    #[test]
    fn resposta_da_pergunta_igual_a_aceita_pelo_claude() {
        let req = &fixture_requests("pergunta.ndjson")[0];
        let mut approval = to_approval(req, Path::new("C:/projeto"));
        let RequestKind::Questions(qs) = &mut approval.kind else {
            unreachable!()
        };
        qs[0].toggle(1);
        qs[1].toggle(0);
        qs[1].toggle(1);
        let line: Value =
            serde_json::from_str(&answer_line(req, &approval, Answer::Submit)).unwrap();
        assert_eq!(line, fixture_answers("pergunta.ndjson")[0]);
    }

    #[test]
    fn recusar_pergunta_nega_com_o_motivo() {
        let req = &fixture_requests("pergunta.ndjson")[0];
        let mut approval = to_approval(req, Path::new("C:/projeto"));
        approval.reason = "depois eu vejo".into();
        let line: Value = serde_json::from_str(&answer_line(req, &approval, Answer::Deny)).unwrap();
        let resp = &line["response"]["response"];
        assert_eq!(resp["behavior"], "deny");
        assert_eq!(
            resp["message"],
            "O usuário preferiu não responder: depois eu vejo"
        );
    }

    fn plan_answer(fixture: &str, answer: Answer, reason: &str) -> (Value, Value) {
        let req = &fixture_requests(fixture)[0];
        let mut approval = to_approval(req, Path::new("C:/projeto"));
        approval.reason = reason.into();
        let line = serde_json::from_str(&answer_line(req, &approval, answer)).unwrap();
        (line, fixture_answers(fixture)[0].clone())
    }

    #[test]
    fn plano_real_vira_cartao_de_plano() {
        let req = &fixture_requests("plano.ndjson")[0];
        let approval = to_approval(req, Path::new("C:/projeto"));
        let RequestKind::Plan(plan) = &approval.kind else {
            panic!("esperava plano");
        };
        assert!(plan.starts_with("1. Criar o arquivo ola.txt"));
    }

    #[test]
    fn aprovar_plano_igual_ao_aceito_pelo_claude() {
        let (ours, real) = plan_answer("plano.ndjson", Answer::Allow, "");
        assert_eq!(ours, real);
        let (ours, real) = plan_answer("plano-edicoes.ndjson", Answer::AllowAlways, "");
        assert_eq!(ours, real);
    }

    #[test]
    fn continuar_planejando_nega_com_o_comentario() {
        let (ours, real) = plan_answer("plano-negado.ndjson", Answer::Deny, "use o texto 'tchau'.");
        assert_eq!(ours["response"]["response"]["behavior"], "deny");
        assert_eq!(
            ours["response"]["response"]["message"],
            "O usuário quer continuar planejando: use o texto 'tchau'."
        );
        assert_eq!(ours, real);
    }

    #[test]
    fn outras_ferramentas_continuam_como_permissao() {
        let req = PermissionRequest {
            request_id: "r1".into(),
            tool_name: "Bash".into(),
            tool_use_id: "t1".into(),
            input: json!({ "command": "cargo test" }),
            description: String::new(),
            suggestions: vec![],
        };
        let approval = to_approval(&req, Path::new("C:/projeto"));
        assert_eq!(approval.kind, RequestKind::Permission);
        assert_eq!(approval.summary, "Rodou `cargo test`");
    }
}
