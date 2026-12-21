//! Modal de configurações: navegação à esquerda e uma página por assunto (docs/DESIGN.md,
//! seção 6.6). Tamanho fixo, proporcional à janela; cada mudança é salva na hora.

mod about_page;
mod agy_page;
mod archived;
mod cli_update;
mod models_row;
mod opencode;
mod pages;
mod search;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Margin, Rect, RichText, Sense, Stroke, Ui,
    UiBuilder, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};

const NAV_WIDTH: f32 = 232.0;

/// Página do modal de configurações.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPage {
    #[default]
    Geral,
    Avisos,
    Cotas,
    Claude,
    Antigravity,
    Codex,
    Opencode,
    Mcp,
    Skills,
    Github,
    Sobre,
}

/// Ícone da navegação: um Solar Icon ou o logo de um provider.
enum NavIcon {
    Solar(SolarIcon),
    Logo(Provider),
}

impl SettingsPage {
    /// Página de um provider (onde fica a conta dele).
    pub fn for_provider(provider: Provider) -> Self {
        match provider {
            Provider::Claude => SettingsPage::Claude,
            Provider::Antigravity => SettingsPage::Antigravity,
            Provider::Codex => SettingsPage::Codex,
            Provider::Opencode => SettingsPage::Opencode,
        }
    }

    fn label(self, lang: Language) -> &'static str {
        match self {
            SettingsPage::Geral => lang.t("Geral", "General"),
            SettingsPage::Avisos => lang.t("Avisos", "Notifications"),
            SettingsPage::Cotas => lang.t("Cotas", "Quotas"),
            SettingsPage::Claude => "Claude",
            SettingsPage::Antigravity => "Antigravity",
            SettingsPage::Codex => "Codex",
            SettingsPage::Opencode => "OpenCode",
            SettingsPage::Mcp => lang.t("Servidores MCP", "MCP Servers"),
            SettingsPage::Skills => lang.t("Skills", "Skills"),
            SettingsPage::Github => "GitHub",
            SettingsPage::Sobre => lang.t("Sobre o Prumo", "About Prumo"),
        }
    }

    fn icon(self) -> NavIcon {
        match self {
            SettingsPage::Geral => NavIcon::Solar(SolarIcon::Settings),
            SettingsPage::Avisos => NavIcon::Solar(SolarIcon::Bell),
            SettingsPage::Cotas => NavIcon::Solar(SolarIcon::Gauge),
            SettingsPage::Claude => NavIcon::Logo(Provider::Claude),
            SettingsPage::Antigravity => NavIcon::Logo(Provider::Antigravity),
            SettingsPage::Codex => NavIcon::Logo(Provider::Codex),
            SettingsPage::Opencode => NavIcon::Logo(Provider::Opencode),
            SettingsPage::Mcp => NavIcon::Solar(SolarIcon::Plug),
            SettingsPage::Skills => NavIcon::Solar(SolarIcon::Read),
            SettingsPage::Github => NavIcon::Solar(SolarIcon::Github),
            SettingsPage::Sobre => NavIcon::Solar(SolarIcon::Info),
        }
    }
}

/// Grupos da navegação, na ordem do DESIGN.md: `(título pt, título en, páginas)`.
const NAV: [(&str, &str, &[SettingsPage]); 4] = [
    (
        "App",
        "App",
        &[
            SettingsPage::Geral,
            SettingsPage::Avisos,
            SettingsPage::Cotas,
        ],
    ),
    (
        "Agentes",
        "Agents",
        &[
            SettingsPage::Claude,
            SettingsPage::Antigravity,
            SettingsPage::Codex,
            SettingsPage::Opencode,
            SettingsPage::Mcp,
            SettingsPage::Skills,
        ],
    ),
    ("Integrações", "Integrations", &[SettingsPage::Github]),
    ("Outros", "Other", &[SettingsPage::Sobre]),
];

/// Tamanho do modal: `min(980, largura − 48)` × `min(680, altura − 48)`. Não depende da página.
pub fn settings_modal_size(screen: Vec2) -> Vec2 {
    Vec2::new(
        (screen.x - 48.0).clamp(320.0, 980.0),
        (screen.y - 48.0).clamp(280.0, 680.0),
    )
}

/// Título Display e frase de apoio de uma página.
pub fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(20.0, style::bold_family()))
                .color(style::TEXT_PRIMARY),
        );
        ui.add_space(2.0);
        ui.label(RichText::new(subtitle).size(12.5).color(style::TEXT_MUTED));
    });
}

/// Cartão de um grupo de linhas.
fn group(ui: &mut Ui, title: Option<&str>, content: impl FnOnce(&mut Ui)) {
    if let Some(title) = title {
        ui.add_space(6.0);
        ui.label(
            RichText::new(title)
                .font(FontId::new(11.5, style::bold_family()))
                .color(style::TEXT_MUTED),
        );
        ui.add_space(4.0);
    }
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
    ui.add_space(12.0);
}

/// Linha de configuração: título e descrição à esquerda, controle à direita.
fn row(ui: &mut Ui, title: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        let text_w = (ui.available_width() - 240.0).max(160.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.add_space(8.0);
            ui.label(RichText::new(title).size(13.5).color(style::TEXT_PRIMARY));
            if let Some(desc) = desc {
                ui.add(
                    egui::Label::new(RichText::new(desc).size(12.0).color(style::TEXT_MUTED))
                        .wrap(),
                );
            }
            ui.add_space(8.0);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

fn row_text(ui: &mut Ui, title: &str, desc: Option<&str>, value: &mut String) -> egui::Response {
    let mut response = None;
    row(ui, title, desc, |ui| {
        response = Some(ui.add(egui::TextEdit::singleline(value).desired_width(230.0)))
    });
    response.expect("row text field")
}

fn divider(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = ui.cursor().top();
    ui.painter()
        .hline(rect.x_range(), y, Stroke::new(1.0, style::BORDER));
}

/// Lista de escolha com a aparência de botão secundário (ComboBox do egui).
pub(crate) fn select_width<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    current: &T,
    options: &[(T, String)],
    width: f32,
) -> Option<T> {
    let text = options
        .iter()
        .find(|(v, _)| v == current)
        .map_or_else(String::new, |(_, l)| l.clone());
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .width(width)
        .show_ui(ui, |ui| {
            for (value, label) in options {
                if ui.selectable_label(value == current, label).clicked() {
                    chosen = Some(value.clone());
                }
            }
        });
    chosen
}

fn select<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    current: &T,
    options: &[(T, String)],
) -> Option<T> {
    select_width(ui, id, current, options, 180.0)
}

impl PrumoApp {
    pub(crate) fn settings(&mut self, ctx: &egui::Context) {
        let size = settings_modal_size(ctx.content_rect().size());
        let page = self.settings_page;
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("configuracoes"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                egui::Frame::new()
                    .fill(style::BG_PANEL)
                    .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(14)),
            )
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let nav = Rect::from_min_size(rect.min, Vec2::new(NAV_WIDTH, rect.height()));
                let content = Rect::from_min_max(pos2(nav.right(), rect.top()), rect.max);
                ui.painter().rect_filled(
                    nav,
                    CornerRadius {
                        nw: 14,
                        sw: 14,
                        ne: 0,
                        se: 0,
                    },
                    style::BG_BASE,
                );
                ui.painter()
                    .vline(nav.right(), nav.y_range(), Stroke::new(1.0, style::BORDER));

                ui.scope_builder(UiBuilder::new().max_rect(nav.shrink(12.0)), |ui| {
                    self.settings_nav(ui);
                });

                let lang = self.config.language;
                let close_rect = Rect::from_min_size(
                    pos2(content.right() - 40.0, content.top() + 12.0),
                    Vec2::splat(28.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(close_rect), |ui| {
                    if style::icon_button(ui, SolarIcon::Close, i18n::settings::close_esc(lang))
                        .clicked()
                    {
                        close = true;
                    }
                });

                let body = Rect::from_min_max(
                    pos2(content.left() + 36.0, content.top() + 28.0),
                    pos2(content.right() - 36.0, content.bottom() - 20.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                    ui.set_clip_rect(body.expand(4.0));
                    if page == SettingsPage::Mcp {
                        self.mcp_page(ui, ctx);
                    } else if page == SettingsPage::Skills {
                        self.skills_page(ui, ctx);
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt(("pagina_config", page as u8))
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.settings_page_ui(ui, page));
                    }
                });
            });
        if close || response.should_close() {
            self.actions.push(Action::CloseSettings);
        }
    }

    /// Navegação com a busca no topo.
    fn settings_nav(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::settings::title(lang))
                    .font(FontId::new(14.0, style::bold_family()))
                    .color(style::TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                style::kbd(ui, "Ctrl ,");
            });
        });
        ui.add_space(10.0);
        self.settings_search_box(ui);
        if !self.settings_search.trim().is_empty() {
            self.settings_search_results(ui);
            return;
        }
        let mcp_total = self.mcp.servers.len();
        for (title_pt, title_en, pages) in NAV {
            ui.add_space(8.0);
            ui.label(
                RichText::new(lang.t(title_pt, title_en))
                    .font(FontId::new(11.5, style::bold_family()))
                    .color(style::TEXT_MUTED),
            );
            ui.add_space(2.0);
            for &page in pages {
                let count = (page == SettingsPage::Mcp && mcp_total > 0).then_some(mcp_total);
                if nav_item(ui, lang, page, self.settings_page == page, count).clicked() {
                    self.settings_page = page;
                }
            }
        }
    }

    /// Campo "Buscar configuração". Esc com texto limpa a busca e é consumido aqui, antes de o
    /// modal vê-lo (senão fecharia); Enter abre a primeira página encontrada.
    fn settings_search_box(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let id = ui.make_persistent_id("busca_config");
        // O egui tira o foco no começo do quadro em que o Esc chega: vale o foco do quadro
        // anterior, guardado abaixo.
        let focus_id = id.with("foco");
        let had_focus = ui.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        let esc = had_focus
            && !self.settings_search.is_empty()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc {
            self.settings_search.clear();
        }
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.settings_search)
                .id(id)
                .hint_text(lang.t("Buscar configuração", "Search settings"))
                .desired_width(f32::INFINITY),
        );
        if esc {
            resp.request_focus();
        }
        let focused = esc || resp.has_focus();
        ui.data_mut(|d| d.insert_temp(focus_id, focused));
        if resp.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let Some(hit) = search::search(&self.settings_search, lang).first()
        {
            self.settings_page = hit.page;
        }
        ui.add_space(4.0);
    }

    /// Páginas encontradas, cada uma com os títulos que bateram logo abaixo.
    fn settings_search_results(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let hits = search::search(&self.settings_search, lang);
        if hits.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new(lang.t("Nada encontrado.", "No results."))
                    .size(12.5)
                    .color(style::TEXT_MUTED),
            );
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("busca_config_resultados")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for hit in &hits {
                    ui.add_space(4.0);
                    let active = self.settings_page == hit.page;
                    if nav_item(ui, lang, hit.page, active, None).clicked() {
                        self.settings_page = hit.page;
                    }
                    for label in &hit.labels {
                        if search_result_item(ui, label).clicked() {
                            self.settings_page = hit.page;
                        }
                    }
                }
            });
    }

    fn settings_page_ui(&mut self, ui: &mut Ui, page: SettingsPage) {
        ui.set_width(ui.available_width());
        match page {
            SettingsPage::Geral => self.page_general(ui),
            SettingsPage::Avisos => self.page_notifications(ui),
            SettingsPage::Cotas => self.page_usage(ui),
            SettingsPage::Claude => self.page_claude(ui),
            SettingsPage::Antigravity => self.page_agy(ui),
            SettingsPage::Codex => self.page_codex(ui),
            SettingsPage::Opencode => self.page_opencode(ui),
            SettingsPage::Github => self.page_github(ui),
            SettingsPage::Sobre => self.page_about(ui),
            // A página de MCP tem rolagem própria (veja `settings`).
            SettingsPage::Mcp | SettingsPage::Skills => {}
        }
        let provider = Provider::ALL
            .into_iter()
            .find(|p| SettingsPage::for_provider(*p) == page);
        // Sem o executável do OpenCode a página dele só mostra onde apontá-lo.
        if let Some(p) = provider
            && (p != Provider::Opencode || self.opencode_executable.is_some())
        {
            self.cli_update_group(ui, p);
        }
    }
}

/// Título encontrado pela busca, recuado sob o item da página.
fn search_result_item(ui: &mut Ui, label: &str) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
        }
        let color = if resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_MUTED
        };
        let galley = widgets::truncated_galley(
            ui,
            label,
            FontId::proportional(12.0),
            color,
            rect.width() - 40.0,
        );
        ui.painter().galley(
            pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    }
    resp
}

/// Item da navegação: ícone, nome e contador opcional; ativo em `BG_SURFACE`.
fn nav_item(
    ui: &mut Ui,
    lang: Language,
    page: SettingsPage,
    active: bool,
    count: Option<usize>,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if active {
            style::BG_SURFACE
        } else if resp.hovered() {
            style::BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(15.0));
        let color = if active || resp.hovered() {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_SECONDARY
        };
        match page.icon() {
            NavIcon::Solar(icon) => widgets::paint_solar_icon(ui, icon, icon_rect, color),
            NavIcon::Logo(p) => widgets::paint_logo(ui, p, icon_rect.shrink(1.0)),
        }
        ui.painter().text(
            pos2(rect.left() + 32.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            page.label(lang),
            FontId::proportional(13.0),
            color,
        );
        if let Some(n) = count {
            ui.painter().text(
                pos2(rect.right() - 10.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                n.to_string(),
                FontId::monospace(11.0),
                style::TEXT_MUTED,
            );
        }
    }
    resp
}

impl PrumoApp {
    /// Confirmação ao fechar com conversas rodando ou terminais abertos.
    pub(crate) fn close_dialog(&mut self, ctx: &egui::Context) {
        let lang = self.config.language;
        let running = self.running_chats();
        let terminals = self.terminal_panel.open_count();
        let dialog = egui::Modal::new(egui::Id::unique("fechar")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(lang.t("Fechar o Prumo?", "Close Prumo?"));
            ui.add_space(8.0);
            match running {
                0 => {}
                1 => {
                    ui.label(lang.t(
                        "1 conversa em andamento será interrompida.",
                        "1 active conversation will be interrupted.",
                    ));
                }
                n => {
                    ui.label(match lang {
                        Language::PtBr => {
                            format!("{n} conversas em andamento serão interrompidas.")
                        }
                        Language::En => format!("{n} active conversations will be interrupted."),
                    });
                }
            }
            match terminals {
                0 => {}
                1 => {
                    ui.label(lang.t(
                        "1 terminal aberto será encerrado.",
                        "1 open terminal will be closed.",
                    ));
                }
                n => {
                    ui.label(match lang {
                        Language::PtBr => format!("{n} terminais abertos serão encerrados."),
                        Language::En => format!("{n} open terminals will be closed."),
                    });
                }
            }
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::danger_button(ui, i18n::common::close(lang)).clicked() {
                    self.actions.push(Action::ConfirmClose);
                }
                if style::ghost_button(
                    ui,
                    RichText::new(i18n::common::cancel(lang)).color(style::TEXT_SECONDARY),
                )
                .clicked()
                {
                    self.actions.push(Action::CancelClose);
                }
            });
        });
        if dialog.should_close() {
            self.actions.push(Action::CancelClose);
        }
    }

    /// Confirmação ao excluir uma ou mais conversas da lista do Prumo.
    pub(crate) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let count = self.confirm_delete.as_ref().map_or(0, Vec::len);
        if count == 0 {
            return;
        }
        let lang = self.config.language;
        let resp = egui::Modal::new(egui::Id::unique("excluir_conversas")).show(ctx, |ui| {
            ui.set_width(360.0);
            let title = if count == 1 {
                lang.t("Excluir 1 conversa?", "Delete 1 conversation?")
                    .to_string()
            } else {
                match lang {
                    Language::PtBr => format!("Excluir {count} conversas?"),
                    Language::En => format!("Delete {count} conversations?"),
                }
            };
            ui.heading(title);
            ui.add_space(8.0);
            ui.label(
                RichText::new(lang.t(
                    "Elas serão removidas da lista do Prumo. Os arquivos originais dos agentes não são alterados.",
                    "They will be removed from Prumo's list. The agents' original files are not modified.",
                ))
                .color(style::TEXT_SECONDARY),
            );
            let opencode = self
                .confirm_delete
                .iter()
                .flatten()
                .any(|k| k.starts_with("opencode:"));
            if opencode && self.opencode_executable.is_some() {
                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.opencode_threads.delete_remote,
                    lang.t(
                        "Apagar também no OpenCode (não dá para desfazer)",
                        "Also delete in OpenCode (cannot be undone)",
                    ),
                );
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::danger_button(ui, i18n::common::delete(lang)).clicked() {
                    self.actions.push(Action::ConfirmDeleteThreads);
                }
                if style::ghost_button(
                    ui,
                    RichText::new(i18n::common::cancel(lang)).color(style::TEXT_SECONDARY),
                )
                .clicked()
                {
                    self.actions.push(Action::CancelDeleteThreads);
                }
            });
        });
        if resp.should_close() {
            self.actions.push(Action::CancelDeleteThreads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanho_do_modal_segue_a_janela_e_nao_a_pagina() {
        assert_eq!(
            settings_modal_size(Vec2::new(1600.0, 1000.0)),
            Vec2::new(980.0, 680.0)
        );
        // Janela pequena (1100 × 720, a padrão): cabe com 24 px de folga em cada lado.
        assert_eq!(
            settings_modal_size(Vec2::new(1100.0, 720.0)),
            Vec2::new(980.0, 672.0)
        );
        assert_eq!(
            settings_modal_size(Vec2::new(900.0, 600.0)),
            Vec2::new(852.0, 552.0)
        );
    }

    #[test]
    fn toda_pagina_aparece_na_navegacao() {
        let all = [
            SettingsPage::Geral,
            SettingsPage::Avisos,
            SettingsPage::Cotas,
            SettingsPage::Claude,
            SettingsPage::Antigravity,
            SettingsPage::Codex,
            SettingsPage::Opencode,
            SettingsPage::Mcp,
            SettingsPage::Github,
            SettingsPage::Sobre,
        ];
        for page in all {
            assert_eq!(
                NAV.iter().filter(|(_, _, ps)| ps.contains(&page)).count(),
                1,
                "{page:?}"
            );
        }
    }
}
