//! Widgets desenhados à mão: logo do provider, monograma do projeto, linha de thread e barra de
//! cota com o tracinho do ritmo.

use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke, Ui, Vec2,
    pos2,
    text::{LayoutJob, TextWrapping},
};

use crate::identity;
use crate::model::{Provider, Thread, UsageWindow, WindowKind};
use crate::pace::{self, PaceStatus};
use crate::time_fmt;
use crate::ui::style;

/// "US$ 12,34".
pub fn usd(value: f64) -> String {
    format!("US$ {value:.2}").replace('.', ",")
}

pub fn logo(provider: Provider) -> egui::ImageSource<'static> {
    match provider {
        Provider::Claude => egui::include_image!("../../assets/icons/claude.svg"),
        Provider::Antigravity => egui::include_image!("../../assets/icons/antigravity.svg"),
        Provider::Opencode => egui::include_image!("../../assets/icons/opencode.svg"),
        Provider::Codex => egui::include_image!("../../assets/icons/codex.svg"),
    }
}

pub fn paint_logo(ui: &Ui, provider: Provider, rect: Rect) {
    egui::Image::new(logo(provider)).paint_at(ui, rect);
}

/// Ícones do pacote Solar (estilo Linear/Bold) embutidos como SVG.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SolarIcon {
    Settings,
    Thinking,
    Read,
    Write,
    Run,
    Search,
    Other,
    ArrowRight,
    ArrowDown,
    ArrowUp,
    Star,
    StarFilled,
    Check,
    Copy,
    Add,
    Close,
    Paperclip,
    /// Medidor das Cotas (arco com ponteiro), desenhado no estilo dos Solar Icons.
    Gauge,
    /// Alterações do Git (documento com + e -).
    Changes,
    /// Integração com o GitHub (PR e CI).
    Github,
    /// Conversas (balão), na faixa de ícones.
    Chat,
    /// Painel lateral (sidebar aberta/compacta).
    Sidebar,
    Refresh,
    Bell,
    Plug,
    Info,
    /// Três pontos (menu ⋯).
    More,
    ArrowLeft,
    /// Gráfico de barras (uso de tokens).
    Chart,
}

pub fn solar_source(icon: SolarIcon) -> egui::ImageSource<'static> {
    match icon {
        SolarIcon::Settings => egui::include_image!("../../assets/icons/solar/settings.svg"),
        SolarIcon::Thinking => egui::include_image!("../../assets/icons/solar/thinking.svg"),
        SolarIcon::Read => egui::include_image!("../../assets/icons/solar/read.svg"),
        SolarIcon::Write => egui::include_image!("../../assets/icons/solar/write.svg"),
        SolarIcon::Run => egui::include_image!("../../assets/icons/solar/run.svg"),
        SolarIcon::Search => egui::include_image!("../../assets/icons/solar/search.svg"),
        SolarIcon::Other => egui::include_image!("../../assets/icons/solar/other.svg"),
        SolarIcon::ArrowRight => egui::include_image!("../../assets/icons/solar/arrow-right.svg"),
        SolarIcon::ArrowDown => egui::include_image!("../../assets/icons/solar/arrow-down.svg"),
        SolarIcon::ArrowUp => egui::include_image!("../../assets/icons/solar/arrow-up.svg"),
        SolarIcon::Star => egui::include_image!("../../assets/icons/solar/star.svg"),
        SolarIcon::StarFilled => egui::include_image!("../../assets/icons/solar/star-filled.svg"),
        SolarIcon::Check => egui::include_image!("../../assets/icons/solar/check.svg"),
        SolarIcon::Copy => egui::include_image!("../../assets/icons/solar/copy.svg"),
        SolarIcon::Chat => egui::include_image!("../../assets/icons/solar/chat.svg"),
        SolarIcon::Sidebar => egui::include_image!("../../assets/icons/solar/sidebar.svg"),
        SolarIcon::Refresh => egui::include_image!("../../assets/icons/solar/refresh.svg"),
        SolarIcon::Bell => egui::include_image!("../../assets/icons/solar/bell.svg"),
        SolarIcon::Plug => egui::include_image!("../../assets/icons/solar/plug.svg"),
        SolarIcon::Info => egui::include_image!("../../assets/icons/solar/info.svg"),
        SolarIcon::More => egui::include_image!("../../assets/icons/solar/more.svg"),
        SolarIcon::ArrowLeft => egui::include_image!("../../assets/icons/solar/arrow-left.svg"),
        SolarIcon::Chart => egui::include_image!("../../assets/icons/solar/chart.svg"),
        SolarIcon::Add => egui::include_image!("../../assets/icons/solar/add.svg"),
        SolarIcon::Close => egui::include_image!("../../assets/icons/solar/close.svg"),
        SolarIcon::Paperclip => egui::include_image!("../../assets/icons/solar/paperclip.svg"),
        SolarIcon::Gauge => egui::include_image!("../../assets/icons/solar/gauge.svg"),
        SolarIcon::Changes => egui::include_image!("../../assets/icons/solar/changes.svg"),
        SolarIcon::Github => egui::include_image!("../../assets/icons/solar/github.svg"),
    }
}

pub fn paint_solar_icon(ui: &Ui, icon: SolarIcon, rect: Rect, color: Color32) {
    egui::Image::new(solar_source(icon))
        .tint(color)
        .paint_at(ui, rect);
}

/// Botão compacto com ícone Solar centralizado e hover sutil.
pub fn solar_icon_button(
    ui: &mut Ui,
    icon: SolarIcon,
    icon_size: f32,
    btn_size: Vec2,
    color: Color32,
    hover_color: Color32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), style::BG_HOVER);
        }
        let tint = if resp.hovered() { hover_color } else { color };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
        paint_solar_icon(ui, icon, icon_rect, tint);
    }
    resp
}

/// Branch, commits a enviar/puxar e ponto de alterações locais, ao lado do nome do projeto.
/// Medido antes (`new`) para o nome do projeto saber quanto espaço sobra.
pub struct GitBadge {
    branch: std::sync::Arc<egui::Galley>,
    ahead: Option<std::sync::Arc<egui::Galley>>,
    behind: Option<std::sync::Arc<egui::Galley>>,
    dot: Option<Color32>,
    pub width: f32,
}

const GIT_BRANCH_MAX: f32 = 110.0;
/// Menor largura da branch: abaixo disso ela some no "…" e o nome do projeto tem prioridade.
const GIT_BRANCH_MIN: f32 = 44.0;
const GIT_ARROW_W: f32 = 7.0;
const GIT_GAP: f32 = 6.0;

impl GitBadge {
    /// `branch_max` limita a largura da branch (até `GIT_BRANCH_MAX`), para o nome do projeto
    /// caber primeiro numa sidebar estreita.
    pub fn new(ui: &Ui, status: &crate::sources::git::GitStatus, branch_max: f32) -> Self {
        let font = FontId::proportional(12.0);
        let branch_color = if status.branch.is_some() {
            style::TEXT_SECONDARY
        } else {
            style::TEXT_MUTED
        };
        let branch = truncated(
            ui,
            &status.label(),
            font.clone(),
            branch_color,
            branch_max.clamp(GIT_BRANCH_MIN, GIT_BRANCH_MAX),
        );
        let count = |n: u32, color: Color32| {
            (n > 0).then(|| truncated(ui, &n.to_string(), font.clone(), color, 40.0))
        };
        let ahead = count(status.ahead, style::TEXT_SECONDARY);
        let behind = count(status.behind, style::AMBER);
        let dot = if status.conflicts > 0 {
            Some(style::RED)
        } else if status.is_dirty() {
            Some(style::AMBER)
        } else {
            None
        };
        let mut width = branch.size().x;
        for g in [&ahead, &behind].into_iter().flatten() {
            width += GIT_GAP + GIT_ARROW_W + 2.0 + g.size().x;
        }
        if dot.is_some() {
            width += GIT_GAP + 6.0;
        }
        Self {
            branch,
            ahead,
            behind,
            dot,
            width,
        }
    }

    /// Largura do crachá sem a branch (setas, contagens e ponto).
    pub fn extras_width(&self) -> f32 {
        self.width - self.branch.size().x
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(self.width, 18.0), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let painter = ui.painter();
        let cy = rect.center().y;
        let mut x = rect.left();
        let text_y = |g: &egui::Galley| cy - g.size().y / 2.0;
        painter.galley(
            pos2(x, text_y(&self.branch)),
            self.branch.clone(),
            style::TEXT_SECONDARY,
        );
        x += self.branch.size().x;
        for (galley, up, color) in [
            (&self.ahead, true, style::TEXT_SECONDARY),
            (&self.behind, false, style::AMBER),
        ] {
            let Some(g) = galley else { continue };
            x += GIT_GAP;
            paint_small_arrow(painter, pos2(x + GIT_ARROW_W / 2.0, cy), up, color);
            x += GIT_ARROW_W + 2.0;
            painter.galley(pos2(x, text_y(g)), g.clone(), color);
            x += g.size().x;
        }
        if let Some(color) = self.dot {
            x += GIT_GAP;
            painter.circle_filled(pos2(x + 3.0, cy), 3.0, color);
        }
        response
    }
}

/// Seta vertical pequena desenhada com o `painter` (a fonte padrão do egui não garante ↑ ↓).
fn paint_small_arrow(painter: &egui::Painter, center: egui::Pos2, up: bool, color: Color32) {
    let stroke = Stroke::new(1.4, color);
    let dir = if up { -1.0 } else { 1.0 };
    let tip = pos2(center.x, center.y + 4.0 * dir);
    let tail = pos2(center.x, center.y - 4.0 * dir);
    painter.line_segment([tail, tip], stroke);
    painter.line_segment([pos2(center.x - 3.0, tip.y - 3.0 * dir), tip], stroke);
    painter.line_segment([pos2(center.x + 3.0, tip.y - 3.0 * dir), tip], stroke);
}

/// Galley numa linha só, cortado com "…" se passar de `max_width`.
pub fn truncated_galley(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    truncated(ui, text, font, color, max_width)
}

/// Texto numa linha só, cortado com "…" se passar de `max_width`.
fn truncated(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.painter().layout_job(job)
}

/// Tipo de ícone vetorial para blocos de raciocínio e ferramentas na transcrição.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToolIcon {
    Thinking,
    Read,
    Write,
    Run,
    Search,
    Other,
}

impl ToolIcon {
    pub fn for_tool(name: &str, summary: &str) -> Self {
        let lower = name.to_lowercase();
        if matches!(
            lower.as_str(),
            "bash" | "run_command" | "command" | "execute" | "shell"
        ) || summary.starts_with("Rodar")
        {
            Self::Run
        } else if matches!(
            lower.as_str(),
            "write" | "edit" | "multiedit" | "write_file" | "edit_file" | "notebookedit"
        ) || summary.starts_with("Escrever")
            || summary.starts_with("Editar")
        {
            Self::Write
        } else if matches!(
            lower.as_str(),
            "read" | "read_file" | "view_file" | "read_resource"
        ) || summary.starts_with("Ler")
        {
            Self::Read
        } else if matches!(
            lower.as_str(),
            "grep" | "glob" | "search_web" | "websearch" | "webfetch" | "find_by_name"
        ) || summary.starts_with("Buscar")
        {
            Self::Search
        } else {
            Self::Other
        }
    }
}

/// Desenha um ícone Solar de ferramenta dentro de um retângulo já posicionado.
pub fn paint_tool_icon_in(ui: &Ui, kind: ToolIcon, rect: Rect, color: Color32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let icon = match kind {
        ToolIcon::Thinking => SolarIcon::Thinking,
        ToolIcon::Read => SolarIcon::Read,
        ToolIcon::Write => SolarIcon::Write,
        ToolIcon::Run => SolarIcon::Run,
        ToolIcon::Search => SolarIcon::Search,
        ToolIcon::Other => SolarIcon::Other,
    };
    paint_solar_icon(ui, icon, rect, color);
}

/// Seta de recolher usando Solar Icons (a fonte padrão do egui não tem ▸/▾).
pub fn collapse_arrow(ui: &mut Ui, collapsed: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let icon = if collapsed {
        SolarIcon::ArrowRight
    } else {
        SolarIcon::ArrowDown
    };
    paint_solar_icon(ui, icon, rect, ui.visuals().weak_text_color());
}

pub fn monogram(ui: &mut Ui, name: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_monogram(ui.painter(), rect, name);
    response
}

/// Desenha o monograma do projeto num retângulo já alocado (a fonte acompanha o lado menor).
pub fn paint_monogram(painter: &egui::Painter, rect: Rect, name: &str) {
    let [r, g, b] = identity::PROJECT_COLORS[identity::color_index(name)];
    let color = Color32::from_rgb(r, g, b);
    painter.rect_filled(
        rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(r, g, b, 36),
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        identity::monogram(name),
        FontId::monospace(rect.width().min(rect.height()) * 0.5),
        color,
    );
}

#[derive(Clone, Copy, Default)]
pub struct RowStyle {
    pub selected: bool,
    /// Parte de uma seleção múltipla (Shift+Click / Ctrl+Click).
    pub multi_selected: bool,
    /// Arquivada: título esmaecido.
    pub dimmed: bool,
    pub status: RowStatus,
}

/// Estado do chat da conversa, mostrado na linha da sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RowStatus {
    #[default]
    None,
    /// Turno rodando: o logo vira um ponto pulsante na assinatura do provider da conversa.
    Running,
    /// Esperando aprovação: ponto âmbar antes do tempo.
    Approval,
    /// Esperando uma resposta (pergunta, plano, formulário): o mesmo ponto âmbar.
    Question,
    /// Terminou e ainda não foi vista: ponto na assinatura antes do tempo.
    Unseen,
}

/// Linha da sidebar (30 px): logo do provider (ou ponto pulsante enquanto responde), título
/// truncado e tempo compacto à direita.
pub fn thread_row(ui: &mut Ui, thread: &Thread, style: RowStyle, now: DateTime<Utc>) -> Response {
    let RowStyle {
        selected,
        multi_selected,
        dimmed,
        status,
    } = style;
    let height = 30.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        Sense::click_and_drag(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // A assinatura é a do provider desta conversa, não a da conversa aberta.
    let accent = style::accent_of(thread.provider);
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("row_hover", thread.provider, &thread.id)),
        response.hovered(),
        0.12,
    );
    if multi_selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), style::accent_soft(ui));
        let bar = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.top() + 6.0),
            pos2(rect.left() + 3.0, rect.bottom() - 6.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), style::accent(ui));
    } else if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), style::BG_SURFACE);
    } else if hover_t > 0.01 {
        let fill = style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, hover_t);
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    }

    let pad = 8.0;
    let icon = 14.0;
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + pad + icon / 2.0, rect.center().y),
        Vec2::splat(icon),
    );
    if status == RowStatus::Running {
        // Ponto pulsante: só pede quadros enquanto o turno roda.
        let t = ui.input(|i| i.time) as f32;
        let pulse = 0.5 + 0.5 * (t * std::f32::consts::TAU / 1.0).sin();
        let c = icon_rect.center();
        // Halo que se expande até a borda do ícone e some, mais o núcleo respirando.
        ui.painter().circle_filled(
            c,
            3.0 + 4.0 * pulse,
            accent.gamma_multiply(0.55 * (1.0 - pulse)),
        );
        ui.painter().circle_filled(
            c,
            3.0 + 1.0 * pulse,
            accent.gamma_multiply(0.7 + 0.3 * pulse),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    } else {
        paint_logo(ui, thread.provider, icon_rect);
    }

    let font = FontId::proportional(13.0);
    let weak = style::TEXT_MUTED;
    let time = ui.painter().layout_no_wrap(
        time_fmt::compact_since(thread.last_activity, now),
        FontId::proportional(11.5),
        weak,
    );
    let time_pos = pos2(
        rect.right() - pad - time.size().x,
        rect.center().y - time.size().y / 2.0,
    );
    let title_left = icon_rect.right() + 8.0;
    let mut title_right = time_pos.x - 10.0;
    let dot = match status {
        RowStatus::Approval | RowStatus::Question => Some(style::AMBER),
        RowStatus::Unseen => Some(accent),
        RowStatus::None | RowStatus::Running => None,
    };
    if let Some(color) = dot {
        ui.painter()
            .circle_filled(pos2(time_pos.x - 9.0, rect.center().y), 3.5, color);
        title_right -= 14.0;
    }
    let title_color = if dimmed {
        style::TEXT_MUTED
    } else if selected {
        style::TEXT_PRIMARY
    } else {
        Color32::from_gray(214)
    };
    let title = truncated(
        ui,
        &thread.title,
        font,
        title_color,
        title_right - title_left,
    );
    ui.painter().galley(
        pos2(title_left, rect.center().y - title.size().y / 2.0),
        title,
        Color32::WHITE,
    );
    ui.painter().galley(time_pos, time, weak);

    match status {
        RowStatus::Approval => response.on_hover_text(format!(
            "{}
Aguardando aprovação",
            thread.title
        )),
        RowStatus::Question => response.on_hover_text(format!(
            "{}
Aguardando sua resposta",
            thread.title
        )),
        _ => response.on_hover_text(&thread.title),
    }
}

/// Uma janela de cota: rótulo, barra animada de "restante" com o tracinho bem visível do ritmo e %.
pub fn usage_bar(
    ui: &mut Ui,
    provider: Provider,
    account: Option<&str>,
    group: Option<&str>,
    window: &UsageWindow,
    now: DateTime<Utc>,
    extra: Option<&str>,
) -> Response {
    let forecast = pace::forecast(window, now);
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
    let anim_frac = ui.ctx().animate_value_with_time(
        ui.make_persistent_id(("usage_bar", provider, account, group, &window.label)),
        remaining as f32 / 100.0,
        0.22,
    );

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let font = FontId::proportional(12.0);
        let label_w = 64.0;
        let pct_w = 36.0;

        let label = truncated(
            ui,
            &window.label,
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
        let accent_color = if critical {
            style::RED
        } else if matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead)) {
            style::AMBER
        } else {
            style::TEXT_SECONDARY
        };
        let pct_color = if critical {
            style::RED
        } else if matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead)) {
            style::AMBER
        } else {
            style::TEXT_PRIMARY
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
            let galley = truncated(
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
        ui.strong(format!("{}: {remaining:.0}% restante", window.label));
        if window.not_started {
            ui.label("Janela ainda não iniciada");
        } else if let Some(p) = pace {
            let color = match p.status {
                PaceStatus::Ahead => style::AMBER,
                _ => ui.visuals().text_color(),
            };
            ui.colored_label(
                color,
                format!(
                    "{} · {:.0}% da janela restante",
                    p.status.label(),
                    p.window_remaining_percent()
                ),
            );
        }
        if let Some(text) = &forecast {
            ui.label(format!("Previsão: {text}"));
        }
        if let Some(reset) = window.resets_at {
            ui.label(format!(
                "Reseta em {} · {}",
                time_fmt::until(reset, now),
                time_fmt::short_local(reset)
            ));
        }
        if let Some(extra) = extra {
            ui.separator();
            ui.label(RichText::new(extra).weak());
        }
    })
}

/// Canto superior esquerdo de um popover de tamanho `size` acima de `anchor`, centralizado nele
/// e a `gap` de distância. Desliza para dentro de `bounds` quando não cabe centralizado; se não
/// couber acima, encosta no topo de `bounds`.
pub fn anchor_above_centered(
    anchor: eframe::egui::Rect,
    size: eframe::egui::Vec2,
    bounds: eframe::egui::Rect,
    gap: f32,
) -> eframe::egui::Pos2 {
    let max_x = (bounds.right() - size.x).max(bounds.left());
    let x = (anchor.center().x - size.x / 2.0).clamp(bounds.left(), max_x);
    let max_y = (bounds.bottom() - size.y).max(bounds.top());
    let y = (anchor.top() - gap - size.y).clamp(bounds.top(), max_y);
    eframe::egui::pos2(x, y)
}

#[cfg(test)]
mod anchor_tests {
    use super::anchor_above_centered;
    use eframe::egui::{Rect, pos2, vec2};

    fn bounds() -> Rect {
        Rect::from_min_max(pos2(8.0, 8.0), pos2(792.0, 592.0))
    }

    #[test]
    fn centraliza_acima_quando_cabe() {
        let anchor = Rect::from_min_size(pos2(380.0, 500.0), vec2(40.0, 26.0));
        let p = anchor_above_centered(anchor, vec2(320.0, 300.0), bounds(), 6.0);
        assert_eq!(p, pos2(240.0, 194.0));
    }

    #[test]
    fn desliza_nas_bordas() {
        let left = Rect::from_min_size(pos2(10.0, 500.0), vec2(40.0, 26.0));
        assert_eq!(
            anchor_above_centered(left, vec2(320.0, 300.0), bounds(), 6.0).x,
            8.0
        );
        let right = Rect::from_min_size(pos2(760.0, 500.0), vec2(30.0, 26.0));
        assert_eq!(
            anchor_above_centered(right, vec2(320.0, 300.0), bounds(), 6.0).x,
            792.0 - 320.0
        );
    }

    #[test]
    fn nunca_sai_dos_limites() {
        let b = bounds();
        for (ax, ay, w, h) in [
            (0.0, 0.0, 320.0, 300.0),
            (780.0, 20.0, 320.0, 700.0),
            (400.0, 100.0, 900.0, 300.0),
        ] {
            let anchor = Rect::from_min_size(pos2(ax, ay), vec2(20.0, 20.0));
            let p = anchor_above_centered(anchor, vec2(w, h), b, 6.0);
            assert!(p.x >= b.left() && p.y >= b.top(), "{p:?}");
            if w <= b.width() {
                assert!(p.x + w <= b.right(), "{p:?}");
            }
            if h <= b.height() {
                assert!(p.y + h <= b.bottom(), "{p:?}");
            }
        }
    }

    #[test]
    fn barras_de_contas_diferentes_nao_compartilham_animacao() {
        let ctx = eframe::egui::Context::default();
        let now = chrono::Utc::now();
        let w_default = crate::model::UsageWindow {
            label: "Semanal".into(),
            kind: crate::model::WindowKind::Weekly,
            used_percent: 76.0,
            resets_at: None,
            not_started: false,
        };
        let w_other = crate::model::UsageWindow {
            label: "Semanal".into(),
            kind: crate::model::WindowKind::Weekly,
            used_percent: 0.0,
            resets_at: None,
            not_started: false,
        };
        let mut id_default = None;
        let mut id_other = None;
        for step in 0..4 {
            let input = eframe::egui::RawInput {
                time: Some(step as f64 * 0.5),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                super::usage_bar(
                    ui,
                    crate::model::Provider::Antigravity,
                    None,
                    Some("Gemini"),
                    &w_default,
                    now,
                    None,
                );
                super::usage_bar(
                    ui,
                    crate::model::Provider::Antigravity,
                    Some("conta-b"),
                    Some("Gemini"),
                    &w_other,
                    now,
                    None,
                );
                id_default = Some(ui.make_persistent_id((
                    "usage_bar",
                    crate::model::Provider::Antigravity,
                    Option::<&str>::None,
                    Some("Gemini"),
                    "Semanal",
                )));
                id_other = Some(ui.make_persistent_id((
                    "usage_bar",
                    crate::model::Provider::Antigravity,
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
