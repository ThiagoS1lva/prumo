//! Painel principal de uma conversa do Claude: cabeçalho compacto, transcrição e, embaixo, o
//! compositor do chat. Sem chat aberto, a transcrição vem do JSONL; com chat, da sessão ao vivo.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::CommonMarkCache;

use crate::app::{Action, PrumoApp};
use crate::chat::session::{Answer, ChatSession};
use crate::model::{Provider, Thread};
use crate::projects::project_name;
use crate::sources::claude_transcript::{DiffKind, DiffLine, Item, Tool};
use crate::time_fmt;
use crate::ui::images::{self, ImageCache};
use crate::ui::{md_viewer, style, widgets};

/// Mensagens mostradas antes de "Mostrar anteriores", para conversas longas não pesarem.
const RECENT_ITEMS: usize = 150;
/// Largura máxima da coluna de leitura.
const COLUMN_WIDTH: f32 = 740.0;
const MAX_DIFF_LINES: usize = 400;
/// Folga acima e abaixo da área visível em que os itens ainda são desenhados de verdade.
const OVERSCAN: f32 = 600.0;
/// Distância mínima do fim da transcrição (em px) para exibir o botão "Ir para o fim".
const JUMP_BOTTOM_THRESHOLD: f32 = 200.0;

const ASSISTANT_FG: Color32 = Color32::from_gray(232);

impl PrumoApp {
    pub(crate) fn conversation(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        let area = ui.max_rect();
        self.drop_target(ui.ctx(), id, area);
        self.conversation_header(ui, id, thread);
        ui.separator();

        egui::Panel::bottom(("compositor", id))
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show(ui, |ui| column(ui, |ui| self.composer(ui, id)));

        egui::CentralPanel::no_frame().show(ui, |ui| self.conversation_body(ui, id, thread));
    }

    /// Arquivos arrastados sobre a janela: realce da conversa e, ao soltar, anexa ao compositor.
    fn drop_target(&mut self, ctx: &egui::Context, id: &str, area: egui::Rect) {
        let (hovering, dropped) = ctx.input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>(),
            )
        });
        if !dropped.is_empty() {
            self.actions.push(Action::AttachFiles(id.into(), dropped));
        }
        if !hovering {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("soltar_imagens"),
        ));
        let rect = area.shrink(8.0);
        painter.rect_filled(rect, 12, style::BG_BASE.gamma_multiply(0.82));
        painter.rect_stroke(
            rect,
            12,
            egui::Stroke::new(1.5, style::accent_in(ctx)),
            egui::StrokeKind::Inside,
        );
        let text = if self.chats.get(id).is_none_or(|c| c.supports_images()) {
            "Solte as imagens para anexar"
        } else {
            "Este modelo não aceita imagens"
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(16.0),
            style::TEXT_PRIMARY,
        );
    }

    fn conversation_body(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        self.transcript_rect = Some(ui.max_rect());
        let show_thinking = self.config.show_thinking;
        let start = self.new_chat_start(id);
        let Self {
            chats,
            transcript,
            markdown,
            transcript_layout,
            actions,
            images,
            ..
        } = self;

        // Com chat aberto, a sessão é a fonte; sem chat, o JSONL lido pelo `Transcript`. Nada de
        // copiar os itens: isso roda a cada quadro e uma conversa longa tem milhares deles.
        let chat = chats.get_mut(id);
        let cwd = chat
            .as_deref()
            .map(|c| c.cwd.clone())
            .or_else(|| thread.map(|t| t.cwd.clone()));
        let loaded: Option<Arc<Vec<Item>>> = match (&chat, thread) {
            (Some(chat), _) => {
                if chat.loading && chat.items().is_empty() {
                    centered_loading(ui);
                    return;
                }
                None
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
                    Some(Ok(items)) => Some(Arc::clone(items)),
                }
            }
            (None, None) => None,
        };
        let show_all = transcript.as_ref().is_some_and(|t| t.show_all);
        // Com texto selecionado, desenha tudo: o egui desfaz a seleção quando o rótulo de uma
        // das pontas some do quadro, e a citação depende dela.
        let virtualize = !ui
            .ctx()
            .plugin::<egui::text_selection::LabelSelectionState>()
            .lock()
            .has_selection();

        let mut want_all = false;
        let jump_id = ui.make_persistent_id(("jump_bottom", id));
        let scroll_requested = ui.ctx().data_mut(|d| {
            let state = d.get_temp_mut_or_default::<ScrollJumpState>(jump_id);
            std::mem::take(&mut state.scroll_requested)
        });
        let mut content_marker = (0usize, 0usize);
        let scroll_out = egui::ScrollArea::vertical()
            .id_salt(("transcricao", id))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                column(ui, |ui| {
                    let items: &[Item] = match (&loaded, chat.as_deref()) {
                        (Some(items), _) => items,
                        (None, Some(chat)) => chat.items(),
                        (None, None) => &[],
                    };
                    let streaming_len = chat
                        .as_deref()
                        .and_then(|c| c.streaming.as_deref())
                        .map_or(0, str::len);
                    content_marker = (items.len(), streaming_len);
                    let visible: Vec<&Item> = items
                        .iter()
                        .filter(|i| show_thinking || !matches!(i, Item::Thinking { .. }))
                        .collect();
                    let hidden = if show_all {
                        0
                    } else {
                        visible.len().saturating_sub(RECENT_ITEMS)
                    };

                    ui.add_space(8.0);
                    if visible.is_empty()
                        && chat
                            .as_ref()
                            .is_none_or(|c| !c.running && c.pending_send.is_none())
                    {
                        if let Some(chat) = chat.as_deref()
                            && chat.is_new
                        {
                            empty_new_chat(ui, id, chat, start.as_ref(), actions);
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
                    if hidden > 0
                        && style::ghost_button_small(ui, &format!("Mostrar {hidden} anteriores"))
                            .clicked()
                    {
                        want_all = true;
                    }
                    transcript_layout.prepare(id, show_thinking, ui.available_width());
                    // Agente agindo agora (rodando e sem texto chegando): o último grupo de
                    // ações mostra no cabeçalho o que está em andamento.
                    let live = loaded.is_none()
                        && chat.as_deref().is_some_and(|c| {
                            c.running && c.streaming.as_deref().is_none_or(str::is_empty)
                        });
                    items_ui(
                        ui,
                        &visible,
                        hidden,
                        transcript_layout,
                        virtualize,
                        live,
                        markdown,
                        images,
                        cwd.as_deref(),
                        id,
                    );
                    if let Some(chat) = chat {
                        live_ui(ui, id, chat, markdown, actions, cwd.as_deref());
                    }
                    ui.add_space(16.0);
                    let (_, bottom_rect) = ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                    if scroll_requested {
                        ui.scroll_to_rect(bottom_rect, Some(egui::Align::BOTTOM));
                    }
                });
            });
        let max_scroll_y = (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
        let distance_from_bottom = (max_scroll_y - scroll_out.state.clamped_offset().y).max(0.0);
        let jump_state = update_jump_state(ui.ctx(), jump_id, distance_from_bottom, content_marker);
        if distance_from_bottom > JUMP_BOTTOM_THRESHOLD
            && jump_to_bottom_button(ui, id, scroll_out.inner_rect, jump_state.has_new).clicked()
        {
            ui.ctx().data_mut(|d| {
                let state = d.get_temp_mut_or_default::<ScrollJumpState>(jump_id);
                state.scroll_requested = true;
                state.has_new = false;
            });
            ui.ctx().request_repaint();
        }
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
                if thread.is_some() {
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
            style::markdown_viewer().show(ui, cache, &formatted);
        });
    }

    for (index, approval) in chat.approvals.iter_mut().enumerate() {
        ui.add_space(10.0);
        ui.push_id(("aprovacao", index), |ui| {
            egui::Frame::new()
                .fill(style::accent_soft(ui))
                .stroke(egui::Stroke::new(1.0, style::accent_line(ui)))
                .corner_radius(12)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                        widgets::paint_logo(ui, chat.provider, rect);
                        ui.label(
                            RichText::new(format!("O {} pede permissão", chat.provider.label()))
                                .color(style::accent(ui))
                                .strong(),
                        );
                    });
                    ui.add_space(4.0);
                    ui.label(summary_job(ui, &approval.summary, style::TEXT_PRIMARY));
                    ui.add_space(8.0);
                    match &approval.diff {
                        Some(diff) => diff_ui(ui, diff),
                        None => code_block(ui, "pedido", &approval.detail),
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if approval.supports_reason {
                            ui.add(
                                egui::TextEdit::singleline(&mut approval.reason)
                                    .hint_text("Motivo (opcional, ao negar)")
                                    .desired_width((ui.available_width() - 330.0).max(120.0)),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::primary_button(ui, "Permitir", true).clicked() {
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::Allow,
                                ));
                            }
                            if approval.can_allow_always
                                && style::secondary_button(ui, "Permitir sempre")
                                    .on_hover_text(
                                        "Aplica a regra sugerida pelo agente só nesta conversa",
                                    )
                                    .clicked()
                            {
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::AllowAlways,
                                ));
                            }
                            if style::danger_ghost_button(ui, "Negar").clicked() {
                                actions.push(Action::AnswerApproval(
                                    id.into(),
                                    index,
                                    Answer::Deny,
                                ));
                            }
                        });
                    });
                });
        });
    }

    if chat.running && chat.pending_send.is_none() && chat.approvals.is_empty() {
        ui.add_space(10.0);
        working_indicator(ui);
    }

    let pending = chat.pending_send.iter().map(|msg| (None, msg));
    let queued = chat
        .queue
        .iter()
        .enumerate()
        .map(|(index, msg)| (Some(index), msg));
    for (index, msg) in pending.chain(queued) {
        let (status, color) = match index {
            Some(_) => ("Na fila", style::TEXT_SECONDARY),
            None if chat.running => ("Enviando…", style::TEXT_SECONDARY),
            None => ("Falha no envio", style::RED),
        };
        ui.add_space(8.0);
        let resp = egui::Frame::new()
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    style::pill(ui, status, color);
                    match msg.images.len() {
                        0 => {}
                        1 => {
                            ui.label(RichText::new("+1 imagem").color(style::TEXT_MUTED).small());
                        }
                        n => {
                            ui.label(
                                RichText::new(format!("+{n} imagens"))
                                    .color(style::TEXT_MUTED)
                                    .small(),
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(index) = index {
                            if style::ghost_button_small(ui, "Cancelar").clicked() {
                                actions.push(Action::CancelQueued(id.into(), index));
                            }
                        } else if !chat.running {
                            if style::ghost_button_small(ui, "Tentar novamente").clicked() {
                                actions.push(Action::RetrySend(id.into()));
                            }
                            if style::ghost_button_small(ui, "Descartar").clicked() {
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

    if let Some(error) = &chat.error {
        ui.add_space(8.0);
        ui.colored_label(style::RED, error);
        if chat.provider == Provider::Codex
            && error.contains("sandbox do Windows")
            && style::secondary_button(ui, "Configurar sandbox do Windows").clicked()
        {
            actions.push(Action::SetupCodexSandbox(id.into()));
        }
        if crate::sources::account::looks_like_auth_error(error) {
            ui.add_space(4.0);
            let label = format!("Entrar no {}", chat.provider.label());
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
fn working_indicator(ui: &mut egui::Ui) {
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
        let text = "Trabalhando…";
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

/// O que o estado vazio da conversa nova mostra além do projeto: branch e arquivos alterados, e
/// as issues abertas do GitHub.
struct NewChatStart {
    project: std::path::PathBuf,
    git: Option<String>,
    issues: Vec<crate::sources::github::GithubIssue>,
}

impl PrumoApp {
    /// Só monta os dados com a conversa nova e vazia (o estado vazio é o único que os usa).
    fn new_chat_start(&self, id: &str) -> Option<NewChatStart> {
        let chat = self.chats.get(id)?;
        if !chat.is_new || !chat.items().is_empty() {
            return None;
        }
        let project = self.current_project()?;
        let git = self
            .git
            .get(&project)
            .and_then(crate::app::GitEntry::status)
            .and_then(|st| {
                let branch = st.branch.clone()?;
                let files = st.staged + st.unstaged + st.untracked + st.conflicts;
                let mut line = branch;
                if files > 0 {
                    line.push_str(&format!(
                        " · {}",
                        crate::ui::changes_panel::files_label(files)
                    ));
                }
                if st.lines_added > 0 {
                    line.push_str(&format!(" · +{}", st.lines_added));
                }
                if st.lines_removed > 0 {
                    let sep = if st.lines_added > 0 { " " } else { " · " };
                    line.push_str(&format!("{sep}−{}", st.lines_removed));
                }
                Some(line)
            });
        let issues = self
            .github
            .get(&project)
            .and_then(|g| g.result.as_ref())
            .and_then(|r| r.as_ref().ok())
            .map(|snap| snap.issues.iter().take(3).cloned().collect())
            .unwrap_or_default();
        Some(NewChatStart {
            project,
            git,
            issues,
        })
    }
}

/// Estado vazio de uma conversa nova: "O que vamos fazer em *projeto*?", branch e alterações,
/// o seletor de agentes (troca a cor de assinatura na hora) e as issues abertas.
fn empty_new_chat(
    ui: &mut egui::Ui,
    id: &str,
    chat: &ChatSession,
    start: Option<&NewChatStart>,
    actions: &mut Vec<Action>,
) {
    let project = project_name(&chat.cwd);
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        widgets::monogram(ui, &project, 36.0);
        ui.add_space(12.0);
        let font = egui::FontId::new(20.0, style::bold_family());
        let mut title = egui::text::LayoutJob::default();
        let plain = |c| egui::TextFormat::simple(font.clone(), c);
        title.append("O que vamos fazer em ", 0.0, plain(style::TEXT_PRIMARY));
        title.append(&project, 0.0, plain(style::accent(ui)));
        title.append("?", 0.0, plain(style::TEXT_PRIMARY));
        ui.label(title);
        ui.add_space(4.0);
        let sub = start
            .and_then(|s| s.git.clone())
            .unwrap_or_else(|| "Escolha o agente e escreva abaixo para começar.".into());
        ui.label(RichText::new(sub).size(12.5).color(style::TEXT_SECONDARY));
        ui.add_space(16.0);

        let providers = Provider::ALL;
        let count = providers.len() as f32;
        let seg_h = 34.0;
        let gap = 4.0;
        let margins = 10.0;
        let gaps = gap * (count - 1.0);
        let seg_w = ((ui.available_width() - gaps - margins) / count).clamp(84.0, 132.0);
        let pill_w = seg_w * count + gaps + margins;
        let pad_x = ((ui.available_width() - pill_w) / 2.0).max(0.0);
        let target = providers
            .iter()
            .position(|&provider| provider == chat.provider)
            .unwrap_or(0);
        let slide = ui.ctx().animate_value_with_time(
            ui.make_persistent_id(("seg_pill_slide", id)),
            target as f32,
            0.16,
        );
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            egui::Frame::new()
                .fill(style::BG_PANEL)
                .stroke(egui::Stroke::new(1.0, style::BORDER))
                .corner_radius(10)
                .inner_margin(4)
                .show(ui, |ui| {
                    let (total_rect, _) = ui.allocate_exact_size(
                        egui::vec2(seg_w * count + gaps, seg_h),
                        egui::Sense::hover(),
                    );
                    if ui.is_rect_visible(total_rect) {
                        let active_x = total_rect.min.x + (seg_w + gap) * slide;
                        let active_rect = egui::Rect::from_min_size(
                            egui::pos2(active_x, total_rect.min.y),
                            egui::vec2(seg_w, seg_h),
                        );
                        ui.painter().rect_filled(active_rect, 7.0, style::BG_ACTIVE);
                        ui.painter().rect_stroke(
                            active_rect,
                            7.0,
                            egui::Stroke::new(1.0, style::accent_line(ui)),
                            egui::StrokeKind::Inside,
                        );
                    }

                    for (index, provider) in providers.into_iter().enumerate() {
                        let rect = egui::Rect::from_min_size(
                            total_rect.min + egui::vec2(index as f32 * (seg_w + gap), 0.0),
                            egui::vec2(seg_w, seg_h),
                        );
                        let resp = ui
                            .interact(
                                rect,
                                ui.scope_id().with(("seg_provider", id, provider)),
                                egui::Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let active = chat.provider == provider;
                        if resp.clicked() && !active {
                            actions.push(Action::SwitchNewChatProvider(id.into(), provider));
                        }
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        if !active && resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                7.0,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                            );
                        }
                        let color = if active {
                            style::TEXT_PRIMARY
                        } else {
                            style::TEXT_SECONDARY
                        };
                        let label = ui.painter().layout_no_wrap(
                            provider.label().into(),
                            egui::FontId::proportional(13.5),
                            color,
                        );
                        let show_icon = label.size().x + 32.0 <= seg_w;
                        let icon_space = if show_icon { 24.0 } else { 0.0 };
                        let content_x = rect.center().x - (label.size().x + icon_space) / 2.0;
                        if show_icon {
                            let icon = egui::Rect::from_center_size(
                                egui::pos2(content_x + 8.0, rect.center().y),
                                egui::Vec2::splat(16.0),
                            );
                            widgets::paint_logo(ui, provider, icon);
                        }
                        ui.painter().galley(
                            egui::pos2(
                                content_x + icon_space,
                                rect.center().y - label.size().y / 2.0,
                            ),
                            label,
                            color,
                        );
                    }
                });
        });
    });

    if let Some(start) = start
        && !start.issues.is_empty()
    {
        ui.add_space(28.0);
        ui.label(
            RichText::new("Issues abertas")
                .size(11.5)
                .color(style::TEXT_MUTED),
        );
        ui.add_space(6.0);
        let now = chrono::Utc::now();
        for issue in &start.issues {
            crate::ui::github_panel::issue_card(ui, &start.project, issue, now, actions);
            ui.add_space(4.0);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ScrollJumpState {
    last_content_marker: Option<(usize, usize)>,
    has_new: bool,
    scroll_requested: bool,
}

fn update_jump_state(
    ctx: &egui::Context,
    id: egui::Id,
    distance_from_bottom: f32,
    marker: (usize, usize),
) -> ScrollJumpState {
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<ScrollJumpState>(id);
        if distance_from_bottom <= JUMP_BOTTOM_THRESHOLD {
            state.has_new = false;
            state.last_content_marker = Some(marker);
        } else {
            if let Some(prev) = state.last_content_marker
                && (marker.0 > prev.0 || (marker.0 == prev.0 && marker.1 > prev.1))
            {
                state.has_new = true;
            }
            state.last_content_marker = Some(marker);
        }
        *state
    })
}

fn jump_to_bottom_button(
    ui: &mut egui::Ui,
    id: &str,
    viewport: egui::Rect,
    has_new: bool,
) -> egui::Response {
    let area_id = ui.make_persistent_id(("jump_bottom_area", id));
    let btn_id = ui.make_persistent_id(("jump_bottom_btn", id));
    let hovered = ui.ctx().read_response(btn_id).is_some_and(|r| r.hovered());
    let fill = if hovered {
        style::BG_HOVER
    } else {
        style::BG_PANEL
    };
    let border = if hovered {
        Color32::from_gray(70)
    } else {
        style::BORDER_STRONG
    };
    let area_resp = egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(viewport.center().x, viewport.bottom() - 12.0))
        .show(ui.ctx(), |ui| {
            let ir = egui::Frame::new()
                .fill(fill)
                .stroke(egui::Stroke::new(1.0, border))
                .corner_radius(egui::CornerRadius::same(14))
                .shadow(ui.ctx().global_style().visuals.window_shadow)
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if has_new {
                            let (dot_rect, _) =
                                ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                3.0,
                                style::accent_in(ui.ctx()),
                            );
                        }
                        let (ico_rect, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        let c = ico_rect.center();
                        let stroke = egui::Stroke::new(1.5, style::TEXT_SECONDARY);
                        ui.painter().line_segment(
                            [egui::pos2(c.x - 3.5, c.y - 1.5), egui::pos2(c.x, c.y + 2.0)],
                            stroke,
                        );
                        ui.painter().line_segment(
                            [egui::pos2(c.x, c.y + 2.0), egui::pos2(c.x + 3.5, c.y - 1.5)],
                            stroke,
                        );
                        let label = if has_new {
                            "Novas mensagens"
                        } else {
                            "Ir para o fim"
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(label).size(12.0).color(style::TEXT_PRIMARY),
                            )
                            .selectable(false),
                        );
                    });
                });
            ui.interact(ir.response.rect, btn_id, egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        });
    area_resp.inner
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

/// Altura medida de cada item da transcrição, para pular os que estão fora da tela.
///
/// Sem isso, cada quadro (cada evento da roda do mouse, cada token chegando) refazia o parse do
/// Markdown, o realce de sintaxe dos blocos de código e as consultas ao disco das menções `.md`
/// das 150 mensagens mostradas, e a rolagem engasgava em conversas longas.
#[derive(Default)]
pub struct TranscriptLayout {
    key: Option<(String, bool, u32)>,
    /// Por índice em `visible`: impressão digital do item, altura incluindo o espaço antes e se
    /// a altura já se repetiu (o 1º quadro de tabelas e grades do egui só dimensiona).
    heights: Vec<Option<(u64, f32, bool)>>,
    /// Markdown já com links das menções `.md` e quebras de linha, por hash do texto original.
    formatted: HashMap<u64, Arc<str>>,
}

impl TranscriptLayout {
    /// Esquece as medidas ao trocar de conversa, de largura ou de filtro de raciocínio.
    fn prepare(&mut self, id: &str, show_thinking: bool, width: f32) {
        let width = width.round() as u32;
        if self
            .key
            .as_ref()
            .is_some_and(|(k, t, w)| k == id && *t == show_thinking && *w == width)
        {
            return;
        }
        if self.key.as_ref().is_none_or(|(k, _, _)| k != id) {
            self.formatted.clear();
        }
        self.key = Some((id.to_string(), show_thinking, width));
        self.heights.clear();
    }

    /// Altura confiável do item: mesma impressão digital e medida estável.
    fn height(&self, index: usize, fingerprint: u64) -> Option<f32> {
        match self.heights.get(index) {
            Some(Some((fp, h, true))) if *fp == fingerprint => Some(*h),
            _ => None,
        }
    }

    fn set_height(&mut self, index: usize, fingerprint: u64, height: f32) {
        if self.heights.len() <= index {
            self.heights.resize(index + 1, None);
        }
        let entry = &mut self.heights[index];
        let stable = entry.is_some_and(|(fp, h, _)| fp == fingerprint && (h - height).abs() < 0.5);
        *entry = Some((fingerprint, height, stable));
    }

    /// Markdown pronto para o `CommonMarkViewer`, calculado uma vez por texto.
    fn formatted(&mut self, text: &str, cwd: Option<&Path>, id: &str) -> Arc<str> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        self.formatted
            .entry(hasher.finish())
            .or_insert_with(|| {
                let linked = md_viewer::linkify_md_mentions(text, cwd, Some(id));
                preserve_chat_line_breaks(&linked).into()
            })
            .clone()
    }
}

/// Muda quando o conteúdo do item muda de um jeito que altera a altura (texto cresce, resultado
/// da ferramenta chega). Barata de propósito: roda para todos os itens a cada quadro.
fn fingerprint(item: &Item) -> u64 {
    let mut h = DefaultHasher::new();
    std::mem::discriminant(item).hash(&mut h);
    match item {
        Item::User { text, images } => (text.len(), images.len()).hash(&mut h),
        Item::Assistant { text } | Item::Thinking { text } => text.len().hash(&mut h),
        Item::Tool(tool) => (
            tool.summary.len(),
            tool.input.len(),
            tool.diff.as_ref().map(Vec::len),
            tool.result.as_ref().map(|r| (r.text.len(), r.is_error)),
        )
            .hash(&mut h),
        Item::Notice { text, detail } => {
            (text.len(), detail.as_ref().map(String::len)).hash(&mut h)
        }
    }
    h.finish()
}

/// Ferramentas e raciocínio: o que o agente faz entre um texto e outro.
fn is_action(item: &Item) -> bool {
    matches!(item, Item::Tool(_) | Item::Thinking { .. })
}

/// Trecho da transcrição desenhado como uma linha: um item sozinho ou uma sequência de ações
/// seguidas (índices em `visible`), que vira um grupo recolhido.
#[derive(Debug, PartialEq)]
enum Segment {
    Single(usize),
    Actions(std::ops::Range<usize>),
}

impl Segment {
    fn start(&self) -> usize {
        match self {
            Self::Single(i) => *i,
            Self::Actions(r) => r.start,
        }
    }
}

/// Junta as ações seguidas a partir de `skip`. Uma ação sozinha fica como está: embrulhá-la
/// não economiza espaço.
fn segments(visible: &[&Item], skip: usize) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut i = skip;
    while i < visible.len() {
        let start = i;
        i += 1;
        if is_action(visible[start]) {
            while i < visible.len() && is_action(visible[i]) {
                i += 1;
            }
        }
        out.push(if i - start > 1 {
            Segment::Actions(start..i)
        } else {
            Segment::Single(start)
        });
    }
    out
}

/// Impressão digital do segmento. A de um grupo combina a dos itens (o grupo aberto cresce
/// junto) e se ele está ao vivo (muda o cabeçalho). Abrir ou fechar o grupo não entra: isso só
/// acontece com ele na tela, e a altura nova é medida de novo antes de valer para pular.
fn segment_fingerprint(visible: &[&Item], segment: &Segment, live: bool) -> u64 {
    match segment {
        Segment::Single(i) => fingerprint(visible[*i]),
        Segment::Actions(range) => {
            let mut h = DefaultHasher::new();
            ("grupo", range.len(), live).hash(&mut h);
            for item in &visible[range.clone()] {
                fingerprint(item).hash(&mut h);
            }
            h.finish()
        }
    }
}

/// Desenha os itens a partir de `skip`. Os já medidos e longe da área visível viram só um
/// espaço da mesma altura, e a barra de rolagem continua certa. `live` diz que o agente está
/// agindo agora: o último grupo de ações mostra no cabeçalho o que está fazendo.
#[allow(clippy::too_many_arguments)]
fn items_ui(
    ui: &mut egui::Ui,
    visible: &[&Item],
    skip: usize,
    layout: &mut TranscriptLayout,
    virtualize: bool,
    live: bool,
    cache: &mut CommonMarkCache,
    images: &mut ImageCache,
    cwd: Option<&Path>,
    id: &str,
) {
    let width = ui.available_width();
    // Escopo próprio: pular ou desenhar itens não muda os ids automáticos do que vem depois.
    ui.push_id("itens", |ui| {
        let view = ui.clip_rect().expand2(egui::vec2(0.0, OVERSCAN));
        for segment in segments(visible, skip) {
            // Alturas e ids pelo índice do primeiro item: estáveis quando o grupo cresce.
            let i = segment.start();
            let trailing_live =
                live && matches!(&segment, Segment::Actions(r) if r.end == visible.len());
            let fp = segment_fingerprint(visible, &segment, trailing_live);
            let top = ui.cursor().top();
            if virtualize
                && let Some(height) = layout.height(i, fp)
                && (top + height < view.top() || top > view.bottom())
            {
                ui.add_space(height);
                continue;
            }
            // Ações seguidas ficam juntas; o resto respira.
            if !(is_action(visible[i]) && i > 0 && is_action(visible[i - 1])) {
                ui.add_space(8.0);
            }
            // Cada item numa sub-UI de largura fixa: uma tabela ou linha de código larga pode
            // vazar, mas não alarga a coluna. Antes, alargava e todo o texto seguinte deixava
            // de quebrar na largura da coluna.
            let mut max_rect = ui.available_rect_before_wrap();
            max_rect.set_width(width);
            // Id fixo por item (`scope_id`), não `id_salt`: com `id_salt` o id do filho inclui
            // um contador que só sobe para os itens desenhados, então pular os de fora da tela
            // mudava o id dos rótulos e o egui desfazia a seleção de texto (o Citar parava).
            let item_id = ui.scope_id().with(("item", i));
            let mut child =
                ui.new_child(egui::UiBuilder::new().scope_id(item_id).max_rect(max_rect));
            match &segment {
                Segment::Single(i) => {
                    item_ui(&mut child, visible[*i], cache, images, layout, cwd, id);
                }
                Segment::Actions(range) => actions_ui(
                    &mut child,
                    visible,
                    range.clone(),
                    trailing_live,
                    cache,
                    images,
                    layout,
                    cwd,
                    id,
                ),
            }
            let mut used = child.min_rect();
            used.set_width(used.width().min(width));
            ui.advance_cursor_after_rect(used);
            layout.set_height(i, fp, ui.cursor().top() - top);
        }
    });
}

/// "3 comandos, 1 edição, raciocínio": o que um grupo de ações fez, por tipo.
fn actions_summary(items: &[&Item]) -> String {
    use widgets::ToolIcon;
    let kinds = [
        (ToolIcon::Run, "comando", "comandos"),
        (ToolIcon::Read, "leitura", "leituras"),
        (ToolIcon::Search, "busca", "buscas"),
        (ToolIcon::Write, "edição", "edições"),
        (ToolIcon::Other, "outra ação", "outras ações"),
    ];
    let mut counts = [0usize; 5];
    let mut thinking = false;
    for item in items {
        match item {
            Item::Tool(tool) => {
                let icon = ToolIcon::for_tool(&tool.name, &tool.summary);
                if let Some(k) = kinds.iter().position(|(kind, ..)| *kind == icon) {
                    counts[k] += 1;
                }
            }
            Item::Thinking { .. } => thinking = true,
            _ => {}
        }
    }
    let mut parts: Vec<String> = kinds
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|((_, one, many), n)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect();
    if thinking {
        parts.push(if parts.is_empty() {
            "Raciocínio".into()
        } else {
            "raciocínio".into()
        });
    }
    parts.join(", ")
}

/// Corta um texto de uma linha no limite de caracteres, com reticências.
fn truncate_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default();
    if line.chars().count() > max || line.len() < text.trim_end().len() {
        let cut: String = line.chars().take(max).collect();
        format!("{}…", cut.trim_end())
    } else {
        line.to_string()
    }
}

/// Sequência de ações recolhida numa linha, sempre fechada de início. Aberta, mostra cada ação
/// como uma linha comum. Ao vivo, o cabeçalho traz também a ação em andamento.
#[allow(clippy::too_many_arguments)]
fn actions_ui(
    ui: &mut egui::Ui,
    visible: &[&Item],
    range: std::ops::Range<usize>,
    live: bool,
    cache: &mut CommonMarkCache,
    images: &mut ImageCache,
    layout: &mut TranscriptLayout,
    cwd: Option<&Path>,
    id: &str,
) {
    let items = &visible[range.clone()];
    let tools = || {
        items.iter().filter_map(|i| match i {
            Item::Tool(t) => Some(t),
            _ => None,
        })
    };
    let failed = tools()
        .filter(|t| t.result.as_ref().is_some_and(|r| r.is_error))
        .count();
    let pending = tools().any(|t| t.result.is_none());
    let last = items.last().copied();
    let icon = match last {
        Some(Item::Tool(t)) => widgets::ToolIcon::for_tool(&t.name, &t.summary),
        _ => widgets::ToolIcon::Thinking,
    };
    let icon_color = if failed > 0 {
        style::RED
    } else if live || pending || tools().next().is_none() {
        style::TEXT_MUTED
    } else {
        style::GREEN
    };

    let style_ref = ui.style().clone();
    let mut job = egui::text::LayoutJob::default();
    let mut append = |text: RichText| {
        text.append_to(
            &mut job,
            &style_ref,
            egui::FontSelection::Default,
            egui::Align::Center,
        );
    };
    append(RichText::new(actions_summary(items)).color(style::TEXT_SECONDARY));
    if failed > 0 {
        let word = if failed == 1 { "falhou" } else { "falharam" };
        append(RichText::new(format!(" · {failed} {word}")).color(style::RED));
    }
    if live {
        let current = match last {
            Some(Item::Tool(t)) => truncate_line(&t.summary.replace('`', ""), 80),
            _ => "Raciocinando…".into(),
        };
        append(RichText::new(format!(" · {current}")).color(style::TEXT_MUTED));
    }

    ui.horizontal(|ui| {
        let (icon_slot, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
        let header = egui::CollapsingHeader::new(job)
            .id_salt("grupo")
            .default_open(false)
            .show(ui, |ui| {
                for (i, item) in range.clone().zip(items) {
                    // Id fixo por item, como na lista de fora: mantém aberto/fechado e seleção.
                    ui.push_id(("item", i), |ui| {
                        item_ui(ui, item, cache, images, layout, cwd, id);
                    });
                }
            })
            .header_response
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        paint_icon_at_header(ui, icon_slot, header.rect, icon, icon_color);
    });
}

fn item_ui(
    ui: &mut egui::Ui,
    item: &Item,
    cache: &mut egui_commonmark::CommonMarkCache,
    image_cache: &mut ImageCache,
    layout: &mut TranscriptLayout,
    cwd: Option<&Path>,
    id: &str,
) {
    match item {
        Item::User { text, images } => {
            // Cartão à direita, com até 88% da coluna e a largura do texto quando é curto.
            let area = ui.available_rect_before_wrap();
            let width = user_bubble_width(ui, text, !images.is_empty(), area.width());
            let rect = egui::Rect::from_min_size(
                egui::pos2(area.right() - width, area.top()),
                egui::vec2(width, area.height()),
            );
            let mut bubble = ui.new_child(
                egui::UiBuilder::new()
                    .scope_id(ui.scope_id().with("bolha"))
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            egui::Frame::new()
                .fill(style::BG_SURFACE)
                .stroke(egui::Stroke::new(1.0, style::BORDER))
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(&mut bubble, |ui| {
                    ui.set_width(ui.available_width());
                    // Imagens antes do texto, na ordem em que foram enviadas.
                    if !images.is_empty() {
                        images::bubble_images(ui, images, image_cache);
                        if !text.is_empty() {
                            ui.add_space(6.0);
                        }
                    }
                    if !text.is_empty() {
                        let formatted = layout.formatted(text, cwd, id);
                        style::markdown_viewer().show(ui, cache, &formatted);
                    }
                });
            ui.advance_cursor_after_rect(bubble.min_rect());
        }
        Item::Assistant { text } => {
            // Resposta do modelo um tom acima do texto normal da interface, para ler melhor.
            ui.visuals_mut().widgets.noninteractive.fg_stroke.color = ASSISTANT_FG;
            let formatted = layout.formatted(text, cwd, id);
            style::markdown_viewer().show(ui, cache, &formatted);
        }
        Item::Thinking { text } => {
            ui.horizontal(|ui| {
                let (icon_slot, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                let header =
                    egui::CollapsingHeader::new(RichText::new("Raciocínio").weak().italics())
                        .id_salt("raciocinio")
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
                        })
                        .header_response
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                paint_icon_at_header(
                    ui,
                    icon_slot,
                    header.rect,
                    widgets::ToolIcon::Thinking,
                    style::TEXT_MUTED,
                );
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

/// Largura da bolha do usuário: a do texto quando cabe numa linha curta, senão 88% da coluna.
fn user_bubble_width(ui: &egui::Ui, text: &str, has_images: bool, column: f32) -> f32 {
    let max = (column * 0.88).floor();
    // Markdown com bloco, tabela ou imagem ocupa a largura toda.
    if has_images || text.contains("```") || text.contains('|') || text.lines().count() > 1 {
        return max;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout(text.to_string(), font, style::TEXT_PRIMARY, max - 28.0);
    (galley.size().x + 28.0 + 12.0).clamp(80.0, max)
}

/// Resumo de uma ação ("Leu `src/app.rs`") com os trechos entre crases em mono.
fn summary_job(ui: &egui::Ui, summary: &str, color: Color32) -> egui::text::LayoutJob {
    let body = egui::TextStyle::Body.resolve(ui.style());
    let mono = egui::FontId::monospace(body.size - 1.0);
    let mut job = egui::text::LayoutJob::default();
    for (i, part) in summary.split('`').enumerate() {
        if part.is_empty() {
            continue;
        }
        let font = if i % 2 == 1 {
            mono.clone()
        } else {
            body.clone()
        };
        job.append(part, 0.0, egui::TextFormat::simple(font, color));
    }
    job
}

fn tool_ui(ui: &mut egui::Ui, tool: &Tool) {
    let failed = tool.result.as_ref().is_some_and(|r| r.is_error);
    let ok = tool.result.as_ref().is_some_and(|r| !r.is_error);
    let color = if failed {
        style::RED
    } else if ok {
        style::TEXT_SECONDARY
    } else {
        style::TEXT_MUTED
    };
    let mut title = summary_job(ui, &tool.summary, color);
    if let Some(diff) = &tool.diff {
        let added = diff.iter().filter(|l| l.kind == DiffKind::Added).count();
        let removed = diff.iter().filter(|l| l.kind == DiffKind::Removed).count();
        let font = egui::FontId::monospace(11.5);
        let fmt = |c: Color32| egui::TextFormat::simple(font.clone(), c);
        title.append(&format!("  +{added}"), 0.0, fmt(style::GREEN));
        title.append(&format!(" −{removed}"), 0.0, fmt(style::RED));
    }
    // Edição vira um cartão: cabeçalho com o caminho e `+N −N`, e o diff ao abrir.
    if tool.diff.is_some() {
        egui::Frame::new()
            .fill(style::BG_CODE)
            .stroke(egui::Stroke::new(1.0, style::BORDER_STRONG))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                tool_row(ui, tool, title, failed, ok);
            });
    } else {
        tool_row(ui, tool, title, failed, ok);
    }
}

fn tool_row(ui: &mut egui::Ui, tool: &Tool, title: egui::text::LayoutJob, failed: bool, ok: bool) {
    let right = ui.max_rect().right();
    ui.horizontal(|ui| {
        let icon_color = if failed {
            style::RED
        } else if ok {
            style::GREEN
        } else {
            style::TEXT_MUTED
        };
        let icon = widgets::ToolIcon::for_tool(&tool.name, &tool.summary);
        let (icon_slot, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
        let header = egui::CollapsingHeader::new(title)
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
        paint_icon_at_header(ui, icon_slot, header.rect, icon, icon_color);
        // Duração à direita da linha, na altura do cabeçalho.
        if let Some(d) = tool.duration {
            ui.painter().text(
                egui::pos2(right, header.rect.center().y),
                egui::Align2::RIGHT_CENTER,
                format_duration(d),
                egui::FontId::proportional(11.5),
                style::TEXT_MUTED,
            );
        }
    });
}

fn paint_icon_at_header(
    ui: &egui::Ui,
    slot: egui::Rect,
    header: egui::Rect,
    kind: widgets::ToolIcon,
    color: Color32,
) {
    let rect = egui::Rect::from_center_size(
        egui::pos2(slot.center().x, header.center().y),
        egui::Vec2::splat(14.0),
    );
    widgets::paint_tool_icon_in(ui, kind, rect, color);
}

/// "< 0,1 s", "0,4 s", "12 s", "3 min", "1 h 5 min".
fn format_duration(d: std::time::Duration) -> String {
    let secs = d.as_secs_f32();
    if secs < 0.1 {
        "< 0,1 s".into()
    } else if secs < 10.0 {
        format!("{secs:.1} s").replace('.', ",")
    } else if secs < 60.0 {
        format!("{} s", secs.round() as u32)
    } else if secs < 3600.0 {
        format!("{} min", (secs / 60.0).round() as u32)
    } else {
        let mins = (secs / 60.0).round() as u32;
        format!("{} h {} min", mins / 60, mins % 60)
    }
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
                    // Calha de números quando o diff veio do `structuredPatch`.
                    let gutter = diff
                        .iter()
                        .filter_map(|l| l.line)
                        .max()
                        .map(|n| n.to_string().len());
                    for line in diff.iter().take(MAX_DIFF_LINES) {
                        let (prefix, fg, bg) = match line.kind {
                            DiffKind::Added => ("+ ", style::GREEN, style::DIFF_ADDED_BG),
                            DiffKind::Removed => ("- ", style::RED, style::DIFF_REMOVED_BG),
                            DiffKind::Same => {
                                ("  ", ui.visuals().weak_text_color(), Color32::TRANSPARENT)
                            }
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .inner_margin(egui::Margin::symmetric(8, 0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let font = egui::FontId::monospace(12.0);
                                let mut job = egui::text::LayoutJob::default();
                                if let Some(width) = gutter {
                                    let n = line.line.map(|n| n.to_string()).unwrap_or_default();
                                    job.append(
                                        &format!("{n:>width$}  "),
                                        0.0,
                                        egui::TextFormat::simple(font.clone(), style::TEXT_MUTED),
                                    );
                                }
                                job.append(
                                    &format!("{prefix}{}", line.text),
                                    0.0,
                                    egui::TextFormat::simple(font, fg),
                                );
                                ui.add(egui::Label::new(job).wrap());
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

    fn tool(name: &str, summary: &str, is_error: Option<bool>) -> Item {
        use crate::sources::claude_transcript::ToolResult;
        Item::Tool(Box::new(Tool {
            id: summary.into(),
            name: name.into(),
            summary: summary.into(),
            input: "entrada".into(),
            diff: None,
            duration: None,
            result: is_error.map(|is_error| ToolResult {
                text: "saída".into(),
                is_error,
            }),
        }))
    }

    fn thinking() -> Item {
        Item::Thinking {
            text: "pensando".into(),
        }
    }

    fn assistant() -> Item {
        Item::Assistant {
            text: "texto".into(),
        }
    }

    #[test]
    fn agrupa_acoes_seguidas_e_deixa_acao_sozinha_como_esta() {
        let items = [
            assistant(),
            tool("Bash", "Rodou `ls`", Some(false)),
            thinking(),
            tool("Read", "Leu `a.rs`", Some(false)),
            assistant(),
            tool("Bash", "Rodou `ls`", Some(false)),
            Item::Notice {
                text: "Interrompido".into(),
                detail: None,
            },
            thinking(),
            thinking(),
        ];
        let visible: Vec<&Item> = items.iter().collect();
        assert_eq!(
            segments(&visible, 0),
            vec![
                Segment::Single(0),
                Segment::Actions(1..4),
                Segment::Single(4),
                Segment::Single(5),
                Segment::Single(6),
                Segment::Actions(7..9),
            ]
        );
        // "Mostrar anteriores" cortando no meio de um grupo: o resto vira grupo a partir dali.
        assert_eq!(
            segments(&visible, 2),
            vec![
                Segment::Actions(2..4),
                Segment::Single(4),
                Segment::Single(5),
                Segment::Single(6),
                Segment::Actions(7..9),
            ]
        );
    }

    #[test]
    fn resume_grupo_por_tipo_de_acao() {
        let items = [
            tool("Bash", "Rodou `ls`", Some(false)),
            thinking(),
            tool("Bash", "Rodou `cargo test`", Some(true)),
            tool("Write", "Escreveu `a.py`", Some(false)),
            tool("Read", "Leu `b.rs`", None),
        ];
        let visible: Vec<&Item> = items.iter().collect();
        assert_eq!(
            actions_summary(&visible),
            "2 comandos, 1 leitura, 1 edição, raciocínio"
        );
        let only_thinking = [thinking(), thinking()];
        let visible: Vec<&Item> = only_thinking.iter().collect();
        assert_eq!(actions_summary(&visible), "Raciocínio");
    }

    #[test]
    fn formata_duracao() {
        use std::time::Duration;
        assert_eq!(format_duration(Duration::from_millis(20)), "< 0,1 s");
        assert_eq!(format_duration(Duration::from_millis(400)), "0,4 s");
        assert_eq!(format_duration(Duration::from_millis(12_200)), "12 s");
        assert_eq!(format_duration(Duration::from_secs(185)), "3 min");
        assert_eq!(format_duration(Duration::from_secs(3900)), "1 h 5 min");
    }

    #[test]
    fn corta_linha_longa_ou_com_quebra() {
        assert_eq!(truncate_line("Rodou ls", 80), "Rodou ls");
        assert_eq!(truncate_line("abcdef", 3), "abc…");
        assert_eq!(truncate_line("linha 1\nlinha 2", 80), "linha 1…");
    }

    /// O grupo nasce fechado: seis ações ocupam a altura de uma.
    #[test]
    fn grupo_de_acoes_comeca_fechado() {
        let many: Vec<Item> = (0..6)
            .map(|n| tool("Bash", &format!("Rodou `cmd {n}`"), Some(false)))
            .collect();
        let one = [tool("Bash", "Rodou `cmd`", Some(false))];
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut height = |items: &[Item], live: bool| {
            let visible: Vec<&Item> = items.iter().collect();
            let mut layout = TranscriptLayout::default();
            let mut h = 0.0;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let top = ui.cursor().top();
                    items_ui(
                        ui,
                        &visible,
                        0,
                        &mut layout,
                        false,
                        live,
                        &mut cache,
                        &mut images,
                        None,
                        "t",
                    );
                    h = ui.cursor().top() - top;
                });
                // Os ícones sobem textura; sem isto o drop do `TexturesDelta` entra em pânico.
                out.textures_delta.clear();
            }
            h
        };
        let single = height(&one, false);
        assert!(single > 0.0);
        assert!((height(&many, false) - single).abs() < 1.0);
        assert!((height(&many, true) - single).abs() < 1.0);
    }

    /// Selecionar texto numa conversa longa (com itens pulados fora da tela) tem que funcionar:
    /// é a seleção que abre o "Citar". Regressão: o id dos itens dependia de quantos tinham sido
    /// pulados, mudava quando a seleção desligava a virtualização, e o egui desfazia a seleção.
    #[test]
    fn selecao_de_texto_funciona_com_itens_pulados() {
        let text =
            "Resposta do modelo com uma linha comprida para selecionar arrastando. ".repeat(4);
        let items: Vec<Item> = (0..40)
            .map(|_| Item::Assistant { text: text.clone() })
            .collect();
        let visible: Vec<&Item> = items.iter().collect();
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut layout = TranscriptLayout::default();
        let mut area = egui::Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>, area: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // Mesma regra de `conversation_body`.
                let virtualize = !ui
                    .ctx()
                    .plugin::<egui::text_selection::LabelSelectionState>()
                    .lock()
                    .has_selection();
                *area = ui.max_rect();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        column(ui, |ui| {
                            layout.prepare("t", true, ui.available_width());
                            items_ui(
                                ui,
                                &visible,
                                0,
                                &mut layout,
                                virtualize,
                                false,
                                &mut cache,
                                &mut images,
                                None,
                                "t",
                            );
                        });
                    });
            });
            out.textures_delta.clear();
        };
        for _ in 0..4 {
            frame(vec![], &mut area);
        }
        // Começa dentro da coluna, que fica centralizada.
        let start = egui::pos2(
            area.center().x - COLUMN_WIDTH.min(area.width()) / 2.0 + 30.0,
            area.center().y,
        );
        let btn = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            vec![egui::Event::PointerMoved(start), btn(start, true)],
            &mut area,
        );
        for dx in [60.0, 150.0, 200.0] {
            frame(
                vec![egui::Event::PointerMoved(start + egui::vec2(dx, 2.0))],
                &mut area,
            );
        }
        assert!(
            ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection(),
            "a seleção sumiu ao desligar a virtualização"
        );
    }

    /// A miniatura chega depois (decodificada numa thread), mas a bolha já nasce com a altura
    /// final: se crescesse ao chegar, a rolagem pularia.
    #[test]
    fn bolha_com_imagens_nao_muda_de_altura_quando_a_miniatura_chega() {
        use crate::chat::attachment::prepare_color_image;
        let prepared: Vec<_> = [[300, 100], [80, 240], [50, 50]]
            .into_iter()
            .map(|size| {
                let img = egui::ColorImage::new(size, vec![Color32::RED; size[0] * size[1]]);
                prepare_color_image(&img).unwrap()
            })
            .collect();
        let item = Item::User {
            text: "olha".into(),
            images: prepared.iter().map(|p| p.attachment.clone()).collect(),
        };
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut layout = TranscriptLayout::default();
        let mut height = |images: &mut ImageCache| {
            let mut h = 0.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let top = ui.cursor().top();
                item_ui(ui, &item, &mut cache, images, &mut layout, None, "t");
                h = ui.cursor().top() - top;
            });
            out.textures_delta.clear();
            h
        };
        let pending = height(&mut images);
        for p in prepared {
            images.insert_thumb(&ctx, p.attachment.key, p.thumb);
        }
        let ready = height(&mut images);
        assert!(pending > images::BUBBLE_THUMB, "{pending}");
        assert_eq!(pending, ready);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// Mede o custo por quadro de rolar uma conversa longa real (0 tokens; só lê o JSONL).
    /// `PRUMO_BENCH_JSONL` escolhe o arquivo (padrão: o maior em `~/.claude/projects`) e
    /// `PRUMO_BENCH_OLD=1` desliga a virtualização para comparar.
    /// `cargo test --release bench_rolagem -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_rolagem() {
        let path = std::env::var_os("PRUMO_BENCH_JSONL")
            .map(std::path::PathBuf::from)
            .or_else(maior_jsonl)
            .expect("nenhum JSONL do Claude");
        let items = crate::sources::claude_transcript::load(&path, Path::new(".")).unwrap();
        let visible: Vec<&Item> = items.iter().collect();
        let hidden = visible.len().saturating_sub(RECENT_ITEMS);
        let virtualize = std::env::var_os("PRUMO_BENCH_OLD").is_none();
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut layout = TranscriptLayout::default();
        let mut altura = 0.0;
        let mut frame = |dy: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(600.0, 450.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, dy),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                let scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        column(ui, |ui| {
                            layout.prepare("bench", true, ui.available_width());
                            items_ui(
                                ui,
                                &visible,
                                hidden,
                                &mut layout,
                                virtualize,
                                false,
                                &mut cache,
                                &mut images,
                                None,
                                "bench",
                            );
                        });
                    });
                altura = scroll.content_size.y;
            });
            std::hint::black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
        };
        for _ in 0..5 {
            frame(0.0);
        }
        let n = 60;
        let start = std::time::Instant::now();
        for _ in 0..n {
            frame(40.0);
        }
        let per = start.elapsed() / n;
        drop(frame);
        println!(
            "{}: {} itens ({} mostrados), altura {altura:.0}, {per:?} por quadro",
            path.display(),
            items.len(),
            items.len() - hidden
        );
    }

    #[test]
    fn estado_do_botao_ir_para_o_fim_marca_novidades_so_quando_rolado_para_cima() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("teste_jump_state");

        // No fundo, conteúdo inicial (10 itens, 0 streaming) não marca novidade.
        let s = update_jump_state(&ctx, id, 0.0, (10, 0));
        assert!(!s.has_new);

        // Rolou para cima sem conteúdo novo: continua sem novidade.
        let s = update_jump_state(&ctx, id, 300.0, (10, 0));
        assert!(!s.has_new);

        // Chegou streaming enquanto rolado para cima: marca novidade.
        let s = update_jump_state(&ctx, id, 300.0, (10, 25));
        assert!(s.has_new);

        // Chegou novo item: mantém novidade.
        let s = update_jump_state(&ctx, id, 350.0, (11, 0));
        assert!(s.has_new);

        // Voltou para perto do fundo: limpa novidade.
        let s = update_jump_state(&ctx, id, 50.0, (11, 0));
        assert!(!s.has_new);
    }

    #[test]
    fn botao_ir_para_o_fim_renderiza_sem_panico() {
        let ctx = egui::Context::default();
        let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(600.0, 400.0));
        let mut center_x = 0.0;
        let mut height = 0.0;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let resp = jump_to_bottom_button(ui, "conv-1", viewport, true);
                center_x = resp.rect.center().x;
                height = resp.rect.height();
            });
            assert!(!out.shapes.is_empty());
            out.textures_delta.clear();
        }
        assert!(height >= 20.0);
        assert!(
            (center_x - 300.0).abs() < 1.0,
            "esperava centro em 300.0, veio {center_x}"
        );
    }

    fn maior_jsonl() -> Option<std::path::PathBuf> {
        let projects = crate::sources::claude_sessions::claude_dir()?.join("projects");
        std::fs::read_dir(projects)
            .ok()?
            .flatten()
            .filter_map(|d| std::fs::read_dir(d.path()).ok())
            .flatten()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "jsonl"))
            .max_by_key(|f| f.metadata().map(|m| m.len()).unwrap_or(0))
            .map(|f| f.path())
    }
}
