//! Uma conversa na lista da sidebar, com o menu de contexto.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText};

use crate::app::panes::ThreadDrag;
use crate::app::{Action, OpencodeAction};
use crate::i18n::Language;
use crate::model::{Provider, Thread};
use crate::ui::style;
use crate::ui::widgets::{self, RowStatus, RowStyle};

/// Onde a conversa aparece na sidebar.
#[derive(Clone, Copy)]
pub(super) enum Entry<'a> {
    Normal,
    /// Na seção "Fixadas", com o nome do projeto (mostrado no tooltip).
    Pinned {
        project: &'a str,
    },
    /// Arquivada: título esmaecido.
    Archived,
}

/// Uma conversa na lista, com o menu de contexto (fixar, arquivar, terminal, pasta).
#[allow(clippy::too_many_arguments)]
pub(super) fn thread_entry(
    ui: &mut egui::Ui,
    thread: &Thread,
    entry: Entry<'_>,
    selected: &Option<(crate::model::Provider, String)>,
    multi_selected: &HashSet<String>,
    project_path: Option<&std::path::Path>,
    project_order: &[String],
    status: &std::collections::HashMap<String, RowStatus>,
    now: DateTime<Utc>,
    lang: Language,
    actions: &mut Vec<Action>,
) {
    let pinned = matches!(entry, Entry::Pinned { .. });
    let archived = matches!(entry, Entry::Archived);
    let key = thread.key();
    let is_multi = multi_selected.contains(&key);
    let style = RowStyle {
        selected: selected
            .as_ref()
            .is_some_and(|(p, id)| *p == thread.provider && *id == thread.id),
        multi_selected: is_multi,
        dimmed: archived,
        status: status.get(&thread.id).copied().unwrap_or_default(),
    };
    let mut resp = widgets::thread_row(ui, thread, style, now);
    // Arrastar a linha até o chat abre a conversa num painel (zonas de soltura em `pane_view`).
    resp.dnd_set_drag_payload(ThreadDrag {
        provider: thread.provider,
        id: thread.id.clone(),
        title: thread.title.clone(),
    });
    if let Entry::Pinned { project } = entry {
        resp = resp.on_hover_text(format!("{}: {project}", lang.t("Projeto", "Project")));
    }
    if resp.clicked() {
        let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        if shift && let Some(proj) = project_path {
            actions.push(Action::RangeSelect(
                proj.to_path_buf(),
                project_order.to_vec(),
                key.clone(),
            ));
        } else if ctrl && let Some(proj) = project_path {
            actions.push(Action::ToggleMultiSelect(proj.to_path_buf(), key.clone()));
        } else {
            actions.push(Action::Select(thread.provider, thread.id.clone()));
        }
    }
    resp.context_menu(|ui| {
        if is_multi && multi_selected.len() > 1 {
            let n = multi_selected.len();
            let delete_label = match lang {
                Language::PtBr => format!("Excluir {n} conversas"),
                Language::En => format!("Delete {n} conversations"),
            };
            if ui
                .button(RichText::new(delete_label).color(style::RED))
                .clicked()
            {
                actions.push(Action::RequestDeleteThreads(
                    multi_selected.iter().cloned().collect(),
                ));
                ui.close();
            }
            if ui
                .button(lang.t("Limpar seleção", "Clear selection"))
                .clicked()
            {
                actions.push(Action::ClearMultiSelect);
                ui.close();
            }
            ui.separator();
        }
        if ui.button(lang.t("Abrir ao lado", "Open beside")).clicked() {
            actions.push(Action::OpenInPane(thread.provider, thread.id.clone()));
            ui.close();
        }
        if thread.provider == Provider::Opencode
            && ui
                .button(lang.t("Bifurcar", "Fork"))
                .on_hover_text(lang.t(
                    "Cria uma cópia da conversa até aqui, para seguir por outro caminho",
                    "Creates a copy of the conversation so far, to take another path",
                ))
                .clicked()
        {
            actions.push(Action::Opencode(OpencodeAction::Fork(thread.id.clone())));
            ui.close();
        }
        ui.separator();
        if ui
            .button(if pinned {
                lang.t("Desafixar", "Unpin")
            } else {
                lang.t("Fixar no topo", "Pin to top")
            })
            .clicked()
        {
            actions.push(Action::TogglePin(key.clone()));
            ui.close();
        }
        if ui
            .button(if archived {
                lang.t("Desarquivar", "Unarchive")
            } else {
                lang.t("Arquivar", "Archive")
            })
            .clicked()
        {
            actions.push(Action::ToggleArchive(key.clone()));
            ui.close();
        }
        if ui
            .button(RichText::new(lang.t("Excluir", "Delete")).color(style::RED))
            .clicked()
        {
            actions.push(Action::RequestDeleteThreads(vec![key.clone()]));
            ui.close();
        }
        ui.separator();
        if ui.button(lang.t("Abrir pasta", "Open folder")).clicked() {
            actions.push(Action::OpenFolder(thread.cwd.clone()));
            ui.close();
        }
    });
}

/// Menu do projeto: o mesmo no botão direito do cabeçalho e no botão ⋯.
#[allow(clippy::too_many_arguments)]
pub(super) fn project_menu(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    opencode: bool,
    path: &std::path::Path,
    config_index: usize,
    has_git: bool,
    pr: Option<&crate::sources::github::PullRequest>,
    merged: usize,
    manual_order: bool,
    lang: Language,
) {
    if ui.button(lang.t("Abrir pasta", "Open folder")).clicked() {
        actions.push(Action::OpenFolder(path.to_path_buf()));
        ui.close();
    }
    if path.is_dir() {
        ui.menu_button(
            lang.t("Nova conversa ao lado", "New conversation beside"),
            |ui| {
                for &provider in Provider::chat_providers(opencode) {
                    if ui.button(provider.label()).clicked() {
                        actions.push(Action::NewChatBeside(provider, path.to_path_buf()));
                        ui.close();
                    }
                }
            },
        );
    }
    if has_git
        && ui
            .button(lang.t("Ver alterações", "View changes"))
            .clicked()
    {
        actions.push(Action::OpenChanges(path.to_path_buf()));
        ui.close();
    }
    if has_git {
        if ui.button(lang.t("Worktrees…", "Worktrees…")).clicked() {
            actions.push(Action::Worktrees(path.to_path_buf(), None));
            ui.close();
        }
        if merged > 0 {
            let label = match lang {
                Language::PtBr => format!("Limpar worktrees mescladas ({merged})…"),
                Language::En => format!("Clean up merged worktrees ({merged})…"),
            };
            if ui.button(label).clicked() {
                actions.push(Action::CleanWorktrees(path.to_path_buf()));
                ui.close();
            }
        }
        if ui
            .button(lang.t("Abrir no GitHub", "Open on GitHub"))
            .clicked()
        {
            actions.push(Action::OpenGithubRepo(path.to_path_buf()));
            ui.close();
        }
        if let Some(pr) = pr {
            let pr_label = match lang {
                Language::PtBr => format!("Abrir PR #{} no GitHub", pr.number),
                Language::En => format!("Open PR #{} on GitHub", pr.number),
            };
            if ui.button(pr_label).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(pr.url.clone()));
                ui.close();
            }
        }
    }
    ui.separator();
    if ui.button(lang.t("Mover para cima", "Move up")).clicked() {
        actions.push(Action::MoveProject(config_index, -1));
        ui.close();
    }
    if ui.button(lang.t("Mover para baixo", "Move down")).clicked() {
        actions.push(Action::MoveProject(config_index, 1));
        ui.close();
    }
    if manual_order
        && ui
            .button(lang.t("Voltar a ordenar por atividade", "Sort by activity again"))
            .clicked()
    {
        actions.push(Action::ResetProjectOrder);
        ui.close();
    }
    ui.separator();
    if ui
        .button(lang.t("Remover projeto", "Remove project"))
        .clicked()
    {
        actions.push(Action::RemoveProject(config_index));
        ui.close();
    }
}

#[cfg(test)]
mod tests;
