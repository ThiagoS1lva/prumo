//! Seletor de modelo e esforço: um popover de uma coluna, centralizado acima do botão
//! (`widgets::anchor_above_centered`). Busca, Favoritos (`Ctrl+1..9`), os modelos de cada
//! provider (a troca de provider só em conversa nova) e o esforço segmentado no rodapé.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::session::SelectOption;
use crate::chat::{EFFORTS, MODELS};
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::ui::{style, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerTab {
    Favorites,
    Provider(Provider),
}

/// Chave estável de um modelo nos favoritos (`"claude:opus"`, `"antigravity:gemini-4-neon"`, ...).
pub fn favorite_key(provider: Provider, model: Option<&str>) -> String {
    format!("{}:{}", provider.slug(), model.unwrap_or(""))
}

pub fn parse_favorite_key(key: &str) -> Option<(Provider, Option<String>)> {
    let (p, m) = key.split_once(':')?;
    let provider = Provider::from_slug(p).filter(|p| Provider::ENABLED.contains(p))?;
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
        let lang = self.config.language;
        let PickerContext {
            id,
            provider,
            model,
            effort,
            live_models,
            live_efforts,
            can_switch_provider,
        } = ctx;
        let has_live_codex_models =
            provider == Provider::Codex && live_models.iter().any(|option| option.value.is_some());
        let preloaded_models;
        let preloaded_efforts;
        let (live_models, live_efforts) = if provider == Provider::Codex && !has_live_codex_models {
            preloaded_models = crate::chat::codex::model_options(&self.codex_models);
            preloaded_efforts =
                crate::chat::codex::effort_options(&self.codex_models, model.as_deref());
            (preloaded_models.as_slice(), preloaded_efforts.as_slice())
        } else {
            (live_models, live_efforts)
        };
        let model_label = live_models
            .iter()
            .find(|o| o.value == model)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| default_model_label(lang, provider, model.as_deref()));
        let effort_label = live_efforts
            .iter()
            .find(|o| o.value == effort)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| default_effort_label(lang, provider, effort.as_deref()));

        let pill_text = if effort.is_some() {
            format!("{model_label} · {effort_label}")
        } else {
            model_label.clone()
        };

        let btn = picker_pill_button(ui, provider, &pill_text);
        let open_id = ui.make_persistent_id(("model_picker_open", id));
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
        if btn.clicked() {
            open = !open;
            self.picker_search.clear();
        }
        if self.open_chat_model_picker.as_deref() == Some(id) {
            self.open_chat_model_picker = None;
            open = true;
            self.picker_search.clear();
        }
        if !open {
            ui.data_mut(|d| d.insert_temp(open_id, false));
            return;
        }

        let claude_models = if provider == Provider::Claude && !live_models.is_empty() {
            live_models.to_vec()
        } else {
            claude_default_models(lang)
        };
        let agy_models = if provider == Provider::Antigravity && !live_models.is_empty() {
            live_models.to_vec()
        } else {
            agy_default_models(lang)
        };
        let codex_models = if provider == Provider::Codex {
            live_models.to_vec()
        } else {
            crate::chat::codex::model_options(&self.codex_models)
        };
        let efforts = if !live_efforts.is_empty() {
            live_efforts.to_vec()
        } else {
            default_efforts(lang, provider)
        };

        // Centralizado acima do botão, dentro da área da conversa (margem de 8 px).
        // O `clip_rect` aqui é o do compositor; na vertical vale a janela (sem a barra de título).
        let clip = ui.clip_rect();
        let screen = ui.ctx().content_rect();
        let bounds = Rect::from_min_max(
            pos2(clip.left(), screen.top() + 40.0),
            pos2(clip.right(), btn.rect.bottom()),
        )
        .shrink(8.0);
        let width = PICKER_WIDTH.min(bounds.width());
        let height_id = open_id.with("altura");
        let last_height = ui.data(|d| d.get_temp::<f32>(height_id).unwrap_or(360.0));
        let pos =
            widgets::anchor_above_centered(btn.rect, Vec2::new(width, last_height), bounds, 6.0);
        let area = egui::Area::new(open_id.with("area"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                style::popover_frame().show(ui, |ui| {
                    ui.set_width(width - 2.0);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    self.picker_body(
                        ui,
                        PickerBody {
                            id,
                            provider,
                            model: &model,
                            effort: &effort,
                            can_switch_provider,
                            claude_models: &claude_models,
                            agy_models: &agy_models,
                            codex_models: &codex_models,
                            efforts: &efforts,
                        },
                    );
                });
            });
        let rect = area.response.rect;
        let outside = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !rect.contains(p) && !btn.rect.contains(p))
        });
        let esc = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if outside || esc {
            open = false;
        }
        ui.data_mut(|d| {
            d.insert_temp(open_id, open);
            d.insert_temp(height_id, rect.height());
        });
    }

    /// Busca, Favoritos, os modelos de cada provider e o esforço no rodapé.
    fn picker_body(&mut self, ui: &mut Ui, b: PickerBody<'_>) {
        let lang = self.config.language;
        let fav_title = lang.t("Favoritos", "Favorites");
        ui.add_space(8.0);
        let search_id = ui.make_persistent_id(("picker_search", b.id));
        let search_focused = ui.memory(|m| m.has_focus(search_id));
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            draw_search_icon(ui);
            ui.add_space(6.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.picker_search)
                    .id(search_id)
                    .frame(egui::Frame::NONE)
                    .hint_text(
                        RichText::new(lang.t("Buscar modelos…", "Search models…"))
                            .color(style::TEXT_MUTED),
                    )
                    .desired_width(ui.available_width() - 12.0),
            );
            if !search_focused && !resp.has_focus() && self.picker_search.is_empty() {
                resp.request_focus();
            }
        });
        ui.add_space(8.0);
        let rect = ui.available_rect_before_wrap();
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1.0, style::BORDER));
        ui.add_space(4.0);

        let query = self.picker_search.trim().to_lowercase();
        let mut sections: Vec<(Option<Provider>, &str, Vec<PickerEntry>)> = Vec::new();
        if !query.is_empty() {
            sections.push((
                None,
                "",
                build_entries(
                    lang,
                    PickerTab::Favorites,
                    &query,
                    &[],
                    b.claude_models,
                    b.agy_models,
                    b.codex_models,
                ),
            ));
        } else {
            if !self.config.favorite_models.is_empty() {
                sections.push((
                    None,
                    fav_title,
                    build_entries(
                        lang,
                        PickerTab::Favorites,
                        "",
                        &self.config.favorite_models,
                        b.claude_models,
                        b.agy_models,
                        b.codex_models,
                    ),
                ));
            }
            for p in [Provider::Claude, Provider::Antigravity, Provider::Codex] {
                if b.can_switch_provider || p == b.provider {
                    sections.push((
                        Some(p),
                        p.label(),
                        build_entries(
                            lang,
                            PickerTab::Provider(p),
                            "",
                            &[],
                            b.claude_models,
                            b.agy_models,
                            b.codex_models,
                        ),
                    ));
                }
            }
        }

        egui::ScrollArea::vertical()
            .id_salt(("picker_models", b.id))
            .max_height(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if sections.iter().all(|(_, _, e)| e.is_empty()) {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(lang.t("Nenhum modelo encontrado.", "No models found."))
                                .size(12.0)
                                .color(style::TEXT_MUTED),
                        );
                    });
                    ui.add_space(20.0);
                    return;
                }
                for (logo, title, entries) in &sections {
                    if !title.is_empty() {
                        section_header(ui, *logo, title);
                    }
                    let favorites = *title == fav_title;
                    for entry in entries {
                        let fav_idx = self
                            .config
                            .favorite_models
                            .iter()
                            .position(|k| k == &entry.fav_key);
                        let allowed = b.can_switch_provider || entry.provider == b.provider;
                        let shortcut = favorites
                            .then_some(fav_idx)
                            .flatten()
                            .filter(|&i| i < 9)
                            .map(|i| format!("Ctrl+{}", i + 1));
                        let (row_clicked, star_clicked) = model_row(
                            ui,
                            lang,
                            entry.provider,
                            &entry.label,
                            entry.provider == b.provider && &entry.value == b.model,
                            fav_idx.is_some(),
                            shortcut.as_deref(),
                            allowed,
                        );
                        if star_clicked {
                            self.actions
                                .push(Action::ToggleFavoriteModel(entry.fav_key.clone()));
                        } else if row_clicked && allowed {
                            // Não fecha: dá para escolher modelo e esforço juntos.
                            self.actions.push(Action::PickChatModel(
                                b.id.into(),
                                entry.provider,
                                entry.value.clone(),
                            ));
                        }
                    }
                    ui.add_space(4.0);
                }
            });

        if b.efforts.is_empty() {
            return;
        }
        let rect = ui.available_rect_before_wrap();
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1.0, style::BORDER));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(
                RichText::new(i18n::common::effort(lang))
                    .size(11.5)
                    .color(style::TEXT_MUTED),
            );
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(2.0, 4.0);
            ui.add_space(10.0);
            for opt in b.efforts {
                if style::segment(ui, &opt.label, &opt.value == b.effort).clicked() {
                    self.actions.push(Action::SetChatModelEffort(
                        b.id.into(),
                        b.model.clone(),
                        opt.value.clone(),
                    ));
                }
            }
        });
        ui.add_space(8.0);
    }
}

const PICKER_WIDTH: f32 = 340.0;

struct PickerBody<'a> {
    id: &'a str,
    provider: Provider,
    model: &'a Option<String>,
    effort: &'a Option<String>,
    can_switch_provider: bool,
    claude_models: &'a [SelectOption],
    agy_models: &'a [SelectOption],
    codex_models: &'a [SelectOption],
    efforts: &'a [SelectOption],
}

/// Título de grupo do seletor: logo do provider (ou nada) e o nome em `TEXT_MUTED`.
fn section_header(ui: &mut Ui, logo: Option<Provider>, title: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::hover());
    let mut x = rect.left() + 14.0;
    if let Some(p) = logo {
        let icon = Rect::from_center_size(pos2(x + 6.0, rect.center().y + 2.0), Vec2::splat(12.0));
        widgets::paint_logo(ui, p, icon);
        x += 18.0;
    }
    ui.painter().text(
        pos2(x, rect.center().y + 2.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(11.5),
        style::TEXT_MUTED,
    );
}

fn build_entries(
    lang: Language,
    tab: PickerTab,
    query: &str,
    favorites: &[String],
    claude_models: &[SelectOption],
    agy_models: &[SelectOption],
    codex_models: &[SelectOption],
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
        push_list(codex_models, Provider::Codex, &mut all);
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
                    Provider::Opencode => continue,
                    Provider::Codex => codex_models,
                };
                let label = list
                    .iter()
                    .find(|o| o.value == val)
                    .map(|o| o.label.clone())
                    .unwrap_or_else(|| default_model_label(lang, p, val.as_deref()));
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
        PickerTab::Provider(Provider::Opencode) => Vec::new(),
        PickerTab::Provider(Provider::Codex) => {
            push_list(codex_models, Provider::Codex, &mut all);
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
            style::BG_HOVER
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

/// Linha de modelo: `[logo] Nome [✓]` à esquerda e `[Ctrl+N] [★]` à direita.
#[allow(clippy::too_many_arguments)]
fn model_row(
    ui: &mut Ui,
    lang: Language,
    provider: Provider,
    label: &str,
    selected: bool,
    favorited: bool,
    shortcut: Option<&str>,
    allowed: bool,
) -> (bool, bool) {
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
        row_hovered && allowed,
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
        resp.clone().on_hover_text(lang.t(
            "Troca de provider disponível em conversas novas",
            "Provider switching is only available in new conversations",
        ));
    }

    let clicked = resp.clicked();
    let star_clicked = clicked && star_hovered;
    let row_clicked = clicked && !star_hovered;
    (row_clicked, star_clicked)
}

fn draw_search_icon(ui: &mut Ui) {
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

fn claude_default_models(lang: Language) -> Vec<SelectOption> {
    MODELS
        .iter()
        .map(|(v, l)| SelectOption {
            value: v.map(str::to_string),
            label: if v.is_none() {
                i18n::common::claude_default_model(lang).to_string()
            } else {
                (*l).to_string()
            },
        })
        .collect()
}

fn agy_default_models(lang: Language) -> Vec<SelectOption> {
    let mut out = vec![SelectOption {
        value: None,
        label: i18n::common::agy_default_model(lang).into(),
    }];
    out.extend(DEFAULT_AGY_MODELS.iter().map(|(v, l)| SelectOption {
        value: Some((*v).to_string()),
        label: (*l).to_string(),
    }));
    out
}

fn default_efforts(lang: Language, provider: Provider) -> Vec<SelectOption> {
    match provider {
        Provider::Claude => EFFORTS
            .iter()
            .map(|(v, l)| SelectOption {
                value: v.map(str::to_string),
                label: if v.is_none() {
                    i18n::common::default_label(lang).to_string()
                } else {
                    (*l).to_string()
                },
            })
            .collect(),
        Provider::Antigravity => {
            let mut out = vec![SelectOption {
                value: None,
                label: i18n::common::default_label(lang).into(),
            }];
            out.extend(DEFAULT_AGY_EFFORTS.iter().map(|(v, l)| SelectOption {
                value: Some((*v).to_string()),
                label: (*l).to_string(),
            }));
            out
        }
        Provider::Codex | Provider::Opencode => Vec::new(),
    }
}

fn default_model_label(lang: Language, provider: Provider, model: Option<&str>) -> String {
    match provider {
        Provider::Claude => match model {
            None => i18n::common::claude_default_model(lang).to_string(),
            some => crate::chat::model_label(some).to_string(),
        },
        Provider::Antigravity => model
            .and_then(|id| {
                DEFAULT_AGY_MODELS
                    .iter()
                    .find(|(v, _)| *v == id)
                    .map(|(_, l)| (*l).to_string())
            })
            .or_else(|| model.map(str::to_string))
            .unwrap_or_else(|| i18n::common::agy_default_model(lang).into()),
        Provider::Codex | Provider::Opencode => model
            .unwrap_or(i18n::common::codex_default_model(lang))
            .to_string(),
    }
}

fn default_effort_label(lang: Language, provider: Provider, effort: Option<&str>) -> String {
    match provider {
        Provider::Claude => match effort {
            None => i18n::common::default_label(lang).to_string(),
            some => crate::chat::effort_label(some).to_string(),
        },
        Provider::Antigravity => effort
            .and_then(|id| {
                DEFAULT_AGY_EFFORTS
                    .iter()
                    .find(|(v, _)| *v == id)
                    .map(|(_, l)| (*l).to_string())
            })
            .or_else(|| effort.map(str::to_string))
            .unwrap_or_else(|| i18n::common::default_label(lang).into()),
        Provider::Codex | Provider::Opencode => effort
            .unwrap_or(i18n::common::default_label(lang))
            .to_string(),
    }
}
