//! Compositor do chat em cartão único: editor com destaque de Markdown ao vivo, alternância de
//! prévia renderizada, seletores discretos de modelo/esforço/modo, barra de contexto e Enviar/Parar.
//! Enter envia, Shift+Enter quebra a linha, Esc interrompe.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Key, KeyboardShortcut, Margin, Modifiers,
    RichText, Stroke, TextFormat,
    text::{LayoutJob, TextWrapping},
};
use egui_commonmark::CommonMarkViewer;

use crate::app::{Action, PrumoApp};
use crate::chat::session::SelectOption;
use crate::chat::{self, EFFORTS, MODELS, MODES};
use crate::model::Provider;
use crate::ui::style;

impl PrumoApp {
    pub(crate) fn composer(&mut self, ui: &mut egui::Ui, id: &str) {
        self.handle_favorite_shortcuts(ui, id);
        let (
            provider,
            model,
            effort,
            mode,
            running,
            context,
            outside,
            models,
            efforts,
            can_switch_provider,
        ) = match self.chats.get(id) {
            Some(c) => (
                c.provider,
                c.model.clone(),
                c.effort.clone(),
                c.mode.clone(),
                c.running,
                c.context,
                c.changed_outside,
                c.available_models(),
                c.available_efforts(),
                c.is_new && c.items().is_empty() && !c.running,
            ),
            None => (
                Provider::Claude,
                self.config.model.clone(),
                self.config.effort.clone(),
                self.config.permission_mode.clone(),
                false,
                None,
                false,
                MODELS
                    .iter()
                    .map(|(v, l)| SelectOption {
                        value: v.map(str::to_string),
                        label: (*l).to_string(),
                    })
                    .collect(),
                EFFORTS
                    .iter()
                    .map(|(v, l)| SelectOption {
                        value: v.map(str::to_string),
                        label: (*l).to_string(),
                    })
                    .collect(),
                false,
            ),
        };
        if outside {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(251, 191, 36, 16))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(251, 191, 36, 110),
                ))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Conversa alterada fora do Prumo.").color(style::AMBER),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::ghost_button(ui, "Ignorar")
                                .on_hover_text("Continuar daqui sem as mensagens de fora")
                                .clicked()
                            {
                                self.actions.push(Action::IgnoreOutsideChange(id.into()));
                            }
                            if style::primary_button(ui, "Recarregar", true)
                                .on_hover_text("Reler a conversa e reabrir o chat")
                                .clicked()
                            {
                                self.actions.push(Action::ReloadChat(id.into()));
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        let edit_id = ui.make_persistent_id(("compositor", id));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        let border = if focused {
            style::ACCENT
        } else {
            style::BORDER_STRONG
        };

        let mut has_text = false;
        let mut draft_non_empty = false;

        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                let previewing = self.preview_draft;
                let draft_text = match self.chats.get(id) {
                    Some(c) => c.draft.clone(),
                    None => self.draft.clone(),
                };
                draft_non_empty = !draft_text.trim().is_empty();
                if !draft_non_empty && self.preview_draft {
                    self.preview_draft = false;
                }

                if previewing && draft_non_empty {
                    egui::ScrollArea::vertical()
                        .id_salt(("compositor_previa", id))
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            CommonMarkViewer::new().show(ui, &mut self.markdown, &draft_text);
                        });
                    has_text = !outside;
                } else {
                    let draft = match self.chats.get_mut(id) {
                        Some(c) => &mut c.draft,
                        None => &mut self.draft,
                    };
                    let hint = if running {
                        "Mensagem para depois deste turno (vai para a fila)".to_string()
                    } else {
                        format!(
                            "Escreva para o {} (Markdown · Enter envia · Shift+Enter quebra linha)",
                            provider.label()
                        )
                    };
                    let mut layouter =
                        |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                            let job = markdown_layout_job(buf.as_str(), wrap_width);
                            ui.fonts_mut(|f| f.layout_job(job))
                        };
                    let edit = egui::TextEdit::multiline(draft)
                        .id(edit_id)
                        .frame(egui::Frame::NONE)
                        .hint_text(RichText::new(hint).color(style::TEXT_MUTED))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .layouter(&mut layouter)
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                    let resp = ui.add(edit);
                    // Com a conversa alterada por fora, enviar espera Recarregar ou Ignorar.
                    has_text = !draft.trim().is_empty() && !outside;
                    let (enter, esc) = ui.input(|i| {
                        (
                            i.key_pressed(Key::Enter) && !i.modifiers.shift,
                            i.key_pressed(Key::Escape),
                        )
                    });
                    if resp.has_focus() && enter && has_text {
                        self.actions.push(Action::SendChat(id.into()));
                    }
                    // Esc interrompe quando o foco está no compositor ou em lugar nenhum.
                    let focus_elsewhere = ui.memory(|m| m.focused().is_some()) && !resp.has_focus();
                    if esc && running && !focus_elsewhere {
                        self.actions.push(Action::Interrupt(id.into()));
                    }
                }

                ui.add_space(6.0);
                ui.painter().hline(
                    ui.available_rect_before_wrap().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0, style::BORDER),
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    self.model_effort_picker(
                        ui,
                        crate::ui::model_picker::PickerContext {
                            id,
                            provider,
                            model,
                            effort,
                            live_models: &models,
                            live_efforts: &efforts,
                            can_switch_provider,
                        },
                    );
                    mode_picker(ui, id, &mode, &mut self.actions);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if running { "Pôr na fila" } else { "Enviar" };
                        if style::primary_button(ui, label, has_text).clicked() {
                            self.actions.push(Action::SendChat(id.into()));
                        }
                        if running
                            && style::danger_button(ui, "Parar")
                                .on_hover_text("Interromper o turno (Esc)")
                                .clicked()
                        {
                            self.actions.push(Action::Interrupt(id.into()));
                        }
                        if draft_non_empty {
                            let toggle = if self.preview_draft {
                                "Editar"
                            } else {
                                "Prévia"
                            };
                            if style::ghost_button(
                                ui,
                                RichText::new(toggle)
                                    .size(12.0)
                                    .color(style::TEXT_SECONDARY),
                            )
                            .on_hover_text("Alternar entre edição e prévia renderizada do Markdown")
                            .clicked()
                            {
                                self.preview_draft = !self.preview_draft;
                            }
                        }
                        if let Some((used, max)) = context {
                            context_bar(ui, used, max);
                        }
                    });
                });
            });
    }
}

/// Destaque de Markdown ao vivo para o `TextEdit`, preservando cada caractere 1-para-1 para não
/// deslocar o cursor nem a seleção.
fn markdown_layout_job(text: &str, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: wrap_width,
            ..Default::default()
        },
        ..Default::default()
    };

    let body = TextFormat::simple(
        FontId::new(13.5, FontFamily::Proportional),
        style::TEXT_PRIMARY,
    );
    let muted = TextFormat::simple(
        FontId::new(13.5, FontFamily::Proportional),
        style::TEXT_MUTED,
    );
    let accent = TextFormat::simple(FontId::new(13.5, FontFamily::Proportional), style::ACCENT);
    let heading = TextFormat::simple(FontId::new(15.0, FontFamily::Proportional), Color32::WHITE);
    let quote = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: style::TEXT_SECONDARY,
        italics: true,
        ..Default::default()
    };
    let code_block = TextFormat {
        font_id: FontId::new(12.5, FontFamily::Monospace),
        color: Color32::from_rgb(203, 213, 225),
        background: style::BG_CODE,
        ..Default::default()
    };
    let inline_code = TextFormat {
        font_id: FontId::new(12.5, FontFamily::Monospace),
        color: Color32::from_rgb(147, 197, 253),
        background: style::BG_CODE,
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: Color32::WHITE,
        underline: Stroke::NONE,
        ..Default::default()
    };

    let mut in_fence = false;
    for chunk in text.split_inclusive('\n') {
        let trimmed = chunk.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            job.append(chunk, 0.0, accent.clone());
            continue;
        }
        if in_fence {
            job.append(chunk, 0.0, code_block.clone());
            continue;
        }
        if trimmed.starts_with('#') {
            job.append(chunk, 0.0, heading.clone());
            continue;
        }
        if trimmed.starts_with('>') {
            job.append(chunk, 0.0, quote.clone());
            continue;
        }
        // Destaque inline simples (`código` e **negrito**).
        let bytes = chunk.as_bytes();
        let mut i = 0;
        let mut start = 0;
        while i < bytes.len() {
            if bytes[i] == b'`'
                && let Some(rel_end) = chunk[i + 1..].find('`')
            {
                if i > start {
                    job.append(&chunk[start..i], 0.0, body.clone());
                }
                let end = i + 1 + rel_end + 1;
                job.append(&chunk[i..end], 0.0, inline_code.clone());
                i = end;
                start = end;
                continue;
            }
            if chunk[i..].starts_with("**")
                && let Some(rel_end) = chunk[i + 2..].find("**")
            {
                if i > start {
                    job.append(&chunk[start..i], 0.0, body.clone());
                }
                let inner_end = i + 2 + rel_end;
                let end = inner_end + 2;
                job.append("**", 0.0, muted.clone());
                job.append(&chunk[i + 2..inner_end], 0.0, bold_fmt.clone());
                job.append("**", 0.0, muted.clone());
                i = end;
                start = end;
                continue;
            }
            i += chunk[i..].chars().next().map_or(1, char::len_utf8);
        }
        if start < chunk.len() {
            job.append(&chunk[start..], 0.0, body.clone());
        }
    }
    job
}

/// Seletor de modo de permissão em pílula, com popup alinhado acima do botão.
fn mode_picker(ui: &mut egui::Ui, id: &str, current: &str, actions: &mut Vec<Action>) {
    let label = chat::mode_label(current);
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.5),
        style::TEXT_SECONDARY,
    );
    let width = 10.0 + galley.size().x + 18.0;
    let (rect, btn) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::click());
    let btn = btn.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if btn.hovered() {
            style::BG_SURFACE_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        ui.painter().galley(
            egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            style::TEXT_SECONDARY,
        );
        let cx = rect.right() - 9.0;
        let cy = rect.center().y;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(cx - 3.0, cy + 1.5),
                egui::pos2(cx + 3.0, cy + 1.5),
                egui::pos2(cx, cy - 2.0),
            ],
            style::TEXT_MUTED,
            Stroke::NONE,
        ));
    }

    egui::Popup::from_toggle_button_response(&btn)
        .align(egui::RectAlign::TOP_START)
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::new()
                .fill(style::BG_SIDEBAR)
                .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(4)),
        )
        .show(|ui| {
            ui.set_min_width(156.0);
            for (value, text) in MODES {
                let active = value == current;
                let (r, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 28.0),
                    egui::Sense::click(),
                );
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if ui.is_rect_visible(r) {
                    if active {
                        ui.painter().rect_filled(
                            r,
                            CornerRadius::same(6),
                            style::BG_SURFACE_ACTIVE,
                        );
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(6), style::BG_SURFACE_HOVER);
                    }
                    ui.painter().text(
                        egui::pos2(r.left() + 10.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(13.0),
                        if active {
                            Color32::WHITE
                        } else {
                            style::TEXT_PRIMARY
                        },
                    );
                }
                if resp.clicked() {
                    if !active {
                        actions.push(Action::SetChatMode(id.into(), value.to_string()));
                    }
                    ui.close();
                }
            }
        });
}

/// Barrinha de uso da janela de contexto; âmbar acima de 80%.
fn context_bar(ui: &mut egui::Ui, used: u64, max: u64) {
    let fraction = if max == 0 {
        0.0
    } else {
        (used as f32 / max as f32).clamp(0.0, 1.0)
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(64.0, 5.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, style::BG_SURFACE_ACTIVE);
    let mut fill = rect;
    fill.set_width(rect.width() * fraction);
    let color = if fraction > 0.8 {
        style::AMBER
    } else {
        style::TEXT_SECONDARY
    };
    painter.rect_filled(fill, 3.0, color);
    resp.on_hover_text(format!(
        "Contexto: {} de {} tokens ({:.0}%)",
        thousands(used),
        thousands(max),
        fraction * 100.0
    ));
    ui.label(
        RichText::new("Contexto")
            .size(11.5)
            .color(style::TEXT_MUTED),
    );
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn separa_milhares() {
        assert_eq!(super::thousands(44_685), "44.685");
        assert_eq!(super::thousands(1_000_000), "1.000.000");
        assert_eq!(super::thousands(12), "12");
    }

    #[test]
    fn markdown_layouter_preserva_texto_exato() {
        let input = "# Título\nTexto com `codigo` e **negrito**\n```rust\nfn a() {}\n```\n";
        let job = super::markdown_layout_job(input, 400.0);
        assert_eq!(job.text, input);
        assert!(job.sections.len() >= 5);
    }
}
