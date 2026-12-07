//! Menu flutuante de autocomplete `@caminho` para mencionar arquivos do projeto.

use std::path::Path;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Key, Margin,
    Modifiers, Order, Rect, RichText, Sense, Stroke, TextFormat, pos2,
    text::{CCursor, CCursorRange, LayoutJob, TextWrapping},
};

use crate::app::PrumoApp;
use crate::i18n::chat as chat_i18n;
use crate::sources::files::{ProjectFile, filter_files_ranked};
use crate::ui::{style, widgets};

use super::markdown::char_to_byte_index;

/// Estado transitório do menu flutuante de autocomplete `@`.
#[derive(Default)]
pub struct MentionMenuState {
    pub selected: usize,
    /// Token dispensado pelo usuário com `Esc` `(start_byte, query)`.
    pub dismissed: Option<(usize, String)>,
    /// Retângulo do popup no quadro anterior, por conversa (cada compositor tem o seu).
    popup_rects: std::collections::HashMap<String, Rect>,
}

impl MentionMenuState {
    pub fn popup_rect(&self, id: &str) -> Option<Rect> {
        self.popup_rects.get(id).copied()
    }

    pub(super) fn set_popup_rect(&mut self, id: &str, rect: Rect) {
        self.popup_rects.insert(id.into(), rect);
    }

    pub(super) fn clear_popup_rect(&mut self, id: &str) {
        self.popup_rects.remove(id);
    }
}

/// Gatilho ativo de uma menção `@caminho` no rascunho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MentionTrigger {
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
    pub(super) query: String,
}

#[derive(Default)]
pub(super) struct MentionKeyResult {
    pub(super) open_before: bool,
    pub(super) handled_enter: bool,
    pub(super) handled_esc: bool,
    pub(super) keyboard_nav: bool,
}

impl PrumoApp {
    fn complete_mention(
        &mut self,
        ui: &egui::Ui,
        id: &str,
        edit_id: egui::Id,
        trigger: &MentionTrigger,
        chosen_path: &str,
    ) {
        let draft = match self.chats.get_mut(id) {
            Some(c) => &mut c.draft,
            None => &mut self.workspace.idle_mut(id).draft,
        };
        let new_cursor =
            apply_mention_completion(draft, trigger.start_byte, trigger.end_byte, chosen_path);
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(new_cursor))));
            state.store(ui.ctx(), edit_id);
        }
        ui.memory_mut(|m| m.request_focus(edit_id));
        self.mention_menu.selected = 0;
        self.mention_menu.dismissed = None;
    }

    /// Avalia o gatilho `@` antes do `TextEdit` quando o menu `/` não está aberto.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_mention_keys(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        edit_id: egui::Id,
        cwd: Option<&Path>,
        focused: bool,
        slash_open_before: bool,
        prev_cursor: usize,
    ) -> MentionKeyResult {
        let mut res = MentionKeyResult::default();
        let pre_mention_trigger = if slash_open_before {
            None
        } else {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.workspace.idle(id).draft.as_str(),
            };
            detect_mention_trigger(draft_ref, prev_cursor)
        };
        if let Some(trig) = &pre_mention_trigger {
            if self
                .mention_menu
                .dismissed
                .as_ref()
                .is_some_and(|(pos, q)| *pos != trig.start_byte || q != &trig.query)
            {
                self.mention_menu.dismissed = None;
            }
        } else {
            self.mention_menu.dismissed = None;
            self.mention_menu.selected = 0;
        }
        let pre_mention_dismissed = pre_mention_trigger.as_ref().is_some_and(|t| {
            self.mention_menu
                .dismissed
                .as_ref()
                .is_some_and(|(pos, q)| *pos == t.start_byte && q == &t.query)
        });
        if focused
            && !pre_mention_dismissed
            && let Some(trig) = &pre_mention_trigger
            && let Some(dir) = cwd
        {
            let (files, _loading) = self.ensure_project_files(dir, ui.ctx());
            let changed = self.changed_files_for(dir);
            let matches = filter_files_ranked(&files, &trig.query, changed.as_ref(), 40);
            if !matches.is_empty() {
                res.open_before = true;
                if self.mention_menu.selected >= matches.len() {
                    self.mention_menu.selected = 0;
                }
                let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                let tab = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
                let accept_enter = ui.input_mut(|i| {
                    if !i.modifiers.shift {
                        i.consume_key(Modifiers::NONE, Key::Enter)
                    } else {
                        false
                    }
                });
                let dismiss_esc = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));

                if down {
                    self.mention_menu.selected = (self.mention_menu.selected + 1) % matches.len();
                    res.keyboard_nav = true;
                }
                if up {
                    self.mention_menu.selected = if self.mention_menu.selected == 0 {
                        matches.len() - 1
                    } else {
                        self.mention_menu.selected - 1
                    };
                    res.keyboard_nav = true;
                }
                if dismiss_esc {
                    self.mention_menu.dismissed = Some((trig.start_byte, trig.query.clone()));
                    res.handled_esc = true;
                } else if tab || accept_enter {
                    res.handled_enter = true;
                    let chosen_path = matches[self.mention_menu.selected].path.clone();
                    self.complete_mention(ui, id, edit_id, trig, &chosen_path);
                }
            }
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn mention_popup(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        edit_id: egui::Id,
        cwd: Option<&Path>,
        card_rect: Rect,
        focused: bool,
        pointer_in_mention_popup: bool,
        keyboard_nav: bool,
        post_cursor: usize,
    ) {
        self.mention_menu.clear_popup_rect(id);
        let lang = self.config.language;
        let mut clicked_mention: Option<(MentionTrigger, String)> = None;
        if let Some(dir) = cwd {
            let post_mention_trigger = {
                let draft_ref = match self.chats.get(id) {
                    Some(c) => c.draft.as_str(),
                    None => self.workspace.idle(id).draft.as_str(),
                };
                detect_mention_trigger(draft_ref, post_cursor)
            };
            let is_mention_dismissed = post_mention_trigger.as_ref().is_some_and(|t| {
                self.mention_menu
                    .dismissed
                    .as_ref()
                    .is_some_and(|(pos, q)| *pos == t.start_byte && q == &t.query)
            });
            let show_mention = (focused || pointer_in_mention_popup) && !is_mention_dismissed;
            if show_mention && let Some(trig) = post_mention_trigger {
                let (files, loading) = self.ensure_project_files(dir, ui.ctx());
                let changed = self.changed_files_for(dir);
                let matches = filter_files_ranked(&files, &trig.query, changed.as_ref(), 40);
                if !matches.is_empty() || loading {
                    if focused && !matches.is_empty() {
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(
                                edit_id,
                                egui::EventFilter {
                                    tab: true,
                                    horizontal_arrows: true,
                                    vertical_arrows: true,
                                    escape: true,
                                },
                            );
                        });
                    }
                    if !matches.is_empty() && self.mention_menu.selected >= matches.len() {
                        self.mention_menu.selected = 0;
                    }
                    let project_name = dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|n| !n.is_empty())
                        .unwrap_or(lang.t("projeto", "project"));
                    let popup_width = card_rect.width().clamp(280.0, 540.0);
                    let area_resp = egui::Area::new(ui.make_persistent_id(("mention_popup", id)))
                        .order(Order::Foreground)
                        .pivot(Align2::LEFT_BOTTOM)
                        .fixed_pos(pos2(card_rect.left(), card_rect.top() - 6.0))
                        .interactable(true)
                        .show(ui.ctx(), |ui| {
                            style::popover_frame()
                                .inner_margin(Margin::same(6))
                                .show(ui, |ui| {
                                    ui.set_width(popup_width - 12.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Image::new(widgets::solar_source(
                                                widgets::SolarIcon::Read,
                                            ))
                                            .tint(style::TEXT_SECONDARY)
                                            .fit_to_exact_size(egui::Vec2::splat(13.0)),
                                        );
                                        ui.label(
                                            RichText::new(chat_i18n::files_in_project(
                                                lang,
                                                project_name,
                                            ))
                                            .size(11.5)
                                            .color(style::TEXT_SECONDARY),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.add_space(4.0);
                                                let right_text = if loading && files.is_empty() {
                                                    lang.t("Indexando…", "Indexing…").to_string()
                                                } else {
                                                    format!("{}", matches.len())
                                                };
                                                ui.label(
                                                    RichText::new(right_text)
                                                        .size(11.0)
                                                        .color(style::TEXT_MUTED),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.painter().hline(
                                        ui.available_rect_before_wrap().x_range(),
                                        ui.cursor().top(),
                                        Stroke::new(1.0, style::BORDER),
                                    );
                                    ui.add_space(4.0);

                                    if matches.is_empty() {
                                        ui.horizontal(|ui| {
                                            ui.add_space(6.0);
                                            ui.label(
                                                RichText::new(lang.t(
                                                    "Indexando arquivos do projeto…",
                                                    "Indexing project files…",
                                                ))
                                                .size(12.0)
                                                .color(style::TEXT_MUTED),
                                            );
                                        });
                                        ui.add_space(4.0);
                                    } else {
                                        let list_height =
                                            (matches.len() as f32 * 28.0).clamp(56.0, 280.0);
                                        egui::ScrollArea::vertical()
                                            .id_salt(("mention_scroll", id))
                                            .min_scrolled_height(list_height)
                                            .max_height(280.0)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                for (idx, file) in matches.iter().enumerate() {
                                                    let selected =
                                                        idx == self.mention_menu.selected;
                                                    let row_resp =
                                                        mention_file_row(ui, id, file, selected);
                                                    if selected && keyboard_nav {
                                                        row_resp.scroll_to_me(Some(Align::Center));
                                                    }
                                                    if row_resp.hovered() && !keyboard_nav {
                                                        self.mention_menu.selected = idx;
                                                    }
                                                    if row_resp.clicked() {
                                                        clicked_mention =
                                                            Some((trig.clone(), file.path.clone()));
                                                    }
                                                }
                                            });
                                    }
                                });
                        });
                    self.mention_menu
                        .set_popup_rect(id, area_resp.response.rect);
                }
            }
        }

        if let Some((trig, chosen_path)) = clicked_mention {
            self.complete_mention(ui, id, edit_id, &trig, &chosen_path);
        }
    }
}

/// Detecta um gatilho `@query` na posição do cursor, exigindo fronteira antes do `@`
/// (início do texto, espaço, quebra de linha ou pontuação de abertura) para ignorar emails.
fn detect_mention_trigger(text: &str, cursor_chars: usize) -> Option<MentionTrigger> {
    let cursor_byte = char_to_byte_index(text, cursor_chars);
    let before = &text[..cursor_byte];
    let mut at_byte = None;
    for (idx, ch) in before.char_indices().rev() {
        if ch == '@' {
            at_byte = Some(idx);
            break;
        }
        if ch.is_whitespace() {
            return None;
        }
    }
    let at_byte = at_byte?;
    let valid_boundary = match before[..at_byte].chars().next_back() {
        None => true,
        Some(prev) => prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | '"' | '\''),
    };
    if !valid_boundary {
        return None;
    }
    Some(MentionTrigger {
        start_byte: at_byte,
        end_byte: cursor_byte,
        query: before[at_byte + 1..].to_string(),
    })
}

/// Substitui `@query` por `@caminho ` (ou `@"caminho com espaco" `) e devolve o novo cursor em caracteres.
fn apply_mention_completion(
    text: &mut String,
    start_byte: usize,
    end_byte: usize,
    path: &str,
) -> usize {
    let norm_path = path.replace('\\', "/");
    let mention = if norm_path.contains(char::is_whitespace) {
        format!("@\"{norm_path}\"")
    } else {
        format!("@{norm_path}")
    };
    let has_trailing_space = text[end_byte..].starts_with(' ');
    let replacement = if has_trailing_space {
        mention
    } else {
        format!("{mention} ")
    };
    text.replace_range(start_byte..end_byte, &replacement);
    let after_byte = start_byte + replacement.len() + usize::from(has_trailing_space);
    text[..after_byte.min(text.len())].chars().count()
}

fn mention_file_row(
    ui: &mut egui::Ui,
    chat_id: &str,
    file: &ProjectFile,
    selected: bool,
) -> egui::Response {
    let height = 26.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("mention_row", chat_id, &file.path)),
        resp.hovered(),
        0.10,
    );

    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_ACTIVE);
        } else if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(6),
                style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, hover_t),
            );
        }

        let center_y = rect.center().y;
        let mut x = rect.left() + 10.0;
        let right_limit = rect.right() - 10.0;

        let name_color = if selected {
            style::accent(ui)
        } else {
            style::TEXT_PRIMARY
        };
        let name_galley = ui.painter().layout_no_wrap(
            file.name.clone(),
            FontId::new(12.5, FontFamily::Monospace),
            name_color,
        );
        ui.painter().galley(
            pos2(x, center_y - name_galley.size().y / 2.0),
            name_galley.clone(),
            name_color,
        );
        x += name_galley.size().x + 8.0;

        if !file.dir.is_empty() {
            let avail = (right_limit - x).max(0.0);
            if avail > 24.0 {
                let mut job = LayoutJob::single_section(
                    file.dir.clone(),
                    TextFormat::simple(FontId::proportional(11.5), style::TEXT_MUTED),
                );
                job.wrap = TextWrapping {
                    max_width: avail,
                    max_rows: 1,
                    overflow_character: Some('…'),
                    ..Default::default()
                };
                let dir_galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    pos2(x, center_y - dir_galley.size().y / 2.0),
                    dir_galley,
                    style::TEXT_MUTED,
                );
            }
        }
    }

    resp.on_hover_text(&file.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_gatilho_arroba_em_posicoes_validas_e_ignora_emails() {
        assert_eq!(
            detect_mention_trigger("@", 1),
            Some(MentionTrigger {
                start_byte: 0,
                end_byte: 1,
                query: String::new(),
            })
        );
        assert_eq!(
            detect_mention_trigger("veja @src/app", 13),
            Some(MentionTrigger {
                start_byte: 5,
                end_byte: 13,
                query: "src/app".into(),
            })
        );
        assert_eq!(
            detect_mention_trigger("linha 1\n@comp", 13),
            Some(MentionTrigger {
                start_byte: 8,
                end_byte: 13,
                query: "comp".into(),
            })
        );
        assert_eq!(
            detect_mention_trigger("abrir (@main", 12),
            Some(MentionTrigger {
                start_byte: 7,
                end_byte: 12,
                query: "main".into(),
            })
        );

        // Emails são ignorados.
        assert_eq!(detect_mention_trigger("a@b.com", 7), None);
        assert_eq!(
            detect_mention_trigger("nome.sobrenome@empresa.com", 26),
            None
        );
        assert_eq!(detect_mention_trigger("foo+bar@x", 9), None);
        assert_eq!(detect_mention_trigger("a_b@c", 5), None);
        assert_eq!(detect_mention_trigger("a-b@c", 5), None);

        // Múltiplas menções na mesma mensagem.
        let multi = "compare @a.rs com @b.rs";
        assert_eq!(
            detect_mention_trigger(multi, 13),
            Some(MentionTrigger {
                start_byte: 8,
                end_byte: 13,
                query: "a.rs".into(),
            })
        );
        assert_eq!(
            detect_mention_trigger(multi, multi.chars().count()),
            Some(MentionTrigger {
                start_byte: 18,
                end_byte: 23,
                query: "b.rs".into(),
            })
        );
    }

    #[test]
    fn aplica_completamento_de_mencao_com_e_sem_espacos() {
        let mut draft = "veja @comp".to_string();
        let cur = apply_mention_completion(&mut draft, 5, 10, "src/ui/composer.rs");
        assert_eq!(draft, "veja @src/ui/composer.rs ");
        assert_eq!(cur, 25);

        let mut with_space = "leia @pa".to_string();
        let cur2 = apply_mention_completion(&mut with_space, 5, 8, "pasta com espaco/x.rs");
        assert_eq!(with_space, "leia @\"pasta com espaco/x.rs\" ");
        assert_eq!(cur2, with_space.chars().count());

        // Preserva espaço existente depois do token.
        let mut mid = "compare @a com @b.rs".to_string();
        let cur3 = apply_mention_completion(&mut mid, 8, 10, "src/app.rs");
        assert_eq!(mid, "compare @src/app.rs com @b.rs");
        assert_eq!(cur3, "compare @src/app.rs ".chars().count());
    }
}
