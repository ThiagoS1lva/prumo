//! Renderização dos itens históricos da transcrição (mensagens, ações, ferramentas e diffs).

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use egui_commonmark::CommonMarkCache;

use crate::i18n::{Language, chat as chat_i18n};
use crate::sources::claude_transcript::{DiffKind, DiffLine, Item, Tool};
use crate::ui::images::{self, ImageCache};
use crate::ui::{style, widgets};

use super::ASSISTANT_FG;
use super::layout::TranscriptLayout;

const MAX_DIFF_LINES: usize = 400;

/// "3 comandos, 1 edição, raciocínio": o que um grupo de ações fez, por tipo.
pub(super) fn actions_summary(items: &[&Item], lang: Language) -> String {
    use widgets::ToolIcon;
    let kinds = [
        (
            ToolIcon::Run,
            lang.t("comando", "command"),
            lang.t("comandos", "commands"),
        ),
        (
            ToolIcon::Read,
            lang.t("leitura", "read"),
            lang.t("leituras", "reads"),
        ),
        (
            ToolIcon::Search,
            lang.t("busca", "search"),
            lang.t("buscas", "searches"),
        ),
        (
            ToolIcon::Write,
            lang.t("edição", "edit"),
            lang.t("edições", "edits"),
        ),
        (
            ToolIcon::Other,
            lang.t("outra ação", "other action"),
            lang.t("outras ações", "other actions"),
        ),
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
            lang.t("Raciocínio", "Reasoning").into()
        } else {
            lang.t("raciocínio", "reasoning").into()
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
pub(super) fn actions_ui(
    ui: &mut egui::Ui,
    visible: &[&Item],
    range: std::ops::Range<usize>,
    live: bool,
    cache: &mut CommonMarkCache,
    images: &mut ImageCache,
    layout: &mut TranscriptLayout,
    cwd: Option<&Path>,
    id: &str,
    lang: Language,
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
    append(RichText::new(actions_summary(items, lang)).color(style::TEXT_SECONDARY));
    if failed > 0 {
        append(RichText::new(chat_i18n::failed_count(lang, failed)).color(style::RED));
    }
    if live {
        let current = match last {
            Some(Item::Tool(t)) => truncate_line(&t.summary.replace('`', ""), 80),
            _ => lang.t("Raciocinando…", "Reasoning…").into(),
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
                        item_ui(ui, item, cache, images, layout, cwd, id, lang);
                    });
                }
            })
            .header_response
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        paint_icon_at_header(ui, icon_slot, header.rect, icon, icon_color);
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn item_ui(
    ui: &mut egui::Ui,
    item: &Item,
    cache: &mut egui_commonmark::CommonMarkCache,
    image_cache: &mut ImageCache,
    layout: &mut TranscriptLayout,
    cwd: Option<&Path>,
    id: &str,
    lang: Language,
) {
    match item {
        Item::User { text, images } => {
            let text = crate::orchestration::teams::strip_coordinator_kickoff(text);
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
                        images::bubble_images(ui, images, image_cache, lang);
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
                let header = egui::CollapsingHeader::new(
                    RichText::new(lang.t("Raciocínio", "Reasoning"))
                        .weak()
                        .italics(),
                )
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
        Item::Tool(tool) => tool_ui(ui, tool, image_cache, lang),
        Item::TurnBoundary => {}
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
pub(super) fn summary_job(ui: &egui::Ui, summary: &str, color: Color32) -> egui::text::LayoutJob {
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

fn tool_ui(ui: &mut egui::Ui, tool: &Tool, image_cache: &mut images::ImageCache, lang: Language) {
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
                tool_row(ui, tool, title, failed, ok, image_cache, lang);
            });
    } else {
        tool_row(ui, tool, title, failed, ok, image_cache, lang);
    }
}

fn tool_row(
    ui: &mut egui::Ui,
    tool: &Tool,
    title: egui::text::LayoutJob,
    failed: bool,
    ok: bool,
    image_cache: &mut images::ImageCache,
    lang: Language,
) {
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
                    Some(diff) => diff_ui(ui, diff, lang),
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
                        ui.label(
                            RichText::new(lang.t("Sem resultado.", "No result."))
                                .weak()
                                .small(),
                        );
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
                chat_i18n::format_duration(lang, d),
                egui::FontId::proportional(11.5),
                style::TEXT_MUTED,
            );
        }
        // Prints e imagens retornados pela ferramenta aparecem direto no chat (clicáveis).
        if let Some(result) = &tool.result
            && !result.images.is_empty()
        {
            ui.add_space(6.0);
            images::bubble_images(ui, &result.images, image_cache, lang);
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

/// Texto monoespaçado num quadro com rolagem própria.
pub(super) fn code_block(ui: &mut egui::Ui, id: &str, text: &str) {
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

pub(super) fn diff_ui(ui: &mut egui::Ui, diff: &[DiffLine], lang: Language) {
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
                            RichText::new(chat_i18n::more_diff_lines(
                                lang,
                                diff.len() - MAX_DIFF_LINES,
                            ))
                            .weak()
                            .small(),
                        );
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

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
                images: Vec::new(),
            }),
        }))
    }

    fn thinking() -> Item {
        Item::Thinking {
            text: "pensando".into(),
        }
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
            actions_summary(&visible, Language::PtBr),
            "2 comandos, 1 leitura, 1 edição, raciocínio"
        );
        let only_thinking = [thinking(), thinking()];
        let visible: Vec<&Item> = only_thinking.iter().collect();
        assert_eq!(actions_summary(&visible, Language::PtBr), "Raciocínio");
    }

    #[test]
    fn formata_duracao() {
        use std::time::Duration;
        assert_eq!(
            chat_i18n::format_duration(Language::PtBr, Duration::from_millis(20)),
            "< 0,1 s"
        );
        assert_eq!(
            chat_i18n::format_duration(Language::PtBr, Duration::from_millis(400)),
            "0,4 s"
        );
        assert_eq!(
            chat_i18n::format_duration(Language::PtBr, Duration::from_millis(12_200)),
            "12 s"
        );
        assert_eq!(
            chat_i18n::format_duration(Language::PtBr, Duration::from_secs(185)),
            "3 min"
        );
        assert_eq!(
            chat_i18n::format_duration(Language::PtBr, Duration::from_secs(3900)),
            "1 h 5 min"
        );
    }

    #[test]
    fn corta_linha_longa_ou_com_quebra() {
        assert_eq!(truncate_line("Rodou ls", 80), "Rodou ls");
        assert_eq!(truncate_line("abcdef", 3), "abc…");
        assert_eq!(truncate_line("linha 1\nlinha 2", 80), "linha 1…");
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
                item_ui(
                    ui,
                    &item,
                    &mut cache,
                    images,
                    &mut layout,
                    None,
                    "t",
                    Language::PtBr,
                );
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
