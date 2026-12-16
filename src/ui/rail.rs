//! Faixa de navegação esquerda e botões do painel direito. As duas áreas usam o mesmo
//! tamanho de ícone e estilo de indicadores.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, Response, Sense, Ui, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::ui::side_pane::{self, SidePane};
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};

pub const RAIL_WIDTH: f32 = 48.0;
const BUTTON: f32 = 34.0;
/// Botões da barra do painel lateral (mais baixa que a faixa de projetos).
const TOOLBAR_BUTTON: f32 = 28.0;
/// Largura da barra com `buttons` botões (e o espaço de 2 px entre eles): quatro fixos e o
/// da Orquestração quando o modo está ligado.
pub(crate) fn toolbar_width(buttons: usize) -> f32 {
    let n = buttons as f32;
    TOOLBAR_BUTTON * n + 2.0 * (n - 1.0).max(0.0)
}

/// Botões da barra no estado atual.
pub(crate) fn toolbar_buttons(orchestration_enabled: bool) -> usize {
    if orchestration_enabled { 5 } else { 4 }
}

/// Marcador no canto de um botão da faixa.
enum Badge {
    None,
    /// Número de arquivos alterados.
    Count(u32),
    /// Ponto de status (CI).
    Dot(Color32),
}

impl PrumoApp {
    pub(crate) fn rail(&mut self, ui: &mut Ui, projects_fit: bool) {
        let lang = self.config.language;
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(2.0);

        if rail_button(
            ui,
            SolarIcon::Chat,
            self.config.sidebar_visible && projects_fit,
            lang.t("Conversas (Ctrl+B)", "Conversations (Ctrl+B)"),
            Badge::None,
        )
        .clicked()
        {
            self.toggle_projects_sidebar(projects_fit);
        }

        let new_cwd = self.new_chat_cwd();
        let new_btn = rail_button(
            ui,
            SolarIcon::Add,
            false,
            if new_cwd.is_some() {
                lang.t("Nova conversa (Ctrl+N)", "New conversation (Ctrl+N)")
            } else {
                lang.t(
                    "Nova conversa (adicione um projeto antes)",
                    "New conversation (add a project first)",
                )
            },
            Badge::None,
        );
        if new_btn.clicked()
            && let Some(cwd) = new_cwd
        {
            self.actions
                .push(Action::NewChat(self.config.last_provider, cwd));
        }

        // Configurações e avatar ficam no pé da faixa.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            avatar(ui);
            ui.add_space(4.0);
            let has_update = self.app_update.has_update();
            if rail_button(
                ui,
                SolarIcon::Settings,
                self.settings_open,
                if has_update {
                    lang.t(
                        "Atualização disponível · Sobre o Prumo",
                        "Update available · About Prumo",
                    )
                } else {
                    lang.t("Configurações (Ctrl+,)", "Settings (Ctrl+,)")
                },
                if has_update {
                    Badge::Dot(style::AMBER)
                } else {
                    Badge::None
                },
            )
            .clicked()
            {
                self.actions.push(Action::OpenSettings(
                    has_update.then_some(crate::ui::settings::SettingsPage::Sobre),
                ));
            }
        });
    }

    /// Um só painel, sem painel lateral e com conversa à vista: os botões do painel lateral vão
    /// na linha do título da conversa em vez de numa linha própria.
    pub(crate) fn toolbar_in_header(&self) -> bool {
        self.side_pane.is_none()
            && !self.workspace.needs_chrome()
            && self.selected().is_some_and(|(_, id)| {
                self.selected_thread().is_some() || self.chats.contains_key(id)
            })
    }

    /// Botões do painel lateral. `compact` encolhe a barra quando ela divide a coluna com as
    /// conversas (sem painel lateral aberto).
    pub(crate) fn side_pane_toolbar(&mut self, ui: &mut Ui, inset: f32, compact: bool) {
        // Uma vez por quadro: ao fechar o painel com uma conversa aberta, a barra passa para o
        // cabeçalho da conversa no mesmo quadro, e os botões de lá têm o mesmo id. O clique
        // chegaria às duas cópias e o painel reabriria.
        let pass = ui.ctx().cumulative_pass_nr();
        let drawn_id = egui::Id::unique("side_pane_toolbar_pass");
        if ui.ctx().data(|d| d.get_temp::<u64>(drawn_id)) == Some(pass) {
            return;
        }
        ui.ctx().data_mut(|d| d.insert_temp(drawn_id, pass));
        let lang = self.config.language;
        let before = self.side_pane;
        // Mesmo tamanho aberto ou fechado: os botões não saem do lugar ao alternar o painel.
        let size = TOOLBAR_BUTTON;
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), size), layout, |ui| {
            ui.add_space(inset);
            ui.spacing_mut().item_spacing.x = 2.0;
            let changed = self
                .current_project()
                .and_then(|p| self.git.get(&p))
                .and_then(crate::app::GitEntry::status)
                .map_or(0, |s| s.staged + s.unstaged + s.untracked + s.conflicts);
            let files_shown = self.side_pane == Some(SidePane::Files)
                && self.changes.open
                && !(self.md_viewer.open && self.changes.show_markdown);
            if self.config.orchestration_enabled
                && pane_button(
                    ui,
                    size,
                    SolarIcon::Orchestration,
                    self.side_pane == Some(SidePane::Orchestration),
                    crate::i18n::orchestration::title(lang),
                    Badge::None,
                )
                .clicked()
            {
                self.side_pane = side_pane::toggle(self.side_pane, SidePane::Orchestration);
            }
            if pane_button(
                ui,
                size,
                SolarIcon::Changes,
                files_shown,
                lang.t("Alterações (Ctrl+Shift+G)", "Changes (Ctrl+Shift+G)"),
                if changed > 0 {
                    Badge::Count(changed)
                } else {
                    Badge::None
                },
            )
            .clicked()
            {
                if files_shown {
                    self.side_pane = None;
                } else {
                    self.actions.push(Action::ToggleChanges(None));
                }
            }

            let ci = self.active_ci_state();
            let gh_hover = match ci {
                Some(crate::sources::github::CiState::Success) => {
                    lang.t("GitHub · CI passou", "GitHub · CI passed")
                }
                Some(crate::sources::github::CiState::Pending) => {
                    lang.t("GitHub · CI em andamento", "GitHub · CI running")
                }
                Some(crate::sources::github::CiState::Failure) => {
                    lang.t("GitHub · CI falhou", "GitHub · CI failed")
                }
                None => lang.t("GitHub (PR e CI)", "GitHub (PR & CI)"),
            };
            if pane_button(
                ui,
                size,
                SolarIcon::Github,
                self.side_pane == Some(SidePane::Github),
                gh_hover,
                ci.map_or(Badge::None, |c| {
                    Badge::Dot(crate::ui::github_panel::ci_color(c))
                }),
            )
            .clicked()
            {
                self.side_pane = side_pane::toggle(self.side_pane, SidePane::Github);
            }

            if pane_button(
                ui,
                size,
                SolarIcon::Gauge,
                self.side_pane == Some(SidePane::Usage),
                lang.t("Cotas e contexto", "Quotas & context"),
                Badge::None,
            )
            .clicked()
            {
                self.side_pane = side_pane::toggle(self.side_pane, SidePane::Usage);
            }
            if pane_button(
                ui,
                size,
                SolarIcon::Run,
                self.side_pane == Some(SidePane::Terminal),
                "Terminal",
                Badge::None,
            )
            .clicked()
            {
                self.side_pane = side_pane::toggle(self.side_pane, SidePane::Terminal);
            }
        });
        if self.side_pane != before {
            ui.ctx().request_repaint();
        }
        if !compact {
            ui.add_space(4.0);
        }
    }
}

/// Botão quadrado da faixa: fundo `BG_SURFACE` e traço de 2 px da assinatura quando ativo.
fn rail_button(ui: &mut Ui, icon: SolarIcon, active: bool, tip: &str, badge: Badge) -> Response {
    let rail = ui.max_rect();
    let (row, _) = ui.allocate_exact_size(Vec2::new(rail.width(), BUTTON), Sense::hover());
    let rect = Rect::from_center_size(row.center(), Vec2::splat(BUTTON));
    navigation_button(ui, rect, icon, active, tip, badge, Some(rail.left()))
}

fn pane_button(
    ui: &mut Ui,
    size: f32,
    icon: SolarIcon,
    active: bool,
    tip: &str,
    badge: Badge,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    navigation_button(ui, rect, icon, active, tip, badge, None)
}

fn navigation_button(
    ui: &Ui,
    rect: Rect,
    icon: SolarIcon,
    active: bool,
    tip: &str,
    badge: Badge,
    rail_left: Option<f32>,
) -> Response {
    let resp = ui
        .interact(
            rect,
            egui::Id::unique(("navigation_button", icon)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, tip)
    });
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    let fill = if active {
        style::BG_SURFACE
    } else if resp.hovered() || resp.has_focus() {
        style::BG_HOVER
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    if active {
        let bar = if let Some(left) = rail_left {
            Rect::from_min_size(pos2(left, rect.top() + 9.0), Vec2::new(2.0, 16.0))
        } else {
            Rect::from_min_size(
                pos2(rect.left() + 9.0, rect.bottom() - 2.0),
                Vec2::new(16.0, 2.0),
            )
        };
        painter.rect_filled(bar, CornerRadius::same(1), style::PRUMO);
    }
    let color = if active || resp.hovered() || resp.has_focus() {
        style::TEXT_PRIMARY
    } else {
        style::TEXT_MUTED
    };
    widgets::paint_solar_icon(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        color,
    );
    match badge {
        Badge::None => {}
        Badge::Dot(c) => {
            let center = pos2(rect.right() - 8.5, rect.top() + 8.5);
            painter.circle_filled(center, 5.0, style::BG_BASE);
            painter.circle_filled(center, 3.5, c);
        }
        Badge::Count(n) => {
            let text = if n > 99 {
                "99+".to_string()
            } else {
                n.to_string()
            };
            let galley = painter.layout_no_wrap(
                text,
                FontId::new(9.5, style::bold_family()),
                style::TEXT_SECONDARY,
            );
            let size = Vec2::new((galley.size().x + 8.0).max(14.0), 13.0);
            let pill =
                Rect::from_min_size(pos2(rect.right() - size.x + 2.0, rect.top() + 3.0), size);
            painter.rect_filled(pill.expand(2.0), CornerRadius::same(8), style::BG_BASE);
            painter.rect_filled(pill, CornerRadius::same(6), style::BG_ACTIVE);
            painter.galley(
                pill.center() - galley.size() / 2.0,
                galley,
                style::TEXT_SECONDARY,
            );
        }
    }
    resp
}

/// Círculo com as iniciais do usuário do Windows.
fn avatar(ui: &mut Ui) {
    let name = std::env::var("USERNAME").unwrap_or_default();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.circle_filled(rect.center(), 13.0, style::BG_ACTIVE);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            initials(&name),
            FontId::proportional(11.0),
            style::TEXT_SECONDARY,
        );
    }
    if !name.is_empty() {
        resp.on_hover_text(format!("{name} · Prumo v{}", env!("CARGO_PKG_VERSION")));
    }
}

/// Até duas iniciais: "Thiago Oliveira" → "TO", "thiago" → "T".
fn initials(name: &str) -> String {
    let letters: String = name
        .split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-')
        .filter_map(|part| part.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if letters.is_empty() {
        "?".into()
    } else {
        letters
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iniciais_do_usuario() {
        assert_eq!(initials("Thiago Oliveira"), "TO");
        assert_eq!(initials("thiago"), "T");
        assert_eq!(initials("ana.maria.souza"), "AM");
        assert_eq!(initials(""), "?");
    }
}
