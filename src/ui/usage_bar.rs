//! Barra de uma janela de cota no painel de Cotas: rótulo, barra animada de "restante" com o
//! tracinho do ritmo, % e a previsão; tooltip com ritmo, previsão e reset, no idioma escolhido.

use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke, Ui, pos2,
};

use crate::i18n::{Language, usage as i18n};
use crate::model::{Provider, UsageWindow, WindowKind};
use crate::pace::{self, PaceStatus};
use crate::time_fmt;
use crate::ui::style;
use crate::ui::widgets::truncated_galley;

/// Onde a barra está: o provider, a conta extra do Antigravity e o grupo (dão o id da animação).
pub struct BarPlace<'a> {
    pub provider: Provider,
    pub account: Option<&'a str>,
    pub group: Option<&'a str>,
}

pub fn usage_bar(
    ui: &mut Ui,
    lang: Language,
    place: BarPlace<'_>,
    window: &UsageWindow,
    now: DateTime<Utc>,
    extra: Option<&str>,
) -> Response {
    let forecast = pace::forecast(lang, window, now);
    // A semanal mostra a previsão numa linha sob a barra; a de sessão (5 h) só no tooltip.
    let forecast_line = forecast
        .as_deref()
        .filter(|_| window.kind == WindowKind::Weekly);
    let height = if forecast_line.is_some() { 38.0 } else { 22.0 };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let row_y = rect.top() + 11.0;
    let pace = pace::compute(window, now);
    let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
    let BarPlace {
        provider,
        account,
        group,
    } = place;
    // O id usa o rótulo interno: trocar o idioma não reinicia a animação.
    let anim_frac = ui.ctx().animate_value_with_time(
        ui.make_persistent_id(("usage_bar", provider, account, group, &window.label)),
        remaining as f32 / 100.0,
        0.22,
    );
    let name = i18n::window_label(lang, &window.label);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let font = FontId::proportional(12.0);
        let label_w = 64.0;
        let pct_w = 36.0;

        let label = truncated_galley(
            ui,
            &name,
            font.clone(),
            style::TEXT_SECONDARY,
            label_w - 6.0,
        );
        painter.galley(
            pos2(rect.left(), row_y - label.size().y / 2.0),
            label,
            style::TEXT_SECONDARY,
        );

        let critical = remaining <= 15.0;
        let ahead = matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead));
        let (accent_color, pct_color) = if critical {
            (style::RED, style::RED)
        } else if ahead {
            (style::AMBER, style::AMBER)
        } else {
            (style::TEXT_SECONDARY, style::TEXT_PRIMARY)
        };
        painter.text(
            pos2(rect.right(), row_y),
            Align2::RIGHT_CENTER,
            format!("{remaining:.0}%"),
            font,
            pct_color,
        );

        let bar = Rect::from_min_max(
            pos2(rect.left() + label_w, row_y - 3.0),
            pos2(rect.right() - pct_w, row_y + 3.0),
        );
        painter.rect_filled(bar, CornerRadius::same(3), style::BG_ACTIVE);
        if anim_frac > 0.002 {
            let mut fill = bar;
            fill.set_right(bar.left() + bar.width() * anim_frac);
            painter.rect_filled(fill, CornerRadius::same(3), accent_color);
        }
        // Tracinho vertical bem visível (claro, sobressaindo tanto na barra cheia quanto no trilho).
        if let Some(p) = pace {
            let x = bar.left() + bar.width() * (p.window_remaining_percent() as f32 / 100.0);
            painter.line_segment(
                [pos2(x, bar.top() - 4.0), pos2(x, bar.bottom() + 4.0)],
                Stroke::new(1.8, style::TEXT_PRIMARY),
            );
        }
        if let Some(text) = forecast_line {
            let galley = truncated_galley(
                ui,
                text,
                FontId::proportional(11.0),
                style::TEXT_MUTED,
                rect.width() - label_w,
            );
            painter.galley(
                pos2(rect.left() + label_w, rect.top() + 24.0),
                galley,
                style::TEXT_MUTED,
            );
        }
    }

    response.on_hover_ui(|ui| {
        ui.strong(i18n::window_remaining(lang, &name, remaining));
        if window.not_started {
            ui.label(lang.t("Janela ainda não iniciada", "Window not started yet"));
        } else if let Some(p) = pace {
            let color = match p.status {
                PaceStatus::Ahead => style::AMBER,
                _ => ui.visuals().text_color(),
            };
            ui.colored_label(
                color,
                i18n::pace_line(lang, p.status.label_for(lang), p.window_remaining_percent()),
            );
        }
        if let Some(text) = &forecast {
            ui.label(i18n::forecast_line(lang, text));
        }
        if let Some(reset) = window.resets_at {
            ui.label(i18n::resets_in(
                lang,
                &time_fmt::until_for(lang, reset, now),
                &time_fmt::short_local_for(lang, reset),
            ));
        }
        if let Some(extra) = extra {
            ui.separator();
            ui.label(RichText::new(extra).weak());
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn semanal(used: f64) -> UsageWindow {
        UsageWindow {
            label: "Semanal".into(),
            kind: WindowKind::Weekly,
            used_percent: used,
            resets_at: None,
            not_started: false,
        }
    }

    fn lugar(account: Option<&str>) -> BarPlace<'_> {
        BarPlace {
            provider: Provider::Antigravity,
            account,
            group: Some("Gemini"),
        }
    }

    #[test]
    fn barras_de_contas_diferentes_nao_compartilham_animacao() {
        let ctx = egui::Context::default();
        let now = Utc::now();
        let (w_default, w_other) = (semanal(76.0), semanal(0.0));
        let mut id_default = None;
        let mut id_other = None;
        for step in 0..4 {
            let input = egui::RawInput {
                time: Some(step as f64 * 0.5),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // Em inglês: o id da animação continua pelo rótulo interno.
                usage_bar(ui, Language::En, lugar(None), &w_default, now, None);
                usage_bar(
                    ui,
                    Language::En,
                    lugar(Some("conta-b")),
                    &w_other,
                    now,
                    None,
                );
                id_default = Some(ui.make_persistent_id((
                    "usage_bar",
                    Provider::Antigravity,
                    Option::<&str>::None,
                    Some("Gemini"),
                    "Semanal",
                )));
                id_other = Some(ui.make_persistent_id((
                    "usage_bar",
                    Provider::Antigravity,
                    Some("conta-b"),
                    Some("Gemini"),
                    "Semanal",
                )));
            });
            out.textures_delta.clear();
        }
        let v_default = ctx.animate_value_with_time(id_default.unwrap(), 0.24, 0.22);
        let v_other = ctx.animate_value_with_time(id_other.unwrap(), 1.0, 0.22);
        assert!((v_default - 0.24).abs() < 0.01, "default={v_default}");
        assert!((v_other - 1.0).abs() < 0.01, "other={v_other}");
    }
}
