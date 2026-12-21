//! Cabeçalho de um grupo de conversas por worktree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, CornerRadius, FontId, Rect, Sense, pos2, vec2};

use crate::app::worktrees::groups::{Head, Kind};
use crate::app::{Action, GitEntry};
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

/// Arquivos alterados na worktree do grupo. A pasta principal já tem o crachá do projeto.
pub(super) fn changes(kind: &Kind<'_>, git: &HashMap<PathBuf, GitEntry>) -> u32 {
    let Kind::Tree(path, _) = kind else {
        return 0;
    };
    git.get(*path)
        .and_then(GitEntry::status)
        .map_or(0, |s| s.staged + s.unstaged + s.untracked + s.conflicts)
}

/// Menu do grupo (botão direito e ⋯).
fn menu(ui: &mut egui::Ui, project: &Path, path: &Path, lang: Language, actions: &mut Vec<Action>) {
    let items = [
        (
            lang.t("Abrir pasta", "Open folder"),
            Action::OpenFolder(path.into()),
        ),
        (
            lang.t("Ver alterações", "View changes"),
            Action::OpenChanges(path.into()),
        ),
        (
            lang.t("Worktrees…", "Worktrees…"),
            Action::Worktrees(project.into(), None),
        ),
    ];
    for (label, action) in items {
        if ui.button(label).clicked() {
            actions.push(action);
            ui.close();
        }
    }
}

/// "+" e ⋯ da worktree, à direita do cabeçalho.
pub(super) fn buttons(
    ui: &mut egui::Ui,
    header: &egui::Response,
    kind: &Kind<'_>,
    project: &Path,
    lang: Language,
    actions: &mut Vec<Action>,
) {
    let Kind::Tree(path, _) = kind else {
        return;
    };
    header.context_menu(|ui| menu(ui, project, path, lang, actions));
    if !shows_buttons(ui, header.rect, header.id) {
        return;
    }
    let slot = |i: f32| {
        Rect::from_center_size(
            pos2(
                header.rect.right() - 14.0 - 26.0 * i,
                header.rect.center().y,
            ),
            vec2(24.0, 24.0),
        )
    };
    let button = |rect: Rect, salt: &str, icon, tip: &str| {
        let resp = ui
            .interact(rect, header.id.with(salt), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), style::BG_ACTIVE);
        }
        let icon_rect = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
        widgets::paint_solar_icon(ui, icon, icon_rect, style::TEXT_SECONDARY);
        resp
    };
    let more = button(
        slot(0.0),
        "mais",
        SolarIcon::More,
        lang.t("Mais ações da worktree", "More worktree actions"),
    );
    let add = button(
        slot(1.0),
        "nova",
        SolarIcon::Add,
        lang.t(
            "Nova conversa nesta worktree",
            "New conversation in this worktree",
        ),
    );
    if add.clicked() {
        actions.push(Action::NewChatInWorktree(
            project.into(),
            path.to_path_buf(),
        ));
    }
    egui::Popup::menu(&more)
        .id(header.id.with("menu"))
        .show(|ui| menu(ui, project, path, lang, actions));
}

/// Os botões aparecem com o ponteiro na linha e ficam enquanto o menu está aberto.
fn shows_buttons(ui: &egui::Ui, rect: Rect, id: egui::Id) -> bool {
    ui.rect_contains_pointer(rect) || egui::Popup::is_id_open(ui.ctx(), id.with("menu"))
}

/// Aviso de agentes respondendo ao mesmo tempo na mesma pasta.
pub(super) fn conflict_line(ui: &mut egui::Ui, running: usize, lang: Language) {
    let text = match lang {
        Language::PtBr => format!("{running} agentes nesta pasta"),
        Language::En => format!("{running} agents in this folder"),
    };
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add(
            egui::Label::new(egui::RichText::new(text).size(11.0).color(style::AMBER))
                .selectable(false),
        )
        .on_hover_text(lang.t(
            "Agentes respondendo ao mesmo tempo podem sobrescrever os arquivos um do outro.",
            "Agents running at the same time can overwrite each other's files.",
        ));
    });
}

/// Desenha o cabeçalho. Com `open`, mostra a seta e aceita clique; `None` é um rótulo fixo.
pub(super) fn header(
    ui: &mut egui::Ui,
    kind: &Kind<'_>,
    project: &Path,
    count: usize,
    open: Option<bool>,
    changes: u32,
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
    let is_tree = matches!(kind, Kind::Tree(..));
    if is_tree && open.is_some() && shows_buttons(ui, rect, id) {
        right -= 54.0;
    } else if changes > 0 {
        let text = format!("{changes} {}", lang.t("alt.", "chg."));
        let font = FontId::proportional(11.0);
        let center = pos2(right, rect.center().y);
        let drawn = ui
            .painter()
            .text(center, Align2::RIGHT_CENTER, text, font, style::AMBER);
        right = drawn.left() - 8.0;
    }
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
