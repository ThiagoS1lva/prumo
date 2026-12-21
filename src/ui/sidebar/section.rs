//! Cabeçalho de um grupo de conversas por worktree.

use std::path::Path;

use eframe::egui::{self, Align2, CornerRadius, FontId, Rect, Sense, pos2, vec2};

use crate::app::worktrees::groups::{Head, Kind};
use crate::i18n::Language;
use crate::projects::project_name;
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};

const HEIGHT: f32 = 24.0;

/// Nome do grupo: a branch, ou a pasta quando não há branch para mostrar.
pub(super) fn title(kind: &Kind<'_>, lang: Language) -> String {
    match kind {
        Kind::Main => lang.t("Pasta principal", "Main folder").to_owned(),
        Kind::Tree(_, Head::Branch(branch)) => branch.clone(),
        Kind::Tree(path, Head::Detached) => format!(
            "{} · {}",
            lang.t("HEAD destacado", "Detached HEAD"),
            project_name(path)
        ),
        Kind::Tree(path, Head::Unknown) => project_name(path),
        Kind::Removed => lang
            .t("Worktrees removidas", "Removed worktrees")
            .to_owned(),
    }
}

/// `true` se o grupo está aberto. As removidas nascem fechadas.
pub(super) fn is_open(kind: &Kind<'_>, toggled: bool) -> bool {
    (*kind != Kind::Removed) != toggled
}

/// Desenha o cabeçalho. Com `open`, mostra a seta e aceita clique; `None` é um rótulo fixo.
pub(super) fn header(
    ui: &mut egui::Ui,
    kind: &Kind<'_>,
    project: &Path,
    count: usize,
    open: Option<bool>,
    lang: Language,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let sense = if open.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let id = egui::Id::unique(("worktree_section", project, kind.key(project)));
    let mut resp = ui.interact(rect, id, sense);
    if open.is_some() {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
        }
    }
    let mut left = rect.left() + 8.0;
    if let Some(open) = open {
        let icon = if open {
            SolarIcon::ArrowDown
        } else {
            SolarIcon::ArrowRight
        };
        let arrow = Rect::from_center_size(pos2(left + 7.0, rect.center().y), vec2(12.0, 12.0));
        widgets::paint_solar_icon(ui, icon, arrow, style::TEXT_MUTED);
        left += 22.0;
    }
    let mut right = rect.right() - 8.0;
    // A contagem só importa quando as conversas não estão à vista.
    if open == Some(false) || (open.is_none() && *kind == Kind::Removed) {
        let drawn = ui.painter().text(
            pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            count.to_string(),
            FontId::proportional(11.5),
            style::TEXT_MUTED,
        );
        right = drawn.left() - 8.0;
    }
    let text = widgets::truncated_galley(
        ui,
        &title(kind, lang),
        FontId::proportional(11.5),
        style::TEXT_MUTED,
        right - left,
    );
    ui.painter().galley(
        pos2(left, rect.center().y - text.size().y / 2.0),
        text,
        style::TEXT_MUTED,
    );
    let hover = match kind {
        Kind::Main => project.display().to_string(),
        Kind::Tree(path, _) => format!("{}\n{}", title(kind, lang), path.display()),
        Kind::Removed => lang
            .t(
                "Conversas de worktrees que não existem mais. O histórico continua disponível.",
                "Conversations from worktrees that no longer exist. Their history is still available.",
            )
            .to_owned(),
    };
    resp.on_hover_text(hover)
}
