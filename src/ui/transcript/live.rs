//! Estado ao vivo da sessão: streaming, pedidos de permissão, fila de envio e erros.

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::CommonMarkCache;

use crate::app::Action;
use crate::chat::session::{Answer, ChatSession};
use crate::model::Provider;
use crate::ui::{md_viewer, style, widgets};

use super::ASSISTANT_FG;
use super::items::{code_block, diff_ui, summary_job};
use super::markdown::preserve_chat_line_breaks;

pub(super) fn live_ui(
    ui: &mut egui::Ui,
    id: &str,
    chat: &mut ChatSession,
    cache: &mut CommonMarkCache,
    actions: &mut Vec<Action>,
    cwd: Option<&Path>,
) {
    if let Some(text) = &chat.streaming
        && !text.is_empty()
    {
        ui.add_space(8.0);
        ui.scope(|ui| {
            ui.visuals_mut().widgets.noninteractive.fg_stroke.color = ASSISTANT_FG;
            let linked = md_viewer::linkify_md_mentions(text, cwd, Some(id));
            let formatted = preserve_chat_line_breaks(&linked);
            style::markdown_viewer().show(ui, cache, &formatted);
        });
    }

    for (index, approval) in chat.approvals.iter_mut().enumerate() {
        ui.add_space(10.0);
        ui.push_id(("aprovacao", index), |ui| {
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
                        widgets::paint_logo(ui, chat.provider, rect);
                        ui.label(
                            RichText::new(format!("O {} pede permissão", chat.provider.label()))
                                .color(style::accent(ui))
                                .strong(),
                        );
                    });
                    ui.add_space(4.0);
                    ui.label(summary_job(ui, &approval.summary, style::TEXT_PRIMARY));
                    ui.add_space(8.0);
                    match &approval.diff {
                        Some(diff) => diff_ui(ui, diff),
                        None => code_block(ui, "pedido", &approval.detail),
                    }
                    ui.add_space(10.0);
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
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::Allow,
                                ));
                            }
                            if approval.can_allow_always
                                && style::secondary_button(ui, "Permitir sempre")
                                    .on_hover_text(
                                        "Aplica a regra sugerida pelo agente só nesta conversa",
                                    )
                                    .clicked()
                            {
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::AllowAlways,
                                ));
                            }
                            if style::danger_ghost_button(ui, "Negar").clicked() {
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::Deny,
                                ));
                            }
                        });
                    });
                });
        });
    }

    if chat.running && chat.pending_send.is_none() && chat.approvals.is_empty() {
        ui.add_space(10.0);
        working_indicator(ui);
    }

    let pending = chat.pending_send.iter().map(|msg| (None, msg));
    let queued = chat
        .queue
        .iter()
        .enumerate()
        .map(|(index, msg)| (Some(index), msg));
    for (index, msg) in pending.chain(queued) {
        let (status, color) = match index {
            Some(_) => ("Na fila", style::TEXT_SECONDARY),
            None if chat.running => ("Enviando…", style::TEXT_SECONDARY),
            None => ("Falha no envio", style::RED),
        };
        ui.add_space(8.0);
        let resp = egui::Frame::new()
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    style::pill(ui, status, color);
                    match msg.images.len() {
                        0 => {}
                        1 => {
                            ui.label(RichText::new("+1 imagem").color(style::TEXT_MUTED).small());
                        }
                        n => {
                            ui.label(
                                RichText::new(format!("+{n} imagens"))
                                    .color(style::TEXT_MUTED)
                                    .small(),
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(index) = index {
                            if style::ghost_button_small(ui, "Cancelar").clicked() {
                                actions.push(Action::CancelQueued(id.into(), index));
                            }
                        } else if !chat.running {
                            if style::ghost_button_small(ui, "Tentar novamente").clicked() {
                                actions.push(Action::RetrySend(id.into()));
                            }
                            if style::ghost_button_small(ui, "Descartar").clicked() {
                                actions.push(Action::DiscardSend(id.into()));
                            }
                        }
                    });
                });
                if !msg.text.is_empty() {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(RichText::new(&msg.text).color(style::TEXT_SECONDARY))
                            .wrap(),
                    );
                }
            });
        dashed_rect(ui, resp.response.rect, style::BORDER_STRONG);
    }

    if let Some(error) = &chat.error {
        ui.add_space(8.0);
        ui.colored_label(style::RED, error);
        if chat.provider == Provider::Codex
            && error.contains("sandbox do Windows")
            && style::secondary_button(ui, "Configurar sandbox do Windows").clicked()
        {
            actions.push(Action::SetupCodexSandbox(id.into()));
        }
        if crate::sources::account::looks_like_auth_error(error) {
            ui.add_space(4.0);
            let label = format!("Entrar no {}", chat.provider.label());
            if style::secondary_button(ui, label.as_str()).clicked() {
                actions.push(Action::OpenSettings(Some(
                    crate::ui::settings::SettingsPage::for_provider(chat.provider),
                )));
            }
        }
    }
}

/// "Trabalhando…" com um ponto pulsante na cor de assinatura e um brilho que corre pelo texto.
/// Só é desenhado com o turno rodando, então o repaint contínuo para junto.
fn working_indicator(ui: &mut egui::Ui) {
    let t = ui.input(|i| i.time) as f32;
    let accent = style::accent(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
        let pulse = 0.5 + 0.5 * (t * 4.0).sin();
        ui.painter().circle_filled(
            rect.center(),
            3.0 + pulse,
            style::with_alpha(accent, 0.55 + 0.45 * pulse),
        );
        let font = egui::TextStyle::Body.resolve(ui.style());
        let text = "Trabalhando…";
        let n = text.chars().count() as f32;
        // O brilho atravessa o texto a cada 1,6 s, com uma folga antes de recomeçar.
        let head = (t / 1.6).fract() * (n + 6.0) - 3.0;
        let mut job = egui::text::LayoutJob::default();
        for (i, ch) in text.chars().enumerate() {
            let d = ((i as f32 - head).abs() / 3.0).min(1.0);
            let color = style::lerp_color(style::TEXT_PRIMARY, style::TEXT_MUTED, d);
            job.append(
                &ch.to_string(),
                0.0,
                egui::TextFormat::simple(font.clone(), color),
            );
        }
        ui.label(job);
    });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(50));
}

/// Borda tracejada (mensagem na fila).
fn dashed_rect(ui: &egui::Ui, rect: egui::Rect, color: Color32) {
    let r = rect.shrink(0.5);
    let points = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    ui.painter().extend(egui::Shape::dashed_line(
        &points,
        egui::Stroke::new(1.0, color),
        5.0,
        4.0,
    ));
}
