//! Seleção de texto na transcrição e popover flutuante de citação ("Citar").

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::ui::style;

impl PrumoApp {
    /// Detecta seleção de texto encerrada dentro da transcrição e abre o popover de "Citar".
    pub(crate) fn check_quote_selection(&mut self, _ctx: &egui::Context) {
        let captured = self.settled_selection.lock().unwrap().take();
        let Some(settled) = captured else {
            return;
        };
        let Some(transcript_rect) = self.transcript_rect else {
            return;
        };
        let Some((_, chat_id)) = self.selected.clone() else {
            return;
        };
        let trimmed = settled.text.trim();
        let inside = transcript_rect.contains(settled.pos)
            || settled.origin.is_some_and(|o| transcript_rect.contains(o));
        if trimmed.is_empty() || !inside {
            return;
        }
        self.pending_quote = Some(crate::app::PendingQuote {
            chat_id,
            text: trimmed.to_string(),
            comment: String::new(),
            pos: settled.pos + egui::vec2(0.0, 12.0),
            just_opened: true,
        });
    }

    /// Popover flutuante de "Citar" (estilo T3 Code): comentário opcional + Cancelar / Salvar.
    pub(crate) fn quote_popover(&mut self, ctx: &egui::Context) {
        let Some(mut pq) = self.pending_quote.take() else {
            return;
        };
        let width = 330.0;
        let screen = ctx.content_rect();
        let x = (pq.pos.x - width * 0.4).clamp(
            screen.left() + 12.0,
            (screen.right() - width - 12.0).max(screen.left() + 12.0),
        );
        let y = pq.pos.y.clamp(
            screen.top() + 12.0,
            (screen.bottom() - 150.0).max(screen.top() + 12.0),
        );

        let mut keep = true;
        let mut save = false;
        let mut clear_selection = false;
        let was_just_opened = pq.just_opened;

        let area_resp = egui::Area::new(egui::Id::unique("quote_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(style::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(egui::CornerRadius::same(10))
                    .shadow(ctx.global_style().visuals.window_shadow)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);

                        // Prévia compacta do trecho citado.
                        let snippet: String = pq
                            .text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(90)
                            .collect();
                        egui::Frame::new()
                            .fill(style::BG_SURFACE)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("\"{snippet}\""))
                                            .size(11.5)
                                            .italics()
                                            .color(style::TEXT_SECONDARY),
                                    )
                                    .selectable(false)
                                    .truncate(),
                                );
                            });
                        ui.add_space(6.0);

                        let (enter, esc) = ui.input(|i| {
                            (
                                i.key_pressed(egui::Key::Enter) && !i.modifiers.shift,
                                i.key_pressed(egui::Key::Escape),
                            )
                        });
                        let edit = egui::TextEdit::multiline(&mut pq.comment)
                            .id_salt("quote_comment")
                            .frame(egui::Frame::NONE)
                            .hint_text(
                                RichText::new("Adicionar um comentário opcional…")
                                    .color(style::TEXT_MUTED),
                            )
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .return_key(egui::KeyboardShortcut::new(
                                egui::Modifiers::SHIFT,
                                egui::Key::Enter,
                            ));
                        let resp = ui.add(edit);
                        if pq.just_opened {
                            resp.request_focus();
                            pq.just_opened = false;
                        }
                        if resp.has_focus() && enter {
                            save = true;
                        }
                        if esc {
                            keep = false;
                            clear_selection = true;
                        }

                        ui.add_space(8.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::primary_button(ui, "Salvar", true).clicked() {
                                save = true;
                            }
                            if style::ghost_button(
                                ui,
                                RichText::new("Cancelar").color(style::TEXT_SECONDARY),
                            )
                            .clicked()
                            {
                                keep = false;
                                clear_selection = true;
                            }
                        });
                    });
            });

        // Clicar fora fecha o popover.
        let clicked_outside = ctx.input(|i| {
            i.pointer.primary_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
        if clicked_outside && !was_just_opened {
            keep = false;
        }

        if save {
            ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .clear_selection();
            self.actions.push(Action::AddQuote(
                pq.chat_id,
                crate::chat::session::Quote {
                    text: pq.text,
                    comment: pq.comment.trim().to_string(),
                },
            ));
        } else if keep {
            self.pending_quote = Some(pq);
        } else if clear_selection {
            ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .clear_selection();
        }
    }
}
