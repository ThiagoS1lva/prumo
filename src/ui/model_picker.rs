//! Popover unificado de seleção de provider, favoritos, modelo e esforço (3 colunas):
//! - esquerda: ícones de Favoritos (estrela), Claude e Antigravity;
//! - centro: busca + lista de modelos com estrela para favoritar e atalho Ctrl+1..9;
//! - direita: níveis de esforço do provider atual.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Margin, Rect, Response, RichText,
    Sense, Stroke, Ui, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::session::SelectOption;
use crate::chat::{EFFORTS, MODELS};
use crate::model::Provider;
use crate::ui::{style, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickerTab {
    #[default]
    Favorites,
    Provider(Provider),
}

/// Chave estável de um modelo nos favoritos (`"claude:opus"`, `"antigravity:gemini-4-neon"`, ...).
pub fn favorite_key(provider: Provider, model: Option<&str>) -> String {
    format!("{}:{}", provider.slug(), model.unwrap_or(""))
}

pub fn parse_favorite_key(key: &str) -> Option<(Provider, Option<String>)> {
    let (p, m) = key.split_once(':')?;
    let provider = match p {
        "claude" => Provider::Claude,
        "antigravity" => Provider::Antigravity,
        _ => return None,
    };
    let model = if m.is_empty() {
        None
    } else {
        Some(m.to_string())
    };
    Some((provider, model))
}

struct PickerEntry {
    provider: Provider,
    value: Option<String>,
    label: String,
    fav_key: String,
}

pub(crate) struct PickerContext<'a> {
    pub id: &'a str,
    pub provider: Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub live_models: &'a [SelectOption],
    pub live_efforts: &'a [SelectOption],
    pub can_switch_provider: bool,
}

impl PrumoApp {
    /// Atalhos `Ctrl+1`..`Ctrl+9` para pular direto para o N-ésimo modelo favorito.
    pub(crate) fn handle_favorite_shortcuts(&mut self, ui: &egui::Ui, id: &str) {
        let keys = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        let pressed = ui.input(|i| {
            if !i.modifiers.command {
                return None;
            }
            keys.iter().position(|&k| i.key_pressed(k))
        });
        if let Some(idx) = pressed
            && let Some(key) = self.config.favorite_models.get(idx)
            && let Some((provider, model)) = parse_favorite_key(key)
        {
            self.actions
                .push(Action::PickChatModel(id.into(), provider, model));
        }
    }

    /// Botão compacto `[logo] Modelo · Esforço` + popover unificado acima do botão.
    pub(crate) fn model_effort_picker(&mut self, ui: &mut Ui, ctx: PickerContext<'_>) {
        let PickerContext {
            id,
            provider,
            model,
            effort,
            live_models,
            live_efforts,
            can_switch_provider,
        } = ctx;
        let model_label = live_models
            .iter()
            .find(|o| o.value == model)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| default_model_label(provider, model.as_deref()));
        let effort_label = live_efforts
            .iter()
            .find(|o| o.value == effort)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| default_effort_label(provider, effort.as_deref()));

        let pill_text = if effort.is_some() {
            format!("{model_label} · {effort_label}")
        } else {
            model_label.clone()
        };

        let btn = picker_pill_button(ui, provider, &pill_text);
        if btn.clicked() {
            self.picker_search.clear();
            // Abre em Favoritos se houver algum; senão, direto no provider atual.
            if self.config.favorite_models.is_empty() || !can_switch_provider {
                self.picker_tab = PickerTab::Provider(provider);
            } else {
                self.picker_tab = PickerTab::Favorites;
            }
        }

        let claude_models = if provider == Provider::Claude && !live_models.is_empty() {
            live_models.to_vec()
        } else {
            claude_default_models()
        };
        let agy_models = if provider == Provider::Antigravity && !live_models.is_empty() {
            live_models.to_vec()
        } else {
            agy_default_models()
        };
        let efforts = if !live_efforts.is_empty() {
            live_efforts.to_vec()
        } else {
            default_efforts(provider)
        };

        egui::Popup::from_toggle_button_response(&btn)
            .align(egui::RectAlign::TOP_START)
            .gap(6.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                egui::Frame::new()
                    .fill(style::BG_SIDEBAR)
                    .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(0)),
            )
            .show(|ui| {
                ui.set_width(476.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                    // 1. Rail lateral (Favoritos, Claude, Antigravity)
                    ui.allocate_ui_with_layout(
                        egui::vec2(44.0, 290.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.add_space(10.0);
                            if rail_star_button(ui, self.picker_tab == PickerTab::Favorites)
                                .on_hover_text("Favoritos (Ctrl+1..9)")
                                .clicked()
                            {
                                self.picker_tab = PickerTab::Favorites;
                            }
                            ui.add_space(6.0);
                            for p in [Provider::Claude, Provider::Antigravity] {
                                let active = self.picker_tab == PickerTab::Provider(p);
                                if rail_provider_button(ui, p, active)
                                    .on_hover_text(p.label())
                                    .clicked()
                                {
                                    self.picker_tab = PickerTab::Provider(p);
                                }
                                ui.add_space(4.0);
                            }
                        },
                    );

                    vertical_divider(ui, 290.0);

                    // 2. Coluna central: busca + lista de modelos
                    ui.allocate_ui_with_layout(
                        egui::vec2(268.0, 290.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add_space(8.0);
                            // Campo de busca com lupa desenhada e sublinhado azul no foco.
                            let search_id = ui.make_persistent_id(("picker_search", id));
                            let search_focused = ui.memory(|m| m.has_focus(search_id));
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                draw_search_icon(ui);
                                ui.add_space(4.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.picker_search)
                                        .id(search_id)
                                        .frame(egui::Frame::NONE)
                                        .hint_text(
                                            RichText::new("Buscar modelos…")
                                                .color(style::TEXT_MUTED),
                                        )
                                        .desired_width(224.0),
                                );
                            });
                            ui.add_space(4.0);
                            let line_color = if search_focused {
                                style::ACCENT
                            } else {
                                style::BORDER
                            };
                            let rect = ui.available_rect_before_wrap();
                            ui.painter().hline(
                                (rect.left() + 10.0)..=(rect.right() - 10.0),
                                rect.top(),
                                Stroke::new(1.0, line_color),
                            );
                            ui.add_space(6.0);

                            let query = self.picker_search.trim().to_lowercase();
                            let entries = build_entries(
                                self.picker_tab,
                                &query,
                                &self.config.favorite_models,
                                &claude_models,
                                &agy_models,
                            );

                            egui::ScrollArea::vertical()
                                .id_salt(("picker_models", id))
                                .max_height(240.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    if entries.is_empty() {
                                        ui.add_space(28.0);
                                        ui.vertical_centered(|ui| {
                                            let msg = if self.picker_tab == PickerTab::Favorites
                                                && query.is_empty()
                                            {
                                                "Clique na estrela de um modelo\npara favoritar aqui."
                                            } else {
                                                "Nenhum modelo encontrado."
                                            };
                                            ui.label(
                                                RichText::new(msg)
                                                    .size(12.0)
                                                    .color(style::TEXT_MUTED),
                                            );
                                        });
                                        return;
                                    }

                                    for entry in &entries {
                                        let is_selected =
                                            entry.provider == provider && entry.value == model;
                                        let fav_idx = self
                                            .config
                                            .favorite_models
                                            .iter()
                                            .position(|k| k == &entry.fav_key);
                                        let allowed =
                                            can_switch_provider || entry.provider == provider;
                                        let shortcut = (self.picker_tab == PickerTab::Favorites
                                            && query.is_empty())
                                        .then_some(fav_idx)
                                        .flatten()
                                        .filter(|&i| i < 9)
                                        .map(|i| format!("Ctrl+{}", i + 1));

                                        let (row_clicked, star_clicked) = model_row(
                                            ui,
                                            entry.provider,
                                            &entry.label,
                                            is_selected,
                                            fav_idx.is_some(),
                                            shortcut.as_deref(),
                                            allowed,
                                        );
                                        if star_clicked {
                                            self.actions.push(Action::ToggleFavoriteModel(
                                                entry.fav_key.clone(),
                                            ));
                                        } else if row_clicked && allowed {
                                            // Não fecha o popover: permite escolher modelo e esforço juntos.
                                            self.actions.push(Action::PickChatModel(
                                                id.into(),
                                                entry.provider,
                                                entry.value.clone(),
                                            ));
                                        }
                                    }
                                });
                        },
                    );

                    vertical_divider(ui, 290.0);

                    // 3. Coluna direita: esforço (Thinking Level)
                    ui.allocate_ui_with_layout(
                        egui::vec2(162.0, 290.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new("Esforço")
                                        .size(12.5)
                                        .strong()
                                        .color(style::TEXT_SECONDARY),
                                );
                            });
                            ui.add_space(6.0);
                            let rect = ui.available_rect_before_wrap();
                            ui.painter().hline(
                                (rect.left() + 10.0)..=(rect.right() - 10.0),
                                rect.top(),
                                Stroke::new(1.0, style::BORDER),
                            );
                            ui.add_space(6.0);

                            for opt in &efforts {
                                let active = opt.value == effort;
                                if effort_row(ui, &opt.label, active).clicked() {
                                    // Mantém aberto até o usuário clicar fora.
                                    self.actions.push(Action::SetChatModelEffort(
                                        id.into(),
                                        model.clone(),
                                        opt.value.clone(),
                                    ));
                                }
                            }
                        },
                    );
                });
            });
    }
}

fn build_entries(
    tab: PickerTab,
    query: &str,
    favorites: &[String],
    claude_models: &[SelectOption],
    agy_models: &[SelectOption],
) -> Vec<PickerEntry> {
    let mut all: Vec<PickerEntry> = Vec::new();
    let push_list = |list: &[SelectOption], provider: Provider, dst: &mut Vec<PickerEntry>| {
        for opt in list {
            dst.push(PickerEntry {
                provider,
                fav_key: favorite_key(provider, opt.value.as_deref()),
                value: opt.value.clone(),
                label: opt.label.clone(),
            });
        }
    };

    if !query.is_empty() {
        push_list(claude_models, Provider::Claude, &mut all);
        push_list(agy_models, Provider::Antigravity, &mut all);
        all.retain(|e| {
            e.label.to_lowercase().contains(query)
                || e.provider.label().to_lowercase().contains(query)
        });
        return all;
    }

    match tab {
        PickerTab::Favorites => {
            for key in favorites {
                let Some((p, val)) = parse_favorite_key(key) else {
                    continue;
                };
                let list = match p {
                    Provider::Claude => claude_models,
                    Provider::Antigravity => agy_models,
                };
                let label = list
                    .iter()
                    .find(|o| o.value == val)
                    .map(|o| o.label.clone())
                    .unwrap_or_else(|| default_model_label(p, val.as_deref()));
                all.push(PickerEntry {
                    provider: p,
                    value: val,
                    label,
                    fav_key: key.clone(),
                });
            }
            all
        }
        PickerTab::Provider(Provider::Claude) => {
            push_list(claude_models, Provider::Claude, &mut all);
            all
        }
        PickerTab::Provider(Provider::Antigravity) => {
            push_list(agy_models, Provider::Antigravity, &mut all);
            all
        }
    }
}

fn picker_pill_button(ui: &mut Ui, provider: Provider, text: &str) -> Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, style::TEXT_PRIMARY);
    let width = 10.0 + 14.0 + 6.0 + galley.size().x + 18.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_SURFACE_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let icon =
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(14.0));
        widgets::paint_logo(ui, provider, icon);
        ui.painter().galley(
            pos2(icon.right() + 6.0, rect.center().y - galley.size().y / 2.0),
            galley,
            style::TEXT_PRIMARY,
        );
        // Setinha discreta apontando para cima.
        let cx = rect.right() - 9.0;
        let cy = rect.center().y;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                pos2(cx - 3.0, cy + 1.5),
                pos2(cx + 3.0, cy + 1.5),
                pos2(cx, cy - 2.0),
            ],
            style::TEXT_MUTED,
            Stroke::NONE,
        ));
    }
    resp
}

fn rail_star_button(ui: &mut Ui, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_SURFACE_HOVER);
        }
        draw_star(
            ui,
            rect.center(),
            7.5,
            active,
            if active {
                style::TEXT_PRIMARY
            } else {
                style::TEXT_MUTED
            },
        );
        if active {
            let bar = Rect::from_min_max(
                pos2(rect.right() + 1.0, rect.top() + 5.0),
                pos2(rect.right() + 3.5, rect.bottom() - 5.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), style::ACCENT);
        }
    }
    resp
}

fn rail_provider_button(ui: &mut Ui, provider: Provider, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() || active {
            let fill = if active {
                style::BG_SURFACE_ACTIVE
            } else {
                style::BG_SURFACE_HOVER
            };
            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        }
        let icon = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
        widgets::paint_logo(ui, provider, icon);
        if active {
            let bar = Rect::from_min_max(
                pos2(rect.right() + 1.0, rect.top() + 5.0),
                pos2(rect.right() + 3.5, rect.bottom() - 5.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), style::ACCENT);
        }
    }
    resp
}

/// Linha de modelo: `[logo] Nome [✓]` à esquerda e `[Ctrl+N] [★]` à direita.
fn model_row(
    ui: &mut Ui,
    provider: Provider,
    label: &str,
    selected: bool,
    favorited: bool,
    shortcut: Option<&str>,
    allowed: bool,
) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(260.0, 30.0), Sense::click());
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
        row_hovered && allowed,
        0.12,
    );
    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            let inner = rect.shrink2(egui::vec2(6.0, 1.0));
            ui.painter().rect_filled(
                inner,
                CornerRadius::same(6),
                style::lerp_color(Color32::TRANSPARENT, style::BG_SURFACE_HOVER, hover_t),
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
        let check_x = text_pos.x + text_galley.size().x + 8.0;
        ui.painter().galley(text_pos, text_galley, fg);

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
        resp.clone()
            .on_hover_text("Troca de provider disponível em conversas novas");
    }

    let clicked = resp.clicked();
    let star_clicked = clicked && star_hovered;
    let row_clicked = clicked && !star_hovered;
    (row_clicked, star_clicked)
}

fn effort_row(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(154.0, 30.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("effort_row_hover", label)),
        resp.hovered(),
        0.12,
    );
    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            let inner = rect.shrink2(egui::vec2(6.0, 1.0));
            ui.painter().rect_filled(
                inner,
                CornerRadius::same(6),
                style::lerp_color(Color32::TRANSPARENT, style::BG_SURFACE_HOVER, hover_t),
            );
        }
        let fg = if selected {
            Color32::WHITE
        } else {
            style::TEXT_SECONDARY
        };
        ui.painter().text(
            pos2(rect.left() + 14.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            fg,
        );
        if selected {
            draw_check(
                ui,
                pos2(rect.right() - 18.0, rect.center().y),
                style::TEXT_PRIMARY,
            );
        }
    }
    resp
}

fn vertical_divider(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, height), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, style::BORDER),
    );
}

fn draw_search_icon(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let c = rect.center() - egui::vec2(1.5, 1.5);
    let stroke = Stroke::new(1.4, style::TEXT_MUTED);
    ui.painter().circle_stroke(c, 4.2, stroke);
    ui.painter()
        .line_segment([c + egui::vec2(3.0, 3.0), c + egui::vec2(6.2, 6.2)], stroke);
}

fn draw_check(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    let p1 = pos2(center.x - 4.0, center.y + 0.5);
    let p2 = pos2(center.x - 1.0, center.y + 3.5);
    let p3 = pos2(center.x + 4.5, center.y - 3.0);
    ui.painter().line_segment([p1, p2], stroke);
    ui.painter().line_segment([p2, p3], stroke);
}

fn draw_star(ui: &Ui, center: egui::Pos2, r: f32, filled: bool, color: Color32) {
    let inner = r * 0.44;
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { r } else { inner };
        pts.push(pos2(
            center.x + rad * angle.cos(),
            center.y + rad * angle.sin(),
        ));
    }
    if filled {
        // Estrela de 5 pontas composta por 5 triângulos saindo do centro (evita artefato côncavo).
        for i in 0..10 {
            let a = pts[i];
            let b = pts[(i + 1) % 10];
            ui.painter().add(egui::Shape::convex_polygon(
                vec![center, a, b],
                color,
                Stroke::NONE,
            ));
        }
    } else {
        ui.painter()
            .add(egui::Shape::closed_line(pts, Stroke::new(1.2, color)));
    }
}

fn claude_default_models() -> Vec<SelectOption> {
    MODELS
        .iter()
        .map(|(v, l)| SelectOption {
            value: v.map(str::to_string),
            label: (*l).to_string(),
        })
        .collect()
}

fn agy_default_models() -> Vec<SelectOption> {
    let mut out = vec![SelectOption {
        value: None,
        label: "Padrão do Antigravity".into(),
    }];
    out.extend(DEFAULT_AGY_MODELS.iter().map(|(v, l)| SelectOption {
        value: Some((*v).to_string()),
        label: (*l).to_string(),
    }));
    out
}

fn default_efforts(provider: Provider) -> Vec<SelectOption> {
    match provider {
        Provider::Claude => EFFORTS
            .iter()
            .map(|(v, l)| SelectOption {
                value: v.map(str::to_string),
                label: (*l).to_string(),
            })
            .collect(),
        Provider::Antigravity => {
            let mut out = vec![SelectOption {
                value: None,
                label: "Padrão".into(),
            }];
            out.extend(DEFAULT_AGY_EFFORTS.iter().map(|(v, l)| SelectOption {
                value: Some((*v).to_string()),
                label: (*l).to_string(),
            }));
            out
        }
    }
}

fn default_model_label(provider: Provider, model: Option<&str>) -> String {
    match provider {
        Provider::Claude => crate::chat::model_label(model).to_string(),
        Provider::Antigravity => model
            .and_then(|id| {
                DEFAULT_AGY_MODELS
                    .iter()
                    .find(|(v, _)| *v == id)
                    .map(|(_, l)| (*l).to_string())
            })
            .or_else(|| model.map(str::to_string))
            .unwrap_or_else(|| "Padrão do Antigravity".into()),
    }
}

fn default_effort_label(provider: Provider, effort: Option<&str>) -> String {
    match provider {
        Provider::Claude => crate::chat::effort_label(effort).to_string(),
        Provider::Antigravity => effort
            .and_then(|id| {
                DEFAULT_AGY_EFFORTS
                    .iter()
                    .find(|(v, _)| *v == id)
                    .map(|(_, l)| (*l).to_string())
            })
            .or_else(|| effort.map(str::to_string))
            .unwrap_or_else(|| "Padrão".into()),
    }
}
