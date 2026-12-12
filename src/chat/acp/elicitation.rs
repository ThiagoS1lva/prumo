//! Perguntas em formulário do OpenCode (`elicitation/create` com `mode: "form"`). O cartão é o
//! mesmo das elicitações MCP do Claude e do Codex; a resposta é `accept` com o `content`
//! validado, `decline` (Recusar) ou `cancel` (interrupção ou fim do processo). As respostas não
//! são gravadas em disco.

use serde_json::Value;

use super::super::acp_protocol;
use super::super::backend::{Answer, Approval, BackendEvent, ChatBackend};
use super::super::form::Form;
use super::super::request::RequestKind;
use super::{AcpBackend, Profile};
use crate::sources::claude_transcript::Item;

impl AcpBackend {
    pub(super) fn handle_elicitation(
        &mut self,
        id: Value,
        params: &Value,
        out: &mut Vec<BackendEvent>,
    ) {
        // Só o perfil do OpenCode anuncia `elicitation.form`.
        if !matches!(self.profile, Profile::Opencode { .. }) {
            self.items.push(Item::Notice {
                text: format!("Pedido do {} não suportado", self.provider().label()),
                detail: Some("elicitation/create: o Prumo recusou este pedido.".into()),
            });
            self.send_line(&acp_protocol::method_not_found(&id, "elicitation/create"));
            return;
        }
        // Só formulários: o OpenCode não manda `url`, e um link sem cartão próprio é recusado.
        if params["mode"].as_str().is_some_and(|m| m != "form") {
            self.send_line(&acp_protocol::elicitation_result(&id, "decline", None));
            return;
        }
        self.flush_chunk(out);
        let key = format!("elicitation-{id}");
        let summary = params["message"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        let form = Form::from_schema(&params["requestedSchema"]);
        let approval = Approval::request(key.clone(), RequestKind::Form(form), summary);
        self.pending_elicitations.insert(key, id);
        out.push(BackendEvent::Approval(approval));
    }

    /// Responde a pergunta do cartão; `false` se o cartão não era de uma pergunta.
    pub(super) fn answer_elicitation(&mut self, approval: &Approval, answer: Answer) -> bool {
        let Some(id) = self.pending_elicitations.remove(&approval.id) else {
            return false;
        };
        let (action, content) = match (&approval.kind, answer) {
            (_, Answer::Deny) => ("decline", None),
            (_, Answer::Cancel) => ("cancel", None),
            (RequestKind::Form(form), _) => match form.content() {
                Ok(content) => ("accept", Some(content)),
                Err(_) => ("decline", None),
            },
            _ => ("cancel", None),
        };
        self.send_line(&acp_protocol::elicitation_result(&id, action, content));
        true
    }

    /// Interrupção ou encerramento: as perguntas abertas são canceladas, nunca respondidas.
    pub(super) fn cancel_elicitations(&mut self) {
        let ids: Vec<Value> = self
            .pending_elicitations
            .drain()
            .map(|(_, id)| id)
            .collect();
        for id in ids {
            self.send_line(&acp_protocol::elicitation_result(&id, "cancel", None));
        }
    }

    fn send_line(&mut self, line: &str) {
        if let Some(p) = &mut self.process {
            let _ = p.send_raw(line);
        }
    }
}
