//! Limpeza das worktrees cujo PR já foi mesclado.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use eframe::egui::{self, RichText};

use super::State;
use super::dialog::Choice;
use crate::app::GitEntry;
use crate::i18n::Language;
use crate::projects::{is_within, norm};
use crate::sources::SourceError;
use crate::sources::git::worktrees::{self, Inventory, Worktree};
use crate::sources::github::{self, BranchPr};
use crate::ui::style;

/// Ignorados mostrados por worktree antes do "e mais N".
const SHOWN_IGNORED: usize = 8;

/// Worktree mesclada no commit em que está.
#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub tree: Worktree,
    pub number: u64,
    oid: String,
    /// Arquivos ignorados que serão apagados junto, ou o motivo de não poder remover.
    pub check: Result<Vec<String>, SourceError>,
}

/// Pedido de remoção com o que o usuário viu e aceitou.
pub(crate) struct Item {
    pub tree: Worktree,
    oid: String,
    accepted: Vec<String>,
}

pub(crate) enum Outcome {
    Scanned(Result<Vec<Candidate>, String>),
    Cleaned(Vec<(PathBuf, Result<(), SourceError>)>),
}

/// PR mesclado no mesmo commit. Fica de fora a pasta principal, HEAD destacado e tudo o que a
/// orquestração criou (ela tem limpeza própria).
fn merged_pr<'a>(tree: &Worktree, oid: &str, prs: &'a [BranchPr]) -> Option<&'a BranchPr> {
    if tree.main || tree.missing {
        return None;
    }
    github::pr_of(prs, tree.branch.as_deref()?, oid)
        .filter(|pr| pr.is_merged() && pr.head_oid == oid)
        .filter(|_| !is_internal(&tree.path))
}

/// A pasta fica nos dados da orquestração? O Git devolve o caminho longo e real, e o do sistema
/// pode vir curto (`RUNNER~1`) ou por uma junção: compara também com o caminho resolvido.
fn is_internal(path: &Path) -> bool {
    static RESOLVED: OnceLock<String> = OnceLock::new();
    let Some(dir) = crate::config::data_dir().map(|dir| dir.join("orchestration")) else {
        return false;
    };
    let path = norm(path);
    if is_within(&path, &norm(&dir)) {
        return true;
    }
    // Só guarda quando resolve: sem a pasta criada ainda, tenta de novo na próxima vez.
    let resolved = RESOLVED.get().cloned().or_else(|| {
        let real = norm(&dir.canonicalize().ok()?);
        let real = real.strip_prefix(r"\\?\").unwrap_or(&real).to_owned();
        Some(RESOLVED.get_or_init(|| real).clone())
    });
    resolved.is_some_and(|dir| is_within(&path, &dir))
}

fn candidates(list: &Inventory, prs: &[BranchPr]) -> Vec<Candidate> {
    list.trees
        .iter()
        .filter(|tree| !tree.main && !tree.missing && tree.branch.is_some())
        .filter_map(|tree| {
            let oid = worktrees::head(&tree.path).ok()?;
            let number = merged_pr(tree, &oid, prs)?.pr.number;
            Some(Candidate {
                check: worktrees::cleanup_check(list, tree),
                tree: tree.clone(),
                number,
                oid,
            })
        })
        .collect()
}

/// Consulta o GitHub na hora: a lista em cache pode estar velha. Roda no worker.
pub(super) fn scan(project: &Path) -> Result<Vec<Candidate>, String> {
    let prs = github::fetch_branch_prs(project).map_err(|e| e.message().to_owned())?;
    let list = worktrees::inventory(project).map_err(|e| e.message)?;
    Ok(candidates(&list, &prs))
}

/// Remove uma por uma; a falha de uma não interrompe as outras. Roda no worker.
pub(super) fn run(project: &Path, items: &[Item]) -> Vec<(PathBuf, Result<(), SourceError>)> {
    items
        .iter()
        .map(|item| {
            let result = worktrees::clean(project, &item.tree, &item.oid, &item.accepted);
            (item.tree.path.clone(), result)
        })
        .collect()
}

impl State {
    /// Quantas worktrees mescladas há, pelo que já está em memória (para o menu do projeto).
    pub(crate) fn merged_count(&self, project: &Path, git: &HashMap<PathBuf, GitEntry>) -> usize {
        let prs = self.prs.of(project);
        if prs.is_empty() {
            return 0;
        }
        let Some(list) = self.inventory(project) else {
            return 0;
        };
        list.trees
            .iter()
            .filter(|tree| {
                git.get(&tree.path)
                    .and_then(GitEntry::status)
                    .and_then(|status| status.head_oid.as_deref())
                    .is_some_and(|oid| merged_pr(tree, oid, prs).is_some())
            })
            .count()
    }
}

#[derive(Default)]
pub(crate) struct Page {
    /// `None` enquanto procura.
    found: Option<Result<Vec<Candidate>, String>>,
    checked: HashSet<PathBuf>,
    results: HashMap<PathBuf, Result<(), SourceError>>,
}

impl Page {
    pub(super) fn apply(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Scanned(found) => {
                // Com arquivos ignorados a caixa nasce desmarcada: apagar exige escolha.
                self.checked = found
                    .iter()
                    .flatten()
                    .filter(|c| c.check.as_ref().is_ok_and(Vec::is_empty))
                    .map(|c| c.tree.path.clone())
                    .collect();
                self.found = Some(found);
            }
            Outcome::Cleaned(results) => {
                self.checked.clear();
                self.results.extend(results);
            }
        }
    }

    pub(super) fn toggle(&mut self, path: &Path) {
        if !self.checked.remove(path) {
            self.checked.insert(path.to_path_buf());
        }
    }

    pub(super) fn selected(&self, in_use: &dyn Fn(&Path) -> bool) -> Vec<Item> {
        self.found
            .iter()
            .flatten()
            .flatten()
            .filter(|c| self.checked.contains(&c.tree.path) && !in_use(&c.tree.path))
            .filter_map(|c| {
                Some(Item {
                    tree: c.tree.clone(),
                    oid: c.oid.clone(),
                    accepted: c.check.as_ref().ok()?.clone(),
                })
            })
            .collect()
    }
}

fn ignored_text(names: &[String], lang: Language) -> String {
    let mut text = names
        .iter()
        .take(SHOWN_IGNORED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN_IGNORED {
        let rest = names.len() - SHOWN_IGNORED;
        text.push_str(&match lang {
            Language::PtBr => format!(" e mais {rest}"),
            Language::En => format!(" and {rest} more"),
        });
    }
    text
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    page: &Page,
    height: f32,
    busy: bool,
    in_use: &dyn Fn(&Path) -> bool,
    lang: Language,
) -> Option<Choice> {
    let mut choice = None;
    ui.strong(lang.t("Limpar worktrees mescladas", "Clean up merged worktrees"));
    match &page.found {
        None if busy => {
            ui.weak(lang.t("Consultando o GitHub…", "Checking GitHub…"));
        }
        None => {
            ui.weak(lang.t(
                "Clique em Atualizar para procurar.",
                "Click Refresh to search.",
            ));
        }
        Some(Err(message)) => {
            ui.colored_label(style::RED, message);
        }
        Some(Ok(found)) if found.is_empty() => {
            ui.label(lang.t(
                "Nenhuma worktree com PR mesclado neste commit.",
                "No worktree with a merged PR at this commit.",
            ));
        }
        Some(Ok(found)) => {
            ui.label(lang.t(
                "As pastas marcadas serão removidas. A branch e as conversas serão mantidas.",
                "The selected folders will be removed. The branch and conversations will be kept.",
            ));
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    for candidate in found {
                        ui.separator();
                        if row(ui, page, candidate, in_use, lang) {
                            choice = Some(Choice::Toggle(candidate.tree.path.clone()));
                        }
                    }
                });
        }
    }
    ui.horizontal_wrapped(|ui| {
        let count = page.selected(in_use).len();
        if count > 0 {
            let label = match (lang, count) {
                (Language::PtBr, 1) => "Remover 1 worktree".to_owned(),
                (Language::PtBr, n) => format!("Remover {n} worktrees"),
                (Language::En, 1) => "Remove 1 worktree".to_owned(),
                (Language::En, n) => format!("Remove {n} worktrees"),
            };
            if style::danger_button(ui, &label).clicked() {
                choice = Some(Choice::Clean);
            }
        }
        if ui.button(lang.t("Atualizar", "Refresh")).clicked() {
            choice = Some(Choice::Scan);
        }
        if ui.button(lang.t("Fechar", "Close")).clicked() {
            choice = Some(Choice::Close);
        }
    });
    choice
}

/// Uma worktree da lista. Devolve `true` se a caixa foi clicada.
fn row(
    ui: &mut egui::Ui,
    page: &Page,
    candidate: &Candidate,
    in_use: &dyn Fn(&Path) -> bool,
    lang: Language,
) -> bool {
    let path = &candidate.tree.path;
    let result = page.results.get(path);
    let used = in_use(path);
    let enabled = candidate.check.is_ok() && !used && !matches!(result, Some(Ok(())));
    let branch = candidate.tree.branch.as_deref().unwrap_or_default();
    let mut checked = enabled && page.checked.contains(path);
    let label = RichText::new(format!("{branch}  #{}", candidate.number)).strong();
    let clicked = ui
        .add_enabled(enabled, egui::Checkbox::new(&mut checked, label))
        .clicked();
    ui.add(egui::Label::new(RichText::new(path.display().to_string()).monospace()).wrap());
    match (result, &candidate.check) {
        (Some(Ok(())), _) => {
            ui.weak(lang.t("Removida.", "Removed."));
        }
        (Some(Err(error)), _) => {
            ui.colored_label(style::RED, lang.t("Não foi removida.", "Not removed."));
            ui.add(egui::Label::new(&error.message).wrap());
        }
        (None, _) if used => {
            ui.weak(lang.t("Em uso no Prumo", "In use in Prumo"));
        }
        (None, Err(error)) => {
            ui.weak(lang.t(
                "Bloqueada: há alterações, arquivos novos, submódulos ou outra worktree dentro dela.",
                "Blocked: it has changes, new files, submodules or another worktree inside.",
            ))
            .on_hover_text(&error.message);
        }
        (None, Ok(names)) if !names.is_empty() => {
            ui.colored_label(
                style::AMBER,
                lang.t(
                    "Estes arquivos ignorados pelo Git serão apagados:",
                    "These Git-ignored files will be deleted:",
                ),
            );
            let text = RichText::new(ignored_text(names, lang)).monospace();
            ui.add(egui::Label::new(text).wrap())
                .on_hover_text(names.join("\n"));
        }
        (None, Ok(_)) => {
            ui.weak(lang.t("Sem arquivos locais", "No local files"));
        }
    }
    clicked
}

#[cfg(test)]
mod tests;
