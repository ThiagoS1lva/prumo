//! Sistema visual do Prumo: paleta em 3 camadas, fontes nativas do Windows, cursor pointer e
//! helpers de botões e cartões.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Margin,
    Response, RichText, Stroke, TextStyle, Ui, epaint::Shadow,
};

// Superfícies (3 camadas de profundidade)
pub const BG_BASE: Color32 = Color32::from_rgb(15, 17, 21);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(20, 23, 30);
pub const BG_SURFACE: Color32 = Color32::from_rgb(26, 31, 41);
pub const BG_SURFACE_HOVER: Color32 = Color32::from_rgb(34, 40, 54);
pub const BG_SURFACE_ACTIVE: Color32 = Color32::from_rgb(41, 48, 66);
pub const BG_CODE: Color32 = Color32::from_rgb(12, 14, 19);

// Bordas
pub const BORDER: Color32 = Color32::from_rgb(38, 44, 58);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(60, 70, 92);

// Texto
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 238, 242);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(155, 163, 180);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(104, 112, 130);

// Acentos semânticos
pub const ACCENT: Color32 = Color32::from_rgb(91, 156, 246);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(11, 14, 20);
pub const GREEN: Color32 = Color32::from_rgb(52, 211, 153);
pub const AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const RED: Color32 = Color32::from_rgb(248, 113, 113);

pub fn apply(ctx: &egui::Context) {
    install_windows_fonts(ctx);

    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.combo_height = 280.0;
        style.spacing.scroll = egui::style::ScrollStyle::thin();

        style.interaction.tooltip_delay = 0.25;

        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(17.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        );

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.panel_fill = BG_BASE;
        v.window_fill = BG_SURFACE;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = BG_CODE;
        v.faint_bg_color = BG_SIDEBAR;
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.override_text_color = Some(TEXT_PRIMARY);
        v.weak_text_alpha = 0.65;
        v.selection.bg_fill = Color32::from_rgba_unmultiplied(91, 156, 246, 52);
        v.selection.stroke = Stroke::new(1.0, ACCENT);

        v.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(120),
        };
        v.window_shadow = Shadow {
            offset: [0, 14],
            blur: 36,
            spread: 0,
            color: Color32::from_black_alpha(160),
        };

        let radius = CornerRadius::same(6);
        v.widgets.noninteractive.bg_fill = BG_BASE;
        v.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.noninteractive.corner_radius = radius;

        v.widgets.inactive.bg_fill = BG_SURFACE;
        v.widgets.inactive.weak_bg_fill = BG_SURFACE;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.inactive.corner_radius = radius;

        v.widgets.hovered.bg_fill = BG_SURFACE_HOVER;
        v.widgets.hovered.weak_bg_fill = BG_SURFACE_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.hovered.corner_radius = radius;
        v.widgets.hovered.expansion = 0.0;

        v.widgets.active.bg_fill = BG_SURFACE_ACTIVE;
        v.widgets.active.weak_bg_fill = BG_SURFACE_ACTIVE;
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.active.corner_radius = radius;
        v.widgets.active.expansion = 0.0;

        v.widgets.open.bg_fill = BG_SURFACE_HOVER;
        v.widgets.open.weak_bg_fill = BG_SURFACE_HOVER;
        v.widgets.open.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.open.corner_radius = radius;
    });
}

/// Família de fonte em negrito real (`Segoe UI Bold`), com fallback para `Proportional`.
pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Interpola linearmente duas cores RGBA (usado em micro-animações de hover/foco).
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Carrega `Segoe UI`, `Segoe UI Bold` e `Cascadia Mono`/`Consolas` da pasta de fontes do Windows,
/// mantendo as fontes embutidas do egui como fallback para símbolos.
fn install_windows_fonts(ctx: &egui::Context) {
    let fonts_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");

    let mut defs = FontDefinitions::default();
    let mut changed = false;

    if let Some(bytes) = first_font(&fonts_dir, &["segoeui.ttf"]) {
        defs.font_data
            .insert("segoe_ui".into(), Arc::new(FontData::from_owned(bytes)));
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".into());
        changed = true;
    }

    let mut bold_chain = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(bytes) = first_font(&fonts_dir, &["segoeuib.ttf", "seguisb.ttf"]) {
        defs.font_data.insert(
            "segoe_ui_bold".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        bold_chain.insert(0, "segoe_ui_bold".into());
        changed = true;
    }
    defs.families.insert(bold_family(), bold_chain);

    if let Some(bytes) = first_font(
        &fonts_dir,
        &["CascadiaMono.ttf", "CascadiaCode.ttf", "consola.ttf"],
    ) {
        defs.font_data
            .insert("win_mono".into(), Arc::new(FontData::from_owned(bytes)));
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "win_mono".into());
        changed = true;
    }

    if changed {
        ctx.set_fonts(defs);
    }
}

fn first_font(dir: &std::path::Path, candidates: &[&str]) -> Option<Vec<u8>> {
    candidates
        .iter()
        .find_map(|name| std::fs::read(dir.join(name)).ok())
}

pub fn sidebar_frame(_ctx: &egui::Context) -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SIDEBAR)
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::symmetric(10, 10))
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

/// Botão fantasma: sem caixa em repouso, fundo suave no hover.
pub fn ghost_button(ui: &mut Ui, label: impl Into<RichText>) -> Response {
    let label: RichText = label.into();
    ui.add(
        egui::Button::new(label)
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Botão primário preenchido com a cor de acento.
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { ACCENT } else { BG_SURFACE_HOVER };
    let text = if enabled { ACCENT_TEXT } else { TEXT_MUTED };
    let resp = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(text).strong())
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Botão discreto de ação destrutiva / interromper.
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(RED).strong())
            .fill(Color32::from_rgba_unmultiplied(248, 113, 113, 24))
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(248, 113, 113, 70),
            ))
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}
