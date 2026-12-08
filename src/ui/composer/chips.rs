//! Chips inferiores (projeto, branch, anel de contexto), miniaturas de anexo e seletor de modo.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Margin, Rect, RichText, Sense,
    Stroke, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::modes_for;
use crate::i18n::{Language, chat as chat_i18n};
use crate::model::Provider;
use crate::ui::{images, style, widgets};

/// Entrada da faixa de anexos: id local, imagem pronta (se for imagem) e caminho (se for arquivo).
pub(super) type StripEntry = (
    u64,
    Option<crate::chat::attachment::Attachment>,
    Option<std::path::PathBuf>,
);

/// Chip de arquivo anexado: nome (truncado) e "x". Devolve `true` ao clicar em remover.
fn file_chip(
    ui: &mut egui::Ui,
    id: &str,
    seq: u64,
    path: &std::path::Path,
    lang: Language,
) -> bool {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into(),
    );
    let shown = if name.chars().count() > 28 {
        format!("{}…", name.chars().take(27).collect::<String>())
    } else {
        name
    };
    let galley =
        ui.painter()
            .layout_no_wrap(shown, FontId::proportional(12.0), style::TEXT_PRIMARY);
    let size = egui::vec2(galley.size().x + 40.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    resp.on_hover_text(path.display().to_string());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(7), style::BG_PANEL);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0, style::BORDER),
        egui::StrokeKind::Inside,
    );
    widgets::paint_solar_icon(
        ui,
        widgets::SolarIcon::Paperclip,
        Rect::from_center_size(
            pos2(rect.left() + 13.0, rect.center().y),
            egui::Vec2::splat(13.0),
        ),
        style::TEXT_MUTED,
    );
    ui.painter().galley(
        pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0),
        galley,
        style::TEXT_PRIMARY,
    );
    let x_rect = Rect::from_center_size(
        pos2(rect.right() - 11.0, rect.center().y),
        egui::Vec2::splat(18.0),
    );
    let x_resp = ui
        .interact(
            x_rect,
            ui.make_persistent_id(("remover_anexo", id, seq)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(lang.t("Remover arquivo", "Remove file"));
    ui.painter().text(
        x_rect.center(),
        Align2::CENTER_CENTER,
        "x",
        FontId::proportional(12.0),
        if x_resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_MUTED
        },
    );
    x_resp.clicked()
}

impl PrumoApp {
    /// Chips abaixo do cartão: pasta do projeto, branch com o número de arquivos alterados e o
    /// anel do contexto (abre Cotas). À direita, a dica de teclado.
    pub(super) fn composer_chips(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        cwd: Option<&std::path::Path>,
    ) {
        let lang = self.config.language;
        let project = self.current_project();
        let status = project
            .as_ref()
            .and_then(|p| self.git.get(p))
            .and_then(crate::app::GitEntry::status);
        let (provider, context, cache) = match self.chats.get(id) {
            Some(c) => (c.provider, c.context, c.cache),
            None => {
                let prov = self
                    .threads
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.provider)
                    .unwrap_or(Provider::Claude);
                let tr = self
                    .workspace
                    .focused()
                    .transcript
                    .as_ref()
                    .filter(|t| t.id == id);
                (prov, tr.and_then(|t| t.context), tr.and_then(|t| t.cache))
            }
        };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);
            if let Some(dir) = cwd {
                let name = dir
                    .file_name()
                    .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into());
                chip(ui, &name, &[]).on_hover_text(dir.display().to_string());
            }
            if let Some(st) = status
                && let Some(branch) = &st.branch
            {
                let (extras, hover) = branch_chip_parts(st, lang);
                let extras: Vec<(&str, Color32)> =
                    extras.iter().map(|(t, c)| (t.as_str(), *c)).collect();
                if chip(ui, branch, &extras).on_hover_text(hover).clicked() {
                    self.actions.push(Action::ToggleChanges(None));
                }
            }
            if let Some((used, max)) = context.filter(|&(_, m)| m > 0) {
                let frac = (used as f32 / max as f32).clamp(0.0, 1.0);
                let used_s = crate::ui::usage_panel::compact_tokens(used);
                let max_s = crate::ui::usage_panel::compact_tokens(max);
                if context_ring(ui, frac)
                    .on_hover_text(chat_i18n::context_hover(lang, &used_s, &max_s))
                    .clicked()
                {
                    self.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
                }
                // Só com conversa existente e parada: o `/compact` precisa de um turno livre.
                let can_compact = self.chats.get(id).is_some_and(|c| !c.is_new && !c.running);
                if can_compact
                    && chip(ui, lang.t("Compactar", "Compact"), &[])
                        .on_hover_text(lang.t(
                            "Compacta o histórico para liberar contexto (/compact)",
                            "Compacts history to free up context (/compact)",
                        ))
                        .clicked()
                {
                    self.actions.push(Action::CompactChat(id.into()));
                }
            }
            if provider == Provider::Claude
                && let Some(st) = cache
            {
                let now = chrono::Utc::now();
                let remaining = st.remaining(now);
                let expired = remaining.is_zero();
                let dot_color = if expired {
                    style::TEXT_MUTED
                } else if remaining.as_secs() < 5 * 60 {
                    style::AMBER
                } else {
                    style::GREEN
                };
                let label = chat_i18n::cache_chip_label(lang, remaining);
                let is_1h = st.ttl == crate::chat::cache_ttl::CacheTtl::OneHour;
                let hover = chat_i18n::cache_chip_hover(lang, is_1h, expired);
                cache_chip(ui, &label, dot_color).on_hover_text(hover);
                if !expired {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(15));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.available_width() > 0.0 {
                    ui.add(
                        egui::Label::new(
                            RichText::new(lang.t(
                                "Enter envia · Shift+Enter quebra linha · / comandos",
                                "Enter to send · Shift+Enter for newline · / commands",
                            ))
                            .size(11.0)
                            .color(style::TEXT_MUTED),
                        )
                        .truncate(),
                    );
                }
            });
        });
    }

    /// Miniaturas das imagens anexadas (com "x" para remover e indicador enquanto preparam) e
    /// chips com o nome dos outros arquivos.
    pub(super) fn attachment_strip(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        attachments: &[StripEntry],
    ) {
        let lang = self.config.language;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (seq, ready, file) in attachments {
                if let Some(path) = file {
                    if file_chip(ui, id, *seq, path, lang) {
                        self.actions.push(Action::RemoveAttachment(id.into(), *seq));
                    }
                    continue;
                }
                let (rect, resp) =
                    ui.allocate_exact_size(egui::Vec2::splat(images::CHIP_THUMB), Sense::click());
                match ready {
                    Some(att) => {
                        let tex = self.images.thumb(ui.ctx(), att);
                        images::paint_cover(ui, rect, tex.as_ref(), 7);
                    }
                    None => {
                        ui.painter().rect_filled(rect, 7, style::BG_PANEL);
                        egui::Spinner::new().size(16.0).paint_at(
                            ui,
                            Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)),
                        );
                    }
                }
                let x_rect = Rect::from_min_size(
                    pos2(rect.right() - 20.0, rect.top() + 2.0),
                    egui::Vec2::splat(18.0),
                );
                let x_resp = ui
                    .interact(
                        x_rect,
                        ui.make_persistent_id(("remover_anexo", id, *seq)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(lang.t("Remover imagem", "Remove image"));
                let x_bg = if x_resp.hovered() {
                    Color32::from_black_alpha(230)
                } else {
                    Color32::from_black_alpha(170)
                };
                ui.painter().circle_filled(x_rect.center(), 8.0, x_bg);
                ui.painter().text(
                    x_rect.center(),
                    Align2::CENTER_CENTER,
                    "x",
                    FontId::proportional(11.0),
                    style::TEXT_PRIMARY,
                );
                if x_resp.clicked() {
                    self.actions.push(Action::RemoveAttachment(id.into(), *seq));
                } else if let Some(att) = ready
                    && resp
                        .on_hover_cursor(CursorIcon::ZoomIn)
                        .on_hover_text(lang.t("Ver imagem", "View image"))
                        .clicked()
                {
                    self.images.open_viewer(ui.ctx(), att);
                }
            }
        });
    }
}

/// Sufixos do chip da branch (`+N −N` das linhas; só a contagem de arquivos quando não há
/// linhas, ex.: só arquivos novos) e o texto do hover.
fn branch_chip_parts(
    st: &crate::sources::git::GitStatus,
    lang: Language,
) -> (Vec<(String, Color32)>, String) {
    let files = st.staged + st.unstaged + st.untracked + st.conflicts;
    let mut extras = Vec::new();
    if st.lines_added > 0 {
        extras.push((format!("+{}", st.lines_added), style::GREEN));
    }
    if st.lines_removed > 0 {
        extras.push((format!("−{}", st.lines_removed), style::RED));
    }
    if extras.is_empty() && files > 0 {
        extras.push((chat_i18n::files_label(lang, files), style::AMBER));
    }
    let hover = if files > 0 {
        format!(
            "{} · {}",
            chat_i18n::files_label(lang, files),
            lang.t("Alterações (Ctrl+Shift+G)", "Changes (Ctrl+Shift+G)")
        )
    } else {
        lang.t(
            "Sem alterações · Alterações (Ctrl+Shift+G)",
            "No changes · Changes (Ctrl+Shift+G)",
        )
        .into()
    };
    (extras, hover)
}

/// Chip discreto abaixo do campo de mensagem, com sufixos coloridos.
fn chip(ui: &mut egui::Ui, text: &str, extras: &[(&str, Color32)]) -> egui::Response {
    let font = FontId::proportional(11.5);
    let main = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), style::TEXT_SECONDARY);
    let extras: Vec<_> = extras
        .iter()
        .map(|(t, c)| {
            (
                ui.painter().layout_no_wrap(t.to_string(), font.clone(), *c),
                *c,
            )
        })
        .collect();
    let extra_w: f32 = extras.iter().map(|(g, _)| g.size().x + 5.0).sum();
    let size = egui::vec2(main.size().x + extra_w + 16.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            style::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let y = rect.center().y - main.size().y / 2.0;
        let mut x = rect.left() + 8.0 + main.size().x + 5.0;
        ui.painter().galley(
            egui::pos2(rect.left() + 8.0, y),
            main,
            style::TEXT_SECONDARY,
        );
        for (g, c) in extras {
            let w = g.size().x;
            ui.painter().galley(egui::pos2(x, y), g, c);
            x += w + 5.0;
        }
    }
    resp
}

/// Chip discreto com ponto colorido para o tempo restante do cache do Claude.
fn cache_chip(ui: &mut egui::Ui, text: &str, dot_color: Color32) -> egui::Response {
    let font = FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, style::TEXT_SECONDARY);
    let size = egui::vec2(galley.size().x + 24.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
        }
        ui.painter()
            .circle_filled(pos2(rect.left() + 10.0, rect.center().y), 3.0, dot_color);
        ui.painter().galley(
            pos2(rect.left() + 18.0, rect.center().y - galley.size().y / 2.0),
            galley,
            style::TEXT_SECONDARY,
        );
    }
    resp
}

/// Anel de 14 px com a fração do contexto usada (âmbar acima de 80%, vermelho acima de 92%).
fn context_ring(ui: &mut egui::Ui, frac: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
        }
        let c = rect.center();
        let r = 6.0;
        ui.painter()
            .circle_stroke(c, r, Stroke::new(2.0, style::BG_ACTIVE));
        let color = crate::ui::usage_panel::context_color(frac, style::TEXT_SECONDARY);
        let n = (frac * 40.0).ceil().max(1.0) as usize;
        let points: Vec<egui::Pos2> = (0..=n)
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2
                    + std::f32::consts::TAU * frac * i as f32 / n as f32;
                c + r * egui::vec2(a.cos(), a.sin())
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.0, color)));
    }
    resp
}

/// Seletor de modo de permissão em pílula, com popup alinhado acima do botão.
pub(super) fn mode_picker(
    ui: &mut egui::Ui,
    id: &str,
    provider: Provider,
    current: &str,
    actions: &mut Vec<Action>,
    lang: Language,
) {
    let label = chat_i18n::mode_label(lang, current);
    // O modo de planejamento fica na cor de assinatura, para lembrar que nada será editado.
    let text_color = if current == "plan" {
        style::accent(ui)
    } else {
        style::TEXT_SECONDARY
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(12.5), text_color);
    let width = 10.0 + galley.size().x + 18.0;
    let (rect, btn) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::click());
    let btn = btn.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover_t = ui.ctx().animate_bool_with_time(
        ui.make_persistent_id(("mode_pill_hover", id)),
        btn.hovered(),
        0.12,
    );
    if ui.is_rect_visible(rect) {
        if hover_t > 0.01 {
            let fill = style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, hover_t);
            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        }
        ui.painter().galley(
            egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        let arrow_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 9.0, rect.center().y),
            egui::Vec2::splat(11.0),
        );
        widgets::paint_solar_icon(
            ui,
            widgets::SolarIcon::ArrowUp,
            arrow_rect,
            style::TEXT_MUTED,
        );
    }

    egui::Popup::from_toggle_button_response(&btn)
        .align(egui::RectAlign::TOP_START)
        .gap(6.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::new()
                .fill(style::BG_PANEL)
                .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(4)),
        )
        .show(|ui| {
            ui.set_min_width(156.0);
            for &(value, _) in modes_for(provider) {
                let text = chat_i18n::mode_label(lang, value);
                let active = value == current;
                let (r, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 28.0),
                    egui::Sense::click(),
                );
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let item_t = ui.ctx().animate_bool_with_time(
                    ui.make_persistent_id(("mode_opt", id, value)),
                    resp.hovered(),
                    0.12,
                );
                if ui.is_rect_visible(r) {
                    if active {
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(6), style::BG_ACTIVE);
                    } else if item_t > 0.01 {
                        ui.painter().rect_filled(
                            r,
                            CornerRadius::same(6),
                            style::lerp_color(Color32::TRANSPARENT, style::BG_HOVER, item_t),
                        );
                    }
                    ui.painter().text(
                        egui::pos2(r.left() + 10.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(13.0),
                        if active {
                            Color32::WHITE
                        } else {
                            style::TEXT_PRIMARY
                        },
                    );
                }
                if resp.clicked() {
                    if !active {
                        actions.push(Action::SetChatMode(id.into(), value.to_string()));
                    }
                    ui.close();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_da_branch_mostra_linhas_ou_arquivos() {
        use crate::sources::git::GitStatus;
        let st = GitStatus {
            unstaged: 2,
            lines_added: 12,
            lines_removed: 3,
            ..Default::default()
        };
        let (extras, hover) = branch_chip_parts(&st, Language::PtBr);
        let texts: Vec<_> = extras.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts, ["+12", "−3"]);
        assert!(hover.starts_with("2 arquivos"));
        // Só arquivos novos: sem linhas, mostra a contagem de arquivos.
        let st = GitStatus {
            untracked: 1,
            ..Default::default()
        };
        let (extras, _) = branch_chip_parts(&st, Language::PtBr);
        assert_eq!(extras[0].0, "1 arquivo");
        assert!(
            branch_chip_parts(&GitStatus::default(), Language::PtBr)
                .0
                .is_empty()
        );
    }
}
