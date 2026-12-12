//! Menu flutuante de autocomplete `/` e skills do Codex.

use std::path::Path;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Key, Margin,
    Modifiers, Order, Rect, RichText, Sense, Stroke, TextFormat, pos2,
    text::{CCursor, CCursorRange, LayoutJob, TextWrapping},
};

use crate::app::{Action, CodexSkillCatalog, PrumoApp};
use crate::chat::session::SlashCommand;
use crate::model::Provider;
use crate::sources::commands::CommandKind;
use crate::ui::{style, widgets};

use super::markdown::char_to_byte_index;

/// Estado transitório do menu flutuante de autocomplete `/`.
#[derive(Default)]
pub struct SlashMenuState {
    pub(super) skills_only: Option<String>,
    pub selected: usize,
    /// Token dispensado pelo usuário com `Esc` `(start_byte, query)`.
    pub dismissed: Option<(usize, String)>,
    /// Retângulo do popup no quadro anterior, por conversa (mantém o menu aberto durante o
    /// clique). Por conversa porque com vários painéis cada compositor tem o seu.
    popup_rects: std::collections::HashMap<String, Rect>,
}

impl SlashMenuState {
    pub fn popup_rect(&self, id: &str) -> Option<Rect> {
        self.popup_rects.get(id).copied()
    }

    pub fn set_popup_rect(&mut self, id: &str, rect: Rect) {
        self.popup_rects.insert(id.into(), rect);
    }

    /// Abre o menu só com as skills do Codex para a conversa `id`, do zero.
    pub fn open_skills_only(&mut self, id: &str) {
        self.skills_only = Some(id.into());
        self.selected = 0;
        self.dismissed = None;
        self.popup_rects.remove(id);
    }

    pub(super) fn take_popup_rect(&mut self, id: &str) -> Option<Rect> {
        self.popup_rects.remove(id)
    }
}

/// Gatilho ativo de um comando `/` no início do rascunho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SlashTrigger {
    pub(super) start_byte: usize,
    pub(super) end_byte: usize,
    pub(super) query: String,
    /// `false` quando há texto antes (só skills fazem sentido ali).
    pub(super) at_start: bool,
}

#[derive(Default)]
pub(super) struct SlashKeyResult {
    pub(super) open_before: bool,
    pub(super) handled_enter: bool,
    pub(super) handled_esc: bool,
    pub(super) keyboard_nav: bool,
}

impl PrumoApp {
    pub(super) fn complete_slash(
        &mut self,
        ui: &egui::Ui,
        id: &str,
        edit_id: egui::Id,
        trigger: &SlashTrigger,
        command: &SlashCommand,
    ) {
        let skill = command.codex_skill().cloned();
        let sigil = if skill.is_some() { '$' } else { '/' };
        let draft = if let Some(chat) = self.chats.get_mut(id) {
            chat.draft_skill = skill;
            &mut chat.draft
        } else {
            let idle = self.workspace.idle_mut(id);
            idle.draft_skill = skill.map(|skill| (id.into(), skill));
            &mut idle.draft
        };
        let token = format!("{sigil}{}", command.name);
        let cursor = apply_slash_completion(draft, trigger.start_byte, trigger.end_byte, &token);
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
            state.store(ui.ctx(), edit_id);
        }
        ui.memory_mut(|m| m.request_focus(edit_id));
        self.slash_menu.selected = 0;
        self.slash_menu.dismissed = None;
        self.slash_menu.skills_only = None;
    }

    /// Avalia o gatilho `/` antes do `TextEdit` para interceptar ↑/↓/Tab/Enter/Esc.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_slash_keys(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        edit_id: egui::Id,
        provider: Provider,
        outside: bool,
        focused: bool,
        prev_cursor: usize,
        all_commands: &[SlashCommand],
    ) -> SlashKeyResult {
        let mut res = SlashKeyResult::default();
        let pre_trigger = {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.workspace.idle(id).draft.as_str(),
            };
            detect_slash_trigger(draft_ref, prev_cursor)
        };
        if let Some(trig) = &pre_trigger {
            if self
                .slash_menu
                .dismissed
                .as_ref()
                .is_some_and(|(pos, q)| *pos != trig.start_byte || q != &trig.query)
            {
                self.slash_menu.dismissed = None;
            }
        } else {
            self.slash_menu.dismissed = None;
            self.slash_menu.selected = 0;
        }

        let pre_dismissed = pre_trigger.as_ref().is_some_and(|t| {
            self.slash_menu
                .dismissed
                .as_ref()
                .is_some_and(|(pos, q)| *pos == t.start_byte && q == &t.query)
        });
        if focused
            && !pre_dismissed
            && let Some(trig) = &pre_trigger
        {
            let matches = matches_for(all_commands, trig, provider);
            let dismiss_esc = (!matches.is_empty() || self.slash_menu.popup_rect(id).is_some())
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if dismiss_esc {
                self.slash_menu.dismissed = Some((trig.start_byte, trig.query.clone()));
                self.slash_menu.skills_only = None;
                res.handled_esc = true;
            } else if !matches.is_empty() {
                res.open_before = true;
                if self.slash_menu.selected >= matches.len() {
                    self.slash_menu.selected = 0;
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

                if down {
                    self.slash_menu.selected = (self.slash_menu.selected + 1) % matches.len();
                    res.keyboard_nav = true;
                }
                if up {
                    self.slash_menu.selected = if self.slash_menu.selected == 0 {
                        matches.len() - 1
                    } else {
                        self.slash_menu.selected - 1
                    };
                    res.keyboard_nav = true;
                }
                if tab || accept_enter {
                    res.handled_enter = true;
                    let chosen = matches[self.slash_menu.selected];
                    if accept_enter
                        && provider == Provider::Codex
                        && !outside
                        && chosen.kind == CommandKind::Builtin
                        && trig.query == chosen.name
                        && self
                            .chats
                            .get(id)
                            .map_or(self.workspace.idle(id).draft.as_str(), |chat| {
                                chat.draft.as_str()
                            })
                            .trim()
                            == format!("/{}", chosen.name)
                    {
                        self.actions.push(Action::SendChat(id.into()));
                    } else {
                        self.complete_slash(ui, id, edit_id, trig, chosen);
                    }
                }
            }
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn slash_popup(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        edit_id: egui::Id,
        provider: Provider,
        cwd: Option<&Path>,
        card_rect: Rect,
        focused: bool,
        pointer_in_popup: bool,
        keyboard_nav: bool,
        skills_only: bool,
        post_cursor: usize,
        all_commands: &[SlashCommand],
    ) -> bool {
        let post_trigger = {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.workspace.idle(id).draft.as_str(),
            };
            detect_slash_trigger(draft_ref, post_cursor)
        };
        if post_trigger.is_none() && skills_only {
            self.slash_menu.skills_only = None;
        }
        if let Some(chat) = self.chats.get_mut(id) {
            if chat
                .draft_skill
                .as_ref()
                .is_some_and(|skill| !skill.matches_draft(&chat.draft))
            {
                chat.draft_skill = None;
            }
        } else {
            let idle = self.workspace.idle_mut(id);
            if idle
                .draft_skill
                .as_ref()
                .is_some_and(|(key, skill)| key != id || !skill.matches_draft(&idle.draft))
            {
                idle.draft_skill = None;
            }
        }

        let is_dismissed = post_trigger.as_ref().is_some_and(|t| {
            self.slash_menu
                .dismissed
                .as_ref()
                .is_some_and(|(pos, q)| *pos == t.start_byte && q == &t.query)
        });
        let show_popup = (focused || pointer_in_popup) && !is_dismissed;
        let mut clicked_command = None;
        let mut slash_popup_shown = false;
        let was_open = self.slash_menu.take_popup_rect(id).is_some();

        if show_popup && let Some(trig) = post_trigger {
            let lang = self.config.language;
            let matches = matches_for(all_commands, &trig, provider);
            let mut catalog_status = None;
            if provider == Provider::Codex
                && let Some(dir) = cwd
            {
                if !was_open {
                    self.request_codex_skills(dir, true);
                }
                catalog_status = match self.codex_skills.get(dir) {
                    Some(CodexSkillCatalog::Loading(_)) => {
                        Some((lang.t("Carregando skills…", "Loading skills…"), None))
                    }
                    Some(CodexSkillCatalog::Failed(error)) => Some((
                        crate::i18n::chat::codex_skills_failed(lang),
                        Some(error.as_str()),
                    )),
                    Some(CodexSkillCatalog::Ready(_)) if skills_only && matches.is_empty() => {
                        Some((
                            lang.t("Nenhuma skill encontrada.", "No skills found."),
                            None,
                        ))
                    }
                    _ => None,
                };
            }
            if !matches.is_empty() || catalog_status.is_some() {
                let mut seen = std::collections::HashSet::new();
                let duplicate_skills: std::collections::HashSet<_> = matches
                    .iter()
                    .filter(|command| command.codex_skill().is_some())
                    .map(|command| command.name.as_str())
                    .filter(|name| !seen.insert(*name))
                    .collect();
                slash_popup_shown = true;
                // Trava Tab/setas/Esc já neste quadro para que `Tab` no quadro seguinte
                // não tire o foco do editor antes de o menu interceptar a tecla.
                if focused {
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
                if self.slash_menu.selected >= matches.len() {
                    self.slash_menu.selected = 0;
                }
                let popup_width = card_rect.width().clamp(280.0, 540.0);
                let area_resp = egui::Area::new(ui.make_persistent_id(("slash_popup", id)))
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
                                        egui::Image::new(widgets::logo(provider))
                                            .fit_to_exact_size(egui::Vec2::splat(13.0)),
                                    );
                                    let heading = crate::i18n::chat::slash_menu_heading(
                                        lang,
                                        skills_only,
                                        provider.label(),
                                    );
                                    ui.label(
                                        RichText::new(heading)
                                            .size(11.5)
                                            .color(style::TEXT_SECONDARY),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(Align::Center),
                                        |ui| {
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(format!("{}", matches.len()))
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

                                if let Some((status, detail)) = catalog_status {
                                    let label = ui.label(
                                        RichText::new(status)
                                            .size(11.5)
                                            .color(style::TEXT_SECONDARY),
                                    );
                                    if let Some(detail) = detail {
                                        label.on_hover_text(detail);
                                    }
                                }
                                if matches.is_empty() {
                                    return;
                                }
                                let list_height = (matches.len() as f32 * 44.0).clamp(88.0, 280.0);
                                egui::ScrollArea::vertical()
                                    .id_salt(("slash_scroll", id))
                                    .min_scrolled_height(list_height)
                                    .max_height(280.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for (idx, cmd) in matches.iter().enumerate() {
                                            let selected = idx == self.slash_menu.selected;
                                            let duplicate = cmd.codex_skill().is_some()
                                                && duplicate_skills.contains(cmd.name.as_str());
                                            let row_resp =
                                                slash_command_row(ui, id, cmd, selected, duplicate);
                                            if selected && keyboard_nav {
                                                row_resp.scroll_to_me(Some(Align::Center));
                                            }
                                            if row_resp.hovered() && !keyboard_nav {
                                                self.slash_menu.selected = idx;
                                            }
                                            if row_resp.clicked() {
                                                clicked_command = Some((trig.clone(), *cmd));
                                            }
                                        }
                                    });
                            });
                    });
                self.slash_menu.set_popup_rect(id, area_resp.response.rect);
            }
        }

        if let Some((trig, chosen)) = clicked_command {
            self.complete_slash(ui, id, edit_id, &trig, chosen);
        }
        slash_popup_shown
    }
}

/// Detecta um gatilho `/query` na palavra sob o cursor: no começo do rascunho ou depois de
/// espaço/quebra de linha, fora de bloco de código e ignorando caminhos e URLs (`/usr/bin`,
/// `/C:/Users`, `src/ui/composer.rs`, `http://x`).
fn detect_slash_trigger(text: &str, cursor_chars: usize) -> Option<SlashTrigger> {
    let cursor_byte = char_to_byte_index(text, cursor_chars);
    let before = &text[..cursor_byte];
    let lead_len = before.rfind(char::is_whitespace).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    let query = before[lead_len..].strip_prefix('/')?;
    if query.contains(['/', '\\', ':', '`']) {
        return None;
    }
    // Dentro de uma cerca ``` aberta o `/` é código, não comando.
    let fences = before[..lead_len]
        .lines()
        .filter(|line| line.trim_start().starts_with("```"))
        .count();
    if fences % 2 == 1 {
        return None;
    }
    if text[cursor_byte..]
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '/' | '\\' | ':'))
    {
        return None;
    }
    Some(SlashTrigger {
        start_byte: lead_len,
        end_byte: cursor_byte,
        query: query.to_string(),
        at_start: before[..lead_len].trim().is_empty(),
    })
}

/// Comandos oferecidos para o gatilho: no meio do texto só skills, porque os comandos nativos
/// (`/plan`, `/compact`...) o provider só executa no começo da mensagem. O Antigravity só aceita
/// `/` no começo, então fora dele o menu não oferece nada.
fn matches_for<'a>(
    commands: &'a [SlashCommand],
    trig: &SlashTrigger,
    provider: Provider,
) -> Vec<&'a SlashCommand> {
    if !trig.at_start && matches!(provider, Provider::Antigravity | Provider::Opencode) {
        return Vec::new();
    }
    let mut found = filter_commands(commands, &trig.query);
    if !trig.at_start {
        found.retain(|command| command.kind != CommandKind::Builtin);
    }
    found
}

/// Filtra e ordena comandos `/` conforme a consulta digitada:
/// prefixo em nome > prefixo em alias > substring em nome/alias > substring em descrição.
fn filter_commands<'a>(commands: &'a [SlashCommand], query: &str) -> Vec<&'a SlashCommand> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return commands.iter().collect();
    }
    let mut ranked: Vec<(u8, usize, &'a SlashCommand)> = commands
        .iter()
        .enumerate()
        .filter_map(|(orig_idx, cmd)| {
            let name_lc = cmd.name.to_ascii_lowercase();
            let rank = if name_lc.starts_with(&q) {
                Some(0)
            } else if cmd
                .aliases
                .iter()
                .any(|a| a.to_ascii_lowercase().starts_with(&q))
            {
                Some(1)
            } else if name_lc.contains(&q)
                || cmd
                    .aliases
                    .iter()
                    .any(|a| a.to_ascii_lowercase().contains(&q))
            {
                Some(2)
            } else if q.len() >= 2 && cmd.description.to_ascii_lowercase().contains(&q) {
                Some(3)
            } else {
                None
            }?;
            Some((rank, orig_idx, cmd))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, c)| c).collect()
}

/// Substitui a consulta pelo token completo e devolve o novo índice do cursor em caracteres.
fn apply_slash_completion(
    text: &mut String,
    start_byte: usize,
    end_byte: usize,
    token: &str,
) -> usize {
    let has_trailing_space = text[end_byte..].starts_with(' ');
    let replacement = if has_trailing_space {
        token.to_owned()
    } else {
        format!("{token} ")
    };
    text.replace_range(start_byte..end_byte, &replacement);
    let after_byte = start_byte + replacement.len() + usize::from(has_trailing_space);
    text[..after_byte.min(text.len())].chars().count()
}

fn slash_command_row(
    ui: &mut egui::Ui,
    chat_id: &str,
    cmd: &SlashCommand,
    selected: bool,
    duplicate: bool,
) -> egui::Response {
    let skill = cmd.codex_skill();
    let description = if duplicate {
        skill
            .and_then(|skill| skill.path.parent().and_then(std::path::Path::parent))
            .map(|origin| origin.display().to_string())
    } else {
        None
    };
    let first_line = description
        .as_deref()
        .unwrap_or(&cmd.description)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let height = if first_line.is_empty() { 28.0 } else { 42.0 };
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let resp = if let Some(skill) = skill {
        resp.on_hover_text(skill.path.display().to_string())
    } else {
        resp
    };
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("slash_row", chat_id, &cmd.name, skill.map(|s| &s.path))),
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

        let top_y = if first_line.is_empty() {
            rect.center().y
        } else {
            rect.top() + 12.0
        };
        let mut x = rect.left() + 10.0;

        // `/nome` em destaque.
        let slash_name = format!("/{}", cmd.name);
        let name_galley = ui.painter().layout_no_wrap(
            slash_name,
            FontId::new(13.0, style::bold_family()),
            if selected {
                style::accent(ui)
            } else {
                Color32::WHITE
            },
        );
        ui.painter().galley(
            pos2(x, top_y - name_galley.size().y / 2.0),
            name_galley.clone(),
            Color32::WHITE,
        );
        x += name_galley.size().x + 6.0;

        // Badge "Skill" à direita quando for skill/comando customizado.
        let mut right_limit = rect.right() - 10.0;
        if cmd.kind != CommandKind::Builtin {
            let badge_galley = ui.painter().layout_no_wrap(
                "Skill".into(),
                FontId::proportional(10.5),
                style::TEXT_SECONDARY,
            );
            let badge_w = badge_galley.size().x + 10.0;
            let badge_h = 16.0;
            let badge_rect = Rect::from_min_size(
                pos2(right_limit - badge_w, top_y - badge_h / 2.0),
                egui::vec2(badge_w, badge_h),
            );
            ui.painter()
                .rect_filled(badge_rect, CornerRadius::same(4), style::BG_ACTIVE);
            ui.painter().galley(
                pos2(
                    badge_rect.left() + 5.0,
                    badge_rect.center().y - badge_galley.size().y / 2.0,
                ),
                badge_galley,
                style::TEXT_SECONDARY,
            );
            right_limit = badge_rect.left() - 6.0;
        }

        // Dica opcional de argumentos (`[name]`, etc.).
        if let Some(hint) = &cmd.argument_hint {
            let avail = (right_limit - x).max(0.0);
            if avail > 24.0 {
                let mut job = LayoutJob::single_section(
                    hint.clone(),
                    TextFormat::simple(FontId::new(11.5, FontFamily::Monospace), style::TEXT_MUTED),
                );
                job.wrap = TextWrapping {
                    max_width: avail,
                    max_rows: 1,
                    overflow_character: Some('…'),
                    ..Default::default()
                };
                let hint_galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    pos2(x, top_y - hint_galley.size().y / 2.0),
                    hint_galley,
                    style::TEXT_MUTED,
                );
            }
        }

        // Descrição truncada em 1 linha.
        if !first_line.is_empty() {
            let desc_w = (rect.width() - 20.0).max(40.0);
            let mut job = LayoutJob::single_section(
                first_line.to_string(),
                TextFormat::simple(FontId::proportional(11.5), style::TEXT_SECONDARY),
            );
            job.wrap = TextWrapping {
                max_width: desc_w,
                max_rows: 1,
                overflow_character: Some('…'),
                ..Default::default()
            };
            let desc_galley = ui.painter().layout_job(job);
            ui.painter().galley(
                pos2(
                    rect.left() + 10.0,
                    rect.bottom() - desc_galley.size().y - 6.0,
                ),
                desc_galley,
                style::TEXT_SECONDARY,
            );
        }
    }

    if cmd.description.chars().count() > 80 {
        resp.on_hover_text(&cmd.description)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_gatilho_barra_no_inicio_e_ignora_caminhos() {
        assert_eq!(
            detect_slash_trigger("/", 1),
            Some(SlashTrigger {
                start_byte: 0,
                end_byte: 1,
                query: String::new(),
                at_start: true,
            })
        );
        assert_eq!(
            detect_slash_trigger("  /pl", 5),
            Some(SlashTrigger {
                start_byte: 2,
                end_byte: 5,
                query: "pl".into(),
                at_start: true,
            })
        );
        // Caminhos e URLs não disparam o popup.
        assert_eq!(detect_slash_trigger("/usr/bin", 8), None);
        assert_eq!(detect_slash_trigger("/C:/Users", 9), None);
        assert_eq!(detect_slash_trigger("src/ui/composer.rs", 18), None);
        assert_eq!(detect_slash_trigger("veja http://x", 13), None);
        assert_eq!(detect_slash_trigger("a/b", 3), None);
        // Cursor logo depois de um espaço: já virou argumento.
        assert_eq!(detect_slash_trigger("/plan detalhes", 14), None);
        assert_eq!(detect_slash_trigger("/plan ", 6), None);
    }

    #[test]
    fn detecta_gatilho_no_meio_do_texto() {
        let t = detect_slash_trigger("usar /pl", 8).unwrap();
        assert_eq!((t.start_byte, t.end_byte, t.query.as_str()), (5, 8, "pl"));
        assert!(!t.at_start);
        // Depois de quebra de linha, com acento antes e cursor no meio do texto.
        let t = detect_slash_trigger("ação\n/gr resto", 8).unwrap();
        assert_eq!((t.start_byte, t.query.as_str()), (7, "gr"));
        assert!(!t.at_start);
        // Dentro de bloco de código não abre; depois de fechar, abre.
        assert_eq!(detect_slash_trigger("```\nx /pl", 9), None);
        assert!(detect_slash_trigger("```\nx\n```\n /pl", 14).is_some());
    }

    #[test]
    fn no_meio_do_texto_so_oferece_skills() {
        let cmd = |name: &str, kind| SlashCommand {
            name: name.into(),
            description: String::new(),
            argument_hint: None,
            aliases: vec![],
            kind,
        };
        let cmds = vec![
            cmd("plan", CommandKind::Builtin),
            cmd("planner", CommandKind::Skill),
        ];
        let start = detect_slash_trigger("/pl", 3).unwrap();
        assert_eq!(matches_for(&cmds, &start, Provider::Claude).len(), 2);
        let mid = detect_slash_trigger("usar /pl", 8).unwrap();
        let found = matches_for(&cmds, &mid, Provider::Claude);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "planner");
        // No Antigravity o menu não abre fora do começo, mas no começo segue igual.
        assert!(matches_for(&cmds, &mid, Provider::Antigravity).is_empty());
        assert_eq!(matches_for(&cmds, &start, Provider::Antigravity).len(), 2);
    }

    #[test]
    fn filtra_comandos_por_prioridade_e_aplica_completar() {
        let cmds = vec![
            SlashCommand {
                name: "compact".into(),
                description: "Compacta o plano atual".into(),
                argument_hint: None,
                aliases: vec![],
                kind: CommandKind::Builtin,
            },
            SlashCommand {
                name: "clear".into(),
                description: "Limpa o contexto".into(),
                argument_hint: None,
                aliases: vec!["reset".into()],
                kind: CommandKind::Builtin,
            },
            SlashCommand {
                name: "plan".into(),
                description: "Planejar antes de executar".into(),
                argument_hint: None,
                aliases: vec![],
                kind: CommandKind::Builtin,
            },
        ];

        // Prefixo em nome (`plan`) vem antes de descrição (`compact` contendo "plano").
        let filtered = filter_commands(&cmds, "pl");
        assert_eq!(filtered[0].name, "plan");
        assert_eq!(filtered[1].name, "compact");

        // Alias `reset` encontra `/clear`.
        let by_alias = filter_commands(&cmds, "res");
        assert_eq!(by_alias.len(), 1);
        assert_eq!(by_alias[0].name, "clear");

        // Aplica substituição preservando cursor em caracteres.
        let mut draft = "  /pl".to_string();
        let cur = apply_slash_completion(&mut draft, 2, 5, "/plan");
        assert_eq!(draft, "  /plan ");
        assert_eq!(cur, 8);
    }
}
