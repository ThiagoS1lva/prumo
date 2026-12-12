//! Compositor do chat em cartão único: editor com Markdown ao vivo (listas `• `, negrito real,
//! itálico, títulos, código) + alternância de prévia renderizada, seletor unificado de
//! provider/modelo/esforço, seletor de modo alinhado e Enviar/Parar.
//! Enter envia, Shift+Enter quebra a linha, Esc interrompe.

mod chips;
mod clipboard_files;
mod markdown;
mod mcp_login_banner;
mod mention_menu;
mod slash_links;
mod slash_menu;

use std::path::PathBuf;

use eframe::egui::{
    self, CornerRadius, Key, KeyboardShortcut, Margin, Modifiers, RichText, Stroke,
    text::{CCursor, CCursorRange},
};

use crate::app::{Action, PrumoApp};
use crate::chat::{EFFORTS, MODELS, session::SelectOption};
use crate::i18n::{Language, chat as chat_i18n};
use crate::model::Provider;
use crate::ui::{style, widgets};

use chips::mode_picker;
pub use markdown::normalize_bullets_to_markdown;
use markdown::{apply_markdown_input_rules, markdown_layout_job};
pub use mention_menu::MentionMenuState;
pub use slash_menu::SlashMenuState;

impl PrumoApp {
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
                    } else if prov == Provider::Opencode {
                        (
                            thread_model.or_else(|| self.config.opencode_model.clone()),
                            self.config.opencode_effort.clone(),
                            self.config.opencode_agent.clone().unwrap_or_default(),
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
        let lang = self.config.language;
        let queues_messages = running
            || self
                .chats
                .get(id)
                .is_some_and(|chat| chat.pending_send.is_some());
        if outside {
            outside_change_banner(ui, id, &mut self.actions, lang);
        }
        self.mcp_login_banner(ui, id);
        if provider == Provider::Claude && !running {
            let (cache, context, dismissed, confirming) = match self.chats.get(id) {
                Some(c) => (
                    c.cache,
                    c.context,
                    c.cache_warn_dismissed,
                    c.cache_warn_confirming,
                ),
                None => {
                    let tr = self
                        .workspace
                        .focused()
                        .transcript
                        .as_ref()
                        .filter(|t| t.id == id);
                    (
                        tr.and_then(|t| t.cache),
                        tr.and_then(|t| t.context),
                        false,
                        false,
                    )
                }
            };
            if !dismissed
                && let (Some(st), Some((used, _))) = (cache, context)
                && st.should_warn(chrono::Utc::now(), used, self.config.cache_warn_tokens)
            {
                cache_expired_banner(ui, id, used, confirming, &mut self.actions, lang);
            }
        }

        let edit_id = ui.make_persistent_id(("compositor", id));
        crate::ui::transcript::request_keys::remember_composer(ui.ctx(), id, edit_id);
        if self.open_codex_skills.as_deref() == Some(id) {
            self.open_codex_skills = None;
            self.slash_menu.open_skills_only(id);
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
        let pane_focused = self.workspace.drawn_pane_is_focused();
        if focused || (pane_focused && ui.memory(|m| m.focused().is_none())) {
            let pasted: Vec<_> = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::PasteImage(img) => Some(img.clone()),
                        _ => None,
                    })
                    .collect()
            });
            let pasted_something = !pasted.is_empty()
                || ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            for img in pasted {
                self.actions.push(Action::AttachPasted(id.into(), img));
            }
            // Arquivos copiados no Explorer: o egui não gera evento para eles.
            if clipboard_files::paste_shortcut_pressed(ui, id) && !pasted_something {
                let files = clipboard_files::clipboard_files();
                if !files.is_empty() {
                    self.actions.push(Action::AttachFiles(id.into(), files));
                }
            }
        }
        let supports_images = self.chats.get(id).is_none_or(|c| c.supports_images());
        // Cópia leve (o `Attachment` é um `Arc`): no máximo 10 por mensagem.
        let attachments: Vec<chips::StripEntry> = self
            .attachments_of(id)
            .iter()
            .map(|a| (a.id, a.ready.clone(), a.file.clone()))
            .collect();
        let preparing = self.attachments_of(id).iter().any(|a| a.is_preparing());
        let has_images = !attachments.is_empty();

        let quotes_snapshot: Vec<crate::chat::session::Quote> = match self.chats.get(id) {
            Some(c) => c.quotes.clone(),
            None => self.workspace.idle(id).quotes.clone(),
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
        let pointer_in_popup = self.slash_menu.popup_rect(id).is_some_and(|r| {
            ui.input(|i| {
                i.pointer
                    .hover_pos()
                    .or_else(|| i.pointer.interact_pos())
                    .is_some_and(|p| r.contains(p))
            })
        });
        let pointer_in_mention_popup = self.mention_menu.popup_rect(id).is_some_and(|r| {
            ui.input(|i| {
                i.pointer
                    .hover_pos()
                    .or_else(|| i.pointer.interact_pos())
                    .is_some_and(|p| r.contains(p))
            })
        });

        let prev_cursor: usize = egui::TextEdit::load_state(ui.ctx(), edit_id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.into())
            .unwrap_or_else(|| match self.chats.get(id) {
                Some(c) => c.draft.chars().count(),
                None => self.workspace.idle(id).draft.chars().count(),
            });

        let slash_keys = self.handle_slash_keys(
            ui,
            id,
            edit_id,
            provider,
            outside,
            focused,
            prev_cursor,
            &all_commands,
        );
        let mention_keys = self.handle_mention_keys(
            ui,
            id,
            edit_id,
            cwd.as_deref(),
            focused,
            slash_keys.open_before,
            prev_cursor,
        );
        let keyboard_nav = slash_keys.keyboard_nav || mention_keys.keyboard_nav;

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

                if !quotes_snapshot.is_empty() {
                    quote_cards_ui(ui, id, &quotes_snapshot, &mut self.actions, lang);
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
                    None => &mut self.workspace.idle_mut(id).draft,
                };
                let hint = if queues_messages {
                    lang.t(
                        "Escreva a próxima mensagem (vai para a fila)",
                        "Type the next message (will be queued)",
                    )
                    .to_string()
                } else {
                    chat_i18n::write_to_provider(lang, provider.label())
                };
                let slash_links = slash_links::SlashLinks {
                    commands: &all_commands,
                    anywhere: !matches!(provider, Provider::Antigravity | Provider::Opencode),
                };
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let job = markdown_layout_job(
                        buf.as_str(),
                        wrap_width,
                        style::accent(ui),
                        &slash_links,
                    );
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
                        slash_keys.open_before
                            || slash_keys.handled_enter
                            || mention_keys.open_before
                            || mention_keys.handled_enter,
                    )
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                    .show(ui);

                if slash_keys.handled_enter || mention_keys.handled_enter {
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
                    && !slash_keys.handled_enter
                    && !mention_keys.handled_enter
                    && has_text
                {
                    self.actions.push(Action::SendChat(id.into()));
                }
                // Esc interrompe quando o foco está no compositor ou em lugar nenhum.
                let focus_elsewhere = ui.memory(|m| m.focused().is_some()) && !resp.has_focus();
                if esc
                    && !slash_keys.handled_esc
                    && !mention_keys.handled_esc
                    && running
                    && !focus_elsewhere
                    && pane_focused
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
                    let hint = if supports_images {
                        lang.t(
                            "Anexar imagens e arquivos (ou cole com Ctrl+V, ou arraste para a conversa)",
                            "Attach images and files (or paste with Ctrl+V, or drag into the conversation)",
                        )
                    } else {
                        lang.t(
                            "Anexar arquivos (este modelo não aceita imagens)",
                            "Attach files (this model does not support images)",
                        )
                    };
                    if style::icon_button(ui, widgets::SolarIcon::Paperclip, hint).clicked() {
                        self.actions.push(Action::PickImages(id.into()));
                    }
                    if provider != Provider::Opencode {
                        mode_picker(ui, id, provider, &mode, &mut self.actions, lang);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if queues_messages {
                            lang.t("Pôr na fila", "Queue")
                        } else {
                            lang.t("Enviar", "Send")
                        };
                        let send = style::primary_button(ui, label, has_text);
                        let send = if preparing {
                            send.on_disabled_hover_text(lang.t(
                                "Aguardando as imagens ficarem prontas",
                                "Waiting for images to finish preparing",
                            ))
                        } else {
                            send
                        };
                        if send.clicked() {
                            self.actions.push(Action::SendChat(id.into()));
                        }
                        if running
                            && style::secondary_button(ui, lang.t("Parar", "Stop"))
                                .on_hover_text(lang.t(
                                    "Interromper o turno (Esc)",
                                    "Interrupt turn (Esc)",
                                ))
                                .clicked()
                        {
                            self.actions.push(Action::Interrupt(id.into()));
                        }
                        if provider == Provider::Opencode {
                            let active = self.chats.get(id)
                                .and_then(|c| c.active_model.as_deref())
                                .or(model.as_deref())
                                .unwrap_or(lang.t("Modelo padrão", "Default model"));
                            let label = if mode.is_empty() { active.to_owned() } else { format!("{active} · {mode}") };
                            ui.add(egui::Label::new(&label).truncate()).on_hover_text(&label);
                        } else {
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
                        }
                        if provider == Provider::Antigravity && !self.config.agy_accounts.is_empty()
                        {
                            let chat_acc = self
                                .chats
                                .get(id)
                                .and_then(|c| c.agy_account.clone())
                                .or_else(|| {
                                    self.threads
                                        .iter()
                                        .find(|t| {
                                            t.provider == Provider::Antigravity && t.id == id
                                        })
                                        .and_then(|t| t.account_id.clone())
                                });
                            let acc_label = self.config.agy_account_label(chat_acc.as_deref());
                            if can_switch_provider {
                                let mut chosen = None;
                                egui::ComboBox::from_id_salt(("agy_acc_picker", id))
                                    .selected_text(&acc_label)
                                    .width(110.0)
                                    .show_ui(ui, |ui| {
                                        let def = lang.t("Padrão", "Default");
                                        if ui
                                            .selectable_label(chat_acc.is_none(), def)
                                            .clicked()
                                        {
                                            chosen = Some(None);
                                        }
                                        for a in &self.config.agy_accounts {
                                            if ui
                                                .selectable_label(
                                                    chat_acc.as_deref() == Some(a.id.as_str()),
                                                    &a.label,
                                                )
                                                .clicked()
                                            {
                                                chosen = Some(Some(a.id.clone()));
                                            }
                                        }
                                    });
                                if let Some(new_acc) = chosen {
                                    self.actions
                                        .push(Action::SetChatAgyAccount(id.into(), new_acc));
                                }
                            } else {
                                ui.label(
                                    RichText::new(acc_label)
                                        .size(11.5)
                                        .color(style::TEXT_MUTED),
                                );
                            }
                        }
                    });
                });
            });
        self.composer_chips(ui, id, cwd.as_deref());

        let card_rect = frame_resp.response.rect;
        let slash_popup_shown = self.slash_popup(
            ui,
            id,
            edit_id,
            provider,
            cwd.as_deref(),
            card_rect,
            focused,
            pointer_in_popup,
            keyboard_nav,
            skills_only,
            post_cursor,
            &all_commands,
        );
        if !slash_popup_shown {
            self.mention_popup(
                ui,
                id,
                edit_id,
                cwd.as_deref(),
                card_rect,
                focused,
                pointer_in_mention_popup,
                keyboard_nav,
                post_cursor,
            );
        } else {
            self.mention_menu.clear_popup_rect(id);
        }
    }
}

fn outside_change_banner(ui: &mut egui::Ui, id: &str, actions: &mut Vec<Action>, lang: Language) {
    egui::Frame::new()
        .fill(style::status_bg(style::AMBER))
        .stroke(Stroke::new(1.0, style::status_line(style::AMBER)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang.t(
                        "Conversa alterada fora do Prumo.",
                        "Conversation modified outside Prumo.",
                    ))
                    .color(style::AMBER),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::ghost_button(
                        ui,
                        RichText::new(lang.t("Ignorar", "Ignore")).color(style::TEXT_SECONDARY),
                    )
                    .on_hover_text(lang.t(
                        "Continuar daqui sem as mensagens de fora",
                        "Continue from here without external messages",
                    ))
                    .clicked()
                    {
                        actions.push(Action::IgnoreOutsideChange(id.into()));
                    }
                    if style::secondary_button(ui, lang.t("Recarregar", "Reload"))
                        .on_hover_text(lang.t(
                            "Reler a conversa e reabrir o chat",
                            "Reload the conversation and reopen chat",
                        ))
                        .clicked()
                    {
                        actions.push(Action::ReloadChat(id.into()));
                    }
                });
            });
        });
    ui.add_space(8.0);
}

fn cache_expired_banner(
    ui: &mut egui::Ui,
    id: &str,
    used_tokens: u64,
    confirming: bool,
    actions: &mut Vec<Action>,
    lang: Language,
) {
    let tokens_str = crate::ui::usage_panel::compact_tokens(used_tokens);
    egui::Frame::new()
        .fill(style::status_bg(style::AMBER))
        .stroke(Stroke::new(1.0, style::status_line(style::AMBER)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(chat_i18n::cache_expired_warning(lang, &tokens_str))
                        .color(style::AMBER),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if confirming {
                        if style::secondary_button(ui, lang.t("Enviar mesmo assim", "Send anyway"))
                            .clicked()
                        {
                            actions.push(Action::ConfirmSendExpiredCache(id.into()));
                        }
                        if style::ghost_button(
                            ui,
                            RichText::new(lang.t("Compactar antes", "Compact first"))
                                .color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        {
                            actions.push(Action::CompactChat(id.into()));
                        }
                        if style::ghost_button(
                            ui,
                            RichText::new(lang.t("Cancelar", "Cancel"))
                                .color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        {
                            actions.push(Action::DismissCacheWarn(id.into()));
                        }
                    } else {
                        if style::secondary_button(ui, lang.t("Compactar antes", "Compact first"))
                            .clicked()
                        {
                            actions.push(Action::CompactChat(id.into()));
                        }
                        if style::ghost_button(
                            ui,
                            RichText::new(lang.t("Ignorar", "Ignore")).color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        {
                            actions.push(Action::DismissCacheWarn(id.into()));
                        }
                    }
                });
            });
        });
    ui.add_space(8.0);
}

fn quote_cards_ui(
    ui: &mut egui::Ui,
    id: &str,
    quotes: &[crate::chat::session::Quote],
    actions: &mut Vec<Action>,
    lang: Language,
) {
    for (idx, q) in quotes.iter().enumerate() {
        egui::Frame::new()
            .fill(style::BG_PANEL)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (bar_rect, _) =
                        ui.allocate_exact_size(egui::vec2(3.0, 16.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(2), style::accent(ui));
                    let preview: String = q.text.split_whitespace().collect::<Vec<_>>().join(" ");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::ghost_button(
                            ui,
                            RichText::new("x").size(11.5).color(style::TEXT_MUTED),
                        )
                        .on_hover_text(lang.t("Remover citação", "Remove quote"))
                        .clicked()
                        {
                            actions.push(Action::RemoveQuote(id.into(), idx));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&preview)
                                        .size(12.0)
                                        .italics()
                                        .color(style::TEXT_SECONDARY),
                                )
                                .truncate(),
                            );
                        });
                    });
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
