//! Corpo do cartão de elicitação MCP: formulário com os campos do `requestedSchema` ou link
//! para abrir. As ações (Enviar/Concluí e Recusar) ficam em `request_card`.

use eframe::egui::{self, RichText};

use crate::chat::form::{FieldKind, Form, FormField};
use crate::ui::style;

use super::request_card::option_row;

/// Mensagem do servidor e os campos. Devolve se o formulário pode ser enviado.
pub(super) fn form_body(ui: &mut egui::Ui, message: &str, form: &mut Form) -> bool {
    message_label(ui, message);
    for (i, field) in form.fields.iter_mut().enumerate() {
        ui.add_space(8.0);
        ui.push_id(("campo", i), |ui| field_ui(ui, field));
    }
    match form.content() {
        Ok(_) => true,
        Err(pending) => {
            ui.add_space(6.0);
            ui.label(RichText::new(pending).size(12.0).color(style::TEXT_MUTED));
            false
        }
    }
}

/// Mensagem do servidor e o link, com o botão para abrir no navegador.
pub(super) fn link_body(ui: &mut egui::Ui, message: &str, url: &str) {
    message_label(ui, message);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if style::secondary_button(ui, "Abrir link").clicked() {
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
        RichText::new("Depois de terminar no navegador, clique em Concluí.")
            .size(12.0)
            .color(style::TEXT_MUTED),
    );
}

fn message_label(ui: &mut egui::Ui, message: &str) {
    if !message.is_empty() {
        ui.add(egui::Label::new(RichText::new(message).color(style::TEXT_PRIMARY)).wrap());
    }
}

fn field_ui(ui: &mut egui::Ui, field: &mut FormField) {
    if field.kind == FieldKind::Bool {
        let label = field.label().to_string();
        if option_row(
            ui,
            0,
            false,
            field.checked,
            true,
            &label,
            &field.description,
        )
        .clicked()
        {
            field.checked = !field.checked;
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(field.label())
                .color(style::TEXT_PRIMARY)
                .strong(),
        );
        if field.required {
            ui.label(
                RichText::new("obrigatório")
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
    match &field.kind {
        FieldKind::Text { format, .. } => {
            let hint = match format.as_deref() {
                Some("email") => "nome@exemplo.com",
                Some("uri") => "https://…",
                Some("date") => "AAAA-MM-DD",
                Some("date-time") => "AAAA-MM-DDThh:mm:ssZ",
                _ => "",
            };
            ui.add(
                egui::TextEdit::singleline(&mut field.text)
                    .hint_text(hint)
                    .desired_width(ui.available_width()),
            );
        }
        FieldKind::Number { integer, .. } => {
            let hint = if *integer { "0" } else { "0,0" };
            ui.add(
                egui::TextEdit::singleline(&mut field.text)
                    .hint_text(hint)
                    .desired_width(160.0),
            );
        }
        FieldKind::Choice { options, multi } => {
            let multi = *multi;
            let mut clicked = None;
            for (i, (_, label)) in options.iter().enumerate() {
                if option_row(ui, i, false, field.selected[i], multi, label, "").clicked() {
                    clicked = Some(i);
                }
            }
            if let Some(i) = clicked {
                field.toggle(i);
            }
        }
        FieldKind::Bool => {}
    }
}
