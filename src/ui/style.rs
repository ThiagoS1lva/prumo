//! Tema escuro e cores compartilhadas.

use eframe::egui::{self, Color32, Margin};

pub const AMBER: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);
pub const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);

pub fn apply(ctx: &egui::Context) {
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(6.0, 3.0);
        style.interaction.tooltip_delay = 0.25;
    });
}

pub fn sidebar_frame(ctx: &egui::Context) -> egui::Frame {
    let visuals = ctx.global_style().visuals.clone();
    egui::Frame::new()
        .fill(visuals.extreme_bg_color)
        .inner_margin(Margin::symmetric(8, 8))
}
