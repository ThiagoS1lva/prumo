//! Compositor do chat em cartão único: editor com Markdown ao vivo (listas `• `, negrito real,
//! itálico, títulos, código) + alternância de prévia renderizada, seletor unificado de
//! provider/modelo/esforço, seletor de modo alinhado e Enviar/Parar.
//! Enter envia, Shift+Enter quebra a linha, Esc interrompe.

use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Key,
    KeyboardShortcut, Margin, Modifiers, Order, Rect, RichText, Sense, Stroke, TextFormat, pos2,
    text::{CCursor, CCursorRange, LayoutJob, TextWrapping},
};

use crate::app::{Action, CodexSkillCatalog, PrumoApp};
use crate::chat::session::{SelectOption, SlashCommand};
use crate::chat::{self, EFFORTS, MODELS, MODES};
use crate::model::Provider;
use crate::sources::commands::CommandKind;
use crate::sources::files::{ProjectFile, filter_files_ranked};
use crate::ui::{images, style, widgets};

/// Estado transitório do menu flutuante de autocomplete `/`.
#[derive(Default)]
pub struct SlashMenuState {
    skills_only: Option<String>,
    pub selected: usize,
    /// Token dispensado pelo usuário com `Esc` `(start_byte, query)`.
    pub dismissed: Option<(usize, String)>,
    /// Retângulo do popup no quadro anterior (mantém o menu aberto durante o clique).
    pub last_popup_rect: Option<Rect>,
}

/// Gatilho ativo de um comando `/` no início do rascunho.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlashTrigger {
    start_byte: usize,
    end_byte: usize,
    query: String,
}

/// Estado transitório do menu flutuante de autocomplete `@`.
#[derive(Default)]
pub struct MentionMenuState {
    pub selected: usize,
    /// Token dispensado pelo usuário com `Esc` `(start_byte, query)`.
    pub dismissed: Option<(usize, String)>,
    /// Retângulo do popup no quadro anterior (mantém o menu aberto durante o clique).
    pub last_popup_rect: Option<Rect>,
}

/// Gatilho ativo de uma menção `@caminho` no rascunho.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MentionTrigger {
    start_byte: usize,
    end_byte: usize,
    query: String,
}

impl PrumoApp {
    fn complete_slash(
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
            self.draft_skill = skill.map(|skill| (id.into(), skill));
            &mut self.draft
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

    pub(crate) fn composer(&mut self, ui: &mut egui::Ui, id: &str) {
        self.handle_favorite_shortcuts(ui, id);
        let (
            provider,
            cwd,
            model,
            effort,
            mode,
            running,
            outside,
            models,
            efforts,
            can_switch_provider,
        ) = match self.chats.get(id) {
            Some(c) => (
                c.provider,
                Some(c.cwd.clone()),
                c.model.clone(),
                c.effort.clone(),
                c.mode.clone(),
                c.running,
                c.changed_outside,
                c.available_models(),
                c.available_efforts(),
                c.is_new && c.items().is_empty() && !c.running && c.pending_send.is_none(),
            ),
            None => {
                let thread_info = self
                    .threads
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| (t.provider, t.cwd.clone(), t.model.clone()));
                let (prov, dir, thread_model) = thread_info
                    .map(|(p, d, m)| (p, Some(d), m))
                    .unwrap_or((Provider::Claude, None::<PathBuf>, None));
                let (model, effort, mode, model_options, effort_options) =
                    if prov == Provider::Codex {
                        (
                            thread_model.or_else(|| self.config.codex_model.clone()),
                            self.config.codex_effort.clone(),
                            self.config.codex_permission_mode.clone(),
                            &[][..],
                            &[][..],
                        )
                    } else {
                        (
                            self.config.model.clone(),
                            self.config.effort.clone(),
                            self.config.permission_mode.clone(),
                            &MODELS[..],
                            &EFFORTS[..],
                        )
                    };
                (
                    prov,
                    dir,
                    model,
                    effort,
                    mode,
                    false,
                    false,
                    model_options
                        .iter()
                        .map(|(v, l)| SelectOption {
                            value: v.map(str::to_string),
                            label: (*l).to_string(),
                        })
                        .collect(),
                    effort_options
                        .iter()
                        .map(|(v, l)| SelectOption {
                            value: v.map(str::to_string),
                            label: (*l).to_string(),
                        })
                        .collect(),
                    false,
                )
            }
        };
        let queues_messages = running
            || self
                .chats
                .get(id)
                .is_some_and(|chat| chat.pending_send.is_some());
        if outside {
            egui::Frame::new()
                .fill(style::status_bg(style::AMBER))
                .stroke(Stroke::new(1.0, style::status_line(style::AMBER)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Conversa alterada fora do Prumo.").color(style::AMBER),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::ghost_button(
                                ui,
                                RichText::new("Ignorar").color(style::TEXT_SECONDARY),
                            )
                            .on_hover_text("Continuar daqui sem as mensagens de fora")
                            .clicked()
                            {
                                self.actions.push(Action::IgnoreOutsideChange(id.into()));
                            }
                            if style::secondary_button(ui, "Recarregar")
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
        if self.open_codex_skills.as_deref() == Some(id) {
            self.open_codex_skills = None;
            self.slash_menu = SlashMenuState {
                skills_only: Some(id.into()),
                ..Default::default()
            };
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                state
                    .cursor
                    .set_char_range(Some(CCursorRange::one(CCursor::new(1))));
                state.store(ui.ctx(), edit_id);
            }
            ui.memory_mut(|m| m.request_focus(edit_id));
        }
        let focused = ui.memory(|m| m.has_focus(edit_id));
        let focus_t = ui.ctx().animate_bool_with_time(
            ui.make_persistent_id(("focus_border", id)),
            focused,
            0.15,
        );
        let border = style::lerp_color(style::BORDER_STRONG, style::accent_line(ui), focus_t);

        // Ctrl+V com imagem na área de transferência (print, Ferramenta de Captura): o
        // `egui-winit` manda `PasteImage` quando não há texto junto.
        if focused || ui.memory(|m| m.focused().is_none()) {
            let pasted: Vec<_> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::PasteImage(img) => Some(img.clone()),
                        _ => None,
                    })
                    .collect()
            });
            for img in pasted {
                self.actions.push(Action::AttachPasted(id.into(), img));
            }
        }
        let supports_images = self.chats.get(id).is_none_or(|c| c.supports_images());
        // Cópia leve (o `Attachment` é um `Arc`): no máximo 10 por mensagem.
        let attachments: Vec<(u64, Option<crate::chat::attachment::Attachment>)> = self
            .attachments_of(id)
            .iter()
            .map(|a| (a.id, a.ready.clone()))
            .collect();
        let preparing = attachments.iter().any(|(_, r)| r.is_none());
        let has_images = attachments.iter().any(|(_, r)| r.is_some());

        let quotes_snapshot: Vec<crate::chat::session::Quote> = match self.chats.get(id) {
            Some(c) => c.quotes.clone(),
            None => self.quotes.clone(),
        };
        let has_quotes = !quotes_snapshot.is_empty();
        let mut has_text = false;

        // Comandos e skills disponíveis para o provider e projeto atuais.
        let mut all_commands = self.commands_for(id, provider, cwd.as_deref());
        let skills_only =
            provider == Provider::Codex && self.slash_menu.skills_only.as_deref() == Some(id);
        if skills_only {
            all_commands.retain(|command| command.codex_skill().is_some());
        }
        let pointer_in_popup = self.slash_menu.last_popup_rect.is_some_and(|r| {
            ui.input(|i| {
                i.pointer
                    .hover_pos()
                    .or_else(|| i.pointer.interact_pos())
                    .is_some_and(|p| r.contains(p))
            })
        });
        let pointer_in_mention_popup = self.mention_menu.last_popup_rect.is_some_and(|r| {
            ui.input(|i| {
                i.pointer
                    .hover_pos()
                    .or_else(|| i.pointer.interact_pos())
                    .is_some_and(|p| r.contains(p))
            })
        });

        // Avalia o gatilho `/` ANTES do TextEdit para interceptar ↑/↓/Tab/Enter/Esc sem vazar
        // para o editor nem disparar o envio do chat.
        let mut keyboard_nav = false;
        let mut slash_handled_esc = false;
        let mut slash_handled_enter = false;
        let mut slash_open_before = false;
        let prev_cursor: usize = egui::TextEdit::load_state(ui.ctx(), edit_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.into())
            .unwrap_or_else(|| match self.chats.get(id) {
                Some(c) => c.draft.chars().count(),
                None => self.draft.chars().count(),
            });
        let pre_trigger = {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.draft.as_str(),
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
            let matches = filter_commands(&all_commands, &trig.query);
            let dismiss_esc = (!matches.is_empty() || self.slash_menu.last_popup_rect.is_some())
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if dismiss_esc {
                self.slash_menu.dismissed = Some((trig.start_byte, trig.query.clone()));
                self.slash_menu.skills_only = None;
                slash_handled_esc = true;
            } else if !matches.is_empty() {
                slash_open_before = true;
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
                    keyboard_nav = true;
                }
                if up {
                    self.slash_menu.selected = if self.slash_menu.selected == 0 {
                        matches.len() - 1
                    } else {
                        self.slash_menu.selected - 1
                    };
                    keyboard_nav = true;
                }
                if tab || accept_enter {
                    slash_handled_enter = true;
                    let chosen = matches[self.slash_menu.selected];
                    if accept_enter
                        && provider == Provider::Codex
                        && !outside
                        && chosen.kind == CommandKind::Builtin
                        && trig.query == chosen.name
                        && self
                            .chats
                            .get(id)
                            .map_or(self.draft.as_str(), |chat| chat.draft.as_str())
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

        // Avalia o gatilho `@` antes do TextEdit apenas quando o menu `/` não está aberto.
        let mut mention_handled_esc = false;
        let mut mention_handled_enter = false;
        let mut mention_open_before = false;
        let pre_mention_trigger = if slash_open_before {
            None
        } else {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.draft.as_str(),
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
            && let Some(dir) = cwd.as_deref()
        {
            let (files, _loading) = self.ensure_project_files(dir, ui.ctx());
            let changed = self.changed_files_for(dir);
            let matches = filter_files_ranked(&files, &trig.query, changed.as_ref(), 40);
            if !matches.is_empty() {
                mention_open_before = true;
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
                    keyboard_nav = true;
                }
                if up {
                    self.mention_menu.selected = if self.mention_menu.selected == 0 {
                        matches.len() - 1
                    } else {
                        self.mention_menu.selected - 1
                    };
                    keyboard_nav = true;
                }
                if dismiss_esc {
                    self.mention_menu.dismissed = Some((trig.start_byte, trig.query.clone()));
                    mention_handled_esc = true;
                } else if tab || accept_enter {
                    mention_handled_enter = true;
                    let chosen_path = matches[self.mention_menu.selected].path.clone();
                    let draft = match self.chats.get_mut(id) {
                        Some(c) => &mut c.draft,
                        None => &mut self.draft,
                    };
                    let new_cursor = apply_mention_completion(
                        draft,
                        trig.start_byte,
                        trig.end_byte,
                        &chosen_path,
                    );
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
            }
        }

        if let Some((notice, at)) = &self.attach_notice {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(notice).size(12.5).color(style::AMBER));
            });
            ui.add_space(4.0);
            let left = std::time::Duration::from_secs(6).saturating_sub(at.elapsed());
            ui.ctx().request_repaint_after(left);
        }

        let mut post_cursor = prev_cursor;
        let frame_resp = egui::Frame::new()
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
                            .fill(style::BG_PANEL)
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
                                        style::accent(ui),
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

                if !attachments.is_empty() {
                    self.attachment_strip(ui, id, &attachments);
                    ui.add_space(6.0);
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
                let hint = if queues_messages {
                    "Escreva a próxima mensagem (vai para a fila)".to_string()
                } else {
                    format!("Escreva para o {}…", provider.label())
                };
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let job = markdown_layout_job(buf.as_str(), wrap_width, style::accent(ui));
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let mut output = egui::TextEdit::multiline(draft)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new(hint).color(style::TEXT_MUTED))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter)
                    .lock_focus(
                        slash_open_before
                            || slash_handled_enter
                            || mention_open_before
                            || mention_handled_enter,
                    )
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                    .show(ui);

                if slash_handled_enter || mention_handled_enter {
                    ui.memory_mut(|m| m.request_focus(edit_id));
                }

                let cursor_now: usize = output
                    .cursor_range
                    .map(|r| r.primary.index.into())
                    .unwrap_or_else(|| draft.chars().count());
                post_cursor = cursor_now;

                // Regras de entrada ao vivo (estilo T3 Code): `- ` / `* ` vira `• ` na hora,
                // e Shift+Enter continua a lista automaticamente.
                if output.response.changed()
                    && let Some(new_cursor) =
                        apply_markdown_input_rules(draft, cursor_now, shift_enter)
                {
                    post_cursor = new_cursor;
                    output
                        .state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(new_cursor))));
                    output.state.store(ui.ctx(), output.response.id);
                }

                let resp = output.response;
                // Com a conversa alterada por fora, enviar espera Recarregar ou Ignorar.
                has_text = (!draft.trim().is_empty() || has_quotes || has_images)
                    && !outside
                    && !preparing;
                if resp.has_focus()
                    && enter
                    && !slash_handled_enter
                    && !mention_handled_enter
                    && has_text
                {
                    self.actions.push(Action::SendChat(id.into()));
                }
                // Esc interrompe quando o foco está no compositor ou em lugar nenhum.
                let focus_elsewhere = ui.memory(|m| m.focused().is_some()) && !resp.has_focus();
                if esc && !slash_handled_esc && !mention_handled_esc && running && !focus_elsewhere
                {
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
                    if supports_images
                        && style::icon_button(
                            ui,
                            widgets::SolarIcon::Paperclip,
                            "Anexar imagens (ou cole com Ctrl+V, ou arraste para a conversa)",
                        )
                        .clicked()
                    {
                        self.actions.push(Action::PickImages(id.into()));
                    }
                    mode_picker(ui, id, &mode, &mut self.actions);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if queues_messages {
                            "Pôr na fila"
                        } else {
                            "Enviar"
                        };
                        let send = style::primary_button(ui, label, has_text);
                        let send = if preparing {
                            send.on_disabled_hover_text("Aguardando as imagens ficarem prontas")
                        } else {
                            send
                        };
                        if send.clicked() {
                            self.actions.push(Action::SendChat(id.into()));
                        }
                        if running
                            && style::secondary_button(ui, "Parar")
                                .on_hover_text("Interromper o turno (Esc)")
                                .clicked()
                        {
                            self.actions.push(Action::Interrupt(id.into()));
                        }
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
                    });
                });
            });
        self.composer_chips(ui, id, cwd.as_deref());

        // Popup flutuante de comandos `/` e skills logo acima do cartão do compositor.
        let post_trigger = {
            let draft_ref = match self.chats.get(id) {
                Some(c) => c.draft.as_str(),
                None => self.draft.as_str(),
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
        } else if self
            .draft_skill
            .as_ref()
            .is_some_and(|(key, skill)| key != id || !skill.matches_draft(&self.draft))
        {
            self.draft_skill = None;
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
        let was_open = self.slash_menu.last_popup_rect.take().is_some();

        if show_popup && let Some(trig) = post_trigger {
            let matches = filter_commands(&all_commands, &trig.query);
            let mut catalog_status = None;
            if provider == Provider::Codex
                && let Some(dir) = cwd.as_deref()
            {
                if !was_open {
                    self.request_codex_skills(dir, true);
                }
                catalog_status = match self.codex_skills.get(dir) {
                    Some(CodexSkillCatalog::Loading(_)) => Some(("Carregando skills…", None)),
                    Some(CodexSkillCatalog::Failed(error)) => Some((
                        "Falha ao carregar skills. Reabra o menu para tentar novamente.",
                        Some(error.as_str()),
                    )),
                    Some(CodexSkillCatalog::Ready(_)) if skills_only && matches.is_empty() => {
                        Some(("Nenhuma skill encontrada.", None))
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
                let card_rect = frame_resp.response.rect;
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
                                    ui.label(
                                        RichText::new(if skills_only {
                                            "Skills do Codex".to_owned()
                                        } else {
                                            format!("Comandos e skills do {}", provider.label())
                                        })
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
                self.slash_menu.last_popup_rect = Some(area_resp.response.rect);
            }
        }

        if let Some((trig, chosen)) = clicked_command {
            self.complete_slash(ui, id, edit_id, &trig, chosen);
        }

        // Popup flutuante de menções `@caminho` (apenas se `/` não estiver aberto).
        self.mention_menu.last_popup_rect = None;
        let mut clicked_mention: Option<(MentionTrigger, String)> = None;
        if !slash_popup_shown && let Some(dir) = cwd.as_deref() {
            let post_mention_trigger = {
                let draft_ref = match self.chats.get(id) {
                    Some(c) => c.draft.as_str(),
                    None => self.draft.as_str(),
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
                        .unwrap_or("projeto");
                    let card_rect = frame_resp.response.rect;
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
                                            RichText::new(format!("Arquivos em {project_name}"))
                                                .size(11.5)
                                                .color(style::TEXT_SECONDARY),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.add_space(4.0);
                                                let right_text = if loading && files.is_empty() {
                                                    "Indexando…".to_string()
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
                                                RichText::new("Indexando arquivos do projeto…")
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
                    self.mention_menu.last_popup_rect = Some(area_resp.response.rect);
                }
            }
        }

        if let Some((trig, chosen_path)) = clicked_mention {
            let draft = match self.chats.get_mut(id) {
                Some(c) => &mut c.draft,
                None => &mut self.draft,
            };
            let new_cursor =
                apply_mention_completion(draft, trig.start_byte, trig.end_byte, &chosen_path);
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
    }
}

impl PrumoApp {
    /// Chips abaixo do cartão: pasta do projeto, branch com o número de arquivos alterados e o
    /// anel do contexto (abre Cotas). À direita, a dica de teclado.
    fn composer_chips(&mut self, ui: &mut egui::Ui, id: &str, cwd: Option<&std::path::Path>) {
        let project = self.current_project();
        let status = project
            .as_ref()
            .and_then(|p| self.git.get(p))
            .and_then(crate::app::GitEntry::status);
        let context = self.chats.get(id).and_then(|c| c.context);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);
            if let Some(dir) = cwd {
                let name = dir
                    .file_name()
                    .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into());
                chip(ui, &name, &[]).on_hover_text(dir.display().to_string());
            }
            if let Some(st) = status
                && let Some(branch) = &st.branch
            {
                let (extras, hover) = branch_chip_parts(st);
                let extras: Vec<(&str, Color32)> =
                    extras.iter().map(|(t, c)| (t.as_str(), *c)).collect();
                if chip(ui, branch, &extras).on_hover_text(hover).clicked() {
                    self.actions.push(Action::ToggleChanges(None));
                }
            }
            if let Some((used, max)) = context.filter(|&(_, m)| m > 0) {
                let frac = (used as f32 / max as f32).clamp(0.0, 1.0);
                if context_ring(ui, frac)
                    .on_hover_text(format!(
                        "Contexto: {} de {} · abre Cotas",
                        crate::ui::usage_panel::compact_tokens(used),
                        crate::ui::usage_panel::compact_tokens(max)
                    ))
                    .clicked()
                {
                    self.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.available_width() > 0.0 {
                    ui.add(
                        egui::Label::new(
                            RichText::new("Enter envia · Shift+Enter quebra linha · / comandos")
                                .size(11.0)
                                .color(style::TEXT_MUTED),
                        )
                        .truncate(),
                    );
                }
            });
        });
    }
}

/// Sufixos do chip da branch (`+N −N` das linhas; só a contagem de arquivos quando não há
/// linhas, ex.: só arquivos novos) e o texto do hover.
fn branch_chip_parts(st: &crate::sources::git::GitStatus) -> (Vec<(String, Color32)>, String) {
    let files = st.staged + st.unstaged + st.untracked + st.conflicts;
    let mut extras = Vec::new();
    if st.lines_added > 0 {
        extras.push((format!("+{}", st.lines_added), style::GREEN));
    }
    if st.lines_removed > 0 {
        extras.push((format!("−{}", st.lines_removed), style::RED));
    }
    if extras.is_empty() && files > 0 {
        extras.push((crate::ui::changes_panel::files_label(files), style::AMBER));
    }
    let hover = if files > 0 {
        format!(
            "{} · Alterações (Ctrl+Shift+G)",
            crate::ui::changes_panel::files_label(files)
        )
    } else {
        "Sem alterações · Alterações (Ctrl+Shift+G)".into()
    };
    (extras, hover)
}

/// Chip discreto abaixo do campo de mensagem, com sufixos coloridos.
fn chip(ui: &mut egui::Ui, text: &str, extras: &[(&str, Color32)]) -> egui::Response {
    let font = FontId::proportional(11.5);
    let main = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), style::TEXT_SECONDARY);
    let extras: Vec<_> = extras
        .iter()
        .map(|(t, c)| {
            (
                ui.painter().layout_no_wrap(t.to_string(), font.clone(), *c),
                *c,
            )
        })
        .collect();
    let extra_w: f32 = extras.iter().map(|(g, _)| g.size().x + 5.0).sum();
    let size = egui::vec2(main.size().x + extra_w + 16.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let y = rect.center().y - main.size().y / 2.0;
        let mut x = rect.left() + 8.0 + main.size().x + 5.0;
        ui.painter().galley(
            egui::pos2(rect.left() + 8.0, y),
            main,
            style::TEXT_SECONDARY,
        );
        for (g, c) in extras {
            let w = g.size().x;
            ui.painter().galley(egui::pos2(x, y), g, c);
            x += w + 5.0;
        }
    }
    resp
}

/// Anel de 14 px com a fração do contexto usada (âmbar acima de 80%, vermelho acima de 92%).
fn context_ring(ui: &mut egui::Ui, frac: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
        }
        let c = rect.center();
        let r = 6.0;
        ui.painter()
            .circle_stroke(c, r, Stroke::new(2.0, style::BG_ACTIVE));
        let color = if frac > 0.92 {
            style::RED
        } else if frac > 0.80 {
            style::AMBER
        } else {
            style::TEXT_SECONDARY
        };
        let n = (frac * 40.0).ceil().max(1.0) as usize;
        let points: Vec<egui::Pos2> = (0..=n)
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2
                    + std::f32::consts::TAU * frac * i as f32 / n as f32;
                c + r * egui::vec2(a.cos(), a.sin())
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.0, color)));
    }
    resp
}

impl PrumoApp {
    /// Miniaturas das imagens anexadas, com "x" para remover e indicador enquanto preparam.
    fn attachment_strip(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        attachments: &[(u64, Option<crate::chat::attachment::Attachment>)],
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (seq, ready) in attachments {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::Vec2::splat(images::CHIP_THUMB), Sense::click());
                match ready {
                    Some(att) => {
                        let tex = self.images.thumb(ui.ctx(), att);
                        images::paint_cover(ui, rect, tex.as_ref(), 7);
                    }
                    None => {
                        ui.painter().rect_filled(rect, 7, style::BG_PANEL);
                        egui::Spinner::new().size(16.0).paint_at(
                            ui,
                            Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)),
                        );
                    }
                }
                let x_rect = Rect::from_min_size(
                    pos2(rect.right() - 20.0, rect.top() + 2.0),
                    egui::Vec2::splat(18.0),
                );
                let x_resp = ui
                    .interact(
                        x_rect,
                        ui.make_persistent_id(("remover_anexo", id, *seq)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Remover imagem");
                let x_bg = if x_resp.hovered() {
                    Color32::from_black_alpha(230)
                } else {
                    Color32::from_black_alpha(170)
                };
                ui.painter().circle_filled(x_rect.center(), 8.0, x_bg);
                ui.painter().text(
                    x_rect.center(),
                    Align2::CENTER_CENTER,
                    "x",
                    FontId::proportional(11.0),
                    style::TEXT_PRIMARY,
                );
                if x_resp.clicked() {
                    self.actions.push(Action::RemoveAttachment(id.into(), *seq));
                } else if let Some(att) = ready
                    && resp
                        .on_hover_cursor(CursorIcon::ZoomIn)
                        .on_hover_text("Ver imagem")
                        .clicked()
                {
                    self.images.open_viewer(ui.ctx(), att);
                }
            }
        });
    }
}

/// Detecta um gatilho `/query` no início do rascunho (ignorando espaços iniciais e caminhos
/// como `/usr/bin`, `/C:/Users` ou `src/ui/composer.rs`).
fn detect_slash_trigger(text: &str, cursor_chars: usize) -> Option<SlashTrigger> {
    let cursor_byte = char_to_byte_index(text, cursor_chars);
    let before = &text[..cursor_byte];
    let lead_len = before.len() - before.trim_start_matches([' ', '\t', '\n', '\r']).len();
    let rest = &before[lead_len..];
    let query = rest.strip_prefix('/')?;
    if query.chars().any(char::is_whitespace) || query.contains(['/', '\\', ':']) {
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
    })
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
fn markdown_layout_job(text: &str, wrap_width: f32, accent_color: Color32) -> LayoutJob {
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
    let accent = TextFormat::simple(FontId::new(13.5, FontFamily::Proportional), accent_color);
    let bullet_fmt = TextFormat::simple(FontId::new(15.0, style::bold_family()), Color32::WHITE);
    let italic_fmt = TextFormat {
        font_id: FontId::new(13.5, FontFamily::Proportional),
        color: style::TEXT_PRIMARY,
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
        color: style::TEXT_SECONDARY,
        background: style::BG_CODE,
        ..Default::default()
    };
    let inline_code = TextFormat {
        font_id: FontId::new(12.5, FontFamily::Monospace),
        color: style::TEXT_PRIMARY,
        background: style::BG_CODE,
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::new(13.5, style::bold_family()),
        color: Color32::WHITE,
        ..Default::default()
    };

    let formats = InlineFormats {
        body: &body,
        muted: &muted,
        bold: &bold_fmt,
        italic: &italic_fmt,
        inline_code: &inline_code,
        accent: &accent,
    };

    let mut in_fence = false;
    let mut first_line = true;
    for chunk in text.split_inclusive('\n') {
        let indent_len = chunk.len() - chunk.trim_start_matches([' ', '\t']).len();
        let trimmed = &chunk[indent_len..];

        // Destaca `/comando` no início do texto (ignorando caminhos como `/usr/bin`).
        if first_line {
            first_line = false;
            if trimmed.starts_with('/') {
                let token_end = trimmed
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(trimmed.len());
                let token = &trimmed[..token_end];
                if token.len() > 1 && !token[1..].contains(['/', '\\', ':']) {
                    if indent_len > 0 {
                        job.append(&chunk[..indent_len], 0.0, body.clone());
                    }
                    let slash_fmt =
                        TextFormat::simple(FontId::new(13.5, style::bold_family()), accent_color);
                    job.append(token, 0.0, slash_fmt);
                    append_inline_markdown(&trimmed[token_end..], &mut job, &formats);
                    continue;
                }
            }
        }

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

        append_inline_markdown(slice, &mut job, &formats);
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

struct InlineFormats<'a> {
    body: &'a TextFormat,
    muted: &'a TextFormat,
    bold: &'a TextFormat,
    italic: &'a TextFormat,
    inline_code: &'a TextFormat,
    accent: &'a TextFormat,
}

fn append_inline_markdown(chunk: &str, job: &mut LayoutJob, fmt: &InlineFormats<'_>) {
    let bytes = chunk.as_bytes();
    let mut i = 0;
    let mut start = 0;
    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(rel_end) = chunk[i + 1..].find('`')
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let end = i + 1 + rel_end + 1;
            job.append(&chunk[i..end], 0.0, fmt.inline_code.clone());
            i = end;
            start = end;
            continue;
        }
        if bytes[i] == b'@'
            && let Some(end) = mention_highlight_end(chunk, i)
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            job.append(&chunk[i..end], 0.0, fmt.accent.clone());
            i = end;
            start = end;
            continue;
        }
        if chunk[i..].starts_with("**")
            && let Some(rel_end) = chunk[i + 2..].find("**")
            && rel_end > 0
        {
            if i > start {
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let inner_end = i + 2 + rel_end;
            let end = inner_end + 2;
            job.append("**", 0.0, fmt.muted.clone());
            job.append(&chunk[i + 2..inner_end], 0.0, fmt.bold.clone());
            job.append("**", 0.0, fmt.muted.clone());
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
                job.append(&chunk[start..i], 0.0, fmt.body.clone());
            }
            let inner_end = i + 1 + rel_end;
            let end = inner_end + 1;
            job.append("*", 0.0, fmt.muted.clone());
            job.append(&chunk[i + 1..inner_end], 0.0, fmt.italic.clone());
            job.append("*", 0.0, fmt.muted.clone());
            i = end;
            start = end;
            continue;
        }
        i += chunk[i..].chars().next().map_or(1, char::len_utf8);
    }
    if start < chunk.len() {
        job.append(&chunk[start..], 0.0, fmt.body.clone());
    }
}

/// Devolve o índice final (em bytes) de uma menção `@caminho` ou `@"caminho com espaco"` em `chunk`.
fn mention_highlight_end(chunk: &str, at_byte: usize) -> Option<usize> {
    let valid_boundary = match chunk[..at_byte].chars().next_back() {
        None => true,
        Some(prev) => prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | '"' | '\''),
    };
    if !valid_boundary {
        return None;
    }
    let after = &chunk[at_byte + 1..];
    if let Some(quoted) = after.strip_prefix('"') {
        let close = quoted.find(['"', '\n', '\r'])?;
        if close == 0 || !quoted[close..].starts_with('"') {
            return None;
        }
        return Some(at_byte + 2 + close + 1);
    }
    let mut len = 0;
    for (idx, ch) in after.char_indices() {
        if ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | '"' | '\'' | ',' | ';') {
            break;
        }
        len = idx + ch.len_utf8();
    }
    if len == 0 {
        None
    } else {
        Some(at_byte + 1 + len)
    }
}

/// Seletor de modo de permissão em pílula, com popup alinhado acima do botão.
fn mode_picker(ui: &mut egui::Ui, id: &str, current: &str, actions: &mut Vec<Action>) {
    let label = chat::mode_label(current);
    // O modo de planejamento fica na cor de assinatura, para lembrar que nada será editado.
    let text_color = if current == "plan" {
        style::accent(ui)
    } else {
        style::TEXT_SECONDARY
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(12.5), text_color);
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
            let fill = style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, hover_t);
            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        }
        ui.painter().galley(
            egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        let arrow_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 9.0, rect.center().y),
            egui::Vec2::splat(11.0),
        );
        widgets::paint_solar_icon(
            ui,
            widgets::SolarIcon::ArrowUp,
            arrow_rect,
            style::TEXT_MUTED,
        );
    }

    egui::Popup::from_toggle_button_response(&btn)
        .align(egui::RectAlign::TOP_START)
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::new()
                .fill(style::BG_PANEL)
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
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(6), style::BG_ACTIVE);
                    } else if item_t > 0.01 {
                        ui.painter().rect_filled(
                            r,
                            CornerRadius::same(6),
                            style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, item_t),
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
    fn chip_da_branch_mostra_linhas_ou_arquivos() {
        use crate::sources::git::GitStatus;
        let st = GitStatus {
            unstaged: 2,
            lines_added: 12,
            lines_removed: 3,
            ..Default::default()
        };
        let (extras, hover) = branch_chip_parts(&st);
        let texts: Vec<_> = extras.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts, ["+12", "−3"]);
        assert!(hover.starts_with("2 arquivos"));
        // Só arquivos novos: sem linhas, mostra a contagem de arquivos.
        let st = GitStatus {
            untracked: 1,
            ..Default::default()
        };
        let (extras, _) = branch_chip_parts(&st);
        assert_eq!(extras[0].0, "1 arquivo");
        assert!(branch_chip_parts(&GitStatus::default()).0.is_empty());
    }

    #[test]
    fn markdown_layouter_preserva_texto_exato() {
        let input = "# Título 😀\n• item com `codigo 🤔`, **negrito 🚀**, *italico*, @src/app.rs, @\"pasta com espaco/x.rs\" e email a@b.com\n```rust\nfn a() {}\n```\n";
        let job = markdown_layout_job(input, 400.0, style::ACCENT_CLAUDE);
        assert_eq!(job.text, input);
        assert!(job.sections.len() >= 6);

        let accent_texts: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.color == style::ACCENT_CLAUDE)
            .map(|s| &job.text[usize::from(s.byte_range.start)..usize::from(s.byte_range.end)])
            .collect();
        assert!(accent_texts.contains(&"@src/app.rs"));
        assert!(accent_texts.contains(&"@\"pasta com espaco/x.rs\""));
        assert!(!accent_texts.iter().any(|t| t.contains("a@b.com")));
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

    #[test]
    fn detecta_gatilho_barra_no_inicio_e_ignora_caminhos() {
        assert_eq!(
            detect_slash_trigger("/", 1),
            Some(SlashTrigger {
                start_byte: 0,
                end_byte: 1,
                query: String::new(),
            })
        );
        assert_eq!(
            detect_slash_trigger("  /pl", 5),
            Some(SlashTrigger {
                start_byte: 2,
                end_byte: 5,
                query: "pl".into(),
            })
        );
        // Caminhos e URLs não disparam o popup.
        assert_eq!(detect_slash_trigger("/usr/bin", 8), None);
        assert_eq!(detect_slash_trigger("/C:/Users", 9), None);
        assert_eq!(detect_slash_trigger("src/ui/composer.rs", 18), None);
        // Depois de espaço já virou argumento do comando.
        assert_eq!(detect_slash_trigger("/plan detalhes", 14), None);
        // No meio do texto não dispara.
        assert_eq!(detect_slash_trigger("usar /plan", 10), None);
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
