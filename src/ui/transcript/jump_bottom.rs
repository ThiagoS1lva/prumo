//! Botão flutuante "Ir para o fim" e controle de novidades enquanto a transcrição está rolada.

use eframe::egui::{self, Color32, RichText};

use crate::i18n::Language;
use crate::ui::style;

/// Distância mínima do fim da transcrição (em px) para exibir o botão "Ir para o fim".
pub(super) const JUMP_BOTTOM_THRESHOLD: f32 = 200.0;

#[derive(Clone, Copy, Default)]
pub(super) struct ScrollJumpState {
    pub(super) last_content_marker: Option<(usize, usize)>,
    pub(super) has_new: bool,
    pub(super) scroll_requested: bool,
}

pub(super) fn update_jump_state(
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

pub(super) fn jump_to_bottom_button(
    ui: &mut egui::Ui,
    id: &str,
    viewport: egui::Rect,
    has_new: bool,
    lang: Language,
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
                            lang.t("Novas mensagens", "New messages")
                        } else {
                            lang.t("Ir para o fim", "Jump to bottom")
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

#[cfg(test)]
mod tests {
    use super::*;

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
                let resp = jump_to_bottom_button(ui, "conv-1", viewport, true, Language::PtBr);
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
}
