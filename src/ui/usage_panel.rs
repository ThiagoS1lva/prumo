//! Card de cotas e contexto no canto superior direito: um bloco por provider, barras com o
//! tracinho visível do ritmo (pace) e, na base do mesmo card, a barra de contexto da conversa.

use chrono::Utc;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::model::{Provider, cost_since};
use crate::time_fmt;
use crate::ui::{style, widgets};

impl PrumoApp {
    pub(crate) fn usage_panel(&mut self, ui: &mut egui::Ui) {
        let now = Utc::now();
        let selected_context = self
            .selected
            .as_ref()
            .and_then(|(_, id)| self.chats.get(id))
            .and_then(|c| c.context);

        egui::Frame::new()
            .fill(style::BG_SIDEBAR)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Cotas")
                            .size(13.0)
                            .strong()
                            .color(style::TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::solar_icon_button(
                            ui,
                            widgets::SolarIcon::Close,
                            13.0,
                            egui::vec2(20.0, 20.0),
                            style::TEXT_MUTED,
                            style::TEXT_PRIMARY,
                        )
                        .on_hover_text("Fechar cotas")
                        .clicked()
                        {
                            self.show_usage_panel = false;
                        }
                        if style::ghost_button(
                            ui,
                            RichText::new("Atualizar")
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                        )
                        .on_hover_text("Consultar as cotas agora")
                        .clicked()
                        {
                            self.actions.push(Action::RefreshUsage);
                        }
                        let latest = self.usage.values().filter_map(|s| s.at).max();
                        if let Some(at) = latest {
                            let ago = time_fmt::compact_since(at, now);
                            let text = if ago == "agora" {
                                "agora".to_string()
                            } else {
                                format!("há {ago}")
                            };
                            ui.label(RichText::new(text).size(11.0).color(style::TEXT_MUTED));
                        }
                    });
                });

                for provider in [Provider::Claude, Provider::Antigravity] {
                    ui.add_space(6.0);
                    let state = self.usage.get(&provider);
                    let header = ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::splat(13.0), Sense::hover());
                        widgets::paint_logo(ui, provider, rect);
                        ui.label(
                            RichText::new(provider.label())
                                .size(12.5)
                                .color(style::TEXT_SECONDARY),
                        );
                        if state.is_none_or(|s| s.loading) {
                            ui.add(egui::Spinner::new().size(10.0));
                        }
                    });

                    let Some(result) = state.and_then(|s| s.result.as_ref()) else {
                        continue;
                    };
                    match result {
                        Ok(usage) => {
                            if let Some(details) = &usage.details {
                                header.response.on_hover_text(details);
                            }
                            for group in &usage.groups {
                                if let Some(name) = &group.name {
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(name)
                                            .size(11.0)
                                            .color(style::TEXT_MUTED),
                                    );
                                }
                                for window in &group.windows {
                                    let extra = (provider == Provider::Claude)
                                        .then_some(window.resets_at)
                                        .flatten()
                                        .map(|reset| {
                                            let since = reset - window.kind.duration();
                                            let usd = cost_since(&self.claude_costs, since);
                                            format!(
                                                "Gasto nesta janela: {} (equivalente em API, sessões desta máquina)",
                                                widgets::usd(usd)
                                            )
                                        });
                                    widgets::usage_bar(ui, provider, group.name.as_deref(), window, now, extra.as_deref());
                                }
                            }
                        }
                        Err(err) => {
                            let resp = ui.colored_label(style::RED, &err.message);
                            if let Some(raw) = &err.raw {
                                resp.on_hover_text(raw);
                            }
                        }
                    }
                }

                // Divisória + barra de contexto logo abaixo, no mesmo card.
                ui.add_space(8.0);
                let line_rect = ui.available_rect_before_wrap();
                ui.painter().hline(
                    line_rect.x_range(),
                    line_rect.top(),
                    Stroke::new(1.0, style::BORDER),
                );
                ui.add_space(8.0);
                context_row(ui, selected_context);
            });
    }
}

/// Linha de contexto na base do card: `Contexto  [====------]  357k / 1m`.
fn context_row(ui: &mut egui::Ui, context: Option<(u64, u64)>) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::hover());
    let target = context
        .filter(|&(_, max)| max > 0)
        .map(|(used, max)| (used as f32 / max as f32).clamp(0.0, 1.0))
        .unwrap_or(0.0);
    let anim =
        ui.ctx()
            .animate_value_with_time(ui.make_persistent_id("contexto_bar"), target, 0.22);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let font = FontId::proportional(12.5);
        painter.text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            "Contexto",
            font.clone(),
            style::TEXT_SECONDARY,
        );

        let right_text = match context {
            Some((used, max)) => format!("{} / {}", compact_tokens(used), compact_tokens(max)),
            None => "—".into(),
        };
        let right_color = if target > 0.92 {
            style::RED
        } else if target > 0.80 {
            style::AMBER
        } else if context.is_some() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_MUTED
        };
        let right_galley = painter.layout_no_wrap(right_text, font, right_color);
        let right_pos = pos2(
            rect.right() - right_galley.size().x,
            rect.center().y - right_galley.size().y / 2.0,
        );

        let bar_left = rect.left() + 62.0;
        let bar_right = (right_pos.x - 10.0).max(bar_left + 20.0);
        let bar = Rect::from_min_max(
            pos2(bar_left, rect.center().y - 2.0),
            pos2(bar_right, rect.center().y + 2.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), style::BG_SURFACE_ACTIVE);
        if anim > 0.002 {
            let mut fill = bar;
            fill.set_right(bar.left() + bar.width() * anim);
            let fill_color = if target > 0.92 {
                style::RED
            } else if target > 0.80 {
                style::AMBER
            } else {
                Color32::from_rgb(225, 228, 235)
            };
            painter.rect_filled(fill, CornerRadius::same(2), fill_color);
        }
        painter.galley(right_pos, right_galley, right_color);
    }

    if let Some((used, max)) = context {
        let pct = if max == 0 {
            0.0
        } else {
            (used as f64 / max as f64) * 100.0
        };
        resp.on_hover_text(format!(
            "Contexto: {} de {} tokens ({pct:.0}%)",
            thousands(used),
            thousands(max),
        ));
    } else {
        resp.on_hover_text("Uso da janela de contexto aparece após o primeiro turno.");
    }
}

pub fn compact_tokens(n: u64) -> String {
    if n >= 950_000 {
        let m = n as f64 / 1_000_000.0;
        if (m - m.round()).abs() < 0.08 {
            format!("{}m", m.round() as u64)
        } else {
            format!("{m:.1}m")
        }
    } else if n >= 1_000 {
        format!("{}k", (n + 500) / 1_000)
    } else {
        n.to_string()
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formata_tokens_compactos() {
        assert_eq!(compact_tokens(357_420), "357k");
        assert_eq!(compact_tokens(1_000_000), "1m");
        assert_eq!(compact_tokens(1_048_576), "1m");
        assert_eq!(compact_tokens(200_000), "200k");
        assert_eq!(compact_tokens(850), "850");
    }
}
