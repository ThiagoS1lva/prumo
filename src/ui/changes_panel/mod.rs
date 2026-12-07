//! Painel lateral "Alterações": arquivos alterados do projeto com a contagem de linhas e o diff
//! de cada um, sem abrir o arquivo no editor. Só leitura: commit, stage e descartar ficam com o
//! agente (botão "Pedir commit") ou com o terminal.
//!
//! As linhas são todas da mesma altura e desenhadas com `show_rows`, então só o que está na tela
//! custa algo por quadro, mesmo com "Ver tudo" aberto em muitos arquivos.

mod state;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Vec2, pos2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::session::Quote;
use crate::i18n::{Language, git_github as i18n};
use crate::sources::git::{ChangedFile, DiffLineKind, DiffSource, GitChanges};
use crate::ui::{style, widgets};

pub use state::{ChangesState, FileKey, commit_request_for};
use state::{DiffEntry, LineSelection, MAX_DIFF_LINES, Note, Row, kind_color, quote_text};

const ROW_H: f32 = 20.0;
const GUTTER_W: f32 = 38.0;

impl PrumoApp {
    /// Painel lateral direito: "Alterações" e o leitor `.md` dividem o mesmo espaço, com abas
    /// quando os dois estão abertos.
    pub(crate) fn side_panel(&mut self, ui: &mut egui::Ui) {
        let both = self.changes.open && self.md_viewer.open;
        self.changes.tabs = both;
        if self.changes.open && !(both && self.changes.show_markdown) {
            self.changes_panel(ui);
        } else {
            self.md_viewer_panel(ui);
        }
    }

    /// Abas Alterações / arquivo `.md`, no lugar do título quando os dois estão abertos.
    pub(crate) fn files_tabs(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let md_name = self
            .md_viewer
            .active_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Markdown")
            .to_string();
        ui.spacing_mut().item_spacing.x = 2.0;
        if side_tab(
            ui,
            lang.t("Alterações", "Changes"),
            !self.changes.show_markdown,
        ) {
            self.changes.show_markdown = false;
        }
        if side_tab(ui, &md_name, self.changes.show_markdown) {
            self.changes.show_markdown = true;
        }
    }

    fn changes_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let ctx = ui.ctx().clone();
        self.changes.poll();
        self.changes.request_missing(&ctx);
        let Some(project) = self.changes.project.clone() else {
            return;
        };
        let project_name = crate::projects::project_name(&project);
        let total = self.changes.data.as_ref().map_or(0, |d| d.worktree.len());

        // Cabeçalho: título (ou as abas), projeto e contagem; à direita fechar, atualizar e citar.
        style::side_header(ui, |ui| {
            if style::icon_button_small(
                ui,
                widgets::SolarIcon::Close,
                lang.t("Fechar (Ctrl+Shift+G)", "Close (Ctrl+Shift+G)"),
            )
            .clicked()
            {
                self.actions.push(Action::CloseChanges);
            }
            let worktree = self
                .changes
                .data
                .as_ref()
                .map(|d| d.worktree.clone())
                .unwrap_or_default();
            if !worktree.is_empty()
                && style::secondary_button(
                    ui,
                    RichText::new(lang.t("Pedir commit", "Ask to commit")).size(12.0),
                )
                .on_hover_text(lang.t(
                    "Coloca no compositor um pedido para o agente commitar estas alterações",
                    "Fills the composer with a request for the agent to commit these changes",
                ))
                .clicked()
            {
                self.actions.push(Action::PrefillChat(
                    project.clone(),
                    commit_request_for(lang, &worktree),
                    None,
                ));
            }
            if style::icon_button_small(
                ui,
                widgets::SolarIcon::Refresh,
                lang.t("Atualizar", "Refresh"),
            )
            .clicked()
            {
                self.actions.push(Action::RefreshGit(project.clone()));
            }
            if let Some(sel) = &self.changes.selection {
                let n = sel.end - sel.start + 1;
                let label = i18n::cite_lines(lang, n);
                if style::ghost_button(
                    ui,
                    RichText::new(label).size(11.5).color(style::TEXT_SECONDARY),
                )
                .on_hover_text(lang.t(
                    "Leva as linhas marcadas ao compositor da conversa",
                    "Sends the selected lines to the conversation composer",
                ))
                .clicked()
                    && let Some((_, DiffEntry::Ready { diff, .. })) =
                        self.changes.diffs.get(&sel.key)
                {
                    let text = quote_text(&sel.key.1, diff, sel.start, sel.end);
                    self.actions.push(Action::PrefillChat(
                        project.clone(),
                        String::new(),
                        Some(Quote {
                            text,
                            comment: String::new(),
                        }),
                    ));
                    self.changes.selection = None;
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if self.changes.tabs {
                    self.files_tabs(ui);
                    return;
                }
                style::side_title(ui, lang.t("Alterações", "Changes"));
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{project_name} · {total}"))
                            .size(12.0)
                            .color(style::TEXT_MUTED),
                    )
                    .truncate(),
                )
                .on_hover_text(project.display().to_string());
            });
        });

        if self.changes.not_a_repo {
            ui.label(
                RichText::new(lang.t(
                    "Esta pasta não está num repositório Git.",
                    "This folder is not in a Git repository.",
                ))
                .color(style::TEXT_MUTED),
            );
            return;
        }
        if let Some(err) = &self.changes.error {
            let resp = ui.colored_label(style::RED, &err.message);
            if let Some(raw) = &err.raw {
                resp.on_hover_text(raw);
            }
        }
        let Some(data) = self.changes.data.clone() else {
            if self.changes.error.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(lang.t("Lendo alterações…", "Reading changes…"))
                            .color(style::TEXT_MUTED),
                    );
                });
            }
            return;
        };

        let rows = self.build_rows(&data);
        let max_chars = self
            .changes
            .diffs
            .iter()
            .filter(|(k, _)| self.changes.expanded.contains(*k))
            .filter_map(|(_, (_, e))| match e {
                DiffEntry::Ready { max_chars, .. } => Some(*max_chars),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let mono = FontId::monospace(12.0);
        let char_w = ui
            .painter()
            .layout_no_wrap("M".into(), mono.clone(), Color32::WHITE)
            .size()
            .x;
        let content_w =
            (GUTTER_W * 2.0 + 24.0 + max_chars as f32 * char_w).max(ui.available_width());

        let mut clicked: Option<usize> = None;
        let mut shift = false;
        let mut on_link = false;
        egui::ScrollArea::both()
            .id_salt("alteracoes")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.set_min_width(content_w);
                let visible = ui.clip_rect();
                for i in range {
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(content_w, ROW_H), Sense::click());
                    // Cabeçalhos e linhas de arquivo ficam na largura visível, mesmo com a
                    // rolagem horizontal aberta por uma linha longa de diff.
                    let view = Rect::from_min_max(
                        pos2(rect.left().max(visible.left()), rect.top()),
                        pos2(visible.right(), rect.bottom()),
                    );
                    if resp.clicked() {
                        clicked = Some(i);
                        shift = ui.input(|inp| inp.modifiers.shift);
                        // "Ver tudo"/"Recolher" fica no fim da linha da seção.
                        on_link = resp
                            .interact_pointer_pos()
                            .is_some_and(|p| p.x > view.right() - 70.0);
                    }
                    self.paint_row(ui, &rows[i], &data, rect, view, &resp, &mono);
                }
            });

        if let Some(i) = clicked {
            self.click_row(&rows[i], &data, shift, on_link);
        }
    }

    fn build_rows(&self, data: &GitChanges) -> Vec<Row> {
        let mut rows = Vec::new();
        let sections: [(usize, Option<DiffSource>, &Vec<ChangedFile>); 2] = [
            (0, Some(DiffSource::Worktree), &data.worktree),
            (1, data.base.clone().map(DiffSource::Branch), &data.branch),
        ];
        for (index, source, files) in sections {
            let Some(source) = source else { continue };
            rows.push(Row::Section(index));
            if self.changes.collapsed[index] {
                continue;
            }
            if files.is_empty() {
                rows.push(Row::Empty);
                continue;
            }
            for f in files {
                let key = (source.clone(), f.path.clone());
                rows.push(Row::File(key.clone()));
                if !self.changes.expanded.contains(&key) {
                    continue;
                }
                match self.changes.diffs.get(&key).map(|(_, e)| e) {
                    None | Some(DiffEntry::Loading) => rows.push(Row::Note(key, Note::Loading)),
                    Some(DiffEntry::Failed(e)) => {
                        rows.push(Row::Note(key, Note::Failed(e.clone())));
                    }
                    Some(DiffEntry::Ready { diff, .. }) => {
                        if diff.binary {
                            rows.push(Row::Note(key, Note::Binary));
                        } else if diff.lines.is_empty() {
                            rows.push(Row::Note(key, Note::NoChanges));
                        } else if diff.lines.len() > MAX_DIFF_LINES
                            && !self.changes.show_big.contains(&key)
                        {
                            rows.push(Row::Note(key, Note::Big(diff.lines.len())));
                        } else {
                            for n in 0..diff.lines.len() {
                                rows.push(Row::Line(key.clone(), n));
                            }
                        }
                    }
                }
            }
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(
        &mut self,
        ui: &mut egui::Ui,
        row: &Row,
        data: &GitChanges,
        rect: Rect,
        view: Rect,
        resp: &egui::Response,
        mono: &FontId,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let lang = self.config.language;
        let painter = ui.painter().clone();
        let accent = style::PRUMO;
        let cy = rect.center().y;
        match row {
            Row::Section(index) => {
                let files = if *index == 0 {
                    &data.worktree
                } else {
                    &data.branch
                };
                let title = if *index == 0 {
                    lang.t("Alterações", "Changes")
                } else {
                    lang.t("Commitado na branch", "Committed on branch")
                };
                let collapsed = self.changes.collapsed[*index];
                paint_chevron(&painter, pos2(view.left() + 7.0, cy), !collapsed);
                let galley = painter.layout_no_wrap(
                    format!("{title}  {}", files.len()),
                    FontId::proportional(11.5),
                    style::TEXT_SECONDARY,
                );
                painter.galley(
                    pos2(view.left() + 16.0, cy - galley.size().y / 2.0),
                    galley,
                    style::TEXT_SECONDARY,
                );
                if !files.is_empty() && !collapsed {
                    let source = if *index == 0 {
                        DiffSource::Worktree
                    } else {
                        DiffSource::Branch(data.base.clone().unwrap_or_default())
                    };
                    let all_open = files.iter().all(|f| {
                        self.changes
                            .expanded
                            .contains(&(source.clone(), f.path.clone()))
                    });
                    let label = if all_open {
                        lang.t("Recolher", "Collapse")
                    } else {
                        lang.t("Ver tudo", "Expand all")
                    };
                    painter.text(
                        pos2(view.right() - 6.0, cy),
                        Align2::RIGHT_CENTER,
                        label,
                        FontId::proportional(11.5),
                        accent,
                    );
                }
                if *index == 1
                    && let Some(base) = &data.base
                {
                    resp.clone().on_hover_text(i18n::commits_since(lang, base));
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
            Row::Empty => {
                painter.text(
                    pos2(view.left() + 16.0, cy),
                    Align2::LEFT_CENTER,
                    lang.t("Nenhuma alteração", "No changes"),
                    FontId::proportional(12.0),
                    style::TEXT_MUTED,
                );
            }
            Row::File(key) => {
                let Some(file) = self.changes.file(key) else {
                    return;
                };
                if resp.hovered() {
                    painter.rect_filled(view, CornerRadius::same(4), style::BG_HOVER);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let open = self.changes.expanded.contains(key);
                paint_chevron(&painter, pos2(view.left() + 13.0, cy), open);

                // Da direita para a esquerda: letra, -N, +N; depois nome e pasta no que sobra.
                let mut right = view.right() - 6.0;
                let letter = painter.layout_no_wrap(
                    file.kind.letter().into(),
                    FontId::new(12.0, style::bold_family()),
                    kind_color(file.kind),
                );
                right -= letter.size().x;
                painter.galley(
                    pos2(right, cy - letter.size().y / 2.0),
                    letter,
                    kind_color(file.kind),
                );
                right -= 10.0;
                let stat_font = FontId::proportional(11.5);
                if file.binary {
                    let g = painter.layout_no_wrap("bin".into(), stat_font, style::TEXT_MUTED);
                    right -= g.size().x;
                    painter.galley(pos2(right, cy - g.size().y / 2.0), g, style::TEXT_MUTED);
                } else {
                    if let Some(d) = file.removed.filter(|d| *d > 0) {
                        let g =
                            painter.layout_no_wrap(format!("-{d}"), stat_font.clone(), style::RED);
                        right -= g.size().x;
                        painter.galley(pos2(right, cy - g.size().y / 2.0), g, style::RED);
                        right -= 6.0;
                    }
                    if let Some(a) = file.added.filter(|a| *a > 0) {
                        let g = painter.layout_no_wrap(format!("+{a}"), stat_font, style::GREEN);
                        right -= g.size().x;
                        painter.galley(pos2(right, cy - g.size().y / 2.0), g, style::GREEN);
                    }
                }

                let (name, dir) = file.name_and_dir();
                let left = view.left() + 24.0;
                let name_job = widgets::truncated_galley(
                    ui,
                    name,
                    FontId::proportional(13.0),
                    style::TEXT_PRIMARY,
                    (right - left - 12.0).max(20.0),
                );
                let name_w = name_job.size().x;
                painter.galley(
                    pos2(left, cy - name_job.size().y / 2.0),
                    name_job,
                    style::TEXT_PRIMARY,
                );
                let dir_left = left + name_w + 6.0;
                if !dir.is_empty() && right - 12.0 - dir_left > 24.0 {
                    let dir_job = widgets::truncated_galley(
                        ui,
                        dir,
                        FontId::proportional(11.5),
                        style::TEXT_MUTED,
                        right - 12.0 - dir_left,
                    );
                    painter.galley(
                        pos2(dir_left, cy - dir_job.size().y / 2.0),
                        dir_job,
                        style::TEXT_MUTED,
                    );
                }
                let mut tip = format!("{}\n{}", file.path, file.kind.describe_for(lang));
                if let Some(old) = &file.old_path {
                    tip.push_str(&i18n::from_old_path(lang, old));
                }
                resp.clone().on_hover_text(tip);
            }
            Row::Note(_, note) => {
                let (text, color) = match note {
                    Note::Loading => (
                        lang.t("Carregando diff…", "Loading diff…").to_string(),
                        style::TEXT_MUTED,
                    ),
                    Note::Failed(e) => (i18n::diff_error(lang, e), style::RED),
                    Note::Binary => (
                        lang.t("Arquivo binário", "Binary file").to_string(),
                        style::TEXT_MUTED,
                    ),
                    Note::NoChanges => (
                        lang.t("Sem diferenças de conteúdo", "No content differences")
                            .to_string(),
                        style::TEXT_MUTED,
                    ),
                    Note::Big(n) => (i18n::big_diff(lang, *n), accent),
                };
                if matches!(note, Note::Big(_)) && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                painter.text(
                    pos2(view.left() + 30.0, cy),
                    Align2::LEFT_CENTER,
                    text,
                    FontId::proportional(12.0),
                    color,
                );
            }
            Row::Line(key, n) => {
                let Some((_, DiffEntry::Ready { diff, .. })) = self.changes.diffs.get(key) else {
                    return;
                };
                let Some(line) = diff.lines.get(*n) else {
                    return;
                };
                let selected = self
                    .changes
                    .selection
                    .as_ref()
                    .is_some_and(|s| &s.key == key && (s.start..=s.end).contains(n));
                let (fg, bg, prefix) = match line.kind {
                    DiffLineKind::Added => (style::GREEN, style::DIFF_ADDED_BG, "+"),
                    DiffLineKind::Removed => (style::RED, style::DIFF_REMOVED_BG, "-"),
                    DiffLineKind::Context => (style::TEXT_SECONDARY, Color32::TRANSPARENT, " "),
                    DiffLineKind::Hunk => (style::TEXT_MUTED, style::BG_SURFACE, ""),
                    DiffLineKind::Note => (style::TEXT_MUTED, Color32::TRANSPARENT, ""),
                };
                painter.rect_filled(rect, CornerRadius::ZERO, bg);
                if selected {
                    painter.rect_filled(rect, CornerRadius::ZERO, style::BG_ACTIVE);
                    painter.rect_filled(
                        Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height())),
                        CornerRadius::ZERO,
                        accent,
                    );
                }
                let num_font = FontId::monospace(11.0);
                for (value, x) in [
                    (line.old, rect.left() + GUTTER_W - 6.0),
                    (line.new, rect.left() + GUTTER_W * 2.0 - 6.0),
                ] {
                    if let Some(v) = value {
                        painter.text(
                            pos2(x, cy),
                            Align2::RIGHT_CENTER,
                            v.to_string(),
                            num_font.clone(),
                            style::TEXT_MUTED,
                        );
                    }
                }
                let text = format!("{prefix}{}", line.text.replace('\t', "    "));
                painter.text(
                    pos2(rect.left() + GUTTER_W * 2.0 + 6.0, cy),
                    Align2::LEFT_CENTER,
                    text,
                    mono.clone(),
                    fg,
                );
                if resp.hovered() && line.kind != DiffLineKind::Hunk {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        }
    }

    fn click_row(&mut self, row: &Row, data: &GitChanges, shift: bool, on_link: bool) {
        match row {
            Row::Section(index) => {
                let files = if *index == 0 {
                    &data.worktree
                } else {
                    &data.branch
                };
                let source = if *index == 0 {
                    Some(DiffSource::Worktree)
                } else {
                    data.base.clone().map(DiffSource::Branch)
                };
                // Clique em "Ver tudo"/"Recolher" (à direita) abre ou fecha todos; no resto da
                // linha, recolhe a seção.
                if on_link
                    && !self.changes.collapsed[*index]
                    && !files.is_empty()
                    && let Some(source) = source
                {
                    let keys: Vec<FileKey> = files
                        .iter()
                        .map(|f| (source.clone(), f.path.clone()))
                        .collect();
                    let all_open = keys.iter().all(|k| self.changes.expanded.contains(k));
                    for k in keys {
                        if all_open {
                            self.changes.expanded.remove(&k);
                        } else {
                            self.changes.expanded.insert(k);
                        }
                    }
                } else {
                    self.changes.collapsed[*index] = !self.changes.collapsed[*index];
                }
            }
            Row::File(key) => self.changes.toggle(key.clone()),
            Row::Note(key, Note::Big(_)) => {
                self.changes.show_big.insert(key.clone());
            }
            Row::Line(key, n) => {
                let kind = match self.changes.diffs.get(key) {
                    Some((_, DiffEntry::Ready { diff, .. })) => diff.lines.get(*n).map(|l| l.kind),
                    _ => None,
                };
                if kind.is_none_or(|k| k == DiffLineKind::Hunk) {
                    return;
                }
                match &mut self.changes.selection {
                    Some(sel) if shift && &sel.key == key => {
                        sel.start = sel.anchor.min(*n);
                        sel.end = sel.anchor.max(*n);
                    }
                    Some(sel) if &sel.key == key && sel.start == *n && sel.end == *n => {
                        self.changes.selection = None;
                    }
                    _ => {
                        self.changes.selection = Some(LineSelection {
                            key: key.clone(),
                            anchor: *n,
                            start: *n,
                            end: *n,
                        });
                    }
                }
            }
            Row::Note(..) | Row::Empty => {}
        }
    }
}

/// "1 arquivo" / "N arquivos".
#[allow(dead_code)]
pub fn files_label(n: u32) -> String {
    files_label_for(Language::PtBr, n)
}

/// "1 arquivo" / "N arquivos" (ou "1 file" / "N files").
#[allow(dead_code)]
pub fn files_label_for(lang: Language, n: u32) -> String {
    i18n::files_label(lang, n)
}

/// Aba do topo do painel lateral (Alterações / arquivo `.md`). Devolve se foi clicada.
fn side_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    style::segment(ui, label, active).clicked()
}

/// Seta de recolher desenhada com o `painter` (a fonte padrão não tem ▸ ▾).
fn paint_chevron(painter: &egui::Painter, center: egui::Pos2, open: bool) {
    let stroke = Stroke::new(1.3, style::TEXT_MUTED);
    let s = 3.0;
    let points = if open {
        [
            pos2(center.x - s, center.y - s / 2.0),
            pos2(center.x, center.y + s / 2.0),
            pos2(center.x + s, center.y - s / 2.0),
        ]
    } else {
        [
            pos2(center.x - s / 2.0, center.y - s),
            pos2(center.x + s / 2.0, center.y),
            pos2(center.x - s / 2.0, center.y + s),
        ]
    };
    painter.line_segment([points[0], points[1]], stroke);
    painter.line_segment([points[1], points[2]], stroke);
}
