//! Painel principal de uma conversa do Claude: cabeçalho compacto, transcrição e, embaixo, o
//! compositor do chat. Sem chat aberto, a transcrição vem do JSONL; com chat, da sessão ao vivo.

mod empty_state;
mod items;
mod jump_bottom;
mod layout;
mod live;
mod markdown;
mod quote;
mod reply_copy;
#[cfg(test)]
mod reply_copy_tests;
mod request_card;
mod request_form;
pub(crate) mod request_keys;
mod tasks_strip;

use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};

use crate::app::panes::Pane;
use crate::app::{Action, PrumoApp};
use crate::config::ToolNoise;
use crate::i18n::{Language, chat as chat_i18n};
use crate::model::{Provider, Thread};
use crate::projects::project_name;
use crate::sources::claude_transcript::Item;
use crate::time_fmt;
use crate::ui::{style, widgets};

use empty_state::empty_new_chat;
use jump_bottom::{
    JUMP_BOTTOM_THRESHOLD, ScrollJumpState, jump_to_bottom_button, update_jump_state,
};
pub use layout::TranscriptLayout;
use layout::items_ui;
use live::live_ui;
pub(crate) use markdown::preserve_chat_line_breaks;
use reply_copy::CopyReply;

/// Mensagens mostradas antes de "Mostrar anteriores", para conversas longas não pesarem.
const RECENT_ITEMS: usize = 150;
/// Largura máxima da coluna de leitura.
const COLUMN_WIDTH: f32 = 740.0;

const ASSISTANT_FG: Color32 = Color32::from_gray(232);

impl PrumoApp {
    pub(crate) fn conversation(&mut self, ui: &mut egui::Ui, id: &str, thread: Option<&Thread>) {
        let area = ui.max_rect();
        let read_only = self.opencode_executable.is_none()
            && thread.is_some_and(|t| t.provider == Provider::Opencode)
            && !self.chats.contains_key(id);
        if !read_only {
            self.drop_target(ui.ctx(), id, area);
        }
        self.conversation_header(ui, id, thread);
        if let Some((path, label)) = self.worktree_label(id) {
            let context = format!("{label} · {}", path.display());
            ui.add(egui::Label::new(egui::RichText::new(&context).monospace().small()).truncate())
                .on_hover_text(&context);
        }
        ui.separator();

        egui::Panel::bottom(("compositor", id))
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show(ui, |ui| {
                column(ui, |ui| {
                    if let Some(tasks) = self.chats.get(id).map(|c| c.tasks.clone()) {
                        tasks_strip::tasks_strip(
                            ui,
                            id,
                            &tasks,
                            &mut self.actions,
                            self.config.language,
                        );
                    }
                    // Sem compositor não há como armar nem iniciar: a faixa só confundiria.
                    if !read_only && self.worktree_available(id) {
                        self.orchestration_strip(ui, id);
                    }
                    if read_only {
                        ui.weak(chat_i18n::opencode_read_only(self.config.language));
                    } else if self.worktree_available(id) {
                        self.composer(ui, id);
                    } else {
                        let lang = self.config.language;
                        ui.weak(lang.t(
                            "Restaure a pasta para enviar mensagens.",
                            "Restore the folder to send messages.",
                        ));
                    }
                })
            });

        egui::CentralPanel::no_frame().show(ui, |ui| self.conversation_body(ui, id, thread));
    }

    /// Arquivos arrastados sobre a janela: realce da conversa e, ao soltar, anexa ao compositor.
    fn drop_target(&mut self, ctx: &egui::Context, id: &str, area: egui::Rect) {
        // Com vários painéis, os arquivos vão só para o painel sob o ponteiro.
        let over_here = self.workspace.pane_count() == 1
            || ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| area.contains(p)));
        let (hovering, dropped) = ctx.input(|i| {
            (
                over_here && !i.raw.hovered_files.is_empty(),
                if over_here {
                    i.raw
                        .dropped_files
                        .iter()
                        .map(|f| f.path().to_path_buf())
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                },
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
        let lang = self.config.language;
        let text = if self.chats.get(id).is_none_or(|c| c.supports_images()) {
            lang.t("Solte os arquivos para anexar", "Drop files to attach")
        } else {
            lang.t(
                "Solte os arquivos para anexar (imagens não são aceitas por este modelo)",
                "Drop files to attach (images are not supported by this model)",
            )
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
        self.workspace.focused_mut().transcript_rect = Some(ui.max_rect());
        let lang = self.config.language;
        let show_thinking = self.config.show_thinking;
        let tool_noise = self.config.tool_noise;
        let start = self.new_chat_start(id);
        if let Some(project) = self.worktree_draft_project(id)
            && ui
                .button(lang.t("Pasta de trabalho…", "Working folder…"))
                .clicked()
        {
            self.actions
                .push(Action::Worktrees(project, Some(id.to_owned())));
        }
        let Self {
            chats,
            workspace,
            markdown,
            actions,
            images,
            ..
        } = self;
        let Pane {
            transcript,
            layout: transcript_layout,
            ..
        } = workspace.focused_mut();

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
                    centered_loading(ui, lang);
                    return;
                }
                None
            }
            (None, Some(thread)) => {
                let Some(t) = transcript.as_mut() else {
                    return;
                };
                t.refresh(thread, ui.ctx(), lang);
                match &t.items {
                    None => {
                        centered_loading(ui, lang);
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
                    let reply_in_progress = chat
                        .as_deref()
                        .is_some_and(|c| c.running && c.pending_send.is_none());
                    let visible =
                        filter_visible_items(items, show_thinking, tool_noise, reply_in_progress);
                    let hidden = if show_all {
                        0
                    } else {
                        visible.items.len().saturating_sub(RECENT_ITEMS)
                    };

                    ui.add_space(8.0);
                    if visible.items.is_empty()
                        && chat
                            .as_ref()
                            .is_none_or(|c| !c.running && c.pending_send.is_none())
                    {
                        if let Some(chat) = chat.as_deref()
                            && chat.is_new
                        {
                            empty_new_chat(
                                ui,
                                id,
                                chat,
                                start.as_ref(),
                                self.opencode_executable.is_some(),
                                actions,
                                lang,
                            );
                        } else {
                            ui.add_space(32.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(lang.t(
                                        "Escreva abaixo para começar a conversa.",
                                        "Type below to start the conversation.",
                                    ))
                                    .color(style::TEXT_MUTED),
                                );
                            });
                        }
                    }
                    if hidden > 0
                        && style::ghost_button_small(ui, &chat_i18n::show_earlier(lang, hidden))
                            .clicked()
                    {
                        want_all = true;
                    }
                    // Arrastar um divisor muda a largura a cada quadro: veja `prepare`.
                    let resizing = ui.ctx().dragged_id().is_some();
                    transcript_layout.prepare(
                        id,
                        show_thinking,
                        tool_noise,
                        ui.available_width(),
                        resizing,
                    );
                    // Agente agindo agora (rodando e sem texto chegando): o último grupo de
                    // ações mostra no cabeçalho o que está em andamento.
                    let live = loaded.is_none()
                        && chat.as_deref().is_some_and(|c| {
                            c.running && c.streaming.as_deref().is_none_or(str::is_empty)
                        });
                    items_ui(
                        ui,
                        &visible.items,
                        &visible.replies,
                        hidden,
                        transcript_layout,
                        virtualize,
                        live,
                        markdown,
                        images,
                        cwd.as_deref(),
                        id,
                        lang,
                    );
                    if let Some(chat) = chat {
                        if show_thinking
                            && tool_noise != ToolNoise::Zen
                            && let Some(thought) = chat.streaming_thought()
                        {
                            ui.weak(thought);
                        }
                        live_ui(ui, id, chat, markdown, actions, cwd.as_deref(), lang);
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
            && jump_to_bottom_button(ui, id, scroll_out.inner_rect, jump_state.has_new, lang)
                .clicked()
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
        let lang = self.config.language;
        let provider = thread
            .map(|t| t.provider)
            .or_else(|| self.chats.get(id).map(|c| c.provider))
            .unwrap_or(Provider::Claude);
        let cwd = thread
            .map(|t| t.cwd.clone())
            .or_else(|| self.chats.get(id).map(|c| c.cwd.clone()))
            .unwrap_or_default();
        let title = thread
            .map(|t| t.title.clone())
            .or_else(|| self.live_chat_title(id))
            .unwrap_or_else(|| lang.t("Nova conversa", "New conversation").to_string());
        let key = format!("{}:{id}", provider.slug());
        let pinned = self.config.pinned.contains(&key);
        let archived = self.config.archived.contains(&key);
        // Sem painel lateral, os botões do painel ficam nesta linha, à direita do título.
        let toolbar = self.toolbar_in_header();
        ui.add_space(if toolbar { 4.0 } else { 6.0 });
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(widgets::logo(provider))
                    .fit_to_exact_size(egui::Vec2::splat(18.0)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toolbar {
                    ui.add_space(6.0);
                    let buttons =
                        crate::ui::rail::toolbar_buttons(self.config.orchestration_enabled);
                    let size = egui::vec2(crate::ui::rail::toolbar_width(buttons), 28.0);
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, layout, |ui| {
                        self.side_pane_toolbar(ui, 0.0, true);
                    });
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
        let stats = chat.and_then(|c| c.live_stats());
        if let Some(tokens) = stats.and_then(|s| s.tokens) {
            parts.push(chat_i18n::turn_tokens(lang, tokens));
        }
        if let Some(cost) = stats
            .and_then(|s| s.cost_usd)
            .or_else(|| thread.and_then(|t| t.cost_usd))
        {
            parts.push(widgets::usd(cost));
        }
        if let Some(thread) = thread {
            parts.push(time_fmt::full_local_for(lang, thread.last_activity));
        }
        let loading = chat.is_none()
            && self
                .workspace
                .focused()
                .transcript
                .as_ref()
                .is_some_and(|t| t.loading);
        // Subtítulo à esquerda; Fixar e Arquivar na mesma reta, à direita.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if thread.is_some() {
                    if style::ghost_button(
                        ui,
                        RichText::new(if archived {
                            lang.t("Desarquivar", "Unarchive")
                        } else {
                            lang.t("Arquivar", "Archive")
                        })
                        .size(12.5)
                        .color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        self.actions.push(Action::ToggleArchive(key.clone()));
                    }
                    if style::ghost_button(
                        ui,
                        RichText::new(if pinned {
                            lang.t("Desafixar", "Unpin")
                        } else {
                            lang.t("Fixar", "Pin")
                        })
                        .size(12.5)
                        .color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        self.actions.push(Action::TogglePin(key.clone()));
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(parts.join("  ·  ")).weak().small())
                            .truncate(),
                    )
                    .on_hover_text(format!(
                        "{}: {}\nID: {id}{}",
                        lang.t("Pasta", "Folder"),
                        cwd.display(),
                        thread
                            .and_then(|t| t.created_at)
                            .map(|c| format!(
                                "\n{} {}",
                                lang.t("Criada em", "Created on"),
                                time_fmt::full_local_for(lang, c)
                            ))
                            .unwrap_or_default()
                    ));
                    if loading {
                        ui.spinner();
                    }
                });
            });
        });
    }
}

fn centered_loading(ui: &mut egui::Ui, lang: Language) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(20.0));
            ui.add_space(6.0);
            ui.label(
                RichText::new(lang.t("Lendo a conversa…", "Loading conversation…"))
                    .color(style::TEXT_SECONDARY),
            );
        });
    });
}

#[derive(Default)]
struct VisibleTranscript<'a> {
    items: Vec<&'a Item>,
    replies: Vec<CopyReply<'a>>,
}

/// Filtra a exibição e liga o último texto visível de cada turno ao trecho original.
fn filter_visible_items(
    items: &[Item],
    show_thinking: bool,
    tool_noise: ToolNoise,
    reply_in_progress: bool,
) -> VisibleTranscript<'_> {
    let mut visible = VisibleTranscript::default();
    let mut turn_start = 0;
    let explicit_turns = matches!(items.first(), Some(Item::TurnBoundary));
    let starts_turn = |item: &Item| {
        matches!(item, Item::TurnBoundary) || (!explicit_turns && matches!(item, Item::User { .. }))
    };
    // O separador fica no fim do trecho anterior e encerra o turno mesmo com outro em andamento.
    for turn in items.split_inclusive(starts_turn) {
        let last_text = turn
            .iter()
            .rposition(|item| matches!(item, Item::Assistant { text } if !text.trim().is_empty()));
        let finished = !reply_in_progress || turn.last().is_some_and(starts_turn);
        for (index, item) in turn.iter().enumerate() {
            let last = Some(index) == last_text;
            let show = match item {
                Item::User { .. } | Item::Notice { .. } => true,
                Item::Assistant { .. } => tool_noise != ToolNoise::Zen || last,
                Item::Thinking { .. } => show_thinking && tool_noise != ToolNoise::Zen,
                Item::Tool(tool) => match tool_noise {
                    ToolNoise::ShowAll => true,
                    ToolNoise::HideSuccessful => tool.result.as_ref().is_none_or(|r| r.is_error),
                    ToolNoise::HideAll | ToolNoise::Zen => false,
                },
                Item::TurnBoundary => false,
            };
            if last && finished {
                visible.replies.push(CopyReply {
                    visible_index: visible.items.len(),
                    turn_start,
                    items: &turn[..=index],
                });
            }
            if show {
                visible.items.push(item);
            }
        }
        turn_start += turn.len();
    }
    visible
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

#[cfg(test)]
mod noise_tests {
    use super::*;
    use crate::sources::claude_transcript::{Tool, ToolResult};

    fn tool(name: &str, result: Option<bool>) -> Item {
        Item::Tool(Box::new(Tool {
            id: name.into(),
            name: name.into(),
            summary: name.into(),
            input: String::new(),
            diff: None,
            result: result.map(|is_error| ToolResult {
                text: String::new(),
                is_error,
                images: Vec::new(),
            }),
            duration: None,
        }))
    }

    #[test]
    fn filtra_niveis_de_ruido_de_ferramentas() {
        let items = vec![
            Item::User {
                text: "oi".into(),
                images: Vec::new(),
            },
            Item::Thinking {
                text: "pensando".into(),
            },
            Item::Assistant {
                text: "vou checar".into(),
            },
            tool("ok", Some(false)),
            tool("falhou", Some(true)),
            tool("rodando", None),
            Item::Assistant {
                text: "pronto".into(),
            },
            Item::Notice {
                text: "aviso".into(),
                detail: None,
            },
        ];

        assert_eq!(
            filter_visible_items(&items, true, ToolNoise::ShowAll, false)
                .items
                .len(),
            8
        );

        let hide_ok = filter_visible_items(&items, true, ToolNoise::HideSuccessful, false).items;
        assert_eq!(hide_ok.len(), 7);
        assert!(
            !hide_ok
                .iter()
                .any(|i| matches!(i, Item::Tool(t) if t.name == "ok"))
        );
        assert!(
            hide_ok
                .iter()
                .any(|i| matches!(i, Item::Tool(t) if t.name == "falhou"))
        );
        assert!(
            hide_ok
                .iter()
                .any(|i| matches!(i, Item::Tool(t) if t.name == "rodando"))
        );

        let hide_all = filter_visible_items(&items, true, ToolNoise::HideAll, false).items;
        assert_eq!(hide_all.len(), 5);
        assert!(!hide_all.iter().any(|i| matches!(i, Item::Tool(_))));

        let zen = filter_visible_items(&items, true, ToolNoise::Zen, false).items;
        assert_eq!(zen.len(), 3);
        assert!(matches!(zen[0], Item::User { .. }));
        assert!(matches!(zen[1], Item::Assistant { text } if text == "pronto"));
        assert!(matches!(zen[2], Item::Notice { .. }));
    }
}
