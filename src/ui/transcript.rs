//! Painel principal de uma conversa do Claude: cabeçalho compacto e a transcrição.

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::CommonMarkViewer;

use crate::app::{Action, PrumoApp};
use crate::model::Thread;
use crate::projects::project_name;
use crate::sources::claude_transcript::{DiffKind, DiffLine, Item, Tool};
use crate::time_fmt;
use crate::ui::{style, widgets};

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
    pub(crate) fn conversation(&mut self, ui: &mut egui::Ui, thread: &Thread) {
        self.conversation_header(ui, thread);
        ui.separator();

        let Some(transcript) = &mut self.transcript else {
            return;
        };
        transcript.refresh(thread, ui.ctx());
        let items = match &transcript.items {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Lendo a conversa…").weak());
                });
                return;
            }
            Some(Err(e)) => {
                ui.colored_label(style::RED, e);
                return;
            }
            Some(Ok(items)) => items.clone(),
        };
        if items.is_empty() {
            ui.label(RichText::new("Conversa sem mensagens.").weak());
            return;
        }

        let show_thinking = self.config.show_thinking;
        let visible: Vec<&Item> = items
            .iter()
            .filter(|i| show_thinking || !matches!(i, Item::Thinking { .. }))
            .collect();
        let hidden = if transcript.show_all {
            0
        } else {
            visible.len().saturating_sub(RECENT_ITEMS)
        };
        let mut show_all = false;
        let cache = &mut self.markdown;
        egui::ScrollArea::vertical()
            .id_salt(("transcricao", &thread.id))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(8.0);
                    if hidden > 0 && ui.button(format!("Mostrar {hidden} anteriores")).clicked() {
                        show_all = true;
                    }
                    for (i, item) in visible.iter().copied().enumerate().skip(hidden) {
                        // Ferramentas e raciocínio seguidos ficam juntos; o resto respira.
                        let compact = matches!(item, Item::Tool(_) | Item::Thinking { .. });
                        let prev_compact = i > 0
                            && matches!(visible[i - 1], Item::Tool(_) | Item::Thinking { .. });
                        if !(compact && prev_compact) {
                            ui.add_space(8.0);
                        }
                        ui.push_id(i, |ui| item_ui(ui, item, cache));
                    }
                    ui.add_space(16.0);
                });
            });
        if show_all && let Some(t) = &mut self.transcript {
            t.show_all = true;
        }
    }

    fn conversation_header(&mut self, ui: &mut egui::Ui, thread: &Thread) {
        let key = thread.key();
        let pinned = self.config.pinned.contains(&key);
        let archived = self.config.archived.contains(&key);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(widgets::logo(thread.provider))
                    .fit_to_exact_size(egui::Vec2::splat(18.0)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(if archived { "Desarquivar" } else { "Arquivar" })
                    .clicked()
                {
                    self.actions.push(Action::ToggleArchive(key.clone()));
                }
                if ui
                    .button(if pinned { "Desafixar" } else { "Fixar" })
                    .clicked()
                {
                    self.actions.push(Action::TogglePin(key.clone()));
                }
                if ui
                    .button("Continuar no terminal")
                    .on_hover_text(format!("claude --resume {}", thread.id))
                    .clicked()
                {
                    self.actions.push(Action::Resume(thread.clone()));
                }
                // O título ocupa o que sobra, alinhado à esquerda.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&thread.title).strong().size(15.0))
                            .truncate(),
                    );
                });
            });
        });

        let project = self
            .views
            .iter()
            .find(|v| v.threads.iter().any(|t| t.id == thread.id))
            .map(|v| v.name.clone())
            .unwrap_or_else(|| project_name(&thread.cwd));
        let mut parts = vec![project];
        if let Some(model) = &thread.model {
            parts.push(model.clone());
        }
        if let Some(cost) = thread.cost_usd {
            parts.push(widgets::usd(cost));
        }
        parts.push(time_fmt::full_local(thread.last_activity));
        let loading = self.transcript.as_ref().is_some_and(|t| t.loading);
        ui.horizontal(|ui| {
            ui.label(RichText::new(parts.join("  ·  ")).weak().small())
                .on_hover_text(format!(
                    "Pasta: {}\nID: {}{}",
                    thread.cwd.display(),
                    thread.id,
                    thread
                        .created_at
                        .map(|c| format!("\nCriada em {}", time_fmt::full_local(c)))
                        .unwrap_or_default()
                ));
            if loading {
                ui.spinner();
            }
        });
    }
}

/// Coluna central de leitura, com no máximo `COLUMN_WIDTH`.
fn column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    let col = width.min(COLUMN_WIDTH);
    ui.horizontal(|ui| {
        ui.add_space(((width - col) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_width(col);
            add(ui);
        });
    });
}

fn item_ui(ui: &mut egui::Ui, item: &Item, cache: &mut egui_commonmark::CommonMarkCache) {
    match item {
        Item::User { text, images } => {
            egui::Frame::new()
                .fill(ui.visuals().widgets.inactive.weak_bg_fill)
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if !text.is_empty() {
                        ui.add(egui::Label::new(text).wrap().selectable(true));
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
            CommonMarkViewer::new().show(ui, cache, text);
        }
        Item::Thinking { text } => {
            egui::CollapsingHeader::new(RichText::new("Raciocínio").weak().italics())
                .id_salt("raciocinio")
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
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
    let mut title = RichText::new(tool.summary.replace('`', ""));
    title = if failed {
        title.color(style::RED)
    } else {
        title.weak()
    };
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
        .on_hover_text(&tool.name);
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
