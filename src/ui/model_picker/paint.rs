use super::*;

pub(super) fn picker_pill_button(ui: &mut Ui, provider: Provider, text: &str) -> Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, style::TEXT_PRIMARY);
    let width = (48.0 + galley.size().x).min(ui.available_width().max(38.0));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(text);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let icon =
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(14.0));
        widgets::paint_logo(ui, provider, icon);
        ui.painter()
            .with_clip_rect(Rect::from_min_max(
                rect.min,
                pos2(rect.right() - 17., rect.bottom()),
            ))
            .galley(
                pos2(icon.right() + 6.0, rect.center().y - galley.size().y / 2.0),
                galley,
                style::TEXT_PRIMARY,
            );
        // Setinha discreta apontando para cima.
        let arrow_rect =
            Rect::from_center_size(pos2(rect.right() - 9.0, rect.center().y), Vec2::splat(11.0));
        widgets::paint_solar_icon(
            ui,
            widgets::SolarIcon::ArrowUp,
            arrow_rect,
            style::TEXT_MUTED,
        );
    }
    resp
}

/// Linha de modelo: `[logo] Nome [✓]` à esquerda e `[Ctrl+N] [★]` à direita. Devolve os
/// cliques (linha, estrela) e o retângulo, para rolar até a linha destacada pelo teclado.
#[allow(clippy::too_many_arguments)]
pub(super) fn model_row(
    ui: &mut Ui,
    lang: Language,
    provider: Provider,
    label: &str,
    selected: bool,
    favorited: bool,
    shortcut: Option<&str>,
    allowed: bool,
    highlighted: bool,
) -> (bool, bool, Rect) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    let star_rect = Rect::from_center_size(
        pos2(rect.right() - 16.0, rect.center().y),
        Vec2::splat(22.0),
    );
    let pointer = ui.ctx().pointer_hover_pos();
    let star_hovered = pointer.is_some_and(|p| star_rect.contains(p));
    let row_hovered = resp.hovered();

    if allowed || star_hovered {
        resp.clone().on_hover_cursor(CursorIcon::PointingHand);
    }

    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("model_row_hover", provider, label)),
        row_hovered && allowed || highlighted,
        0.12,
    );
    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            let inner = rect.shrink2(egui::vec2(6.0, 1.0));
            ui.painter().rect_filled(
                inner,
                CornerRadius::same(6),
                style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, hover_t),
            );
        }
        let icon =
            Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(14.0));
        widgets::paint_logo(ui, provider, icon);

        let fg = if !allowed {
            style::TEXT_MUTED
        } else if selected {
            Color32::WHITE
        } else {
            style::TEXT_PRIMARY
        };
        let font = FontId::proportional(13.0);
        let text_galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
        let text_pos = pos2(
            icon.right() + 8.0,
            rect.center().y - text_galley.size().y / 2.0,
        );
        let right = star_rect.left() - if shortcut.is_some() { 58. } else { 8. };
        let limit = right - if selected { 18. } else { 0. };
        let check_x = (text_pos.x + text_galley.size().x).min(limit) + 8.;
        if text_pos.x + text_galley.size().x > limit {
            resp.clone().on_hover_text(label);
        }
        ui.painter()
            .with_clip_rect(Rect::from_min_max(rect.min, pos2(limit, rect.bottom())))
            .galley(text_pos, text_galley, fg);

        if selected {
            draw_check(ui, pos2(check_x, rect.center().y), style::TEXT_PRIMARY);
        }

        if let Some(sc) = shortcut {
            let sc_galley = ui.painter().layout_no_wrap(
                sc.to_string(),
                FontId::proportional(10.5),
                style::TEXT_MUTED,
            );
            let badge = Rect::from_center_size(
                pos2(
                    star_rect.left() - sc_galley.size().x / 2.0 - 8.0,
                    rect.center().y,
                ),
                sc_galley.size() + egui::vec2(8.0, 4.0),
            );
            ui.painter()
                .rect_filled(badge, CornerRadius::same(4), style::BG_SURFACE);
            ui.painter().galley(
                badge.center() - sc_galley.size() / 2.0,
                sc_galley,
                style::TEXT_MUTED,
            );
        }

        if favorited || row_hovered {
            let star_color = if favorited {
                style::AMBER
            } else if star_hovered {
                style::TEXT_PRIMARY
            } else {
                style::TEXT_MUTED
            };
            draw_star(ui, star_rect.center(), 5.5, favorited, star_color);
        }
    }

    if !allowed {
        resp.clone().on_hover_text(lang.t(
            "Troca de provider disponível em conversas novas",
            "Provider switching is only available in new conversations",
        ));
    }

    let clicked = resp.clicked();
    let star_clicked = clicked && star_hovered;
    let row_clicked = clicked && !star_hovered;
    (row_clicked, star_clicked, rect)
}

pub(super) fn draw_search_icon(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        widgets::paint_solar_icon(ui, widgets::SolarIcon::Search, rect, style::TEXT_MUTED);
    }
}

fn draw_check(ui: &Ui, center: egui::Pos2, color: Color32) {
    let rect = Rect::from_center_size(center, Vec2::splat(13.0));
    widgets::paint_solar_icon(ui, widgets::SolarIcon::Check, rect, color);
}

fn draw_star(ui: &Ui, center: egui::Pos2, r: f32, filled: bool, color: Color32) {
    let icon = if filled {
        widgets::SolarIcon::StarFilled
    } else {
        widgets::SolarIcon::Star
    };
    let rect = Rect::from_center_size(center, Vec2::splat(r * 2.1));
    widgets::paint_solar_icon(ui, icon, rect, color);
}
