//! Cartão de pedido do agente na transcrição: permissão de ferramenta, perguntas com opções ou
//! plano para aprovar. O visual segue `docs/DESIGN.md` (seção 6.3, "Pedido de permissão",
//! "Pergunta do agente" e "Plano para aprovar").

use eframe::egui::{self, RichText};
use egui_commonmark::CommonMarkCache;

use crate::app::Action;
use crate::chat::request::{self, ChoiceOption, Question, RequestKind};
use crate::chat::session::{Answer, Approval};
use crate::i18n::Language;
use crate::model::Provider;
use crate::sources::claude_transcript::DiffLine;
use crate::ui::{style, widgets};

use super::items::{code_block, diff_ui, summary_job};
use super::request_form;

#[allow(clippy::too_many_arguments)]
pub(super) fn request_card(
    ui: &mut egui::Ui,
    id: &str,
    provider: Provider,
    index: usize,
    approval: &mut Approval,
    cache: &mut CommonMarkCache,
    actions: &mut Vec<Action>,
    lang: Language,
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
                    RichText::new(title(provider, approval, lang))
                        .color(style::accent(ui))
                        .strong(),
                );
            });
            ui.add_space(4.0);
            match &mut approval.kind {
                RequestKind::Permission => {
                    tool_body(
                        ui,
                        &approval.summary,
                        &approval.detail,
                        &approval.diff,
                        lang,
                    );
                    permission_actions(ui, approval, &answer, actions, lang);
                }
                RequestKind::Choice { options, chosen } => {
                    tool_body(
                        ui,
                        &approval.summary,
                        &approval.detail,
                        &approval.diff,
                        lang,
                    );
                    if let Some(i) = choice_actions(ui, options) {
                        *chosen = Some(i);
                        actions.push(answer(Answer::Submit));
                    }
                }
                RequestKind::Questions(questions) => {
                    let active = (index == 0).then(|| request::active_question(questions));
                    for (qi, question) in questions.iter_mut().enumerate() {
                        let shortcuts = active == Some(qi);
                        ui.push_id(("pergunta", qi), |ui| {
                            question_ui(ui, question, shortcuts, lang);
                        });
                        ui.add_space(8.0);
                    }
                    let ready = request::all_answered(questions);
                    ui.add_space(2.0);
                    reply_actions(
                        ui,
                        Some((
                            &mut approval.reason,
                            lang.t(
                                "Motivo (opcional, ao não responder)",
                                "Reason (optional, when skipping)",
                            ),
                        )),
                        (lang.t("Responder", "Submit"), ready),
                        lang.t("Não responder", "Skip"),
                        &answer,
                        actions,
                    );
                }
                RequestKind::Plan(plan) => {
                    plan_body(ui, plan, cache);
                    ui.add_space(10.0);
                    plan_actions(ui, &mut approval.reason, &answer, actions, lang);
                }
                RequestKind::Form(form) => {
                    let enter = request_form::form_body(ui, &approval.summary, form, lang);
                    ui.add_space(8.0);
                    let clicked = request_form::form_actions(ui, lang.t("Enviar", "Submit"), lang);
                    match clicked {
                        Some(Answer::Submit) | None if clicked.is_some() || enter => {
                            if form.content_for(lang).is_ok() {
                                actions.push(answer(Answer::Submit));
                            } else {
                                // Com pendências, mostra os erros e foca o primeiro inválido.
                                form.attempted = true;
                                form.focus_invalid = true;
                            }
                        }
                        Some(other) => actions.push(answer(other)),
                        None => {}
                    }
                }
                RequestKind::Link(url) => {
                    request_form::link_body(ui, &approval.summary, url, lang);
                    ui.add_space(8.0);
                    if let Some(a) = request_form::form_actions(ui, lang.t("Concluí", "Done"), lang)
                    {
                        actions.push(answer(a));
                    }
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
    lang: Language,
) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(reason)
                .hint_text(lang.t(
                    "O que mudar (ao continuar planejando)",
                    "What to change (when continuing to plan)",
                ))
                .desired_width((ui.available_width() - 420.0).max(120.0)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::primary_button(
                ui,
                lang.t("Aprovar e aceitar edições", "Approve and accept edits"),
                true,
            )
            .on_hover_text(lang.t(
                "Sai do modo plano e passa para Aceitar edições",
                "Exits plan mode and switches to Accept edits",
            ))
            .clicked()
            {
                actions.push(answer(Answer::AllowAlways));
            }
            if style::secondary_button(ui, lang.t("Aprovar", "Approve"))
                .on_hover_text(lang.t(
                    "Sai do modo plano e continua pedindo permissão para editar",
                    "Exits plan mode and keeps asking permission to edit",
                ))
                .clicked()
            {
                actions.push(answer(Answer::Allow));
            }
            if style::ghost_button(ui, lang.t("Continuar planejando", "Keep planning")).clicked() {
                actions.push(answer(Answer::Deny));
            }
        });
    });
}

fn title(provider: Provider, approval: &Approval, lang: Language) -> String {
    let name = provider.label();
    match (lang, &approval.kind) {
        (Language::PtBr, RequestKind::Permission | RequestKind::Choice { .. }) => {
            format!("O {name} pede permissão")
        }
        (Language::En, RequestKind::Permission | RequestKind::Choice { .. }) => {
            format!("{name} requests permission")
        }
        (Language::PtBr, RequestKind::Questions(qs)) if qs.len() == 1 => {
            format!("O {name} tem uma pergunta")
        }
        (Language::En, RequestKind::Questions(qs)) if qs.len() == 1 => {
            format!("{name} has a question")
        }
        (Language::PtBr, RequestKind::Questions(qs)) => {
            format!("O {name} tem {} perguntas", qs.len())
        }
        (Language::En, RequestKind::Questions(qs)) => format!("{name} has {} questions", qs.len()),
        (Language::PtBr, RequestKind::Plan(_)) => format!("O {name} propõe um plano"),
        (Language::En, RequestKind::Plan(_)) => format!("{name} proposes a plan"),
        (Language::PtBr, RequestKind::Form(_) | RequestKind::Link(_))
            if !approval.detail.is_empty() =>
        {
            format!("O MCP {} pede informações", approval.detail)
        }
        (Language::En, RequestKind::Form(_) | RequestKind::Link(_))
            if !approval.detail.is_empty() =>
        {
            format!("MCP {} requests information", approval.detail)
        }
        // Sem servidor: a pergunta é do próprio agente (o `question` do OpenCode).
        (Language::PtBr, RequestKind::Form(_) | RequestKind::Link(_)) => {
            format!("O {name} pede informações")
        }
        (Language::En, RequestKind::Form(_) | RequestKind::Link(_)) => {
            format!("{name} requests information")
        }
    }
}

/// Resumo e o comando (ou o diff) do pedido de ferramenta.
fn tool_body(
    ui: &mut egui::Ui,
    summary: &str,
    detail: &str,
    diff: &Option<Vec<DiffLine>>,
    lang: Language,
) {
    ui.label(summary_job(ui, summary, style::TEXT_PRIMARY));
    ui.add_space(8.0);
    match diff {
        Some(diff) => diff_ui(ui, diff, lang),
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
    lang: Language,
) {
    ui.horizontal(|ui| {
        if approval.supports_reason {
            ui.add(
                egui::TextEdit::singleline(&mut approval.reason)
                    .hint_text(lang.t(
                        "Motivo (opcional, ao negar)",
                        "Reason (optional, when denying)",
                    ))
                    .desired_width((ui.available_width() - 330.0).max(120.0)),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::primary_button(ui, lang.t("Permitir", "Allow"), true).clicked() {
                actions.push(answer(Answer::Allow));
            }
            if approval.can_allow_always
                && style::secondary_button(ui, lang.t("Permitir sempre", "Always allow"))
                    .on_hover_text(lang.t(
                        "Aplica a regra sugerida pelo agente só nesta conversa",
                        "Applies the agent's suggested rule to this conversation only",
                    ))
                    .clicked()
            {
                actions.push(answer(Answer::AllowAlways));
            }
            if style::danger_ghost_button(ui, lang.t("Negar", "Deny")).clicked() {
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

/// Pergunta com as opções; `shortcuts` mostra os números (só na pergunta ativa do 1º cartão).
fn question_ui(ui: &mut egui::Ui, q: &mut Question, shortcuts: bool, lang: Language) {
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
            shortcuts,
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
            lang.t("Sua resposta…", "Your answer…")
        } else {
            lang.t("Outra resposta…", "Other answer…")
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
    if resp.has_focus() {
        // Anel de foco do teclado (DESIGN.md, seção 7).
        let rect = resp.rect;
        let painter = ui.painter();
        painter.rect_stroke(
            rect.expand(1.0),
            7.0,
            egui::Stroke::new(3.0, style::accent_soft(ui)),
            egui::StrokeKind::Outside,
        );
        painter.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.0, style::accent_line(ui)),
            egui::StrokeKind::Inside,
        );
    }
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
#[path = "request_card_tests.rs"]
pub(super) mod tests;
