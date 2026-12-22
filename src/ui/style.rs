//! Sistema visual do Prumo (docs/DESIGN.md): paleta neutra com a assinatura por agente, fontes
//! nativas do Windows, cursor pointer e helpers de botões e cartões.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Margin,
    Response, RichText, Stroke, TextStyle, Ui, epaint::Shadow,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::model::Provider;

// Superfícies (veja docs/DESIGN.md, seção 2)
pub const BG_BASE: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0C);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x14, 0x14, 0x15);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x1D);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x23, 0x23, 0x26);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(0x2B, 0x2B, 0x2F);
pub const BG_CODE: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x10);

// Bordas
pub const BORDER: Color32 = Color32::from_rgb(0x22, 0x22, 0x25);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x34, 0x34, 0x3A);

// Texto
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xED, 0xED, 0xED);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA1, 0xA1, 0xA6);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6B, 0x6B, 0x70);

/// Cor do Prumo (o âmbar do ícone, `assets/icon.png`): destaque do que **não depende do provider**
/// e não é status (barra do ícone ativo, interruptores, painéis de Alterações e MCP, modal de
/// uso). A assinatura do agente fica para o que é da conversa. Status usa verde/âmbar/vermelho.
pub const PRUMO: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);

// Assinatura por agente: nos widgets use `accent(ui)`, nunca as constantes direto.
pub const ACCENT_CLAUDE: Color32 = Color32::from_rgb(0xCF, 0x6B, 0x47);
pub const ACCENT_ANTIGRAVITY: Color32 = Color32::from_rgb(0x3F, 0x88, 0xFC);
pub const ACCENT_OPENCODE: Color32 = Color32::from_rgb(0x2D, 0xD4, 0xBF);
pub const ACCENT_CODEX: Color32 = Color32::from_rgb(0x9B, 0x87, 0xF5);

// Botão primário e enviar
pub const PRIMARY_BG: Color32 = Color32::from_rgb(0xED, 0xED, 0xED);
pub const PRIMARY_FG: Color32 = Color32::from_rgb(0x11, 0x11, 0x12);

// Linhas de diff (`+` e `−`): verde e vermelho de status a 12%, pré-multiplicados.
pub const DIFF_ADDED_BG: Color32 = Color32::from_rgba_premultiplied(11, 24, 17, 31);
pub const DIFF_REMOVED_BG: Color32 = Color32::from_rgba_premultiplied(27, 12, 11, 31);

// Status (fixos, não seguem o agente)
pub const GREEN: Color32 = Color32::from_rgb(0x5F, 0xC9, 0x8A);
pub const AMBER: Color32 = Color32::from_rgb(0xE0, 0xA8, 0x4A);
pub const RED: Color32 = Color32::from_rgb(0xE0, 0x62, 0x5C);

/// Nome do tema de realce de sintaxe dos blocos de código (`assets/syntax/prumo.tmTheme`).
pub const SYNTAX_THEME: &str = "prumo";
pub const SYNTAX_THEME_BYTES: &[u8] = include_bytes!("../../assets/syntax/prumo.tmTheme");

/// A cor de assinatura de um provider.
pub fn accent_of(provider: Provider) -> Color32 {
    match provider {
        Provider::Claude => ACCENT_CLAUDE,
        Provider::Antigravity => ACCENT_ANTIGRAVITY,
        Provider::Codex => ACCENT_CODEX,
        Provider::Opencode => ACCENT_OPENCODE,
    }
}

/// A assinatura a 45%: bordas com assinatura (permissão, anel de foco, sublinhado de link).
pub fn accent_line_of(provider: Provider) -> Color32 {
    with_alpha(accent_of(provider), 0.45)
}

/// A assinatura a 14%: fundo de itens com assinatura (seleção múltipla, Planejar ligado).
pub fn accent_soft_of(provider: Provider) -> Color32 {
    with_alpha(accent_of(provider), 0.14)
}

/// `PRUMO` a 45%: bordas com a cor do Prumo (editor de MCP aberto).
pub fn prumo_line() -> Color32 {
    with_alpha(PRUMO, 0.45)
}

/// Fundo de status: a cor a 8% (pílulas, avisos).
pub fn status_bg(c: Color32) -> Color32 {
    with_alpha(c, 0.08)
}

/// Borda de status: a cor a 25%.
pub fn status_line(c: Color32) -> Color32 {
    with_alpha(c, 0.25)
}

pub fn with_alpha(c: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (alpha * 255.0).round() as u8)
}

/// Fundo da seleção de texto: a assinatura a 35%, forte o bastante para ler sobre ela.
fn selection_bg(provider: Provider) -> Color32 {
    with_alpha(accent_of(provider), 0.35)
}

fn active_provider_id() -> egui::Id {
    egui::Id::unique("prumo_provider_ativo")
}

/// Provider cuja assinatura vale no quadro: o da conversa aberta (inclusive uma conversa nova,
/// que já tem o agente escolhido no segmentado) ou, sem conversa, o padrão das configurações.
pub fn active_provider(selected: Option<Provider>, default: Provider) -> Provider {
    selected.unwrap_or(default)
}

/// Guarda o provider ativo no contexto e ajusta o tema (seleção de texto, links) só quando ele
/// muda. Chamado uma vez por quadro, no início de `App::ui`, com o `Ui` raiz: ele já foi criado
/// com o estilo antigo e os painéis herdam o estilo dele, então recebe o novo na hora.
pub fn set_active_provider(ui: &mut Ui, provider: Provider) {
    let ctx = ui.ctx().clone();
    let id = active_provider_id();
    if ctx.data(|d| d.get_temp::<Provider>(id)) == Some(provider) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, provider));
    ctx.global_style_mut(|style| {
        let v = &mut style.visuals;
        v.selection.bg_fill = selection_bg(provider);
        v.hyperlink_color = accent_of(provider);
    });
    ui.set_style(ctx.global_style());
}

fn current_provider(ctx: &egui::Context) -> Provider {
    ctx.data(|d| d.get_temp::<Provider>(active_provider_id()))
        .unwrap_or(Provider::Claude)
}

/// A assinatura em uso no quadro (veja `set_active_provider`).
pub fn accent(ui: &Ui) -> Color32 {
    accent_in(ui.ctx())
}

/// `accent` para quem só tem o contexto (pintura em camada própria).
pub fn accent_in(ctx: &egui::Context) -> Color32 {
    accent_of(current_provider(ctx))
}

/// `accent_soft_of` do provider ativo.
pub fn accent_soft(ui: &Ui) -> Color32 {
    accent_soft_of(current_provider(ui.ctx()))
}

/// `accent_line_of` do provider ativo.
pub fn accent_line(ui: &Ui) -> Color32 {
    accent_line_of(current_provider(ui.ctx()))
}

/// Cache do Markdown com o tema de sintaxe do Prumo carregado.
pub fn markdown_cache() -> CommonMarkCache {
    let mut cache = CommonMarkCache::default();
    // O tema vem embutido no binário; se falhar, o viewer cai no tema padrão do egui_commonmark.
    let _ = cache.add_syntax_theme_from_bytes(SYNTAX_THEME, SYNTAX_THEME_BYTES);
    cache
}

/// `CommonMarkViewer` já com o tema de sintaxe do Prumo.
pub fn markdown_viewer<'f>() -> CommonMarkViewer<'f> {
    CommonMarkViewer::new()
        .syntax_theme_dark(SYNTAX_THEME)
        .syntax_theme_light(SYNTAX_THEME)
}

pub fn apply(ctx: &egui::Context) {
    install_windows_fonts(ctx);

    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.combo_height = 280.0;
        style.spacing.scroll = egui::style::ScrollStyle::thin();

        style.interaction.tooltip_delay = 0.25;

        // Semibold: o `CommonMarkViewer` usa este estilo no título de nível 1 (os outros níveis
        // só mudam de tamanho, sem gancho para o peso).
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(15.0, bold_family()));
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(12.5, FontFamily::Name(BUTTON_FONT_FAMILY.into())),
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
        v.window_fill = BG_PANEL;
        v.window_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = BG_CODE;
        v.faint_bg_color = BG_PANEL;
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.override_text_color = Some(TEXT_PRIMARY);
        v.weak_text_alpha = 0.65;
        // Seleção de texto e links seguem a assinatura (veja `set_active_provider`). O egui pinta
        // o texto selecionado com `selection.stroke`, então ele fica neutro.
        v.selection.bg_fill = selection_bg(Provider::Claude);
        v.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.hyperlink_color = ACCENT_CLAUDE;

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

        v.widgets.hovered.bg_fill = BG_HOVER;
        v.widgets.hovered.weak_bg_fill = BG_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.hovered.corner_radius = radius;
        v.widgets.hovered.expansion = 0.0;

        v.widgets.active.bg_fill = BG_ACTIVE;
        v.widgets.active.weak_bg_fill = BG_ACTIVE;
        v.widgets.active.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.active.corner_radius = radius;
        v.widgets.active.expansion = 0.0;

        v.widgets.open.bg_fill = BG_HOVER;
        v.widgets.open.weak_bg_fill = BG_HOVER;
        v.widgets.open.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
        v.widgets.open.corner_radius = radius;
    });
}

/// Família de destaque (`Segoe UI Semibold`), com fallback para `Proportional`.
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

/// Carrega `Segoe UI Variable` (ou `Segoe UI`), `Segoe UI Semibold` e `Cascadia Mono`/`Consolas`
/// da pasta de fontes do Windows, mantendo as fontes embutidas do egui como fallback para símbolos.
fn install_windows_fonts(ctx: &egui::Context) {
    let fonts_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");

    let mut defs = FontDefinitions::default();

    if let Some(bytes) = first_font(&fonts_dir, &[BODY_FONT, "segoeui.ttf"]) {
        defs.font_data
            .insert("segoe_ui".into(), Arc::new(FontData::from_owned(bytes)));
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".into());
    }

    let mut bold_chain = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(bytes) = first_font(&fonts_dir, &["seguisb.ttf", "segoeuib.ttf"]) {
        defs.font_data.insert(
            "segoe_ui_bold".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        bold_chain.insert(0, "segoe_ui_bold".into());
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
    }

    // Botões usam a mesma fonte do corpo com símbolos monocromáticos, como 🗐 e ✔.
    let mut button_chain = defs.families[&FontFamily::Proportional].clone();

    if let Some(bytes) = first_font(&fonts_dir, &["seguiemj.ttf"]) {
        let name = "segoe_ui_emoji".to_owned();
        defs.font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        for chain in defs.families.values_mut() {
            chain.push(name.clone());
        }
    }

    // No corpo, a fonte de emojis tem prioridade sobre a fonte de símbolos.
    if let Some(bytes) = first_font(&fonts_dir, &["seguisym.ttf"]) {
        defs.font_data.insert(
            "segoe_ui_symbol".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("segoe_ui_symbol".into());
        button_chain.push("segoe_ui_symbol".into());
    }

    defs.families
        .insert(FontFamily::Name(BUTTON_FONT_FAMILY.into()), button_chain);
    ctx.set_fonts(defs);
}

const BUTTON_FONT_FAMILY: &str = "button";

/// Fonte do corpo. A `SegUIVar.ttf` é variável e o egui usa só a instância padrão (Text, 400).
const BODY_FONT: &str = "SegUIVar.ttf";

fn first_font(dir: &std::path::Path, candidates: &[&str]) -> Option<Vec<u8>> {
    candidates
        .iter()
        .find_map(|name| std::fs::read(dir.join(name)).ok())
}

/// Espaço entre os cartões da moldura (sidebar, conversa e painel lateral).
pub const GAP: f32 = 6.0;

/// Cartão flutuante da moldura: `BG_PANEL`, borda `BORDER` e raio 10. A margem interna fica com
/// quem usa.
pub fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
}

/// Altura do cabeçalho dos panes laterais: com a margem de 12 px do cartão, dá 46 px.
pub const SIDE_HEADER_H: f32 = 34.0;

/// Cabeçalho comum dos panes laterais (Alterações, `.md`, GitHub e Cotas). `add` roda da
/// direita para a esquerda: fechar primeiro, depois as ações e, por último, um
/// `left_to_right` com o título ou as abas. Embaixo, um fio `BORDER` de borda a borda do cartão.
pub fn side_header(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, SIDE_HEADER_H),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, SIDE_HEADER_H));
            ui.spacing_mut().item_spacing.x = 4.0;
            add(ui);
        },
    );
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(
        (rect.left() - 14.0)..=(rect.right() + 14.0),
        rect.top() + 2.0,
        Stroke::new(1.0, BORDER),
    );
    ui.add_space(12.0);
}

/// Título de um pane lateral (dentro de `side_header`).
pub fn side_title(ui: &mut Ui, title: &str) -> Response {
    ui.label(RichText::new(title).strong().size(13.5).color(TEXT_PRIMARY))
}

/// Popover (seletor de modelo, menu `/`): `BG_PANEL`, borda forte, raio 12 e sombra.
pub fn popover_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(110),
        })
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

// Botões (docs/DESIGN.md, seção 6.1). Todos com cursor de mão; o hover vem dos `visuals`.

/// Botão fantasma: sem caixa, fundo `BG_HOVER` no hover. Para ações leves (Ignorar,
/// Configurar, Começar conversa); substitui os links soltos. O texto padrão é `TEXT_SECONDARY`
/// (passe `RichText` com cor só para status, como âmbar).
pub fn ghost_button(ui: &mut Ui, label: impl Into<RichText>) -> Response {
    let label: RichText = label.into();
    ui.add(
        egui::Button::new(label)
            .frame_when_inactive(false)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Variante pequena (11,5) do `ghost_button`, para cabeçalhos e linhas densas.
pub fn ghost_button_small(ui: &mut Ui, label: &str) -> Response {
    ghost_colored(ui, RichText::new(label).size(11.5), TEXT_SECONDARY)
}

/// Ação destrutiva leve (Negar, Remover): texto `RED`, sem caixa.
pub fn danger_ghost_button(ui: &mut Ui, label: impl Into<RichText>) -> Response {
    ghost_colored(ui, label.into(), RED)
}

fn ghost_colored(ui: &mut Ui, label: RichText, color: Color32) -> Response {
    ui.add(
        egui::Button::new(label.color(color))
            .frame_when_inactive(false)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Botão secundário: `BG_SURFACE` com borda, para ações de apoio (Recarregar, Verificar).
pub fn secondary_button(ui: &mut Ui, label: impl Into<RichText>) -> Response {
    ui.add(
        egui::Button::new(label.into().color(TEXT_PRIMARY))
            .stroke(Stroke::new(1.0, BORDER_STRONG))
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Botão primário: claro sobre o fundo escuro (não usa a assinatura). No máximo um por área.
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled { PRIMARY_BG } else { BG_HOVER };
    let text = if enabled { PRIMARY_FG } else { TEXT_MUTED };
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

/// Botão final de uma confirmação destrutiva (Excluir, Confirmar): fundo `RED`.
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(RED)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Botão só de ícone (28×28), sempre com tooltip.
pub fn icon_button(ui: &mut Ui, icon: crate::ui::widgets::SolarIcon, tip: &str) -> Response {
    crate::ui::widgets::solar_icon_button(
        ui,
        icon,
        15.0,
        egui::vec2(28.0, 28.0),
        TEXT_SECONDARY,
        TEXT_PRIMARY,
    )
    .on_hover_text(tip)
}

/// Variante pequena (24×24) do `icon_button`, para cabeçalhos de painel.
pub fn icon_button_small(ui: &mut Ui, icon: crate::ui::widgets::SolarIcon, tip: &str) -> Response {
    crate::ui::widgets::solar_icon_button(
        ui,
        icon,
        13.0,
        egui::vec2(24.0, 24.0),
        TEXT_SECONDARY,
        TEXT_PRIMARY,
    )
    .on_hover_text(tip)
}

/// Trilho de um controle segmentado: `BG_BASE` com borda, para agrupar `segment`s.
pub fn seg_group(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(BG_BASE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add(ui);
            });
        });
}

/// Segmento de um controle segmentado (abas pequenas, filtros, modos): o ativo em `BG_ACTIVE`.
pub fn segment(ui: &mut Ui, label: &str, active: bool) -> Response {
    let text =
        RichText::new(label)
            .size(12.0)
            .color(if active { TEXT_PRIMARY } else { TEXT_SECONDARY });
    let mut button = egui::Button::new(text)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(4));
    button = if active {
        button.fill(BG_ACTIVE)
    } else {
        button.frame_when_inactive(false)
    };
    ui.add(button).on_hover_cursor(CursorIcon::PointingHand)
}

/// Interruptor (30×18) pintado com o `painter`: desligado em `BG_ACTIVE`, ligado no âmbar do Prumo.
/// Devolve a resposta com `changed()` quando o valor muda.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let size = egui::vec2(30.0, 18.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    if enabled {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
        let track = lerp_color(BG_ACTIVE, PRUMO, t);
        let track = if enabled {
            track
        } else {
            track.gamma_multiply(0.5)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(9), track);
        let x = egui::lerp((rect.left() + 9.0)..=(rect.right() - 9.0), t);
        let knob = if enabled { Color32::WHITE } else { TEXT_MUTED };
        painter.circle_filled(egui::pos2(x, rect.center().y), 6.5, knob);
    }
    resp
}

/// Atalho de teclado ("Ctrl ,"): mono 10,5 com borda `BORDER_STRONG`.
pub fn kbd(ui: &mut Ui, keys: &str) -> Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(keys)
                    .font(FontId::monospace(10.5))
                    .color(TEXT_MUTED),
            );
        })
        .response
}

/// Pílula: 20 px de altura, texto e borda na cor dada sobre ela a 8% (status, assinatura ou
/// neutra com `TEXT_SECONDARY`).
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .fill(status_bg(color))
        .stroke(Stroke::new(1.0, status_line(color)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).color(color));
        })
        .response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cor_do_prumo_e_o_ambar_do_icone() {
        assert_eq!(PRUMO, Color32::from_rgb(245, 158, 11));
        assert_eq!(prumo_line().a(), 115);
        assert_ne!(PRUMO, ACCENT_CLAUDE);
    }

    #[test]
    fn assinatura_por_provider() {
        assert_eq!(accent_of(Provider::Claude), ACCENT_CLAUDE);
        assert_eq!(accent_of(Provider::Antigravity), ACCENT_ANTIGRAVITY);
        assert_eq!(accent_of(Provider::Codex), ACCENT_CODEX);
        assert_eq!(accent_line_of(Provider::Claude).a(), 115);
        assert_eq!(accent_soft_of(Provider::Antigravity).a(), 36);
    }

    #[test]
    fn provider_ativo_segue_a_conversa_e_cai_no_padrao() {
        // Conversa aberta (inclusive nova, já com o agente do segmentado) manda.
        assert_eq!(
            active_provider(Some(Provider::Antigravity), Provider::Claude),
            Provider::Antigravity
        );
        // Sem conversa aberta, vale o padrão das configurações.
        assert_eq!(
            active_provider(None, Provider::Antigravity),
            Provider::Antigravity
        );
    }

    #[test]
    fn trocar_provider_atualiza_tema_e_assinatura() {
        let ctx = egui::Context::default();
        let mut cor = Color32::TRANSPARENT;
        let mut selecao = Color32::TRANSPARENT;
        for provider in Provider::ALL {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                set_active_provider(ui, provider);
                cor = accent(ui);
                selecao = ui.visuals().selection.bg_fill;
            });
            out.textures_delta.clear();
            assert_eq!(cor, accent_of(provider));
            assert_eq!(selecao, selection_bg(provider));
        }
    }

    /// Ação em texto azul clicável (`ui.link`, `Hyperlink`) parece amadora e some no tema novo;
    /// use `ghost_button` (docs/DESIGN.md, seção 6.1).
    #[test]
    fn ui_sem_links_soltos_de_acao() {
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui")];
        let proibidos = [concat!("ui", ".link("), concat!("Hyper", "link::")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for p in proibidos {
                    assert!(
                        !text.contains(p),
                        "{} usa {p}; troque por style::ghost_button",
                        path.display()
                    );
                }
            }
        }
    }

    #[test]
    fn tema_de_sintaxe_embutido_carrega() {
        let mut cache = CommonMarkCache::default();
        assert!(
            cache
                .add_syntax_theme_from_bytes(
                    SYNTAX_THEME,
                    include_bytes!("../../assets/syntax/prumo.tmTheme"),
                )
                .is_ok()
        );
    }

    #[cfg(windows)]
    #[test]
    fn botao_de_copiar_codigo_tem_os_dois_simbolos_monocromaticos() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = TextStyle::Button.resolve(ui.style());
            ui.fonts_mut(|fonts| {
                assert!(fonts.has_glyphs(&font, "🗐✔"));
                let galley = fonts.layout_no_wrap("🗐✔".into(), font, Color32::WHITE);
                let glyphs = &galley.rows[0].glyphs;
                assert_eq!(glyphs.len(), 2);
                assert!(glyphs.iter().all(|glyph| !glyph.is_color));
            });
        });
        out.textures_delta.clear();
    }

    #[cfg(windows)]
    #[test]
    fn emojis_sao_coloridos_no_texto_normal_no_negrito_e_no_codigo() {
        let ctx = egui::Context::default();
        install_windows_fonts(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.fonts_mut(|fonts| {
                for family in [
                    FontFamily::Proportional,
                    bold_family(),
                    FontFamily::Monospace,
                ] {
                    let font = FontId::new(14.0, family);
                    for emoji in ['😀', '🚀', '🤔'] {
                        assert!(fonts.has_glyph(&font, emoji), "{emoji} ausente em {font:?}");
                        let galley =
                            fonts.layout_no_wrap(emoji.to_string(), font.clone(), Color32::WHITE);
                        assert!(
                            galley.mesh_bounds.is_positive(),
                            "{emoji} vazio em {font:?}"
                        );
                        assert!(
                            galley.rows[0].glyphs[0].is_color,
                            "{emoji} sem cor em {font:?}"
                        );
                    }
                }
            });
        });
        out.textures_delta.clear();
    }
}
