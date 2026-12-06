//! Cartão de pedido do agente na transcrição: permissão de ferramenta, perguntas com opções ou
//! plano para aprovar. O visual segue `docs/DESIGN.md` (seção 6.3, "Pedido de permissão",
//! "Pergunta do agente" e "Plano para aprovar").

use eframe::egui::{self, RichText};
use egui_commonmark::CommonMarkCache;

use crate::app::Action;
use crate::chat::request::{self, ChoiceOption, Question, RequestKind};
use crate::chat::session::{Answer, Approval};
use crate::model::Provider;
use crate::sources::claude_transcript::DiffLine;
use crate::ui::{style, widgets};

use super::items::{code_block, diff_ui, summary_job};
use super::request_form;

pub(super) fn request_card(
    ui: &mut egui::Ui,
    id: &str,
    provider: Provider,
    index: usize,
    approval: &mut Approval,
    cache: &mut CommonMarkCache,
    actions: &mut Vec<Action>,
) {
    let answer = |a: Answer| Action::AnswerApproval(id.into(), index, a);
    egui::Frame::new()
        .fill(style::accent_soft(ui))
        .stroke(egui::Stroke::new(1.0, style::accent_line(ui)))
        .corner_radius(12)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                widgets::paint_logo(ui, provider, rect);
                ui.label(
                    RichText::new(title(provider, approval))
                        .color(style::accent(ui))
                        .strong(),
                );
            });
            ui.add_space(4.0);
            match &mut approval.kind {
                RequestKind::Permission => {
                    tool_body(ui, &approval.summary, &approval.detail, &approval.diff);
                    permission_actions(ui, approval, &answer, actions);
                }
                RequestKind::Choice { options, chosen } => {
                    tool_body(ui, &approval.summary, &approval.detail, &approval.diff);
                    if let Some(i) = choice_actions(ui, options) {
                        *chosen = Some(i);
                        actions.push(answer(Answer::Submit));
                    }
                }
                RequestKind::Questions(questions) => {
                    for (qi, question) in questions.iter_mut().enumerate() {
                        ui.push_id(("pergunta", qi), |ui| question_ui(ui, question));
                        ui.add_space(8.0);
                    }
                    let ready = request::all_answered(questions);
                    ui.add_space(2.0);
                    reply_actions(
                        ui,
                        Some((&mut approval.reason, "Motivo (opcional, ao não responder)")),
                        ("Responder", ready),
                        "Não responder",
                        &answer,
                        actions,
                    );
                }
                RequestKind::Plan(plan) => {
                    plan_body(ui, plan, cache);
                    ui.add_space(10.0);
                    plan_actions(ui, &mut approval.reason, &answer, actions);
                }
                RequestKind::Form(form) => {
                    let ready = request_form::form_body(ui, &approval.summary, form);
                    ui.add_space(8.0);
                    reply_actions(ui, None, ("Enviar", ready), "Recusar", &answer, actions);
                }
                RequestKind::Link(url) => {
                    request_form::link_body(ui, &approval.summary, url);
                    ui.add_space(8.0);
                    reply_actions(ui, None, ("Concluí", true), "Recusar", &answer, actions);
                }
            }
        });
}

/// Plano em Markdown num bloco com rolagem própria, para não empurrar as ações para longe.
fn plan_body(ui: &mut egui::Ui, plan: &str, cache: &mut CommonMarkCache) {
    egui::Frame::new()
        .fill(style::BG_CODE)
        .stroke(egui::Stroke::new(1.0, style::BORDER))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("plano")
                .max_height(360.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    style::markdown_viewer().show(ui, cache, plan);
                });
        });
}

fn plan_actions(
    ui: &mut egui::Ui,
    reason: &mut String,
    answer: &dyn Fn(Answer) -> Action,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(reason)
                .hint_text("O que mudar (ao continuar planejando)")
                .desired_width((ui.available_width() - 420.0).max(120.0)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::primary_button(ui, "Aprovar e aceitar edições", true)
                .on_hover_text("Sai do modo plano e passa para Aceitar edições")
                .clicked()
            {
                actions.push(answer(Answer::AllowAlways));
            }
            if style::secondary_button(ui, "Aprovar")
                .on_hover_text("Sai do modo plano e continua pedindo permissão para editar")
                .clicked()
            {
                actions.push(answer(Answer::Allow));
            }
            if style::ghost_button(ui, "Continuar planejando").clicked() {
                actions.push(answer(Answer::Deny));
            }
        });
    });
}

fn title(provider: Provider, approval: &Approval) -> String {
    let name = provider.label();
    match &approval.kind {
        RequestKind::Permission | RequestKind::Choice { .. } => {
            format!("O {name} pede permissão")
        }
        RequestKind::Questions(qs) if qs.len() == 1 => format!("O {name} tem uma pergunta"),
        RequestKind::Questions(qs) => format!("O {name} tem {} perguntas", qs.len()),
        RequestKind::Plan(_) => format!("O {name} propõe um plano"),
        RequestKind::Form(_) | RequestKind::Link(_) if !approval.detail.is_empty() => {
            format!("O MCP {} pede informações", approval.detail)
        }
        RequestKind::Form(_) | RequestKind::Link(_) => "Um MCP pede informações".into(),
    }
}

/// Resumo e o comando (ou o diff) do pedido de ferramenta.
fn tool_body(ui: &mut egui::Ui, summary: &str, detail: &str, diff: &Option<Vec<DiffLine>>) {
    ui.label(summary_job(ui, summary, style::TEXT_PRIMARY));
    ui.add_space(8.0);
    match diff {
        Some(diff) => diff_ui(ui, diff),
        None => code_block(ui, "pedido", detail),
    }
    ui.add_space(10.0);
}

/// Um botão por opção do agente, na ordem dele: recusas em vermelho, o resto secundário.
/// Devolve a opção clicada.
fn choice_actions(ui: &mut egui::Ui, options: &[ChoiceOption]) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        for (i, opt) in options.iter().enumerate() {
            let resp = if opt.is_reject() {
                style::danger_ghost_button(ui, opt.label.as_str())
            } else {
                style::secondary_button(ui, opt.label.as_str())
            };
            if resp.clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

fn permission_actions(
    ui: &mut egui::Ui,
    approval: &mut Approval,
    answer: &dyn Fn(Answer) -> Action,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        if approval.supports_reason {
            ui.add(
                egui::TextEdit::singleline(&mut approval.reason)
                    .hint_text("Motivo (opcional, ao negar)")
                    .desired_width((ui.available_width() - 330.0).max(120.0)),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::primary_button(ui, "Permitir", true).clicked() {
                actions.push(answer(Answer::Allow));
            }
            if approval.can_allow_always
                && style::secondary_button(ui, "Permitir sempre")
                    .on_hover_text("Aplica a regra sugerida pelo agente só nesta conversa")
                    .clicked()
            {
                actions.push(answer(Answer::AllowAlways));
            }
            if style::danger_ghost_button(ui, "Negar").clicked() {
                actions.push(answer(Answer::Deny));
            }
        });
    });
}

/// Linha de ações dos pedidos que não são permissão: motivo, recusa (ghost) e envio (primário).
pub(super) fn reply_actions(
    ui: &mut egui::Ui,
    reason: Option<(&mut String, &str)>,
    (submit, ready): (&str, bool),
    refuse: &str,
    answer: &dyn Fn(Answer) -> Action,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        if let Some((reason, hint)) = reason {
            ui.add(
                egui::TextEdit::singleline(reason)
                    .hint_text(hint)
                    .desired_width((ui.available_width() - 260.0).max(120.0)),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::primary_button(ui, submit, ready).clicked() {
                actions.push(answer(Answer::Submit));
            }
            if style::ghost_button(ui, refuse).clicked() {
                actions.push(answer(Answer::Deny));
            }
        });
    });
}

fn question_ui(ui: &mut egui::Ui, q: &mut Question) {
    ui.horizontal_wrapped(|ui| {
        if !q.header.is_empty() {
            tag(ui, &q.header);
        }
        ui.add(egui::Label::new(RichText::new(&q.text).color(style::TEXT_PRIMARY).strong()).wrap());
    });
    ui.add_space(2.0);
    let mut clicked = None;
    for (i, opt) in q.options.iter().enumerate() {
        if option_row(
            ui,
            i,
            true,
            q.selected[i],
            q.multi,
            &opt.label,
            &opt.description,
        )
        .clicked()
        {
            clicked = Some(i);
        }
    }
    if let Some(i) = clicked {
        q.toggle(i);
    }
    if q.allow_other {
        ui.add_space(2.0);
        let hint = if q.options.is_empty() {
            "Sua resposta…"
        } else {
            "Outra resposta…"
        };
        let edit = egui::TextEdit::singleline(&mut q.other)
            .hint_text(hint)
            .password(q.secret)
            .desired_width(ui.available_width());
        if ui.add(edit).changed() {
            q.typed_other();
        }
    }
}

/// Etiqueta curta em mono com borda (cabeçalho da pergunta, nome do campo).
pub(super) fn tag(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, style::BORDER_STRONG))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .monospace()
                    .size(11.0)
                    .color(style::TEXT_SECONDARY),
            );
        });
}

/// Linha clicável de opção: marcador, rótulo, descrição e (com `shortcut`) o número do atalho.
pub(super) fn option_row(
    ui: &mut egui::Ui,
    index: usize,
    shortcut: bool,
    on: bool,
    multi: bool,
    label: &str,
    description: &str,
) -> egui::Response {
    let accent = style::accent(ui);
    let resp = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("opcao", index))
                .sense(egui::Sense::click()),
            |ui| {
                let hovered = ui.response().hovered();
                egui::Frame::new()
                    .fill(if hovered {
                        style::BG_HOVER
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(14.0, 16.0), egui::Sense::hover());
                            paint_marker(ui, rect, on, multi, accent);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 28.0).max(40.0));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(label).color(style::TEXT_PRIMARY),
                                    )
                                    .wrap()
                                    .selectable(false),
                                );
                                if !description.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(description)
                                                .size(12.0)
                                                .color(style::TEXT_SECONDARY),
                                        )
                                        .wrap()
                                        .selectable(false),
                                    );
                                }
                            });
                            if shortcut && index < 9 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        style::kbd(ui, &(index + 1).to_string());
                                    },
                                );
                            }
                        });
                    });
            },
        )
        .response;
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_marker(ui: &egui::Ui, rect: egui::Rect, on: bool, multi: bool, accent: egui::Color32) {
    let c = egui::pos2(rect.center().x, rect.top() + 9.0);
    let painter = ui.painter();
    let color = if on { accent } else { style::BORDER_STRONG };
    let stroke = egui::Stroke::new(1.5, color);
    if multi {
        let r = egui::Rect::from_center_size(c, egui::vec2(13.0, 13.0));
        if on {
            painter.rect_filled(r, 3.0, accent);
        } else {
            painter.rect_stroke(r, 3.0, stroke, egui::StrokeKind::Inside);
        }
    } else {
        painter.circle_stroke(c, 6.5, stroke);
        if on {
            painter.circle_filled(c, 3.5, accent);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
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
}
