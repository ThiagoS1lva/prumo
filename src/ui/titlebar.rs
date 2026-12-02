//! Barra de título customizada (janela sem bordas nativas, estilo T3 Code):
//! - esquerda: alternar sidebar + logo/nome do Prumo + breadcrumb `projeto / conversa`;
//! - direita: alternar painel de cotas + controles nativos (minimizar, maximizar, fechar);
//! - arrastar na área livre move a janela; duplo clique maximiza/restaura; bordas redimensionam.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Rect, ResizeDirection, Response,
    RichText, Sense, Stroke, Ui, Vec2, ViewportCommand, pos2,
};

use crate::app::PrumoApp;
use crate::projects::project_name;
use crate::ui::{style, widgets};

const TITLEBAR_HEIGHT: f32 = 38.0;

impl PrumoApp {
    pub(crate) fn titlebar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !is_maximized {
            handle_window_resize(&ctx);
        }

        // Breadcrumb da conversa selecionada: (nome do projeto, título).
        let breadcrumb = self.selected.as_ref().and_then(|(_, id)| {
            let thread = self.selected_thread();
            let chat = self.chats.get(id);
            let cwd = thread
                .map(|t| t.cwd.clone())
                .or_else(|| chat.map(|c| c.cwd.clone()))?;
            let project = self
                .views
                .iter()
                .find(|v| v.threads.iter().any(|t| t.id == *id))
                .map(|v| v.name.clone())
                .unwrap_or_else(|| project_name(&cwd));
            let title = thread
                .map(|t| t.title.clone())
                .or_else(|| chat.and_then(|c| c.title.clone()))
                .unwrap_or_else(|| "Nova conversa".into());
            Some((project, title))
        });

        egui::Panel::top("titlebar")
            .exact_size(TITLEBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(style::BG_SIDEBAR)
                    .stroke(Stroke::new(1.0, style::BORDER))
                    .inner_margin(Margin {
                        left: 10,
                        right: 4,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                // Interação de arraste registrada ANTES dos botões para que os botões desenhados
                // depois sempre vençam o hit-test do egui.
                let full_rect = ui.max_rect();
                let drag_resp = ui.interact(
                    full_rect,
                    ui.scope_id().with("titlebar_drag"),
                    Sense::click_and_drag(),
                );
                let mut interactive_rects: Vec<Rect> = Vec::new();

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // Botão de alternar a sidebar esquerda.
                    let left_toggle = panel_toggle_button(ui, true, self.show_sidebar)
                        .on_hover_text("Mostrar/ocultar barra lateral");
                    interactive_rects.push(left_toggle.rect);
                    if left_toggle.clicked() {
                        self.show_sidebar = !self.show_sidebar;
                    }

                    // Ícone do Prumo (prumo dourado vetorial) + nome.
                    paint_prumo_mark(ui);
                    ui.label(
                        RichText::new("Prumo")
                            .font(FontId::new(13.5, style::bold_family()))
                            .color(style::TEXT_PRIMARY),
                    )
                    .on_hover_text(concat!("Prumo v", env!("CARGO_PKG_VERSION")));

                    // Breadcrumb `projeto / conversa`.
                    if let Some((project, title)) = &breadcrumb {
                        ui.add_space(6.0);
                        let (div_rect, _) =
                            ui.allocate_exact_size(egui::vec2(1.0, 16.0), Sense::hover());
                        ui.painter().vline(
                            div_rect.center().x,
                            div_rect.y_range(),
                            Stroke::new(1.0, style::BORDER_STRONG),
                        );
                        ui.add_space(6.0);
                        widgets::monogram(ui, project, 18.0);
                        ui.label(
                            RichText::new(project)
                                .size(13.0)
                                .color(style::TEXT_SECONDARY),
                        );
                        ui.label(RichText::new("/").size(13.0).color(style::TEXT_MUTED));
                        let max_title_w = (ui.available_width() - 180.0).max(80.0);
                        ui.add_sized(
                            [max_title_w, 20.0],
                            egui::Label::new(
                                RichText::new(title)
                                    .font(FontId::new(13.0, style::bold_family()))
                                    .color(style::TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                    }

                    // Direita: controles da janela + alternar painel de cotas.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;

                        let close_btn = window_button(ui, WindowBtn::Close);
                        interactive_rects.push(close_btn.rect);
                        if close_btn.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }

                        let max_btn = window_button(
                            ui,
                            if is_maximized {
                                WindowBtn::Restore
                            } else {
                                WindowBtn::Maximize
                            },
                        );
                        interactive_rects.push(max_btn.rect);
                        if max_btn.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                        }

                        let min_btn = window_button(ui, WindowBtn::Minimize);
                        interactive_rects.push(min_btn.rect);
                        if min_btn.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }

                        ui.add_space(6.0);
                        let usage_toggle = icon_toggle_button(
                            ui,
                            widgets::SolarIcon::Gauge,
                            self.show_usage_panel,
                            None,
                        )
                        .on_hover_text("Cotas e contexto");
                        interactive_rects.push(usage_toggle.rect);
                        if usage_toggle.clicked() {
                            self.show_usage_panel = !self.show_usage_panel;
                        }

                        let ci_dot = self
                            .active_ci_state()
                            .map(crate::ui::github_panel::ci_color);
                        let gh_hover = match self.active_ci_state() {
                            Some(crate::sources::github::CiState::Success) => "GitHub · CI passou",
                            Some(crate::sources::github::CiState::Pending) => {
                                "GitHub · CI em andamento"
                            }
                            Some(crate::sources::github::CiState::Failure) => "GitHub · CI falhou",
                            None => "GitHub (PR e CI)",
                        };
                        let github_toggle = icon_toggle_button(
                            ui,
                            widgets::SolarIcon::Github,
                            self.show_github_panel,
                            ci_dot,
                        )
                        .on_hover_text(gh_hover);
                        interactive_rects.push(github_toggle.rect);
                        if github_toggle.clicked() {
                            self.show_github_panel = !self.show_github_panel;
                        }

                        let changes_toggle = icon_toggle_button(
                            ui,
                            widgets::SolarIcon::Changes,
                            self.changes.open,
                            None,
                        )
                        .on_hover_text("Alterações do projeto (Ctrl+Shift+G)");
                        interactive_rects.push(changes_toggle.rect);
                        if changes_toggle.clicked() {
                            self.actions.push(crate::app::Action::ToggleChanges(None));
                        }
                    });
                });

                let pointer_on_btn = ctx.input(|i| {
                    i.pointer
                        .interact_pos()
                        .is_some_and(|p| interactive_rects.iter().any(|r| r.contains(p)))
                });
                if !pointer_on_btn {
                    if drag_resp.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                    } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                }
            });
    }
}

/// Losango dourado do Prumo desenhado em vetor (16×16).
fn paint_prumo_mark(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let c = rect.center();
    // Fio do prumo acima.
    p.line_segment(
        [pos2(c.x, rect.top() + 1.0), pos2(c.x, c.y - 3.5)],
        Stroke::new(1.2, style::TEXT_MUTED),
    );
    // Peso do prumo (losango âmbar).
    let pts = vec![
        pos2(c.x, c.y - 3.5),
        pos2(c.x + 4.5, c.y + 1.0),
        pos2(c.x, c.y + 6.5),
        pos2(c.x - 4.5, c.y + 1.0),
    ];
    p.add(egui::Shape::convex_polygon(pts, style::AMBER, Stroke::NONE));
}

/// Botão de ícone de painel lateral (esquerda ou direita) com Solar Icons.
fn panel_toggle_button(ui: &mut Ui, left_side: bool, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_SURFACE_HOVER
        } else if active {
            style::BG_SURFACE
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let color = if active || resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_MUTED
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
        widgets::paint_solar_icon_ex(
            ui,
            widgets::SolarIcon::Sidebar,
            icon_rect,
            color,
            !left_side,
        );
    }
    resp
}

/// Botão de ícone que liga e desliga um painel (Cotas, GitHub, Alterações) na barra superior.
fn icon_toggle_button(
    ui: &mut Ui,
    icon: widgets::SolarIcon,
    active: bool,
    status_dot: Option<Color32>,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_SURFACE_HOVER
        } else if active {
            style::BG_SURFACE_ACTIVE
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let color = if active {
            style::ACCENT
        } else if resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_MUTED
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
        widgets::paint_solar_icon(ui, icon, icon_rect, color);
        if let Some(dot) = status_dot {
            let c = pos2(rect.right() - 5.5, rect.top() + 5.5);
            ui.painter().circle_filled(c, 3.8, style::BG_SIDEBAR);
            ui.painter().circle_filled(c, 2.7, dot);
        }
    }
    resp
}

#[derive(Clone, Copy)]
enum WindowBtn {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn window_button(ui: &mut Ui, kind: WindowBtn) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 28.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let hover_bg = match kind {
            WindowBtn::Close => Color32::from_rgb(212, 62, 62),
            _ => style::BG_SURFACE_HOVER,
        };
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), hover_bg);
        }
        let color = if resp.hovered() {
            Color32::WHITE
        } else {
            style::TEXT_SECONDARY
        };
        let p = ui.painter();
        let c = rect.center();
        let stroke = Stroke::new(1.25, color);
        match kind {
            WindowBtn::Minimize => {
                p.line_segment([pos2(c.x - 5.0, c.y), pos2(c.x + 5.0, c.y)], stroke);
            }
            WindowBtn::Maximize => {
                let r = Rect::from_center_size(c, Vec2::splat(9.0));
                p.rect_stroke(r, CornerRadius::same(1), stroke, egui::StrokeKind::Middle);
            }
            WindowBtn::Restore => {
                let front = Rect::from_center_size(c + egui::vec2(-1.2, 1.2), Vec2::splat(7.5));
                p.rect_stroke(
                    front,
                    CornerRadius::same(1),
                    stroke,
                    egui::StrokeKind::Middle,
                );
                p.line_segment(
                    [
                        pos2(front.left() + 2.0, front.top() - 2.2),
                        pos2(front.right() + 2.2, front.top() - 2.2),
                    ],
                    stroke,
                );
                p.line_segment(
                    [
                        pos2(front.right() + 2.2, front.top() - 2.2),
                        pos2(front.right() + 2.2, front.bottom() - 2.0),
                    ],
                    stroke,
                );
            }
            WindowBtn::Close => {
                let d = 4.5;
                p.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], stroke);
                p.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], stroke);
            }
        }
    }
    resp
}

/// Redimensionamento nas 8 bordas/cantos para janela sem moldura nativa.
fn handle_window_resize(ctx: &egui::Context) {
    let screen = ctx.content_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let edge = 4.0;
    // Não intercepta cliques sobre os botões da janela no canto superior direito.
    if pos.y - screen.top() < TITLEBAR_HEIGHT && screen.right() - pos.x < 120.0 {
        return;
    }
    let left = pos.x - screen.left() <= edge;
    let right = screen.right() - pos.x <= edge;
    let top = pos.y - screen.top() <= edge;
    let bottom = screen.bottom() - pos.y <= edge;

    let (dir, cursor) = match (left, right, top, bottom) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, _, _, _) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, true, _, _) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ => return,
    };

    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}
