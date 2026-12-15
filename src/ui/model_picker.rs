//! Seletor de modelo e esforço: um popover de uma coluna, centralizado acima do botão
//! (`widgets::anchor_above_centered`). Busca, Favoritos (`Ctrl+1..9`), os modelos de cada
//! provider (a troca de provider só em conversa nova) e o esforço segmentado no rodapé.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, pos2,
};

mod filter;
mod nav;
mod paint;
mod sections;
use crate::app::{Action, PrumoApp};
use crate::chat::acp::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::session::SelectOption;
use crate::chat::{EFFORTS, MODELS};
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::sources::opencode_api::{Catalog, Model};
use crate::ui::{style, widgets};
use paint::{draw_search_icon, model_row, picker_pill_button};
use sections::{PickerFilter, Saved, SectionKind, effective_filter, sections};
#[cfg(test)]
use sections::{PickerTab, build_entries};

/// Chave estável de um modelo nos favoritos (`"claude:opus"`, `"antigravity:gemini-4-neon"`, ...).
pub fn favorite_key(provider: Provider, model: Option<&str>) -> String {
    format!("{}:{}", provider.slug(), model.unwrap_or(""))
}

/// Onde os testes leem o que o seletor da conversa `id` mostrou (`"linhas"`, `"altura"`,
/// `"segmentos"`), sem depender do caminho de ids da UI.
#[cfg(test)]
pub(crate) fn test_id(id: &str, what: &str) -> egui::Id {
    egui::Id::NULL.with(("model_picker_teste", id, what))
}

pub fn parse_favorite_key(key: &str) -> Option<(Provider, Option<String>)> {
    let (p, m) = key.split_once(':')?;
    let provider = Provider::from_slug(p)?;
    if provider == Provider::Opencode
        && !m
            .split_once('/')
            .is_some_and(|(p, m)| !p.is_empty() && !m.is_empty())
    {
        return None;
    }
    let model = if m.is_empty() {
        None
    } else {
        Some(m.to_string())
    };
    Some((provider, model))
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
            && (provider != Provider::Opencode || self.opencode_executable.is_some())
            && self.workspace.drawn_pane_is_focused()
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
        let oc = provider == Provider::Opencode;
        let (mut catalog, mut loading) = if oc {
            self.opencode_catalog(ui.ctx(), id)
        } else {
            (None, false)
        };
        let current = catalog
            .as_ref()
            .and_then(|c| c.models.get(model.as_deref()?));
        let model_label = current
            .map(|m| m.label.clone())
            .or_else(|| {
                live_models
                    .iter()
                    .find(|o| o.value == model)
                    .filter(|_| !oc || model.is_some())
                    .map(|o| o.label.clone())
            })
            .unwrap_or_else(|| default_model_label(lang, provider, model.as_deref()));
        let effort_label = live_efforts
            .iter()
            .find(|o| o.value == effort)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| default_effort_label(lang, provider, effort.as_deref()));

        let pill_text = if effort.as_deref().is_some_and(|v| !oc || v != "default") {
            format!("{model_label} · {effort_label}")
        } else {
            model_label.clone()
        };

        let btn = picker_pill_button(ui, provider, &pill_text);
        let open_id = ui.make_persistent_id(("model_picker_open", id));
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
        let opening = btn.clicked() || self.open_chat_model_picker.as_deref() == Some(id);
        if btn.clicked() {
            open = !open;
        }
        if self.open_chat_model_picker.as_deref() == Some(id) {
            self.open_chat_model_picker = None;
            open = true;
        }
        if opening {
            self.picker_search.clear();
            ui.data_mut(|d| d.remove_temp::<(Option<usize>, String)>(open_id.with("hl")));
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
        let efforts = if oc {
            let active = self.chats.get(id).and_then(|c| c.active_model.as_deref());
            oc_efforts(lang, current, live_efforts, active == model.as_deref())
        } else if !live_efforts.is_empty() {
            live_efforts.to_vec()
        } else {
            default_efforts(lang, provider)
        };

        let show_oc = (oc || can_switch_provider) && self.opencode_executable.is_some();
        if !oc && show_oc {
            (catalog, loading) = self.opencode_catalog(ui.ctx(), id);
        }
        let opencode_models = oc_models(catalog.as_deref(), if oc { live_models } else { &[] });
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
        let mut picked = false;
        let area = egui::Area::new(open_id.with("area"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                style::popover_frame().show(ui, |ui| {
                    ui.set_width(width - 2.0);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    picked = self.picker_body(
                        ui,
                        PickerBody {
                            id,
                            state_id: open_id,
                            provider,
                            model: &model,
                            effort: &effort,
                            can_switch_provider,
                            claude_models: &claude_models,
                            agy_models: &agy_models,
                            codex_models: &codex_models,
                            opencode_models: &opencode_models,
                            oc_status: (show_oc && opencode_models.is_empty()).then_some(loading),
                            efforts: &efforts,
                        },
                    );
                });
            });
        let rect = area.response.rect;
        // O menu de origens abre fora do popover: o clique nele não fecha o seletor. Lido fora
        // do `ui.input`, que já trava o contexto (consultar a memória lá dentro é deadlock).
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        let outside = !popup_open
            && ui.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !rect.contains(p) && !btn.rect.contains(p))
            });
        let esc = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        if outside || esc || picked {
            open = false;
        }
        ui.data_mut(|d| {
            d.insert_temp(open_id, open);
            d.insert_temp(height_id, rect.height());
            #[cfg(test)]
            d.insert_temp(test_id(id, "altura"), rect.height());
        });
    }

    /// Busca, filtro, Favoritos, Recentes, os modelos de cada provider e o esforço no rodapé.
    /// Devolve `true` quando o Enter escolheu um modelo (aí o seletor fecha).
    fn picker_body(&mut self, ui: &mut Ui, b: PickerBody<'_>) -> bool {
        let lang = self.config.language;
        ui.add_space(8.0);
        let search_id = ui.make_persistent_id(("picker_search", b.id));
        let search_focused = ui.memory(|m| m.has_focus(search_id));
        let keys = if search_focused {
            nav::read_keys(ui)
        } else {
            nav::Keys::default()
        };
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
        let query = self.picker_search.trim().to_lowercase();
        // O filtro vai direto para a config: ela é regravada no próximo salvamento ou ao sair.
        let mut filter = effective_filter(
            &PickerFilter::from_key(&self.config.model_picker_filter),
            &b,
        );
        let saved = Saved {
            favorites: &self.config.favorite_models,
            recents: &self.config.recent_models,
        };
        if let Some(f) = filter::filter_row(ui, lang, &b, &query, saved, &filter) {
            self.config.model_picker_filter = f.key();
            filter = f;
        }
        if let Some(f) = nav::step_filter(&filter::filter_options(&b), &filter, keys.filter) {
            self.config.model_picker_filter = f.key();
            filter = f;
        }
        if !filter::filter_options(&b).is_empty() {
            ui.add_space(8.0);
        }
        let rect = ui.available_rect_before_wrap();
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1.0, style::BORDER));
        ui.add_space(4.0);

        let saved = Saved {
            favorites: &self.config.favorite_models,
            recents: &self.config.recent_models,
        };
        let full = sections(lang, "", saved, &PickerFilter::All, &b);
        let sections = sections(lang, &query, saved, &filter, &b);
        let searching = !query.is_empty();
        let collapsed = if searching {
            Default::default()
        } else {
            nav::collapsed(ui.ctx())
        };
        let allowed = |p: Provider| b.can_switch_provider || p == b.provider;
        let rows = nav::rows(&sections, &collapsed, |e| allowed(e.provider));
        // Destaque do teclado: volta ao começo quando a busca ou o filtro mudam.
        let hl_id = b.state_id.with("hl");
        let sig = format!("{query}|{}", filter.key());
        let (old, old_sig) = ui
            .data(|d| d.get_temp::<(Option<usize>, String)>(hl_id))
            .unwrap_or_default();
        let start = if old_sig == sig {
            old
        } else {
            searching.then_some(0)
        };
        let hl = nav::move_highlight(start, keys.vertical, rows.len());
        ui.data_mut(|d| d.insert_temp(hl_id, (hl, sig)));
        let target = hl.and_then(|i| rows.get(i)).copied();
        let mut picked = false;
        if keys.enter
            && let Some((si, ei)) = target
        {
            let e = &sections[si].entries[ei];
            let pick = Action::PickChatModel(b.id.into(), e.provider, e.value.clone());
            self.actions.push(pick);
            picked = true;
        }
        #[cfg(test)]
        ui.data_mut(|d| {
            let listed: Vec<String> = sections
                .iter()
                .filter(|s| !nav::collapsible(s) || !collapsed.contains(&s.title))
                .flat_map(|s| s.entries.iter().map(|e| e.fav_key.clone()))
                .collect();
            let hl = target.map(|(si, ei)| sections[si].entries[ei].fav_key.clone());
            d.insert_temp(test_id(b.id, "linhas"), (listed, hl));
        });

        // Altura fixa pela vista "Todos": filtrar ou buscar não encolhe o popover (que, ancorado
        // acima do botão, mudaria de posição) nem deixa a lista presa no tamanho menor.
        let natural: f32 = full
            .iter()
            .map(|s| 30.0 * s.entries.len() as f32 + if s.title.is_empty() { 4.0 } else { 30.0 })
            .sum::<f32>()
            + if b.oc_status.is_some() { 50.0 } else { 0.0 };
        let list_height = natural.clamp(90.0, 300.0);
        egui::ScrollArea::vertical()
            .id_salt(("picker_models", b.id))
            .min_scrolled_height(list_height)
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(list_height);
                let shows_oc = matches!(filter, PickerFilter::All)
                    || filter.provider() == Some(Provider::Opencode);
                if let Some(loading) = b.oc_status.filter(|_| shows_oc) {
                    section_header(ui, Some(Provider::Opencode), "OpenCode", None);
                    let status = i18n::chat::catalog_status(lang, loading);
                    if ui
                        .add_enabled(!loading, egui::Button::new(status).frame(false))
                        .clicked()
                    {
                        self.retry_opencode_catalog(b.id);
                    }
                }
                if (b.oc_status.is_none() || !shows_oc)
                    && sections.iter().all(|s| s.entries.is_empty())
                {
                    let empty = if filter == PickerFilter::Favorites && query.is_empty() {
                        lang.t(
                            "Nenhum favorito. Marque modelos com a estrela.",
                            "No favorites yet. Star a model to add it.",
                        )
                    } else {
                        lang.t("Nenhum modelo encontrado.", "No models found.")
                    };
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(empty).size(12.0).color(style::TEXT_MUTED));
                    });
                    ui.add_space(20.0);
                    return;
                }
                for (si, section) in sections.iter().enumerate() {
                    if !section.title.is_empty() {
                        let fold = (!searching && nav::collapsible(section))
                            .then(|| (collapsed.contains(&section.title), section.entries.len()));
                        let header = section_header(ui, section.logo, &section.title, fold);
                        if fold.is_some() && header.clicked() {
                            nav::toggle_collapsed(ui.ctx(), &section.title);
                        }
                        if fold.is_some_and(|(closed, _)| closed) {
                            continue;
                        }
                    }
                    let favorites = section.kind == SectionKind::Favorites;
                    for (ei, entry) in section.entries.iter().enumerate() {
                        let fav_idx = self
                            .config
                            .favorite_models
                            .iter()
                            .position(|k| k == &entry.fav_key);
                        let allowed = allowed(entry.provider);
                        let highlighted = target == Some((si, ei));
                        let shortcut = favorites
                            .then_some(fav_idx)
                            .flatten()
                            .filter(|&i| i < 9)
                            .map(|i| format!("Ctrl+{}", i + 1));
                        let (row_clicked, star_clicked, rect) = model_row(
                            ui,
                            lang,
                            entry.provider,
                            &entry.label,
                            entry.provider == b.provider && &entry.value == b.model,
                            fav_idx.is_some(),
                            shortcut.as_deref(),
                            allowed,
                            highlighted,
                        );
                        if highlighted && keys.vertical != 0 {
                            ui.scroll_to_rect(rect, None);
                        }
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
            return picked;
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
                if style::segment(
                    ui,
                    &opt.label,
                    &opt.value == b.effort
                        || (b.provider == Provider::Opencode
                            && b.effort.is_none()
                            && opt.value.as_deref() == Some("default")),
                )
                .clicked()
                {
                    self.actions.push(Action::SetChatModelEffort(
                        b.id.into(),
                        b.model.clone(),
                        opt.value.clone(),
                    ));
                }
            }
        });
        ui.add_space(8.0);
        picked
    }
}

const PICKER_WIDTH: f32 = 340.0;

struct PickerBody<'a> {
    id: &'a str,
    /// Id do popover: guarda o destaque do teclado.
    state_id: egui::Id,
    provider: Provider,
    model: &'a Option<String>,
    effort: &'a Option<String>,
    can_switch_provider: bool,
    claude_models: &'a [SelectOption],
    agy_models: &'a [SelectOption],
    codex_models: &'a [SelectOption],
    opencode_models: &'a [SelectOption],
    oc_status: Option<bool>,
    efforts: &'a [SelectOption],
}

/// Título de grupo do seletor: logo do provider (ou nada) e o nome em `TEXT_MUTED`. Nos grupos
/// recolhíveis (`fold` = recolhido, quantidade), uma seta à esquerda e a quantidade à direita
/// quando recolhido; o clique no título alterna.
fn section_header(
    ui: &mut Ui,
    logo: Option<Provider>,
    title: &str,
    fold: Option<(bool, usize)>,
) -> Response {
    let sense = if fold.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), sense);
    let mut x = rect.left() + 14.0;
    if let Some((closed, count)) = fold {
        let icon = if closed {
            widgets::SolarIcon::ArrowRight
        } else {
            widgets::SolarIcon::ArrowDown
        };
        let r = Rect::from_center_size(pos2(x + 4.0, rect.center().y + 2.0), Vec2::splat(11.0));
        widgets::paint_solar_icon(ui, icon, r, style::TEXT_MUTED);
        x += 14.0;
        if closed {
            ui.painter().text(
                pos2(rect.right() - 16.0, rect.center().y + 2.0),
                Align2::RIGHT_CENTER,
                count.to_string(),
                FontId::proportional(11.0),
                style::TEXT_MUTED,
            );
        }
    }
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
    if fold.is_some() {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub(crate) fn claude_default_models(lang: Language) -> Vec<SelectOption> {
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

pub(crate) fn agy_default_models(lang: Language) -> Vec<SelectOption> {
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

pub(crate) fn default_efforts(lang: Language, provider: Provider) -> Vec<SelectOption> {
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
        Provider::Opencode => model.unwrap_or(i18n::chat::opencode_default(lang)).into(),
        Provider::Codex => model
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

pub(crate) fn oc_models(catalog: Option<&Catalog>, live: &[SelectOption]) -> Vec<SelectOption> {
    if live.iter().any(|m| m.value.is_some()) {
        return live.iter().filter(|m| m.value.is_some()).cloned().collect();
    }
    catalog
        .into_iter()
        .flat_map(|c| &c.models)
        .map(|(id, m)| SelectOption {
            value: Some(id.clone()),
            label: m.label.clone(),
        })
        .collect()
}

fn oc_efforts(
    lang: Language,
    model: Option<&Model>,
    live: &[SelectOption],
    active: bool,
) -> Vec<SelectOption> {
    let mut options: Vec<_> = if active && live.iter().any(|o| o.value.is_some()) {
        live.iter()
            .filter(|o| o.value.as_deref().is_some_and(|id| id != "default"))
            .cloned()
            .collect()
    } else {
        model
            .into_iter()
            .flat_map(|m| &m.variants)
            .map(|v| SelectOption {
                value: Some(v.clone()),
                label: v.clone(),
            })
            .collect()
    };
    if !options.is_empty() {
        options.insert(
            0,
            SelectOption {
                value: Some("default".into()),
                label: i18n::common::default_label(lang).into(),
            },
        );
    }
    options
}

#[cfg(test)]
mod tests;
