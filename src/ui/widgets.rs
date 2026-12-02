//! Widgets desenhados à mão: logo do provider, monograma do projeto, linha de thread e barra de
//! cota com o tracinho do ritmo.

use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke, Ui, Vec2,
    pos2,
    text::{LayoutJob, TextWrapping},
};

use crate::identity;
use crate::model::{Provider, Thread, UsageWindow};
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
    }
}

pub fn paint_logo(ui: &Ui, provider: Provider, rect: Rect) {
    egui::Image::new(logo(provider)).paint_at(ui, rect);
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

/// Desenha um ícone vetorial minimalista (14×14) para pensamento, leitura, escrita, execução ou busca.
pub fn paint_tool_icon(ui: &mut Ui, kind: ToolIcon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let c = rect.center();
    let stroke = Stroke::new(1.35, color);
    match kind {
        ToolIcon::Thinking => {
            // Estrela/faísca de 4 pontas minimalista (pensamento/raciocínio).
            let r = 5.5;
            let k = 1.6;
            let pts = vec![
                pos2(c.x, c.y - r),
                pos2(c.x + k, c.y - k),
                pos2(c.x + r, c.y),
                pos2(c.x + k, c.y + k),
                pos2(c.x, c.y + r),
                pos2(c.x - k, c.y + k),
                pos2(c.x - r, c.y),
                pos2(c.x - k, c.y - k),
            ];
            p.add(egui::Shape::closed_line(pts, stroke));
        }
        ToolIcon::Read => {
            // Folha de documento com duas linhas de texto.
            let doc = Rect::from_center_size(c, egui::vec2(9.5, 11.5));
            p.rect_stroke(doc, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            p.line_segment(
                [
                    pos2(doc.left() + 2.5, c.y - 1.5),
                    pos2(doc.right() - 2.5, c.y - 1.5),
                ],
                Stroke::new(1.1, color),
            );
            p.line_segment(
                [
                    pos2(doc.left() + 2.5, c.y + 1.8),
                    pos2(doc.right() - 3.5, c.y + 1.8),
                ],
                Stroke::new(1.1, color),
            );
        }
        ToolIcon::Write => {
            // Lápis diagonal minimalista.
            p.line_segment(
                [pos2(c.x - 4.0, c.y + 4.0), pos2(c.x + 3.5, c.y - 3.5)],
                stroke,
            );
            p.line_segment(
                [pos2(c.x + 1.5, c.y - 5.0), pos2(c.x + 5.0, c.y - 1.5)],
                Stroke::new(1.2, color),
            );
            p.line_segment(
                [pos2(c.x - 5.0, c.y + 5.0), pos2(c.x - 1.8, c.y + 4.2)],
                Stroke::new(1.2, color),
            );
        }
        ToolIcon::Run => {
            // Prompt de terminal `>_`.
            p.line_segment([pos2(c.x - 4.8, c.y - 3.2), pos2(c.x - 1.2, c.y)], stroke);
            p.line_segment([pos2(c.x - 1.2, c.y), pos2(c.x - 4.8, c.y + 3.2)], stroke);
            p.line_segment(
                [pos2(c.x + 0.5, c.y + 3.2), pos2(c.x + 5.0, c.y + 3.2)],
                stroke,
            );
        }
        ToolIcon::Search => {
            // Lupa.
            let lc = c - egui::vec2(1.2, 1.2);
            p.circle_stroke(lc, 3.6, stroke);
            p.line_segment(
                [lc + egui::vec2(2.6, 2.6), lc + egui::vec2(5.4, 5.4)],
                stroke,
            );
        }
        ToolIcon::Other => {
            p.circle_filled(c, 3.0, color);
        }
    }
}

/// Seta de recolher desenhada à mão (a fonte padrão do egui não tem ▸/▾).
pub fn collapse_arrow(ui: &mut Ui, collapsed: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    let c = rect.center();
    let s = 3.5;
    let points = if collapsed {
        vec![
            pos2(c.x - s * 0.6, c.y - s),
            pos2(c.x + s * 0.8, c.y),
            pos2(c.x - s * 0.6, c.y + s),
        ]
    } else {
        vec![
            pos2(c.x - s, c.y - s * 0.6),
            pos2(c.x + s, c.y - s * 0.6),
            pos2(c.x, c.y + s * 0.8),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        ui.visuals().weak_text_color(),
        Stroke::NONE,
    ));
}

/// Botão com uma engrenagem desenhada (a fonte padrão não tem o ⚙).
pub fn gear_button(ui: &mut Ui) -> Response {
    let resp = ui
        .add_sized(
            [26.0, 24.0],
            egui::Button::new("")
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(6)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let c = resp.rect.center();
    let color = if resp.hovered() {
        style::TEXT_PRIMARY
    } else {
        style::TEXT_SECONDARY
    };
    let painter = ui.painter();
    for k in 0..8 {
        let dir = Vec2::angled(k as f32 * std::f32::consts::FRAC_PI_4);
        painter.line_segment([c + dir * 3.5, c + dir * 6.0], Stroke::new(1.8, color));
    }
    painter.circle_stroke(c, 3.8, Stroke::new(1.6, color));
    resp
}

pub fn monogram(ui: &mut Ui, name: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let [r, g, b] = identity::PROJECT_COLORS[identity::color_index(name)];
    let color = Color32::from_rgb(r, g, b);
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(r, g, b, 36),
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        identity::monogram(name),
        FontId::monospace(size * 0.5),
        color,
    );
    response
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

/// Estado do chat da conversa, mostrado antes do tempo.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum RowStatus {
    #[default]
    None,
    /// Turno rodando: spinner.
    Running,
    /// Esperando aprovação: ponto âmbar.
    Approval,
    /// Terminou e ainda não foi vista: ponto azul.
    Unseen,
}

/// Linha da sidebar: logo do provider, título truncado e tempo compacto à direita.
pub fn thread_row(ui: &mut Ui, thread: &Thread, style: RowStyle, now: DateTime<Utc>) -> Response {
    let RowStyle {
        selected,
        multi_selected,
        dimmed,
        status,
    } = style;
    let height = 28.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("row_hover", thread.provider, &thread.id)),
        response.hovered(),
        0.12,
    );
    if multi_selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(91, 156, 246, 38),
        );
        let bar = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.top() + 5.0),
            pos2(rect.left() + 3.5, rect.bottom() - 5.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), style::ACCENT);
    } else if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), style::BG_SURFACE_ACTIVE);
        // Barra lateral sutil de acento indicando a conversa selecionada.
        let bar = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.top() + 5.0),
            pos2(rect.left() + 3.5, rect.bottom() - 5.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), style::ACCENT);
    } else if hover_t > 0.01 {
        let fill = style::lerp_color(Color32::TRANSPARENT, style::BG_SURFACE_HOVER, hover_t);
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    }

    let pad = 8.0;
    let icon = 14.0;
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + pad + icon / 2.0, rect.center().y),
        Vec2::splat(icon),
    );
    paint_logo(ui, thread.provider, icon_rect);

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
    if status != RowStatus::None {
        let c = pos2(time_pos.x - 10.0, rect.center().y);
        match status {
            RowStatus::Running => {
                egui::Spinner::new()
                    .size(11.0)
                    .paint_at(ui, Rect::from_center_size(c, Vec2::splat(11.0)));
            }
            RowStatus::Approval => {
                ui.painter().circle_filled(c, 4.0, style::AMBER);
            }
            RowStatus::Unseen => {
                ui.painter().circle_filled(c, 4.0, style::ACCENT);
            }
            RowStatus::None => {}
        }
        title_right -= 16.0;
    }
    let title_color = if dimmed {
        style::TEXT_MUTED
    } else if selected {
        style::TEXT_PRIMARY
    } else {
        Color32::from_rgb(212, 216, 224)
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

    response.on_hover_text(&thread.title)
}

/// Uma janela de cota: rótulo, barra animada de "restante" com o tracinho bem visível do ritmo e %.
pub fn usage_bar(
    ui: &mut Ui,
    provider: Provider,
    group: Option<&str>,
    window: &UsageWindow,
    now: DateTime<Utc>,
    extra: Option<&str>,
) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::hover());
    let pace = pace::compute(window, now);
    let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
    let anim_frac = ui.ctx().animate_value_with_time(
        ui.make_persistent_id(("usage_bar", provider, group, &window.label)),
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
            pos2(rect.left(), rect.center().y - label.size().y / 2.0),
            label,
            style::TEXT_SECONDARY,
        );

        let critical = remaining <= 15.0;
        let accent_color = if critical {
            style::RED
        } else if matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead)) {
            style::AMBER
        } else {
            Color32::from_rgb(225, 228, 235)
        };
        let pct_color = if critical {
            style::RED
        } else if matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead)) {
            style::AMBER
        } else {
            style::TEXT_PRIMARY
        };
        painter.text(
            pos2(rect.right(), rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{remaining:.0}%"),
            font,
            pct_color,
        );

        let bar = Rect::from_min_max(
            pos2(rect.left() + label_w, rect.center().y - 2.0),
            pos2(rect.right() - pct_w, rect.center().y + 2.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), style::BG_SURFACE_ACTIVE);
        if anim_frac > 0.002 {
            let mut fill = bar;
            fill.set_right(bar.left() + bar.width() * anim_frac);
            painter.rect_filled(fill, CornerRadius::same(2), accent_color);
        }
        // Tracinho vertical bem visível (claro, sobressaindo tanto na barra cheia quanto no trilho).
        if let Some(p) = pace {
            let x = bar.left() + bar.width() * (p.window_remaining_percent() as f32 / 100.0);
            painter.line_segment(
                [pos2(x, bar.top() - 4.0), pos2(x, bar.bottom() + 4.0)],
                Stroke::new(1.8, Color32::from_rgba_unmultiplied(215, 222, 235, 220)),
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
