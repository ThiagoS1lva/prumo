//! Estado ao vivo da sessão: streaming, pedidos de permissão, fila de envio e erros.

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::CommonMarkCache;

use crate::app::Action;
use crate::chat::session::ChatSession;
use crate::i18n::{Language, chat as chat_i18n};
use crate::model::Provider;
use crate::ui::{md_viewer, style};

use super::ASSISTANT_FG;
use super::markdown::preserve_chat_line_breaks;
use super::request_card;

#[allow(clippy::too_many_arguments)]
pub(super) fn live_ui(
    ui: &mut egui::Ui,
    id: &str,
    chat: &mut ChatSession,
    cache: &mut CommonMarkCache,
    actions: &mut Vec<Action>,
    cwd: Option<&Path>,
    lang: Language,
) {
    if let Some(text) = &chat.streaming
        && !text.is_empty()
    {
        ui.add_space(8.0);
        ui.scope(|ui| {
            ui.visuals_mut().widgets.noninteractive.fg_stroke.color = ASSISTANT_FG;
            let linked = md_viewer::linkify_file_mentions(text, cwd, Some(id));
            let formatted = preserve_chat_line_breaks(&linked);
            style::markdown_viewer().show(ui, cache, &formatted);
        });
    }

    let provider = chat.provider;
    for (index, approval) in chat.approvals.iter_mut().enumerate() {
        ui.add_space(10.0);
        ui.push_id(("aprovacao", index), |ui| {
            request_card::request_card(ui, id, provider, index, approval, cache, actions, lang);
        });
    }

    if chat.running && chat.pending_send.is_none() && chat.approvals.is_empty() {
        ui.add_space(10.0);
        if let Some((attempt, next)) = chat.live_stats().and_then(|s| s.retry.as_ref()) {
            ui.weak(chat_i18n::retry_at(lang, *attempt, next));
        } else {
            working_indicator(ui, lang);
        }
    }

    let pending = chat.pending_send.iter().map(|msg| (None, msg));
    let queued = chat
        .queue
        .iter()
        .enumerate()
        .map(|(index, msg)| (Some(index), msg));
    for (index, msg) in pending.chain(queued) {
        let (status, color) = match index {
            Some(_) => (lang.t("Na fila", "Queued"), style::TEXT_SECONDARY),
            None if chat.running => (lang.t("Enviando…", "Sending…"), style::TEXT_SECONDARY),
            None => (lang.t("Falha no envio", "Send failed"), style::RED),
        };
        ui.add_space(8.0);
        let resp = egui::Frame::new()
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    style::pill(ui, status, color);
                    if !msg.images.is_empty() {
                        ui.label(
                            RichText::new(chat_i18n::plus_images(lang, msg.images.len()))
                                .color(style::TEXT_MUTED)
                                .small(),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(index) = index {
                            if style::ghost_button_small(ui, lang.t("Cancelar", "Cancel")).clicked()
                            {
                                actions.push(Action::CancelQueued(id.into(), index));
                            }
                        } else if !chat.running {
                            if style::ghost_button_small(ui, lang.t("Tentar novamente", "Retry"))
                                .clicked()
                            {
                                actions.push(Action::RetrySend(id.into()));
                            }
                            if style::ghost_button_small(ui, lang.t("Descartar", "Discard"))
                                .clicked()
                            {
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

    if chat.auth_login {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(crate::i18n::settings::complete_login_in_terminal(lang));
        });
    } else if let Some(error) = &chat.error {
        ui.add_space(8.0);
        ui.colored_label(style::RED, error);
        if chat.provider == Provider::Codex
            && error.contains("sandbox do Windows")
            && style::secondary_button(
                ui,
                lang.t("Configurar sandbox do Windows", "Set up Windows sandbox"),
            )
            .clicked()
        {
            actions.push(Action::SetupCodexSandbox(id.into()));
        }
        if chat.provider == Provider::Opencode
            && crate::sources::account::looks_like_auth_error(error)
        {
            // `auth_required` do ACP: `opencode acp --login` num console e reenvio da mensagem.
            ui.add_space(4.0);
            ui.label(chat_i18n::opencode_needs_login(lang));
            let label = chat_i18n::sign_in_to(lang, chat.provider.label());
            if style::primary_button(ui, &label, true).clicked() {
                actions.push(Action::Opencode(crate::app::OpencodeAction::Login(Some(
                    id.into(),
                ))));
            }
        } else if crate::sources::account::looks_like_auth_error(error) {
            ui.add_space(4.0);
            let label = chat_i18n::sign_in_to(lang, chat.provider.label());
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
fn working_indicator(ui: &mut egui::Ui, lang: Language) {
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
        let text = lang.t("Trabalhando…", "Working…");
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
