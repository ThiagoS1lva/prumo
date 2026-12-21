//! Conversas de um projeto na sidebar aberta: normais, "Mostrar mais" e arquivadas.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText};

use super::entry::{Entry, thread_entry};
use super::{THREADS_PER_PROJECT, list_action, orchestration_group, section};
use crate::app::Action;
use crate::app::worktrees::groups::{self, Kind, Place};
use crate::i18n::Language;
use crate::model::{Provider, Thread};
use crate::orchestration::links::LinkIndex;
use crate::orchestration::projection::UiCommand;
use crate::projects::{Listing, ProjectView};
use crate::ui::widgets::RowStatus;

/// Estado do quadro compartilhado por todas as linhas da lista.
pub(super) struct Rows<'a> {
    pub selected: &'a Option<(Provider, String)>,
    pub multi_selected: &'a HashSet<String>,
    pub status: &'a HashMap<String, RowStatus>,
    pub links: &'a LinkIndex,
    pub existing_roots: &'a HashSet<String>,
    pub by_key: &'a HashMap<(Provider, &'a str), &'a Thread>,
    pub live_runs: &'a HashSet<String>,
    /// Grupo de cada conversa (sem entrada = pasta principal).
    pub places: &'a HashMap<String, Place>,
    /// Listas abertas no "Mostrar mais", pela chave do grupo.
    pub show_more: &'a HashSet<PathBuf>,
    pub sources: section::Sources<'a>,
    pub searching: bool,
    pub now: DateTime<Utc>,
    pub lang: Language,
}

/// Conversas de cada pasta respondendo agora. Subagentes ficam de fora: a orquestração já
/// controla a pasta deles.
fn running_by_folder(view: &ProjectView, rows: &Rows<'_>) -> HashMap<PathBuf, usize> {
    let active = view.threads.iter().filter(|t| {
        matches!(
            rows.status.get(&t.id),
            Some(RowStatus::Running | RowStatus::Approval | RowStatus::Question)
        ) && !orchestration_group::is_hidden_subagent(rows.links, t, false, rows.existing_roots)
    });
    groups::sections(active, rows.places)
        .iter()
        .filter(|s| s.kind != Kind::Removed)
        .map(|s| (s.kind.key(&view.path), s.threads.len()))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project_threads(
    ui: &mut egui::Ui,
    view: &ProjectView,
    listing: &Listing<'_>,
    show_archived: bool,
    rows: &Rows<'_>,
    toggled: &mut HashSet<PathBuf>,
    expanded_groups: &mut HashSet<String>,
    actions: &mut Vec<Action>,
    orch_commands: &mut Vec<UiCommand>,
) {
    let (lang, searching) = (rows.lang, rows.searching);
    let has_rows = !listing.normal.is_empty() || !listing.archived.is_empty();
    if !has_rows {
        let text = if listing.pinned.is_empty() {
            lang.t("    Nenhuma conversa ainda", "    No conversations yet")
        } else {
            lang.t(
                "    Só conversas fixadas (no topo)",
                "    Only pinned conversations (at the top)",
            )
        };
        ui.label(RichText::new(text).weak().small());
    }
    let archived_open = !listing.archived.is_empty() && (searching || show_archived);
    let visible_normal: Vec<&Thread> = listing
        .normal
        .iter()
        .copied()
        .filter(|t| {
            !orchestration_group::is_hidden_subagent(rows.links, t, searching, rows.existing_roots)
        })
        .collect();
    let sections = groups::sections(visible_normal, rows.places);
    // Sem conversa em worktree, a lista fica sem cabeçalhos.
    let titled = sections.iter().any(|s| s.kind != Kind::Main);
    let running = if titled {
        running_by_folder(view, rows)
    } else {
        HashMap::new()
    };
    let mut lists = Vec::new();
    for section in &sections {
        let key = section.kind.key(&view.path);
        let open = !titled || searching || section::is_open(&section.kind, toggled.contains(&key));
        let expanded = searching || rows.show_more.contains(&key);
        let shown = match (open, expanded) {
            (false, _) => 0,
            (true, true) => section.threads.len(),
            (true, false) => section.threads.len().min(THREADS_PER_PROJECT),
        };
        lists.push((section, key, open, expanded, shown));
    }
    // Ordem das linhas à vista, para o Shift+clique atravessar os grupos.
    let mut project_order: Vec<String> = lists
        .iter()
        .flat_map(|(section, .., shown)| section.threads[..*shown].iter().map(|t| t.key()))
        .collect();
    if archived_open {
        project_order.extend(listing.archived.iter().map(|t| t.key()));
    }
    for (section, key, open, expanded, shown) in lists {
        let total = section.threads.len();
        if titled {
            let info = section::Info::new(&section.kind, &view.path, rows.sources, lang);
            let resp = section::header(
                ui,
                &section.kind,
                &view.path,
                total,
                Some(open),
                &info,
                lang,
            );
            section::buttons(ui, &resp, &section.kind, &view.path, &info, lang, actions);
            if let Some(&count) = running.get(&key).filter(|n| **n > 1) {
                section::conflict_line(ui, count, lang);
            }
            if resp.clicked() && !searching && !toggled.remove(&key) {
                toggled.insert(key.clone());
            }
        }
        for thread in &section.threads[..shown] {
            thread_entry(
                ui,
                thread,
                Entry::Normal,
                rows.selected,
                rows.multi_selected,
                Some(&view.path),
                &project_order,
                rows.status,
                rows.now,
                lang,
                actions,
            );
            // Na busca os subagentes já aparecem na lista: o grupo os repetiria.
            if !searching {
                orchestration_group::subagent_dropdown(
                    ui,
                    (thread.provider, &thread.id),
                    rows.links,
                    rows.existing_roots,
                    expanded_groups,
                    rows.by_key,
                    rows.selected,
                    rows.live_runs,
                    rows.now,
                    lang,
                    actions,
                    orch_commands,
                );
            }
        }
        if open && !searching && total > THREADS_PER_PROJECT {
            let text = if expanded {
                lang.t("Mostrar menos", "Show less").to_string()
            } else {
                format!(
                    "{} ({})",
                    lang.t("Mostrar mais", "Show more"),
                    total - THREADS_PER_PROJECT
                )
            };
            list_action(ui, text, || actions.push(Action::ToggleShowMore(key)));
        }
    }

    // Arquivadas: na busca aparecem junto (esmaecidas); fora dela, atrás de um link.
    if !listing.archived.is_empty() {
        if !searching {
            let text = if archived_open {
                lang.t("Esconder arquivadas", "Hide archived").to_string()
            } else {
                format!(
                    "{} ({})",
                    lang.t("Arquivadas", "Archived"),
                    listing.archived.len()
                )
            };
            list_action(ui, text, || {
                actions.push(Action::ToggleShowArchived(view.path.clone()))
            });
        }
        if archived_open {
            for thread in &listing.archived {
                thread_entry(
                    ui,
                    thread,
                    Entry::Archived,
                    rows.selected,
                    rows.multi_selected,
                    Some(&view.path),
                    &project_order,
                    rows.status,
                    rows.now,
                    lang,
                    actions,
                );
            }
        }
    }
}
