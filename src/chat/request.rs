//! Pedidos do agente ao usuário: o que cada cartão mostra e o estado das escolhas feitas nele.
//!
//! Os adaptadores convertem o pedido do provider num `RequestKind`. O cartão guarda as escolhas
//! nele, e na resposta o adaptador recebe o pedido inteiro de volta para montar o formato dele.

use crate::i18n::Language;

/// O que o agente pede.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestKind {
    /// Usar uma ferramenta: Permitir, Permitir sempre e Negar.
    Permission,
    /// Uma ou mais perguntas com opções e texto livre.
    Questions(Vec<Question>),
    /// Plano em Markdown: aprovar (com ou sem aceitar edições) ou continuar planejando.
    Plan(String),
    /// Formulário de um servidor MCP (elicitação); o nome do servidor fica em `detail`.
    Form(super::form::Form),
    /// Link para abrir e confirmar (elicitação MCP por URL); o servidor fica em `detail`.
    Link(String),
    /// Permissão com opções próprias do agente (ACP): um botão por opção.
    Choice {
        options: Vec<ChoiceOption>,
        /// Opção clicada, enviada com `Answer::Submit`.
        chosen: Option<usize>,
    },
}

/// Opção de um pedido ACP (`name` e `kind` do `session/request_permission`).
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceOption {
    pub label: String,
    /// `allow_once`, `allow_always`, `reject_once`, `reject_always` ou outro valor do agente.
    pub kind: String,
}

impl ChoiceOption {
    pub fn is_reject(&self) -> bool {
        self.kind.starts_with("reject")
    }
}

impl RequestKind {
    /// Pede só permissão (Permitir/Negar ou as opções do agente), não uma resposta.
    pub fn is_permission(&self) -> bool {
        matches!(self, Self::Permission | Self::Choice { .. })
    }

    /// O que o agente espera, para o aviso do Windows ("Claude tem uma pergunta").
    pub fn waiting_text(&self) -> &'static str {
        self.waiting_text_for(Language::PtBr)
    }

    /// O que o agente espera, traduzido para o idioma da interface.
    pub fn waiting_text_for(&self, lang: Language) -> &'static str {
        match self {
            Self::Permission | Self::Choice { .. } => lang.t("pede aprovação", "requests approval"),
            Self::Questions(_) => lang.t("tem uma pergunta", "has a question"),
            Self::Plan(_) => lang.t("propõe um plano", "proposes a plan"),
            Self::Form(_) | Self::Link(_) => lang.t("pede informações", "requests information"),
        }
    }
}

/// Pergunta com opções (Claude `AskUserQuestion`, Codex `requestUserInput`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Question {
    /// Chave da resposta no protocolo: o texto da pergunta no Claude, o `id` no Codex.
    pub id: String,
    /// Rótulo curto ("Cor", "Banco").
    pub header: String,
    pub text: String,
    pub options: Vec<QuestionOption>,
    /// Aceita mais de uma opção.
    pub multi: bool,
    /// Aceita uma resposta digitada ("Outra").
    pub allow_other: bool,
    /// A resposta digitada é segredo (campo mascarado).
    pub secret: bool,
    /// Opções marcadas, na ordem de `options`.
    pub selected: Vec<bool>,
    /// Resposta digitada.
    pub other: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

impl Question {
    pub fn new(id: String, header: String, text: String, options: Vec<QuestionOption>) -> Self {
        let selected = vec![false; options.len()];
        Self {
            id,
            header,
            text,
            options,
            selected,
            ..Self::default()
        }
    }

    /// Marca a opção `index`. Na escolha única, desmarca as outras e limpa o texto livre.
    pub fn toggle(&mut self, index: usize) {
        if index >= self.selected.len() {
            return;
        }
        if self.multi {
            self.selected[index] = !self.selected[index];
        } else {
            let on = !self.selected[index];
            self.selected.fill(false);
            self.selected[index] = on;
            if on {
                self.other.clear();
            }
        }
    }

    /// Digitar na escolha única troca a opção marcada pela resposta livre.
    pub fn typed_other(&mut self) {
        if !self.multi && !self.other.trim().is_empty() {
            self.selected.fill(false);
        }
    }

    /// Rótulos escolhidos e, por último, o texto livre.
    pub fn answers(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .options
            .iter()
            .zip(&self.selected)
            .filter(|(_, on)| **on)
            .map(|(o, _)| o.label.clone())
            .collect();
        let other = self.other.trim();
        if self.allow_other && !other.is_empty() {
            out.push(other.to_string());
        }
        out
    }

    pub fn is_answered(&self) -> bool {
        !self.answers().is_empty()
    }
}

/// Pergunta que recebe os atalhos de número: a primeira sem resposta, ou a última.
pub fn active_question(questions: &[Question]) -> usize {
    questions
        .iter()
        .position(|q| !q.is_answered())
        .unwrap_or(questions.len().saturating_sub(1))
}

/// Todas as perguntas têm resposta.
pub fn all_answered(questions: &[Question]) -> bool {
    questions.iter().all(Question::is_answered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(multi: bool) -> Question {
        let opts = ["Azul", "Verde", "Roxo"]
            .map(|l| QuestionOption {
                label: l.into(),
                description: String::new(),
            })
            .to_vec();
        let mut q = Question::new("Qual cor?".into(), "Cor".into(), "Qual cor?".into(), opts);
        q.multi = multi;
        q.allow_other = true;
        q
    }

    #[test]
    fn escolha_unica_troca_a_opcao_e_o_texto_livre() {
        let mut q = question(false);
        assert!(!q.is_answered());
        q.toggle(0);
        q.toggle(1);
        assert_eq!(q.answers(), ["Verde"]);
        q.other = "Laranja".into();
        q.typed_other();
        assert_eq!(q.answers(), ["Laranja"]);
        q.toggle(2);
        assert_eq!(q.answers(), ["Roxo"]);
        assert!(q.other.is_empty());
    }

    #[test]
    fn escolha_multipla_junta_opcoes_e_texto_livre() {
        let mut q = question(true);
        q.toggle(0);
        q.toggle(2);
        q.other = " Laranja ".into();
        assert_eq!(q.answers(), ["Azul", "Roxo", "Laranja"]);
        q.toggle(0);
        assert_eq!(q.answers(), ["Roxo", "Laranja"]);
    }

    #[test]
    fn texto_livre_so_conta_quando_permitido() {
        let mut q = question(false);
        q.allow_other = false;
        q.other = "Laranja".into();
        assert!(!q.is_answered());
        assert!(!all_answered(&[q]));
    }

    #[test]
    fn aviso_diz_o_que_o_agente_espera() {
        assert_eq!(RequestKind::Permission.waiting_text(), "pede aprovação");
        assert_eq!(
            RequestKind::Questions(vec![question(false)]).waiting_text(),
            "tem uma pergunta"
        );
        assert_eq!(
            RequestKind::Plan("x".into()).waiting_text(),
            "propõe um plano"
        );
        assert_eq!(
            RequestKind::Link("u".into()).waiting_text(),
            "pede informações"
        );
        let choice = RequestKind::Choice {
            options: vec![],
            chosen: None,
        };
        assert!(choice.is_permission());
        assert!(!RequestKind::Plan("x".into()).is_permission());
    }
}
