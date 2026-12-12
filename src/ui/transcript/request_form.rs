//! Corpo do cartão de elicitação MCP: formulário com os campos do `requestedSchema` ou link
//! para abrir, e a linha de ações (Enviar/Concluí, Recusar e Cancelar).

use eframe::egui::{self, RichText};

use crate::chat::form::{FieldKind, Form, FormField};
use crate::chat::session::Answer;
use crate::i18n::Language;
use crate::ui::style;

use super::request_card::option_row;

/// Mensagem do servidor e os campos. Devolve `true` quando o Enter num campo de texto pediu o
/// envio. Antes da primeira tentativa a pendência aparece discreta no fim; depois, em vermelho
/// junto a cada campo, com o foco no primeiro inválido.
pub(super) fn form_body(ui: &mut egui::Ui, message: &str, form: &mut Form, lang: Language) -> bool {
    message_label(ui, message);
    let focus = if std::mem::take(&mut form.focus_invalid) {
        form.first_invalid(lang)
    } else {
        None
    };
    let attempted = form.attempted;
    let mut enter = false;
    for (i, field) in form.fields.iter_mut().enumerate() {
        ui.add_space(8.0);
        ui.push_id(("campo", i), |ui| {
            enter |= field_ui(ui, field, focus == Some(i), lang);
            if attempted && let Some(error) = field.error(lang) {
                ui.label(RichText::new(error).size(12.0).color(style::RED));
            }
        });
    }
    if !attempted && let Err(pending) = form.content_for(lang) {
        ui.add_space(6.0);
        ui.label(RichText::new(pending).size(12.0).color(style::TEXT_MUTED));
    }
    enter
}

/// Ações do formulário e do link: Cancelar e Recusar (ghost) e o envio (primário, sempre
/// clicável: com pendências, o formulário mostra os erros em vez de enviar).
pub(super) fn form_actions(ui: &mut egui::Ui, submit: &str, lang: Language) -> Option<Answer> {
    let mut out = None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if style::primary_button(ui, submit, true).clicked() {
            out = Some(Answer::Submit);
        }
        if style::ghost_button(ui, lang.t("Recusar", "Decline"))
            .on_hover_text(lang.t(
                "Responde que você não quer informar",
                "Replies that you decline to answer",
            ))
            .clicked()
        {
            out = Some(Answer::Deny);
        }
        if style::ghost_button(ui, lang.t("Cancelar", "Cancel"))
            .on_hover_text(lang.t(
                "Fecha o pedido sem responder; o turno continua",
                "Dismisses the request without answering; the turn goes on",
            ))
            .clicked()
        {
            out = Some(Answer::Cancel);
        }
    });
    out
}

/// Mensagem do servidor e o link, com o botão para abrir no navegador.
pub(super) fn link_body(ui: &mut egui::Ui, message: &str, url: &str, lang: Language) {
    message_label(ui, message);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if style::secondary_button(ui, lang.t("Abrir link", "Open link")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        ui.add(
            egui::Label::new(
                RichText::new(url)
                    .monospace()
                    .size(12.0)
                    .color(style::TEXT_SECONDARY),
            )
            .truncate(),
        )
        .on_hover_text(url);
    });
    ui.add_space(2.0);
    ui.label(
        RichText::new(lang.t(
            "Depois de terminar no navegador, clique em Concluí.",
            "After finishing in the browser, click Done.",
        ))
        .size(12.0)
        .color(style::TEXT_MUTED),
    );
}

fn message_label(ui: &mut egui::Ui, message: &str) {
    if !message.is_empty() {
        ui.add(egui::Label::new(RichText::new(message).color(style::TEXT_PRIMARY)).wrap());
    }
}

/// Desenha o campo; `focus` pede o foco nele. Devolve `true` com Enter num campo de texto.
fn field_ui(ui: &mut egui::Ui, field: &mut FormField, focus: bool, lang: Language) -> bool {
    if field.kind == FieldKind::Bool {
        let label = field.label().to_string();
        let resp = option_row(
            ui,
            0,
            false,
            field.checked,
            true,
            &label,
            &field.description,
        );
        if focus {
            resp.request_focus();
        }
        if resp.clicked() {
            field.checked = !field.checked;
        }
        return false;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(field.label())
                .color(style::TEXT_PRIMARY)
                .strong(),
        );
        if field.required {
            ui.label(
                RichText::new(lang.t("obrigatório", "required"))
                    .size(11.0)
                    .color(style::TEXT_MUTED),
            );
        }
    });
    if !field.description.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(&field.description)
                    .size(12.0)
                    .color(style::TEXT_SECONDARY),
            )
            .wrap(),
        );
    }
    ui.add_space(2.0);
    let submitted = |ui: &egui::Ui, resp: egui::Response| {
        if focus {
            resp.request_focus();
        }
        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    };
    match &field.kind {
        FieldKind::Text { format, .. } => {
            let hint = match format.as_deref() {
                Some("email") => lang.t("nome@exemplo.com", "name@example.com"),
                Some("uri") => "https://…",
                Some("date") => lang.t("AAAA-MM-DD", "YYYY-MM-DD"),
                Some("date-time") => lang.t("AAAA-MM-DDThh:mm:ssZ", "YYYY-MM-DDThh:mm:ssZ"),
                _ => "",
            };
            let resp = ui.add(
                egui::TextEdit::singleline(&mut field.text)
                    .hint_text(hint)
                    .desired_width(ui.available_width()),
            );
            submitted(ui, resp)
        }
        FieldKind::Number { integer, .. } => {
            let hint = if *integer { "0" } else { lang.t("0,0", "0.0") };
            let resp = ui.add(
                egui::TextEdit::singleline(&mut field.text)
                    .hint_text(hint)
                    .desired_width(160.0),
            );
            submitted(ui, resp)
        }
        FieldKind::Choice { options, multi } => {
            let multi = *multi;
            let mut clicked = None;
            for (i, (_, label)) in options.iter().enumerate() {
                let resp = option_row(ui, i, false, field.selected[i], multi, label, "");
                if focus && i == 0 {
                    resp.request_focus();
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
            if let Some(i) = clicked {
                field.toggle(i);
            }
            false
        }
        FieldKind::Bool => false,
    }
}
