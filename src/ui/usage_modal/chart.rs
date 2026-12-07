//! Gráfico de barras empilhadas por tipo de token, desenhado com o `painter` (sem `egui_plot`).
//! Segue docs/DESIGN.md: a assinatura só aparece na saída; entrada e cache ficam em cinzas.

use chrono::{NaiveDateTime, Timelike};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2,
};

use super::fmt;
use crate::i18n::Language;
use crate::ui::style;
use crate::usage_stats::{Bucket, Granularity};

pub const CACHE_READ: Color32 = Color32::from_rgb(0x34, 0x34, 0x3A);
pub const CACHE_WRITE: Color32 = Color32::from_rgb(0x5A, 0x5A, 0x60);
pub const INPUT: Color32 = style::TEXT_SECONDARY;

const LEFT: f32 = 52.0;
const BOTTOM: f32 = 22.0;
const TOP: f32 = 6.0;
const DIVISIONS: usize = 4;

/// Máximo do eixo (múltiplo de 4 passos "redondos": 1, 2, 2,5 ou 5 × 10ⁿ) e o passo.
pub fn nice_axis(max: f64) -> (f64, f64) {
    if max <= 0.0 {
        return (DIVISIONS as f64, 1.0);
    }
    let raw = max / DIVISIONS as f64;
    let magnitude = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * magnitude)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * magnitude);
    (step * DIVISIONS as f64, step)
}

#[cfg(test)]
fn x_label(start: NaiveDateTime, granularity: Granularity) -> String {
    x_label_for(Language::PtBr, start, granularity)
}

fn x_label_for(lang: Language, start: NaiveDateTime, granularity: Granularity) -> String {
    let date_fmt = lang.t("%d/%m", "%m/%d");
    match granularity {
        Granularity::Day => start.format(date_fmt).to_string(),
        Granularity::Hour if start.hour() == 0 => start.format(date_fmt).to_string(),
        Granularity::Hour => format!("{:02}h", start.hour()),
    }
}

/// De quantas em quantas barras vai um rótulo no eixo X.
fn label_step(count: usize, granularity: Granularity) -> usize {
    match granularity {
        Granularity::Hour => {
            if count <= 24 {
                3
            } else {
                6
            }
        }
        Granularity::Day => count.div_ceil(7).max(1),
    }
}

fn tooltip_title(start: NaiveDateTime, granularity: Granularity, lang: Language) -> String {
    use chrono::Datelike;
    let day = format!(
        "{} {}",
        fmt::weekday_short_for(lang, start.weekday()),
        start.format(lang.t("%d/%m", "%m/%d"))
    );
    match granularity {
        Granularity::Day => day,
        Granularity::Hour => format!("{day}, {:02}h", start.hour()),
    }
}

/// Altura total das barras: tudo, ou sem o cache lido.
fn drawn_total(b: &Bucket, hide_cache_read: bool) -> u64 {
    let t = b.sum.tokens;
    t.total() - if hide_cache_read { t.cache_read } else { 0 }
}

fn segments(b: &Bucket, accent: Color32, lang: Language) -> [(&'static str, Color32, u64); 4] {
    let t = b.sum.tokens;
    [
        (lang.t("Cache lido", "Cache read"), CACHE_READ, t.cache_read),
        (
            lang.t("Cache escrito", "Cache write"),
            CACHE_WRITE,
            t.cache_write,
        ),
        (lang.t("Entrada", "Input"), INPUT, t.input),
        (lang.t("Saída", "Output"), accent, t.output),
    ]
}

/// Desenha as barras; passar o mouse destaca uma coluna e abre o detalhe.
pub fn stacked_bars(
    ui: &mut Ui,
    buckets: &[Bucket],
    granularity: Granularity,
    accent: Color32,
    hide_cache_read: bool,
    height: f32,
    lang: Language,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if !ui.is_rect_visible(rect) || buckets.is_empty() {
        return;
    }
    let painter = ui.painter_at(rect.expand2(vec2(0.0, 2.0)));
    let plot = Rect::from_min_max(
        pos2(rect.left() + LEFT, rect.top() + TOP),
        pos2(rect.right(), rect.bottom() - BOTTOM),
    );
    let max = buckets
        .iter()
        .map(|b| drawn_total(b, hide_cache_read))
        .max()
        .unwrap_or(0);
    let (axis_max, step) = nice_axis(max as f64);

    let mono = FontId::monospace(10.5);
    for i in 0..=DIVISIONS {
        let y = plot.bottom() - plot.height() * i as f32 / DIVISIONS as f32;
        let color = if i == 0 {
            style::BORDER_STRONG
        } else {
            style::BORDER
        };
        painter.hline(plot.x_range(), y, Stroke::new(1.0, color));
        let label = if i == 0 {
            "0".to_string()
        } else {
            fmt::tokens_for(lang, (step * i as f64) as u64)
        };
        painter.text(
            pos2(plot.left() - 8.0, y),
            Align2::RIGHT_CENTER,
            label,
            mono.clone(),
            style::TEXT_MUTED,
        );
    }

    let n = buckets.len();
    let slot = plot.width() / n as f32;
    let bar_w = (slot * 0.68).clamp(2.0, 44.0);
    let hovered = resp
        .hover_pos()
        .filter(|p| p.y >= plot.top() - TOP && p.y <= rect.bottom() && p.x >= plot.left())
        .map(|p| (((p.x - plot.left()) / slot) as usize).min(n - 1));

    for (i, bucket) in buckets.iter().enumerate() {
        let cx = plot.left() + slot * (i as f32 + 0.5);
        if hovered == Some(i) {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(cx - slot / 2.0, plot.top()),
                    pos2(cx + slot / 2.0, plot.bottom()),
                ),
                CornerRadius::same(4),
                Color32::from_white_alpha(9),
            );
        }
        let dim = hovered.is_some_and(|h| h != i);
        let parts = segments(bucket, accent, lang);
        let top_part = parts.iter().rposition(|(_, _, v)| *v > 0);
        let top_part = top_part.filter(|i| !(hide_cache_read && *i == 0));
        let mut y = plot.bottom();
        for (idx, (_, color, value)) in parts.iter().enumerate() {
            if *value == 0 || (hide_cache_read && idx == 0) {
                continue;
            }
            let h = (plot.height() * *value as f32 / axis_max as f32).max(1.0);
            let color = if dim {
                color.gamma_multiply(0.35)
            } else {
                *color
            };
            let radius = if Some(idx) == top_part {
                CornerRadius {
                    nw: 2,
                    ne: 2,
                    sw: 0,
                    se: 0,
                }
            } else {
                CornerRadius::ZERO
            };
            painter.rect_filled(
                Rect::from_min_max(pos2(cx - bar_w / 2.0, y - h), pos2(cx + bar_w / 2.0, y)),
                radius,
                color,
            );
            y -= h;
        }
    }

    let every = label_step(n, granularity);
    for (i, bucket) in buckets.iter().enumerate().filter(|(i, _)| i % every == 0) {
        painter.text(
            pos2(plot.left() + slot * (i as f32 + 0.5), plot.bottom() + 6.0),
            Align2::CENTER_TOP,
            x_label_for(lang, bucket.start, granularity),
            mono.clone(),
            style::TEXT_MUTED,
        );
    }

    if let (Some(i), Some(pointer)) = (hovered, resp.hover_pos()) {
        tooltip(ui, resp.id, pointer, &buckets[i], granularity, accent, lang);
    }
}

fn tooltip(
    ui: &Ui,
    id: egui::Id,
    pointer: egui::Pos2,
    bucket: &Bucket,
    granularity: Granularity,
    accent: Color32,
    lang: Language,
) {
    const WIDTH: f32 = 200.0;
    let screen = ui.ctx().content_rect();
    let mut pos = pointer + Vec2::new(16.0, 12.0);
    if pos.x + WIDTH > screen.right() - 8.0 {
        pos.x = pointer.x - WIDTH - 16.0;
    }
    egui::Area::new(id.with("dica"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            style::popover_frame()
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(11, 9))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - 22.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · {} {}",
                            tooltip_title(bucket.start, granularity, lang),
                            fmt::thousands_for(lang, bucket.sum.responses as u64),
                            lang.t("respostas", "responses"),
                        ))
                        .font(FontId::new(12.0, style::bold_family()))
                        .color(style::TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    let parts = segments(bucket, accent, lang);
                    for (name, color, value) in parts.iter().rev() {
                        tooltip_row(ui, Some(*color), name, &fmt::tokens_for(lang, *value));
                    }
                    ui.add_space(3.0);
                    let line = ui.available_rect_before_wrap();
                    ui.painter().hline(
                        line.x_range(),
                        ui.cursor().top(),
                        Stroke::new(1.0, style::BORDER),
                    );
                    ui.add_space(5.0);
                    tooltip_row(
                        ui,
                        None,
                        "Total",
                        &fmt::tokens_for(lang, bucket.sum.tokens.total()),
                    );
                    if bucket.sum.usd > 0.0 {
                        tooltip_row(
                            ui,
                            None,
                            lang.t("Equivalente em API", "API equivalent"),
                            &crate::ui::widgets::usd(bucket.sum.usd),
                        );
                    }
                });
        });
}

fn tooltip_row(ui: &mut Ui, color: Option<Color32>, name: &str, value: &str) {
    ui.horizontal(|ui| {
        if let Some(color) = color {
            let (sq, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter().rect_filled(sq, CornerRadius::same(2), color);
        }
        ui.label(
            egui::RichText::new(name)
                .size(11.5)
                .color(style::TEXT_SECONDARY),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(value)
                    .font(FontId::monospace(11.5))
                    .color(style::TEXT_PRIMARY),
            );
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eixo_usa_passos_redondos() {
        assert_eq!(nice_axis(0.0), (4.0, 1.0));
        // 13 M / 4 = 3,25 M: o primeiro passo redondo acima é 5 M.
        assert_eq!(nice_axis(13_000_000.0), (20_000_000.0, 5_000_000.0));
        assert_eq!(nice_axis(100.0), (100.0, 25.0));
        assert_eq!(nice_axis(101.0), (200.0, 50.0));
    }

    #[test]
    fn rotulos_do_eixo_x() {
        use chrono::NaiveDate;
        let d = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        assert_eq!(
            x_label(d.and_hms_opt(0, 0, 0).unwrap(), Granularity::Day),
            "20/11"
        );
        assert_eq!(
            x_label(d.and_hms_opt(9, 0, 0).unwrap(), Granularity::Hour),
            "09h"
        );
        assert_eq!(
            x_label(d.and_hms_opt(0, 0, 0).unwrap(), Granularity::Hour),
            "20/11"
        );
        assert_eq!(label_step(30, Granularity::Day), 5);
        assert_eq!(label_step(7, Granularity::Day), 1);
        assert_eq!(label_step(24, Granularity::Hour), 3);
    }
}
