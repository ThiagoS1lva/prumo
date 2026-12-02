//! Painel principal de uma conversa do Claude: cabeçalho compacto, transcrição e, embaixo, o
//! compositor do chat. Sem chat aberto, a transcrição vem do JSONL; com chat, da sessão ao vivo.

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::app::{Action, PrumoApp};
use crate::chat::session::{Answer, ChatSession};
use crate::model::{Provider, Thread};
use crate::projects::project_name;
use crate::sources::claude_transcript::{DiffKind, DiffLine, Item, Tool};
use crate::time_fmt;
use crate::ui::{md_viewer, style, widgets};

/// Mensagens mostradas antes de "Mostrar anteriores", para conversas longas não pesarem.
const RECENT_ITEMS: usize = 150;
/// Largura máxima da coluna de leitura.
const COLUMN_WIDTH: f32 = 860.0;
const MAX_DIFF_LINES: usize = 400;

const ASSISTANT_FG: Color32 = Color32::from_gray(232);
const ADDED_BG: Color32 = Color32::from_rgba_premultiplied(20, 60, 30, 90);
const REMOVED_BG: Color32 = Color32::from_rgba_premultiplied(75, 25, 25, 90);
const ADDED_FG: Color32 = Color32::from_rgb(126, 231, 135);
const REMOVED_FG: Color32 = Color32::from_rgb(255, 161, 152);

impl PrumoApp {
    pub(crate) fn conversation(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        self.conversation_header(ui, id, thread);
        ui.separator();

        egui::Panel::bottom(("compositor", id))
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show(ui, |ui| column(ui, |ui| self.composer(ui, id)));

        egui::CentralPanel::no_frame().show(ui, |ui| self.conversation_body(ui, id, thread));
    }

    fn conversation_body(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        self.transcript_rect = Some(ui.max_rect());
        let show_thinking = self.config.show_thinking;
        let Self {
            chats,
            transcript,
            markdown,
            actions,
            ..
        } = self;

        // Com chat aberto, a sessão é a fonte; sem chat, o JSONL lido pelo `Transcript`.
        let chat = chats.get_mut(id);
        let cwd = chat
            .as_deref()
            .map(|c| c.cwd.clone())
            .or_else(|| thread.map(|t| t.cwd.clone()));
        let items: Vec<Item> = match (&chat, thread) {
            (Some(chat), _) => {
                if chat.loading && chat.items().is_empty() {
                    centered_loading(ui);
                    return;
                }
                chat.items().to_vec()
            }
            (None, Some(thread)) => {
                let Some(t) = transcript.as_mut() else {
                    return;
                };
                t.refresh(thread, ui.ctx());
                match &t.items {
                    None => {
                        centered_loading(ui);
                        return;
                    }
                    Some(Err(e)) => {
                        ui.colored_label(style::RED, e);
                        return;
                    }
                    Some(Ok(items)) => items.as_ref().clone(),
                }
            }
            (None, None) => Vec::new(),
        };
        let show_all = transcript.as_ref().is_some_and(|t| t.show_all);

        let visible: Vec<&Item> = items
            .iter()
            .filter(|i| show_thinking || !matches!(i, Item::Thinking { .. }))
            .collect();
        let hidden = if show_all {
            0
        } else {
            visible.len().saturating_sub(RECENT_ITEMS)
        };
        let mut want_all = false;
        egui::ScrollArea::vertical()
            .id_salt(("transcricao", id))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(8.0);
                    if visible.is_empty() && chat.as_ref().is_none_or(|c| !c.running) {
                        if let Some(chat) = chat.as_deref()
                            && chat.is_new
                        {
                            empty_new_chat(ui, id, chat, actions);
                        } else {
                            ui.add_space(32.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Escreva abaixo para começar a conversa.")
                                        .color(style::TEXT_MUTED),
                                );
                            });
                        }
                    }
                    if hidden > 0 && ui.button(format!("Mostrar {hidden} anteriores")).clicked() {
                        want_all = true;
                    }
                    for (i, item) in visible.iter().copied().enumerate().skip(hidden) {
                        // Ferramentas e raciocínio seguidos ficam juntos; o resto respira.
                        let compact = matches!(item, Item::Tool(_) | Item::Thinking { .. });
                        let prev_compact = i > 0
                            && matches!(visible[i - 1], Item::Tool(_) | Item::Thinking { .. });
                        if !(compact && prev_compact) {
                            ui.add_space(8.0);
                        }
                        ui.push_id(i, |ui| {
                            item_ui(ui, item, markdown, cwd.as_deref(), id);
                        });
                    }
                    if let Some(chat) = chat {
                        live_ui(ui, id, chat, markdown, actions, cwd.as_deref());
                    }
                    ui.add_space(16.0);
                });
            });
        if want_all && let Some(t) = transcript {
            t.show_all = true;
        }
    }

    fn conversation_header(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        let provider = thread
            .map(|t| t.provider)
            .or_else(|| self.chats.get(id).map(|c| c.provider))
            .unwrap_or(Provider::Claude);
        let cwd = thread
            .map(|t| t.cwd.clone())
            .or_else(|| self.chats.get(id).map(|c| c.cwd.clone()))
            .unwrap_or_default();
        let title = thread
            .map(|t| t.title.as_str())
            .or_else(|| self.chats.get(id).and_then(|c| c.title.as_deref()))
            .unwrap_or("Nova conversa");
        let key = format!("{}:{id}", provider.slug());
        let pinned = self.config.pinned.contains(&key);
        let archived = self.config.archived.contains(&key);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(widgets::logo(provider))
                    .fit_to_exact_size(egui::Vec2::splat(18.0)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(thread) = thread {
                    if style::ghost_button(
                        ui,
                        RichText::new(if archived { "Desarquivar" } else { "Arquivar" })
                            .size(12.5)
                            .color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        self.actions.push(Action::ToggleArchive(key.clone()));
                    }
                    if style::ghost_button(
                        ui,
                        RichText::new(if pinned { "Desafixar" } else { "Fixar" })
                            .size(12.5)
                            .color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        self.actions.push(Action::TogglePin(key.clone()));
                    }
                    if style::ghost_button(
                        ui,
                        RichText::new("Continuar no terminal")
                            .size(12.5)
                            .color(style::TEXT_SECONDARY),
                    )
                    .on_hover_text(format!(
                        "{} --resume {}",
                        thread.provider.binary(),
                        thread.id
                    ))
                    .clicked()
                    {
                        self.actions.push(Action::Resume(thread.clone()));
                    }
                }
                // O título ocupa o que sobra, alinhado à esquerda.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(title).strong().size(15.0)).truncate());
                });
            });
        });

        let project = self
            .views
            .iter()
            .find(|v| v.threads.iter().any(|t| t.id == id))
            .map(|v| v.name.clone())
            .unwrap_or_else(|| project_name(&cwd));
        let mut parts = vec![project];
        let chat = self.chats.get(id);
        if let Some(model) = chat
            .and_then(|c| c.active_model.clone())
            .or_else(|| thread.and_then(|t| t.model.clone()))
        {
            parts.push(model);
        }
        if let Some(cost) = thread.and_then(|t| t.cost_usd) {
            parts.push(widgets::usd(cost));
        }
        if let Some(thread) = thread {
            parts.push(time_fmt::full_local(thread.last_activity));
        }
        let loading = chat.is_none() && self.transcript.as_ref().is_some_and(|t| t.loading);
        ui.horizontal(|ui| {
            ui.label(RichText::new(parts.join("  ·  ")).weak().small())
                .on_hover_text(format!(
                    "Pasta: {}\nID: {id}{}",
                    cwd.display(),
                    thread
                        .and_then(|t| t.created_at)
                        .map(|c| format!("\nCriada em {}", time_fmt::full_local(c)))
                        .unwrap_or_default()
                ));
            if loading {
                ui.spinner();
            }
        });
    }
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
                    .fill(style::BG_SIDEBAR)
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

/// O que só existe com o chat aberto: texto chegando, aprovações, fila, erros.
fn live_ui(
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
            CommonMarkViewer::new().show(ui, cache, &formatted);
        });
    }

    for (index, approval) in chat.approvals.iter_mut().enumerate() {
        ui.add_space(10.0);
        ui.push_id(("aprovacao", index), |ui| {
            egui::Frame::new()
                .fill(style::BG_SURFACE)
                .stroke(egui::Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(251, 191, 36, 120),
                ))
                .corner_radius(10)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(format!("O {} pede aprovação", chat.provider.label()))
                            .color(style::AMBER)
                            .size(12.0)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    ui.label(RichText::new(approval.summary.replace('`', "")).strong());
                    ui.add_space(6.0);
                    match &approval.diff {
                        Some(diff) => diff_ui(ui, diff),
                        None => code_block(ui, "pedido", &approval.detail),
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if style::primary_button(ui, "Permitir", true).clicked() {
                            actions.push(Action::AnswerApproval(id.into(), index, Answer::Allow));
                        }
                        if approval.can_allow_always
                            && ui
                                .button("Permitir sempre nesta conversa")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(
                                    "Aplica a regra sugerida pelo Claude Code só nesta conversa",
                                )
                                .clicked()
                        {
                            actions.push(Action::AnswerApproval(
                                id.into(),
                                index,
                                Answer::AllowAlways,
                            ));
                        }
                        if style::danger_button(ui, "Negar").clicked() {
                            actions.push(Action::AnswerApproval(id.into(), index, Answer::Deny));
                        }
                        if approval.supports_reason {
                            ui.add(
                                egui::TextEdit::singleline(&mut approval.reason)
                                    .hint_text("Motivo (opcional, ao negar)")
                                    .desired_width(f32::INFINITY),
                            );
                        }
                    });
                });
        });
    }

    if chat.running && chat.approvals.is_empty() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Trabalhando…").weak());
        });
    }

    for (index, text) in chat.queue.iter().enumerate() {
        ui.add_space(6.0);
        egui::Frame::new()
            .stroke(egui::Stroke::new(
                1.0,
                ui.visuals().widgets.inactive.bg_stroke.color,
            ))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("na fila").weak().small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Cancelar").clicked() {
                            actions.push(Action::CancelQueued(id.into(), index));
                        }
                    });
                });
                ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
            });
    }

    if let Some(error) = &chat.error {
        ui.add_space(8.0);
        ui.colored_label(style::RED, error);
    }
}

/// Estado vazio de uma conversa nova: monograma do projeto e seletor segmentado para alternar
/// entre Claude e Antigravity antes da primeira mensagem.
fn empty_new_chat(ui: &mut egui::Ui, id: &str, chat: &ChatSession, actions: &mut Vec<Action>) {
    let project = project_name(&chat.cwd);
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        widgets::monogram(ui, &project, 36.0);
        ui.add_space(10.0);
        ui.label(
            RichText::new(&project)
                .size(18.0)
                .strong()
                .color(style::TEXT_PRIMARY),
        );
        ui.add_space(2.0);
        ui.label(
            RichText::new("Escolha o agente e escreva abaixo para começar.")
                .size(13.0)
                .color(style::TEXT_SECONDARY),
        );
        ui.add_space(16.0);

        // Seletor segmentado (pill) Claude | Antigravity, centralizado e com indicador deslizante.
        let seg_w = 132.0;
        let seg_h = 34.0;
        let gap = 4.0;
        let pill_w = seg_w * 2.0 + gap + 8.0;
        let pad_x = ((ui.available_width() - pill_w) / 2.0).max(0.0);
        let target = if chat.provider == Provider::Antigravity {
            1.0
        } else {
            0.0
        };
        let slide = ui.ctx().animate_value_with_time(
            ui.make_persistent_id(("seg_pill_slide", id)),
            target,
            0.16,
        );
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            egui::Frame::new()
                .fill(style::BG_SIDEBAR)
                .stroke(egui::Stroke::new(1.0, style::BORDER))
                .corner_radius(10)
                .inner_margin(4)
                .show(ui, |ui| {
                    let (total_rect, _) = ui.allocate_exact_size(
                        egui::vec2(seg_w * 2.0 + gap, seg_h),
                        egui::Sense::hover(),
                    );
                    let left_rect =
                        egui::Rect::from_min_size(total_rect.min, egui::vec2(seg_w, seg_h));
                    let right_rect = egui::Rect::from_min_size(
                        egui::pos2(total_rect.min.x + seg_w + gap, total_rect.min.y),
                        egui::vec2(seg_w, seg_h),
                    );
                    let left_resp = ui
                        .interact(
                            left_rect,
                            ui.scope_id().with(("seg_claude", id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let right_resp = ui
                        .interact(
                            right_rect,
                            ui.scope_id().with(("seg_agy", id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);

                    if ui.is_rect_visible(total_rect) {
                        let active_x = total_rect.min.x + (seg_w + gap) * slide;
                        let active_rect = egui::Rect::from_min_size(
                            egui::pos2(active_x, total_rect.min.y),
                            egui::vec2(seg_w, seg_h),
                        );
                        ui.painter()
                            .rect_filled(active_rect, 7.0, style::BG_SURFACE_ACTIVE);
                        ui.painter().rect_stroke(
                            active_rect,
                            7.0,
                            egui::Stroke::new(1.0, style::BORDER_STRONG),
                            egui::StrokeKind::Inside,
                        );

                        for (provider, rect, resp) in [
                            (Provider::Claude, left_rect, &left_resp),
                            (Provider::Antigravity, right_rect, &right_resp),
                        ] {
                            let active = chat.provider == provider;
                            if !active && resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    7.0,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                                );
                            }
                            let icon = egui::Rect::from_center_size(
                                egui::pos2(rect.left() + 24.0, rect.center().y),
                                egui::Vec2::splat(16.0),
                            );
                            widgets::paint_logo(ui, provider, icon);
                            ui.painter().text(
                                egui::pos2(icon.right() + 8.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                provider.label(),
                                egui::FontId::proportional(13.5),
                                if active {
                                    style::TEXT_PRIMARY
                                } else {
                                    style::TEXT_SECONDARY
                                },
                            );
                        }
                    }

                    if left_resp.clicked() && chat.provider != Provider::Claude {
                        actions.push(Action::SwitchNewChatProvider(id.into(), Provider::Claude));
                    }
                    if right_resp.clicked() && chat.provider != Provider::Antigravity {
                        actions.push(Action::SwitchNewChatProvider(
                            id.into(),
                            Provider::Antigravity,
                        ));
                    }
                });
        });
    });
}

fn centered_loading(ui: &mut egui::Ui) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(20.0));
            ui.add_space(6.0);
            ui.label(RichText::new("Lendo a conversa…").color(style::TEXT_SECONDARY));
        });
    });
}

/// Coluna central de leitura, com no máximo `COLUMN_WIDTH`.
fn column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    let col = width.min(COLUMN_WIDTH);
    ui.horizontal(|ui| {
        ui.add_space(((width - col) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_width(col);
            ui.set_max_width(col);
            add(ui);
        });
    });
}

fn item_ui(
    ui: &mut egui::Ui,
    item: &Item,
    cache: &mut egui_commonmark::CommonMarkCache,
    cwd: Option<&Path>,
    id: &str,
) {
    match item {
        Item::User { text, images } => {
            egui::Frame::new()
                .fill(style::BG_SURFACE)
                .stroke(egui::Stroke::new(1.0, style::BORDER))
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !text.is_empty() {
                        let linked = md_viewer::linkify_md_mentions(text, cwd, Some(id));
                        let formatted = preserve_chat_line_breaks(&linked);
                        CommonMarkViewer::new().show(ui, cache, &formatted);
                    }
                    if *images > 0 {
                        let label = if *images == 1 {
                            "1 imagem".to_string()
                        } else {
                            format!("{images} imagens")
                        };
                        ui.label(RichText::new(label).weak().small());
                    }
                });
        }
        Item::Assistant { text } => {
            // Resposta do modelo um tom acima do texto normal da interface, para ler melhor.
            ui.visuals_mut().widgets.noninteractive.fg_stroke.color = ASSISTANT_FG;
            let linked = md_viewer::linkify_md_mentions(text, cwd, Some(id));
            let formatted = preserve_chat_line_breaks(&linked);
            CommonMarkViewer::new().show(ui, cache, &formatted);
        }
        Item::Thinking { text } => {
            ui.horizontal(|ui| {
                widgets::paint_tool_icon(ui, widgets::ToolIcon::Thinking, style::TEXT_MUTED);
                egui::CollapsingHeader::new(RichText::new("Raciocínio").weak().italics())
                    .id_salt("raciocinio")
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
                    })
                    .header_response
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
            });
        }
        Item::Tool(tool) => tool_ui(ui, tool),
        Item::Notice { text, detail } => {
            let label = RichText::new(text).weak().small().italics();
            match detail {
                Some(detail) => {
                    egui::CollapsingHeader::new(label)
                        .id_salt("aviso")
                        .show(ui, |ui| code_block(ui, "detalhe", detail));
                }
                None => {
                    ui.vertical_centered(|ui| ui.label(label));
                }
            }
        }
    }
}

fn tool_ui(ui: &mut egui::Ui, tool: &Tool) {
    let failed = tool.result.as_ref().is_some_and(|r| r.is_error);
    let ok = tool.result.as_ref().is_some_and(|r| !r.is_error);
    let mut title = RichText::new(tool.summary.replace('`', ""));
    title = if failed {
        title.color(style::RED)
    } else if ok {
        title.color(style::TEXT_SECONDARY)
    } else {
        title.color(style::TEXT_MUTED)
    };
    ui.horizontal(|ui| {
        let icon_color = if failed {
            style::RED
        } else if ok {
            style::GREEN
        } else {
            style::TEXT_MUTED
        };
        let icon = widgets::ToolIcon::for_tool(&tool.name, &tool.summary);
        widgets::paint_tool_icon(ui, icon, icon_color);
        egui::CollapsingHeader::new(title)
            .id_salt("ferramenta")
            .show(ui, |ui| {
                match &tool.diff {
                    Some(diff) => diff_ui(ui, diff),
                    None if !tool.input.trim().is_empty() => code_block(ui, "entrada", &tool.input),
                    None => {}
                }
                match &tool.result {
                    Some(result) if !result.text.trim().is_empty() && tool.diff.is_none() => {
                        ui.add_space(4.0);
                        code_block(ui, "resultado", &result.text);
                    }
                    Some(result) if result.is_error => {
                        ui.add_space(4.0);
                        code_block(ui, "resultado", &result.text);
                    }
                    None => {
                        ui.label(RichText::new("Sem resultado.").weak().small());
                    }
                    _ => {}
                }
            })
            .header_response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(&tool.name);
    });
}

/// Texto monoespaçado num quadro com rolagem própria.
fn code_block(ui: &mut egui::Ui, id: &str, text: &str) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(4)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(320.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(text).monospace().size(12.0))
                            .wrap()
                            .selectable(true),
                    );
                });
        });
}

fn diff_ui(ui: &mut egui::Ui, diff: &[DiffLine]) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("diff")
                .max_height(420.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for line in diff.iter().take(MAX_DIFF_LINES) {
                        let (prefix, fg, bg) = match line.kind {
                            DiffKind::Added => ("+ ", ADDED_FG, ADDED_BG),
                            DiffKind::Removed => ("- ", REMOVED_FG, REMOVED_BG),
                            DiffKind::Same => {
                                ("  ", ui.visuals().weak_text_color(), Color32::TRANSPARENT)
                            }
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .inner_margin(egui::Margin::symmetric(8, 0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{prefix}{}", line.text))
                                            .monospace()
                                            .size(12.0)
                                            .color(fg),
                                    )
                                    .wrap(),
                                );
                            });
                    }
                    if diff.len() > MAX_DIFF_LINES {
                        ui.label(
                            RichText::new(format!(
                                "  … mais {} linhas",
                                diff.len() - MAX_DIFF_LINES
                            ))
                            .weak()
                            .small(),
                        );
                    }
                });
        });
}

/// Converte quebras simples (`\n`) entre linhas de texto em quebras reais de Markdown (`  \n`),
/// preservando blocos de código cercados, tabelas, títulos, listas e linhas em branco.
pub(crate) fn preserve_chat_line_breaks(md: &str) -> String {
    let normalized = md.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out = String::with_capacity(normalized.len() + lines.len() * 2);
    let mut fence: Option<char> = None;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some(ch) = fence {
            if trimmed.starts_with(ch)
                && trimmed.bytes().take_while(|&b| b == ch as u8).count() >= 3
            {
                fence = None;
            }
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some('`');
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some('~');
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }

        out.push_str(line);
        if i + 1 < lines.len() {
            let next = lines[i + 1].trim_start();
            let add_hard_break = !trimmed.is_empty()
                && !next.is_empty()
                && !line.ends_with("  ")
                && !line.ends_with('\\')
                && !is_block_line(trimmed)
                && !is_block_line(next);
            if add_hard_break {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}

fn is_block_line(trimmed: &str) -> bool {
    trimmed.starts_with('#')
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
        || trimmed.starts_with('|')
        || trimmed.starts_with('>')
        || trimmed == "---"
        || trimmed == "***"
        || trimmed == "___"
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || is_ordered_item(trimmed)
}

fn is_ordered_item(trimmed: &str) -> bool {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0
        && matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')'))
        && trimmed.as_bytes().get(digits + 1) == Some(&b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserva_quebras_de_linha_em_prosa_sem_estragar_codigo_e_tabelas() {
        let input = "Linha 1\nLinha 2\n\n```rust\nfn a() {}\nfn b() {}\n```\n\n| A | B |\n| - | - |\n| 1 | 2 |";
        let out = preserve_chat_line_breaks(input);
        assert!(out.contains("Linha 1  \nLinha 2\n\n"));
        assert!(out.contains("fn a() {}\nfn b() {}"));
        assert!(out.contains("| A | B |\n| - | - |\n| 1 | 2 |"));
    }
}
