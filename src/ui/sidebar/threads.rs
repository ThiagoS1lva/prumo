//! Conversas de um projeto na sidebar aberta: normais, "Mostrar mais" e arquivadas.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText};

use super::entry::{Entry, thread_entry};
use super::{THREADS_PER_PROJECT, list_action, orchestration_group};
use crate::app::Action;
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
    pub searching: bool,
    pub now: DateTime<Utc>,
    pub lang: Language,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project_threads(
    ui: &mut egui::Ui,
    view: &ProjectView,
    listing: &Listing<'_>,
    show_more: bool,
    show_archived: bool,
    rows: &Rows<'_>,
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
    let expanded = searching || show_more;
    let limit = if expanded {
        usize::MAX
    } else {
        THREADS_PER_PROJECT
    };
    let archived_open = !listing.archived.is_empty() && (searching || show_archived);
    let visible_normal: Vec<&Thread> = listing
        .normal
        .iter()
        .copied()
        .filter(|t| {
            !orchestration_group::is_hidden_subagent(rows.links, t, searching, rows.existing_roots)
        })
        .collect();
    let mut project_order: Vec<String> =
        visible_normal.iter().take(limit).map(|t| t.key()).collect();
    if archived_open {
        project_order.extend(listing.archived.iter().map(|t| t.key()));
    }
    for thread in visible_normal.iter().take(limit) {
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
    if !searching && visible_normal.len() > THREADS_PER_PROJECT {
        let text = if expanded {
            lang.t("Mostrar menos", "Show less").to_string()
        } else {
            format!(
                "{} ({})",
                lang.t("Mostrar mais", "Show more"),
                visible_normal.len() - THREADS_PER_PROJECT
            )
        };
        list_action(ui, text, || {
            actions.push(Action::ToggleShowMore(view.path.clone()))
        });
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
