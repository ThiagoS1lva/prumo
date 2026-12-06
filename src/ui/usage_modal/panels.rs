//! Painéis abaixo do gráfico: mapa de calor, quebra por dimensão e ranking de conversas.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};

use super::{card, fmt, seg_group};
use crate::model::Thread;
use crate::projects;
use crate::ui::style;
use crate::ui::widgets;
use crate::usage_stats::{Dimension, Heatmap, SessionRank, Sum};

const WEEKDAYS: [&str; 7] = ["Seg", "Ter", "Qua", "Qui", "Sex", "Sáb", "Dom"];
const LABEL_W: f32 = 30.0;

fn card_title(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::new(13.0, style::bold_family()))
            .color(style::TEXT_PRIMARY),
    );
}

/// Mapa de calor hora do dia × dia da semana; a intensidade é a assinatura sobre `BG_ACTIVE`.
pub fn heatmap_card(ui: &mut Ui, heat: &Heatmap, days: i64, accent: Color32) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            card_title(ui, "Quando você mais usa");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("hora × dia da semana, últimos {days} dias"))
                        .size(11.5)
                        .color(style::TEXT_MUTED),
                );
            });
        });
        ui.add_space(12.0);
        if heat.max == 0 {
            empty(ui, 150.0);
            return;
        }
        let width = ui.available_width();
        let cell_w = (width - LABEL_W) / 24.0;
        let cell_h = (cell_w * 0.8).clamp(10.0, 20.0);
        let gap = 2.0;
        let (rect, resp) =
            ui.allocate_exact_size(vec2(width, 16.0 + 7.0 * cell_h + 6.0 * gap), Sense::hover());
        let painter = ui.painter_at(rect);
        let origin = pos2(rect.left() + LABEL_W, rect.top() + 16.0);
        let font = FontId::monospace(10.0);
        for h in (0..24).step_by(3) {
            painter.text(
                pos2(origin.x + cell_w * (h as f32 + 0.5), rect.top()),
                Align2::CENTER_TOP,
                h.to_string(),
                font.clone(),
                style::TEXT_MUTED,
            );
        }
        let cell_rect = |d: usize, h: usize| {
            Rect::from_min_size(
                pos2(
                    origin.x + cell_w * h as f32,
                    origin.y + (cell_h + gap) * d as f32,
                ),
                vec2(cell_w - gap, cell_h),
            )
        };
        for (d, name) in WEEKDAYS.iter().enumerate() {
            painter.text(
                pos2(
                    rect.left(),
                    origin.y + (cell_h + gap) * d as f32 + cell_h / 2.0,
                ),
                Align2::LEFT_CENTER,
                *name,
                font.clone(),
                style::TEXT_MUTED,
            );
            for h in 0..24 {
                let v = heat.cells[d][h] as f32 / heat.max as f32;
                let color = if heat.cells[d][h] == 0 {
                    style::BG_ACTIVE
                } else {
                    style::lerp_color(style::BG_ACTIVE, accent, 0.2 + 0.8 * v.sqrt())
                };
                painter.rect_filled(cell_rect(d, h), CornerRadius::same(3), color);
            }
        }
        let hovered = resp.hover_pos().and_then(|p| {
            (0..7)
                .flat_map(|d| (0..24).map(move |h| (d, h)))
                .find(|&(d, h)| cell_rect(d, h).expand(gap / 2.0).contains(p))
        });
        if let Some((d, h)) = hovered {
            painter.rect_stroke(
                cell_rect(d, h),
                CornerRadius::same(3),
                Stroke::new(1.5, style::TEXT_PRIMARY),
                egui::StrokeKind::Outside,
            );
            let text = format!(
                "{}, {h:02}h: {}",
                WEEKDAYS[d],
                fmt::tokens(heat.cells[d][h])
            );
            resp.on_hover_text(text);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new("menos").size(11.0).color(style::TEXT_MUTED));
            let (bar, _) = ui.allocate_exact_size(vec2(110.0, 6.0), Sense::hover());
            for i in 0..22 {
                let seg = Rect::from_min_size(
                    pos2(bar.left() + i as f32 * 5.0, bar.top()),
                    vec2(5.0, 6.0),
                );
                let t = i as f32 / 21.0;
                ui.painter().rect_filled(
                    seg,
                    CornerRadius::ZERO,
                    style::lerp_color(style::BG_ACTIVE, accent, 0.2 + 0.8 * t.sqrt()),
                );
            }
            ui.label(RichText::new("mais").size(11.0).color(style::TEXT_MUTED));
        });
    });
}

fn empty(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Sem uso neste período.",
        FontId::proportional(12.5),
        style::TEXT_MUTED,
    );
}

/// Nome de um grupo da quebra: pasta do projeto (só o nome) ou o próprio rótulo.
fn group_label(dimension: Dimension, key: &str) -> String {
    match dimension {
        Dimension::Project if key.is_empty() => "(sem projeto)".into(),
        Dimension::Project => projects::project_name(std::path::Path::new(key)),
        _ => key.to_string(),
    }
}

/// "Onde foi o gasto": barras de participação por projeto, modelo ou agente.
pub fn breakdown_card(ui: &mut Ui, tab: &mut Dimension, groups: &[(String, Sum)]) {
    const SHOWN: usize = 6;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            card_title(ui, "Onde foi o gasto");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                seg_group(ui, |ui| {
                    for (d, label) in [
                        (Dimension::Provider, "Agente"),
                        (Dimension::Model, "Modelo"),
                        (Dimension::Project, "Projeto"),
                    ] {
                        if style::segment(ui, label, *tab == d).clicked() {
                            *tab = d;
                        }
                    }
                });
            });
        });
        ui.add_space(12.0);
        if groups.is_empty() {
            empty(ui, 110.0);
            return;
        }
        let max = groups[0].1.tokens.total().max(1);
        let shown = groups.len().min(SHOWN);
        for (key, sum) in &groups[..shown] {
            share_row(
                ui,
                &group_label(*tab, key),
                &fmt::tokens(sum.tokens.total()),
                sum.tokens.total() as f32 / max as f32,
            );
        }
        if groups.len() > shown {
            let rest: u64 = groups[shown..].iter().map(|(_, s)| s.tokens.total()).sum();
            share_row(
                ui,
                &format!("Outros ({})", groups.len() - shown),
                &fmt::tokens(rest),
                rest as f32 / max as f32,
            );
        }
    });
}

fn share_row(ui: &mut Ui, label: &str, value: &str, fraction: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 31.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let value_galley = painter.layout_no_wrap(
        value.to_string(),
        FontId::monospace(11.5),
        style::TEXT_SECONDARY,
    );
    let name = widgets::truncated_galley(
        ui,
        label,
        FontId::proportional(12.5),
        style::TEXT_PRIMARY,
        width - value_galley.size().x - 12.0,
    );
    painter.galley(rect.left_top(), name, style::TEXT_PRIMARY);
    painter.galley(
        pos2(rect.right() - value_galley.size().x, rect.top() + 1.0),
        value_galley,
        style::TEXT_SECONDARY,
    );
    let track = Rect::from_min_size(pos2(rect.left(), rect.top() + 21.0), vec2(width, 6.0));
    painter.rect_filled(track, CornerRadius::same(3), style::BG_ACTIVE);
    let mut fill = track;
    fill.set_right(track.left() + track.width() * fraction.clamp(0.0, 1.0));
    painter.rect_filled(fill, CornerRadius::same(3), style::TEXT_SECONDARY);
}

fn thread_title(threads: &[Thread], rank: &SessionRank) -> String {
    threads
        .iter()
        .find(|t| t.provider == rank.provider && *t.id == *rank.session)
        .map(|t| t.title.clone())
        .unwrap_or_else(|| {
            let short: String = rank.session.chars().take(8).collect();
            format!("Conversa {short}")
        })
}

/// Conversas que mais consumiram tokens no período.
pub fn ranking_card(ui: &mut Ui, ranking: &[SessionRank], threads: &[Thread]) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            card_title(ui, "Conversas que mais consumiram");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("no período")
                        .size(11.5)
                        .color(style::TEXT_MUTED),
                );
            });
        });
        ui.add_space(8.0);
        if ranking.is_empty() {
            empty(ui, 70.0);
            return;
        }
        let width = ui.available_width();
        let (cols, widths) = columns(width);
        header_row(ui, width, &cols, &widths);
        for rank in ranking {
            rank_row(
                ui,
                rank,
                &thread_title(threads, rank),
                width,
                &cols,
                &widths,
            );
        }
    });
}

/// Colunas numéricas (da direita para a esquerda) e a largura de cada uma.
fn columns(width: f32) -> ([f32; 3], [f32; 3]) {
    let widths = [84.0, 84.0, 96.0]; // US$, respostas, tokens
    let usd = width;
    let resp = usd - widths[0];
    let tokens = resp - widths[1];
    ([usd, resp, tokens], widths)
}

fn header_row(ui: &mut Ui, width: f32, cols: &[f32; 3], _widths: &[f32; 3]) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let p = ui.painter_at(rect);
    let font = FontId::proportional(11.5);
    p.text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        "Conversa",
        font.clone(),
        style::TEXT_MUTED,
    );
    for (x, text) in cols.iter().zip(["US$", "Respostas", "Tokens"]) {
        p.text(
            pos2(rect.left() + x - 4.0, rect.center().y),
            Align2::RIGHT_CENTER,
            text,
            font.clone(),
            style::TEXT_MUTED,
        );
    }
}

fn rank_row(
    ui: &mut Ui,
    rank: &SessionRank,
    title: &str,
    width: f32,
    cols: &[f32; 3],
    widths: &[f32; 3],
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, style::BORDER));
    if resp.hovered() {
        p.rect_filled(
            rect.shrink2(vec2(0.0, 1.0)),
            CornerRadius::same(6),
            style::BG_HOVER,
        );
    }
    let text_w = width - widths.iter().sum::<f32>() - 12.0;
    let name = widgets::truncated_galley(
        ui,
        title,
        FontId::proportional(13.0),
        style::TEXT_PRIMARY,
        text_w,
    );
    p.galley(
        pos2(rect.left() + 2.0, rect.top() + 7.0),
        name,
        style::TEXT_PRIMARY,
    );
    let project = projects::project_name(std::path::Path::new(&*rank.project));
    let sub = format!("{} · {} · {}", rank.provider.label(), project, rank.model);
    let sub = widgets::truncated_galley(
        ui,
        &sub,
        FontId::proportional(11.0),
        style::TEXT_MUTED,
        text_w,
    );
    p.galley(
        pos2(rect.left() + 2.0, rect.top() + 26.0),
        sub,
        style::TEXT_MUTED,
    );
    let mono = FontId::monospace(12.0);
    let values = [
        if rank.sum.usd > 0.0 {
            format!("{:.2}", rank.sum.usd).replace('.', ",")
        } else {
            "—".to_string()
        },
        fmt::thousands(rank.sum.responses as u64),
        fmt::tokens(rank.sum.tokens.total()),
    ];
    for (x, text) in cols.iter().zip(values) {
        p.text(
            pos2(rect.left() + x - 4.0, rect.center().y),
            Align2::RIGHT_CENTER,
            text,
            mono.clone(),
            style::TEXT_SECONDARY,
        );
    }
}
