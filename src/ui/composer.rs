//! Compositor do chat em cartão único: editor com Markdown ao vivo (listas `• `, negrito real,
//! itálico, títulos, código) + alternância de prévia renderizada, seletor unificado de
//! provider/modelo/esforço, seletor de modo alinhado e Enviar/Parar.
//! Enter envia, Shift+Enter quebra a linha, Esc interrompe.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Key, KeyboardShortcut, Margin, Modifiers,
    RichText, Stroke, TextFormat,
    text::{CCursor, CCursorRange, LayoutJob, TextWrapping},
};

use crate::app::{Action, PrumoApp};
use crate::chat::session::SelectOption;
use crate::chat::{self, EFFORTS, MODELS, MODES};
use crate::model::Provider;
use crate::ui::style;

impl PrumoApp {
    pub(crate) fn composer(&mut self, ui: &mut egui::Ui, id: &str) {
        self.handle_favorite_shortcuts(ui, id);
        let (provider, model, effort, mode, running, outside, models, efforts, can_switch_provider) =
            match self.chats.get(id) {
                Some(c) => (
                    c.provider,
                    c.model.clone(),
                    c.effort.clone(),
                    c.mode.clone(),
                    c.running,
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
        let focus_t = ui.ctx().animate_bool_with_time(
            ui.make_persistent_id(("focus_border", id)),
            focused,
            0.15,
        );
        let border = style::lerp_color(style::BORDER_STRONG, style::ACCENT, focus_t);

        let quotes_snapshot: Vec<crate::chat::session::Quote> = match self.chats.get(id) {
            Some(c) => c.quotes.clone(),
            None => self.quotes.clone(),
        };
        let has_quotes = !quotes_snapshot.is_empty();
        let mut has_text = false;

        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Cartões de citações anexadas acima do editor.
                if !quotes_snapshot.is_empty() {
                    for (idx, q) in quotes_snapshot.iter().enumerate() {
                        egui::Frame::new()
                            .fill(style::BG_SIDEBAR)
                            .stroke(Stroke::new(1.0, style::BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(3.0, 16.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        bar_rect,
                                        CornerRadius::same(2),
                                        style::ACCENT,
                                    );
                                    let preview: String =
                                        q.text.split_whitespace().collect::<Vec<_>>().join(" ");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if style::ghost_button(
                                                ui,
                                                RichText::new("x")
                                                    .size(11.5)
                                                    .color(style::TEXT_MUTED),
                                            )
                                            .on_hover_text("Remover citação")
                                            .clicked()
                                            {
                                                self.actions
                                                    .push(Action::RemoveQuote(id.into(), idx));
                                            }
                                            ui.with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&preview)
                                                                .size(12.0)
                                                                .italics()
                                                                .color(style::TEXT_SECONDARY),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        },
                                    );
                                });
                                if !q.comment.is_empty() {
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&q.comment)
                                                .size(12.5)
                                                .color(style::TEXT_PRIMARY),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        ui.add_space(4.0);
                    }
                    ui.add_space(2.0);
                }

                let (enter, shift_enter, esc) = ui.input(|i| {
                    (
                        i.key_pressed(Key::Enter) && !i.modifiers.shift,
                        i.key_pressed(Key::Enter) && i.modifiers.shift,
                        i.key_pressed(Key::Escape),
                    )
                });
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
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let job = markdown_layout_job(buf.as_str(), wrap_width);
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let mut output = egui::TextEdit::multiline(draft)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new(hint).color(style::TEXT_MUTED))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter)
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                    .show(ui);

                // Regras de entrada ao vivo (estilo T3 Code): `- ` / `* ` vira `• ` na hora,
                // e Shift+Enter continua a lista automaticamente.
                if output.response.changed() {
                    let cursor: usize = output
                        .cursor_range
                        .map(|r| r.primary.index.into())
                        .unwrap_or_else(|| draft.chars().count());
                    if let Some(new_cursor) = apply_markdown_input_rules(draft, cursor, shift_enter)
                    {
                        output
                            .state
                            .cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(new_cursor))));
                        output.state.store(ui.ctx(), output.response.id);
                    }
                }

                let resp = output.response;
                // Com a conversa alterada por fora, enviar espera Recarregar ou Ignorar.
                has_text = (!draft.trim().is_empty() || has_quotes) && !outside;
                if resp.has_focus() && enter && has_text {
                    self.actions.push(Action::SendChat(id.into()));
                }
                // Esc interrompe quando o foco está no compositor ou em lugar nenhum.
                let focus_elsewhere = ui.memory(|m| m.focused().is_some()) && !resp.has_focus();
                if esc && running && !focus_elsewhere {
                    self.actions.push(Action::Interrupt(id.into()));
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
                    });
                });
            });
    }
}

/// Converte bullets visuais (`• `) de volta para Markdown padrão (`- `) antes de enviar ao modelo.
pub fn normalize_bullets_to_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let rest = &line[indent_len..];
        if let Some(after) = rest.strip_prefix("• ") {
            out.push_str(&line[..indent_len]);
            out.push_str("- ");
            out.push_str(after);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Regras de entrada de Markdown ao vivo (estilo T3 Code):
/// - digitar `- ` ou `* ` no começo da linha vira `• ` imediatamente;
/// - `Shift+Enter` numa linha com `• texto` continua a lista com `• ` na nova linha;
/// - `Shift+Enter` numa linha só com `• ` encerra a lista.
fn apply_markdown_input_rules(
    text: &mut String,
    cursor_chars: usize,
    shift_enter: bool,
) -> Option<usize> {
    let byte_pos = char_to_byte_index(text, cursor_chars);
    let before = &text[..byte_pos];

    // 1. Shift+Enter: continua ou encerra lista com `• `.
    if shift_enter && before.ends_with('\n') {
        let prev_end = byte_pos - 1;
        let prev_start = before[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        let prev_line = &text[prev_start..prev_end];
        let indent_len = prev_line.len() - prev_line.trim_start_matches([' ', '\t']).len();
        let rest = &prev_line[indent_len..];
        if let Some(content) = rest.strip_prefix("• ") {
            let indent = prev_line[..indent_len].to_string();
            if content.trim().is_empty() {
                // Linha de bullet vazia: remove o bullet e a quebra extra.
                text.replace_range(prev_start..byte_pos, "");
                return Some(text[..prev_start].chars().count());
            }
            let prefix = format!("{indent}• ");
            let added_chars = prefix.chars().count();
            text.insert_str(byte_pos, &prefix);
            return Some(cursor_chars + added_chars);
        }
    }

    // 2. `- ` ou `* ` no início da linha -> `• `.
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line_before = &text[line_start..byte_pos];
    let indent_len = line_before.len() - line_before.trim_start_matches([' ', '\t']).len();
    let trimmed = &line_before[indent_len..];
    if trimmed == "- " || trimmed == "* " {
        let replace_start = line_start + indent_len;
        text.replace_range(replace_start..byte_pos, "• ");
        // `- ` (2 chars) -> `• ` (2 chars): cursor permanece no mesmo índice em caracteres.
        return Some(cursor_chars);
    }

    None
}

fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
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
    let bullet_fmt = TextFormat::simple(FontId::new(15.0, style::bold_family()), Color32::WHITE);
    let italic_fmt = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: Color32::from_rgb(225, 229, 238),
        italics: true,
        ..Default::default()
    };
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
        font_id: FontId::new(13.5, style::bold_family()),
        color: Color32::WHITE,
        ..Default::default()
    };

    let mut in_fence = false;
    for chunk in text.split_inclusive('\n') {
        let indent_len = chunk.len() - chunk.trim_start_matches([' ', '\t']).len();
        let trimmed = &chunk[indent_len..];

        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            job.append(chunk, 0.0, accent.clone());
            continue;
        }
        if in_fence {
            job.append(chunk, 0.0, code_block.clone());
            continue;
        }
        // Títulos `# `, `## `, `### ` em negrito real e tamanho graduado.
        if let Some(hashes) = heading_prefix_len(trimmed) {
            let size = match hashes {
                1 => 18.0,
                2 => 16.0,
                _ => 14.5,
            };
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            let prefix_end = indent_len + hashes + 1;
            let hash_fmt = TextFormat::simple(
                FontId::new(size, FontFamily::Proportional),
                style::TEXT_MUTED,
            );
            let title_fmt =
                TextFormat::simple(FontId::new(size, style::bold_family()), Color32::WHITE);
            job.append(&chunk[indent_len..prefix_end], 0.0, hash_fmt);
            job.append(&chunk[prefix_end..], 0.0, title_fmt);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append("> ", 0.0, accent.clone());
            job.append(rest, 0.0, quote.clone());
            continue;
        }

        let mut slice = chunk;
        if let Some(rest) = trimmed.strip_prefix("• ") {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append("• ", 0.0, bullet_fmt.clone());
            slice = rest;
        } else if let Some(num_end) = ordered_list_prefix_len(trimmed) {
            if indent_len > 0 {
                job.append(&chunk[..indent_len], 0.0, body.clone());
            }
            job.append(&trimmed[..num_end], 0.0, accent.clone());
            slice = &trimmed[num_end..];
        }

        append_inline_markdown(
            slice,
            &mut job,
            &body,
            &muted,
            &bold_fmt,
            &italic_fmt,
            &inline_code,
        );
    }
    job
}

fn heading_prefix_len(s: &str) -> Option<usize> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
        Some(hashes)
    } else {
        None
    }
}

fn ordered_list_prefix_len(s: &str) -> Option<usize> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && s.as_bytes().get(digits) == Some(&b'.')
        && s.as_bytes().get(digits + 1) == Some(&b' ')
    {
        Some(digits + 2)
    } else {
        None
    }
}

fn append_inline_markdown(
    chunk: &str,
    job: &mut LayoutJob,
    body: &TextFormat,
    muted: &TextFormat,
    bold_fmt: &TextFormat,
    italic_fmt: &TextFormat,
    inline_code: &TextFormat,
) {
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
            && rel_end > 0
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
        if bytes[i] == b'*'
            && !chunk[i..].starts_with("**")
            && let Some(rel_end) = chunk[i + 1..].find('*')
            && rel_end > 0
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, body.clone());
            }
            let inner_end = i + 1 + rel_end;
            let end = inner_end + 1;
            job.append("*", 0.0, muted.clone());
            job.append(&chunk[i + 1..inner_end], 0.0, italic_fmt.clone());
            job.append("*", 0.0, muted.clone());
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
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("mode_pill_hover", id)),
        btn.hovered(),
        0.12,
    );
    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            let fill = style::lerp_color(Color32::TRANSPARENT, style::BG_SURFACE_HOVER, hover_t);
            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        }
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
                let item_t = ui.ctx().animate_bool_with_time(
                    ui.make_persistent_id(("mode_opt", id, value)),
                    resp.hovered(),
                    0.12,
                );
                if ui.is_rect_visible(r) {
                    if active {
                        ui.painter().rect_filled(
                            r,
                            CornerRadius::same(6),
                            style::BG_SURFACE_ACTIVE,
                        );
                    } else if item_t > 0.01 {
                        ui.painter().rect_filled(
                            r,
                            CornerRadius::same(6),
                            style::lerp_color(
                                Color32::TRANSPARENT,
                                style::BG_SURFACE_HOVER,
                                item_t,
                            ),
                        );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_layouter_preserva_texto_exato() {
        let input =
            "# Título\n• item com `codigo`, **negrito** e *italico*\n```rust\nfn a() {}\n```\n";
        let job = markdown_layout_job(input, 400.0);
        assert_eq!(job.text, input);
        assert!(job.sections.len() >= 6);
    }

    #[test]
    fn regra_de_lista_transforma_traco_em_bullet_e_normaliza_ao_enviar() {
        let mut s = "- ".to_string();
        assert_eq!(apply_markdown_input_rules(&mut s, 2, false), Some(2));
        assert_eq!(s, "• ");

        s.push_str("teste\n");
        let cur = s.chars().count();
        assert_eq!(apply_markdown_input_rules(&mut s, cur, true), Some(cur + 2));
        assert_eq!(s, "• teste\n• ");

        assert_eq!(normalize_bullets_to_markdown(&s), "- teste\n- ");
    }
}
