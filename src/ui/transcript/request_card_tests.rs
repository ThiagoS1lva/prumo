//! Testes de clique do cartão de pedido (`request_card`).

use super::*;
use crate::chat::request::QuestionOption;

/// Desenha o cartão num quadro e devolve as ações e a posição de cada texto pintado.
pub(crate) struct CardHarness {
    pub ctx: egui::Context,
    pub actions: Vec<Action>,
    pub texts: Vec<(String, egui::Pos2)>,
    cache: CommonMarkCache,
}

impl CardHarness {
    pub fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            actions: Vec::new(),
            texts: Vec::new(),
            cache: CommonMarkCache::default(),
        }
    }

    pub fn frame(&mut self, approval: &mut Approval, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let actions = &mut self.actions;
        let cache = &mut self.cache;
        let mut out = self.ctx.run_ui(input, |ui| {
            request_card(
                ui,
                "conversa",
                Provider::Claude,
                0,
                approval,
                cache,
                actions,
                Language::PtBr,
            );
        });
        out.textures_delta.clear();
        self.texts = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .collect();
    }

    pub fn pos(&self, text: &str) -> egui::Pos2 {
        self.texts
            .iter()
            .find(|(t, _)| t == text)
            .unwrap_or_else(|| panic!("texto {text:?} não desenhado: {:?}", self.texts))
            .1
    }

    /// Move o mouse até o texto e clica (o egui só entrega o clique com o hover anterior).
    pub fn click(&mut self, approval: &mut Approval, text: &str) {
        let pos = self.pos(text);
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(approval, vec![egui::Event::PointerMoved(pos)]);
        self.frame(approval, vec![btn(true)]);
        self.frame(approval, vec![btn(false)]);
        self.frame(approval, vec![]);
    }
}

fn opts(labels: &[&str]) -> Vec<QuestionOption> {
    labels
        .iter()
        .map(|l| QuestionOption {
            label: (*l).into(),
            description: format!("Escolher {l}"),
        })
        .collect()
}

pub(crate) fn questions_approval() -> Approval {
    let mut cor = Question::new(
        "Qual cor?".into(),
        "Cor".into(),
        "Qual cor?".into(),
        opts(&["Azul", "Verde"]),
    );
    cor.allow_other = true;
    let mut frutas = Question::new(
        "Quais frutas?".into(),
        "Frutas".into(),
        "Quais frutas?".into(),
        opts(&["Maçã", "Pera", "Uva"]),
    );
    frutas.multi = true;
    frutas.allow_other = true;
    Approval::request(
        "r1".into(),
        RequestKind::Questions(vec![cor, frutas]),
        "2 perguntas para você".into(),
    )
}

fn answers(approval: &Approval) -> Vec<Vec<String>> {
    match &approval.kind {
        RequestKind::Questions(qs) => qs.iter().map(Question::answers).collect(),
        _ => unreachable!(),
    }
}

#[test]
fn clicar_nas_opcoes_marca_e_responder_envia() {
    let mut approval = questions_approval();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    assert!(h.texts.iter().any(|(t, _)| t == "O Claude tem 2 perguntas"));

    // Sem todas as respostas, Responder não faz nada.
    h.click(&mut approval, "Responder");
    assert!(h.actions.is_empty());

    h.click(&mut approval, "Azul");
    h.click(&mut approval, "Verde");
    h.click(&mut approval, "Maçã");
    h.click(&mut approval, "Escolher Pera");
    assert_eq!(answers(&approval), [vec!["Verde"], vec!["Maçã", "Pera"]]);

    h.click(&mut approval, "Responder");
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(id, 0, Answer::Submit)] if id == "conversa"
    ));
}

#[test]
fn nao_responder_envia_recusa() {
    let mut approval = questions_approval();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    h.click(&mut approval, "Não responder");
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(_, 0, Answer::Deny)]
    ));
}

#[test]
fn plano_mostra_o_markdown_e_as_tres_acoes() {
    let mut approval = Approval::request(
        "r1".into(),
        RequestKind::Plan(
            "## Passos

1. Criar `ola.txt`
"
            .into(),
        ),
        "Plano pronto para revisar".into(),
    );
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    assert!(h.texts.iter().any(|(t, _)| t == "O Claude propõe um plano"));
    assert!(h.texts.iter().any(|(t, _)| t == "Passos"));
    for (label, want) in [
        ("Aprovar e aceitar edições", "always"),
        ("Aprovar", "allow"),
        ("Continuar planejando", "deny"),
    ] {
        h.actions.clear();
        h.click(&mut approval, label);
        let got = match h.actions.as_slice() {
            [Action::AnswerApproval(_, 0, Answer::AllowAlways)] => "always",
            [Action::AnswerApproval(_, 0, Answer::Allow)] => "allow",
            [Action::AnswerApproval(_, 0, Answer::Deny)] => "deny",
            _ => "nada",
        };
        assert_eq!(got, want, "{label}");
    }
}

#[test]
fn formulario_mcp_so_envia_com_o_obrigatorio() {
    let form = crate::chat::form::Form::from_schema(&serde_json::json!({
        "type": "object", "required": ["projeto"],
        "properties": {
            "projeto": {"type": "string", "title": "Projeto", "enum": ["loja", "blog"]},
            "publico": {"type": "boolean", "title": "Público"},
        },
    }));
    let mut approval = Approval::request(
        "r1".into(),
        RequestKind::Form(form),
        "Qual projeto usar?".into(),
    );
    approval.detail = "supabase-app".into();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    assert!(
        h.texts
            .iter()
            .any(|(t, _)| t == "O MCP supabase-app pede informações")
    );
    h.click(&mut approval, "Enviar");
    assert!(
        h.actions.is_empty(),
        "Enviar não pode valer sem o obrigatório"
    );
    // A tentativa mostra o erro junto ao campo e põe o foco na primeira opção dele.
    assert!(h.texts.iter().any(|(t, _)| t == "Preencha \"Projeto\"."));
    assert!(
        h.ctx.memory(|m| m.focused()).is_some(),
        "foco no campo inválido"
    );
    h.click(&mut approval, "blog");
    h.click(&mut approval, "Público");
    h.click(&mut approval, "Enviar");
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(_, 0, Answer::Submit)]
    ));
    let RequestKind::Form(form) = &approval.kind else {
        unreachable!()
    };
    assert_eq!(
        form.content().unwrap(),
        serde_json::json!({"projeto": "blog", "publico": true})
    );

    // Sem servidor, a pergunta é do próprio agente (o `question` do OpenCode).
    approval.detail.clear();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    assert!(
        h.texts
            .iter()
            .any(|(t, _)| t == "O Claude pede informações")
    );
}

#[test]
fn formulario_cancela_e_envia_com_enter() {
    let schema = serde_json::json!({
        "type": "object", "required": ["nome"],
        "properties": {"nome": {"type": "string", "title": "Nome"}},
    });
    let new = || {
        Approval::request(
            "r1".into(),
            RequestKind::Form(crate::chat::form::Form::from_schema(&schema)),
            "Como se chama?".into(),
        )
    };
    let mut approval = new();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.click(&mut approval, "Cancelar");
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(_, 0, Answer::Cancel)]
    ));

    // Enter no campo de texto envia quando não há pendência.
    let mut approval = new();
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.click(&mut approval, "Enviar");
    assert!(h.actions.is_empty());
    let key = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    h.frame(&mut approval, vec![egui::Event::Text("Ana".into())]);
    h.frame(&mut approval, vec![key(true), key(false)]);
    h.frame(&mut approval, vec![]);
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(_, 0, Answer::Submit)]
    ));
}

#[test]
fn opcao_propria_do_agente_envia_a_escolhida() {
    let mut approval = Approval::permission(
        "call-1".into(),
        "Rodar `npm install`".into(),
        "npm install".into(),
        None,
        false,
        false,
    );
    approval.kind = RequestKind::Choice {
        options: ["Permitir", "Permitir neste projeto", "Negar"]
            .iter()
            .zip(["allow_once", "allow_project", "reject_once"])
            .map(|(l, k)| crate::chat::request::ChoiceOption {
                label: (*l).into(),
                kind: k.into(),
            })
            .collect(),
        chosen: None,
    };
    let mut h = CardHarness::new();
    h.frame(&mut approval, vec![]);
    h.frame(&mut approval, vec![]);
    h.click(&mut approval, "Permitir neste projeto");
    assert!(matches!(
        h.actions.as_slice(),
        [Action::AnswerApproval(_, 0, Answer::Submit)]
    ));
    assert!(matches!(
        approval.kind,
        RequestKind::Choice {
            chosen: Some(1),
            ..
        }
    ));
}
