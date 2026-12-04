//! Faixa de ícones da esquerda (48 px, sobre o `BG_BASE`): Conversas, Nova conversa, Alterações,
//! GitHub, Cotas e, embaixo, Configurações e o avatar. Alterações, GitHub e Cotas abrem e fecham
//! o painel lateral único (veja `side_pane`).

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, Response, Sense, Ui, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::ui::side_pane::{self, SidePane};
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};

pub const RAIL_WIDTH: f32 = 48.0;
const BUTTON: f32 = 34.0;

/// Marcador no canto de um botão da faixa.
enum Badge {
    None,
    /// Número de arquivos alterados.
    Count(u32),
    /// Ponto de status (CI).
    Dot(Color32),
}

impl PrumoApp {
    pub(crate) fn rail(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(2.0);

        if rail_button(
            ui,
            SolarIcon::Chat,
            self.show_sidebar,
            "Conversas (Ctrl+B)",
            Badge::None,
        )
        .clicked()
        {
            self.show_sidebar = !self.show_sidebar;
        }

        let new_cwd = self.new_chat_cwd();
        let new_btn = rail_button(
            ui,
            SolarIcon::Add,
            false,
            if new_cwd.is_some() {
                "Nova conversa (Ctrl+N)"
            } else {
                "Nova conversa (adicione um projeto antes)"
            },
            Badge::None,
        );
        if new_btn.clicked()
            && let Some(cwd) = new_cwd
        {
            self.actions
                .push(Action::NewChat(self.config.last_provider, cwd));
        }

        let changed = self
            .current_project()
            .and_then(|p| self.git.get(&p))
            .and_then(crate::app::GitEntry::status)
            .map_or(0, |s| s.staged + s.unstaged + s.untracked + s.conflicts);
        let files_shown = self.side_pane == Some(SidePane::Files) && self.changes.open;
        if rail_button(
            ui,
            SolarIcon::Changes,
            files_shown,
            "Alterações (Ctrl+Shift+G)",
            if changed > 0 {
                Badge::Count(changed)
            } else {
                Badge::None
            },
        )
        .clicked()
        {
            self.actions.push(Action::ToggleChanges(None));
        }

        let ci = self.active_ci_state();
        let gh_hover = match ci {
            Some(crate::sources::github::CiState::Success) => "GitHub · CI passou",
            Some(crate::sources::github::CiState::Pending) => "GitHub · CI em andamento",
            Some(crate::sources::github::CiState::Failure) => "GitHub · CI falhou",
            None => "GitHub (PR e CI)",
        };
        if rail_button(
            ui,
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

        if rail_button(
            ui,
            SolarIcon::Gauge,
            self.side_pane == Some(SidePane::Usage),
            "Cotas e contexto",
            Badge::None,
        )
        .clicked()
        {
            self.side_pane = side_pane::toggle(self.side_pane, SidePane::Usage);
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
                    "Atualização disponível · Sobre o Prumo"
                } else {
                    "Configurações (Ctrl+,)"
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
}

/// Botão quadrado da faixa: fundo `BG_SURFACE` e traço de 2 px da assinatura quando ativo.
fn rail_button(ui: &mut Ui, icon: SolarIcon, active: bool, tip: &str, badge: Badge) -> Response {
    let rail = ui.max_rect();
    let (row, _) = ui.allocate_exact_size(Vec2::new(rail.width(), BUTTON), Sense::hover());
    let rect = Rect::from_center_size(row.center(), Vec2::splat(BUTTON));
    let resp = ui
        .interact(rect, ui.scope_id().with(tip), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    let fill = if active {
        style::BG_SURFACE
    } else if resp.hovered() {
        style::BG_HOVER
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    if active {
        let bar = Rect::from_min_max(
            pos2(rail.left(), rect.top() + 9.0),
            pos2(rail.left() + 2.0, rect.bottom() - 9.0),
        );
        painter.rect_filled(bar, CornerRadius::same(1), style::accent(ui));
    }
    let color = if active || resp.hovered() {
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
