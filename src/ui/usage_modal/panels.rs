//! Painéis abaixo do gráfico: mapa de calor, quebra por dimensão e ranking de conversas.

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};

use super::snapshot::QuotaProjection;
use super::{card, fmt, seg_group};
use crate::model::Thread;
use crate::pace::Projection;
use crate::projects;
use crate::time_fmt;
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

/// Um trecho de frase; o que está em destaque sai em negrito.
type Piece = (String, bool);

fn plain(text: &str) -> Piece {
    (text.to_string(), false)
}

fn strong(text: impl Into<String>) -> Piece {
    (text.into(), true)
}

/// Frase da projeção: quando a cota acaba (ou com quanto chega ao reset) e o dia mais pesado.
fn describe<Tz: TimeZone>(
    p: &Projection,
    busiest: Option<(NaiveDate, f64)>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<Piece> {
    let mut out = if p.exhausted {
        vec![
            plain("A cota desta janela já acabou; reseta em "),
            strong(time_fmt::until(p.resets_at, now)),
            plain("."),
        ]
    } else if let Some(at) = p.exhausts_at {
        let local = at.with_timezone(tz).naive_local();
        vec![
            plain("No ritmo médio desta janela a cota acaba "),
            strong(format!(
                "{} {}",
                fmt::weekday_short(local.weekday()),
                local.format("%H:%M")
            )),
            plain(", cerca de "),
            strong(time_fmt::until(p.resets_at, at)),
            plain(" antes de resetar."),
        ]
    } else {
        vec![
            plain("No ritmo médio desta janela você chega ao reset com cerca de "),
            strong(format!("{:.0}%", p.at_reset_percent)),
            plain(" usado."),
        ]
    };
    if let Some((day, share)) = busiest {
        out.push(plain(" "));
        out.push(strong(fmt::weekday_short(day.weekday())));
        out.push(plain(&format!(
            " foi o dia mais pesado ({share:.0}% dos tokens da janela)."
        )));
    }
    out
}

fn rich_label(ui: &mut Ui, pieces: &[Piece]) {
    use egui::text::{LayoutJob, TextFormat};
    let mut job = LayoutJob::default();
    for (text, bold) in pieces {
        let (font, color) = if *bold {
            (FontId::new(12.5, style::bold_family()), style::TEXT_PRIMARY)
        } else {
            (FontId::proportional(12.5), style::TEXT_SECONDARY)
        };
        job.append(text, 0.0, TextFormat::simple(font, color));
    }
    ui.add(egui::Label::new(job).wrap());
}

/// Projeção da cota semanal de cada agente que tem cota lida.
pub fn projection_card(ui: &mut Ui, projections: &[QuotaProjection]) {
    card(ui, |ui| {
        card_title(ui, "Projeção da cota semanal");
        ui.add_space(10.0);
        if projections.is_empty() {
            ui.label(
                RichText::new(
                    "Sem base para projetar: a janela semanal ainda não começou ou a cota não foi lida.",
                )
                .size(12.5)
                .color(style::TEXT_MUTED),
            );
            return;
        }
        let now = Utc::now();
        for (i, q) in projections.iter().enumerate() {
            if i > 0 {
                ui.add_space(14.0);
            }
            projection_row(ui, q, now);
        }
    });
}

fn projection_row(ui: &mut Ui, q: &QuotaProjection, now: DateTime<Utc>) {
    let p = &q.projection;
    ui.horizontal(|ui| {
        let (logo, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        widgets::paint_logo(ui, q.provider, logo);
        ui.label(
            RichText::new(format!("{} · {}", q.provider.label(), q.label))
                .size(12.5)
                .color(style::TEXT_PRIMARY),
        );
    });
    ui.add_space(6.0);
    let bar_w = (ui.available_width() * 0.42).min(380.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        ui.vertical(|ui| {
            ui.set_width(bar_w);
            let (rect, _) = ui.allocate_exact_size(vec2(bar_w, 8.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(4), style::BG_ACTIVE);
            let color = if p.used_percent >= 90.0 {
                style::RED
            } else if p.used_percent > p.elapsed_percent + 5.0 {
                style::AMBER
            } else {
                style::TEXT_SECONDARY
            };
            let at = |percent: f64| {
                rect.left() + rect.width() * (percent as f32 / 100.0).clamp(0.0, 1.0)
            };
            let mut fill = rect;
            fill.set_right(at(p.used_percent));
            painter.rect_filled(fill, CornerRadius::same(4), color);
            let tick = at(p.elapsed_percent);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(tick - 1.0, rect.top() - 3.0),
                    pos2(tick + 1.0, rect.bottom() + 3.0),
                ),
                CornerRadius::same(1),
                style::TEXT_PRIMARY,
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{:.0}% usado", p.used_percent))
                        .size(11.0)
                        .color(style::TEXT_MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("ritmo esperado {:.0}%", p.elapsed_percent))
                            .size(11.0)
                            .color(style::TEXT_MUTED),
                    );
                });
            });
        });
        ui.vertical(|ui| {
            rich_label(ui, &describe(p, q.busiest_day, now, &chrono::Local));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{UsageWindow, WindowKind};
    use chrono::{Duration, FixedOffset};

    fn texto(p: &[Piece]) -> String {
        p.iter().map(|(t, _)| t.as_str()).collect()
    }

    fn projecao(used: f64, resets_in: Duration, now: DateTime<Utc>) -> Projection {
        let w = UsageWindow {
            label: "Semanal".into(),
            kind: WindowKind::Weekly,
            used_percent: used,
            resets_at: Some(now + resets_in),
            not_started: false,
        };
        crate::pace::project(&w, now).unwrap()
    }

    fn agora() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap()
    }

    fn brt() -> FixedOffset {
        FixedOffset::west_opt(3 * 3600).unwrap()
    }

    #[test]
    fn frase_quando_a_cota_acaba_antes_do_reset() {
        let p = projecao(71.0, Duration::days(3), agora());
        let quinta = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let frase = texto(&describe(&p, Some((quinta, 31.4)), agora(), &brt()));
        assert!(
            frase.starts_with("No ritmo médio desta janela a cota acaba "),
            "{frase}"
        );
        assert!(frase.contains(" antes de resetar."), "{frase}");
        assert!(
            frase.ends_with("Qui foi o dia mais pesado (31% dos tokens da janela)."),
            "{frase}"
        );
    }

    #[test]
    fn frase_quando_chega_ao_reset_abaixo_de_100() {
        let p = projecao(30.0, Duration::days(3), agora());
        assert_eq!(
            texto(&describe(&p, None, agora(), &brt())),
            "No ritmo médio desta janela você chega ao reset com cerca de 52% usado."
        );
    }

    #[test]
    fn frase_de_cota_esgotada() {
        let p = projecao(100.0, Duration::days(3), agora());
        assert_eq!(
            texto(&describe(&p, None, agora(), &brt())),
            "A cota desta janela já acabou; reseta em 3d 0h."
        );
    }
}
