//! Faixa do filtro do seletor de modelos: segmentado com "Todos", a estrela dos Favoritos e o
//! logo de cada provider, a quantidade na dica (e no segmento durante a busca), o menu de
//! origens do OpenCode e a dica de teclado à direita.

use super::sections::{PickerFilter, Saved, available_providers, count, origins};
use super::*;

/// Segmentos na ordem de desenho (e de Alt+←/→); vazio quando a faixa não aparece.
pub(super) fn filter_options(b: &PickerBody<'_>) -> Vec<PickerFilter> {
    let providers = available_providers(b);
    if providers.len() < 2 {
        return Vec::new();
    }
    let mut out = vec![PickerFilter::All, PickerFilter::Favorites];
    out.extend(providers.into_iter().map(PickerFilter::Provider));
    out
}

/// Desenha a faixa e devolve o filtro escolhido neste quadro, se mudou.
pub(super) fn filter_row(
    ui: &mut Ui,
    lang: Language,
    b: &PickerBody<'_>,
    query: &str,
    saved: Saved<'_>,
    current: &PickerFilter,
) -> Option<PickerFilter> {
    let options = filter_options(b);
    if options.is_empty() {
        return None;
    }
    let mut chosen = None;
    #[cfg(test)]
    let mut rects = Vec::new();
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        style::seg_group(ui, |ui| {
            for f in &options {
                let n = count(lang, query, saved, f, b);
                let active = match f {
                    PickerFilter::Provider(Provider::Opencode) => {
                        current.provider() == Some(Provider::Opencode)
                    }
                    _ => f == current,
                };
                let searching = !query.is_empty();
                let resp = filter_segment(ui, f, lang, active, searching.then_some(n));
                let resp = resp.on_hover_text(format!("{} · {n}", filter_name(lang, f)));
                #[cfg(test)]
                rects.push((f.key(), resp.rect));
                if resp.clicked() {
                    chosen = Some(f.clone());
                }
            }
        });
        let all_origins = origins(b);
        if current.provider() == Some(Provider::Opencode) && all_origins.len() > 1 {
            ui.add_space(6.0);
            let all = lang.t("Todas as origens", "All origins");
            let selected = match current {
                PickerFilter::Origin(o) => o.as_str(),
                _ => all,
            };
            egui::ComboBox::from_id_salt(("picker_origin", b.id))
                .width(ui.available_width().min(120.0) - 12.0)
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    let open = PickerFilter::Provider(Provider::Opencode);
                    if ui.selectable_label(*current == open, all).clicked() {
                        chosen = Some(open);
                    }
                    for o in all_origins {
                        let f = PickerFilter::Origin(o.clone());
                        if ui.selectable_label(*current == f, o).clicked() {
                            chosen = Some(f);
                        }
                    }
                });
            return;
        }
        let hint = "↑↓ Enter · Alt+←→";
        let font = FontId::proportional(10.5);
        let width = ui
            .painter()
            .layout_no_wrap(hint.into(), font.clone(), style::TEXT_MUTED);
        if ui.available_width() > width.size().x + 20.0 {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(hint).font(font).color(style::TEXT_MUTED));
            });
        }
    });
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(super::test_id(b.id, "segmentos"), rects));
    chosen
}

pub(super) fn filter_name(lang: Language, f: &PickerFilter) -> String {
    match f {
        PickerFilter::All => lang.t("Todos os modelos", "All models").into(),
        PickerFilter::Favorites => lang.t("Favoritos", "Favorites").into(),
        PickerFilter::Provider(p) => p.label().into(),
        PickerFilter::Origin(o) => format!("OpenCode · {o}"),
    }
}

/// Um segmento: "Todos" em texto, a estrela ou o logo do provider, e a quantidade durante a
/// busca. Com zero resultados fica apagado.
fn filter_segment(
    ui: &mut Ui,
    f: &PickerFilter,
    lang: Language,
    active: bool,
    count: Option<usize>,
) -> Response {
    let color = if active {
        style::TEXT_PRIMARY
    } else {
        style::TEXT_SECONDARY
    };
    let text = (*f == PickerFilter::All).then(|| {
        ui.painter().layout_no_wrap(
            lang.t("Todos", "All").into(),
            FontId::proportional(12.0),
            color,
        )
    });
    let number = count.map(|n| {
        ui.painter()
            .layout_no_wrap(n.to_string(), FontId::proportional(10.5), style::TEXT_MUTED)
    });
    let content = text.as_ref().map_or(13.0, |g| g.size().x);
    let extra = number.as_ref().map_or(0.0, |g| g.size().x + 4.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(content + extra + 14.0, 22.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let fill = if active {
        style::BG_ACTIVE
    } else if resp.hovered() {
        style::BG_HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if count == Some(0) && !active {
        inner.multiply_opacity(0.45);
    }
    let left = rect.left() + 7.0;
    match (f, text) {
        (_, Some(g)) => {
            let pos = pos2(left, rect.center().y - g.size().y / 2.0);
            inner.painter().galley(pos, g, color);
        }
        (PickerFilter::Provider(p), None) => {
            let icon = Rect::from_min_size(pos2(left, rect.center().y - 6.5), Vec2::splat(13.0));
            widgets::paint_logo(&inner, *p, icon);
        }
        _ => {
            let icon = Rect::from_min_size(pos2(left, rect.center().y - 6.5), Vec2::splat(13.0));
            widgets::paint_solar_icon(&inner, widgets::SolarIcon::StarFilled, icon, color);
        }
    }
    if let Some(g) = number {
        let pos = pos2(left + content + 4.0, rect.center().y - g.size().y / 2.0);
        inner.painter().galley(pos, g, style::TEXT_MUTED);
    }
    resp
}
