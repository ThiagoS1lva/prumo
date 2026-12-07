//! Seleção de texto na transcrição e popover flutuante de citação ("Citar").

use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::ui::style;

/// Largura do menu de botão direito sobre o texto selecionado.
const MENU_WIDTH: f32 = 128.0;

impl PrumoApp {
    /// Guarda a seleção de texto encerrada dentro da transcrição. Quem abre o "Citar" é o menu de
    /// botão direito (`quote_menu`); selecionar só para copiar não abre mais nada.
    pub(crate) fn check_quote_selection(&mut self, ctx: &egui::Context) {
        // Um novo clique descarta a seleção guardada; o arrasto que a refaz termina depois.
        if self.quote_menu.is_none() && ctx.input(|i| i.pointer.primary_pressed()) {
            self.quote_selection = None;
        }
        let captured = self.settled_selection.lock().unwrap().take();
        let Some(settled) = captured else {
            return;
        };
        let trimmed = settled.text.trim();
        let pane = self.workspace.pane_containing(settled.pos).or_else(|| {
            settled
                .origin
                .and_then(|o| self.workspace.pane_containing(o))
        });
        let Some((_, chat_id)) = pane.and_then(|p| p.conversation.clone()) else {
            return;
        };
        if trimmed.is_empty() {
            return;
        }
        self.quote_selection = Some((chat_id, trimmed.to_string()));
    }

    /// Menu de botão direito sobre o texto selecionado: "Copiar" e "Citar". "Citar" abre o
    /// popover de comentário (`quote_popover`).
    pub(crate) fn quote_menu(&mut self, ctx: &egui::Context) {
        let open_at = ctx.input(|i| {
            i.pointer
                .button_clicked(egui::PointerButton::Secondary)
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(pos) = open_at {
            let current = self
                .workspace
                .pane_containing(pos)
                .and_then(|p| p.conversation.as_ref())
                .map(|(_, id)| id);
            self.quote_menu = self
                .quote_selection
                .as_ref()
                .is_some_and(|(id, _)| Some(id) == current)
                .then_some(pos);
        }
        let Some(pos) = self.quote_menu else {
            return;
        };
        let Some((chat_id, text)) = self.quote_selection.clone() else {
            self.quote_menu = None;
            return;
        };

        let screen = ctx.content_rect();
        let x = pos.x.clamp(
            screen.left() + 8.0,
            (screen.right() - MENU_WIDTH - 8.0).max(screen.left() + 8.0),
        );
        let y = pos.y.clamp(
            screen.top() + 8.0,
            (screen.bottom() - 80.0).max(screen.top() + 8.0),
        );
        let lang = self.config.language;
        let mut copy = false;
        let mut quote = false;
        let area = egui::Area::new(egui::Id::unique("quote_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(style::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(egui::CornerRadius::same(8))
                    .shadow(ctx.global_style().visuals.window_shadow)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_width(MENU_WIDTH - 8.0);
                        for (label, flag) in [
                            (lang.t("Copiar", "Copy"), &mut copy),
                            (lang.t("Citar", "Quote"), &mut quote),
                        ] {
                            let resp = ui.add_sized(
                                [ui.available_width(), 26.0],
                                egui::Button::new(RichText::new(label).color(style::TEXT_PRIMARY))
                                    .fill(egui::Color32::TRANSPARENT)
                                    .stroke(egui::Stroke::NONE),
                            );
                            *flag |= resp.clicked();
                        }
                    });
            });

        let (pressed_outside, esc) = ctx.input(|i| {
            (
                i.pointer.primary_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !area.response.rect.contains(p)),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if copy {
            ctx.copy_text(text);
            self.quote_menu = None;
        } else if quote {
            self.quote_menu = None;
            self.pending_quote = Some(crate::app::PendingQuote {
                chat_id,
                text,
                comment: String::new(),
                pos: egui::pos2(x, y),
                just_opened: true,
            });
        } else if pressed_outside || esc {
            self.quote_menu = None;
            self.quote_selection = None;
        }
    }

    /// Popover flutuante de "Citar" (estilo T3 Code): comentário opcional + Cancelar / Salvar.
    pub(crate) fn quote_popover(&mut self, ctx: &egui::Context) {
        let Some(mut pq) = self.pending_quote.take() else {
            return;
        };
        let lang = self.config.language;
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
                                RichText::new(lang.t(
                                    "Adicionar um comentário opcional…",
                                    "Add an optional comment…",
                                ))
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
                            if style::primary_button(ui, lang.t("Salvar", "Save"), true).clicked() {
                                save = true;
                            }
                            if style::ghost_button(
                                ui,
                                RichText::new(lang.t("Cancelar", "Cancel"))
                                    .color(style::TEXT_SECONDARY),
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
