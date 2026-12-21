use super::*;
use crate::ui::style;

pub(super) enum Page {
    List,
    Create,
    Remove(Worktree),
    Cleanup(cleanup::Page),
}

pub(super) struct Dialog {
    pub project: PathBuf,
    pub draft: Option<String>,
    pub page: Page,
    pub error: Option<String>,
    branch: String,
    base: String,
    path: String,
}

impl Dialog {
    pub fn new(project: PathBuf, draft: Option<String>) -> Self {
        Self {
            project,
            draft,
            page: Page::List,
            error: None,
            branch: String::new(),
            base: "HEAD".into(),
            path: String::new(),
        }
    }
}

pub(super) enum Choice {
    Close,
    Refresh,
    Select(PathBuf),
    Create,
    Remove(Worktree, PathBuf),
    /// Marca ou desmarca uma worktree na limpeza.
    Toggle(PathBuf),
    Clean,
    Scan,
}

impl PrumoApp {
    pub(in crate::app) fn worktrees_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.worktrees.modal.take() else {
            return;
        };
        let lang = self.config.language;
        let inventory = self.worktrees.inventory(&dialog.project);
        let busy = self.worktrees.pending.contains(&dialog.project);
        let mut choice = None;
        let response = egui::Modal::new(egui::Id::unique("worktrees")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 36.0).clamp(180.0, 520.0));
            ui.heading(format!("{} · {}", lang.t("Worktrees", "Worktrees"), crate::projects::project_name(&dialog.project)));
            ui.add_enabled_ui(!busy, |ui| match &dialog.page {
                Page::List => {
                    if let Some(list) = inventory {
                        let height = (ctx.content_rect().height() - 160.0).clamp(85.0, 340.0);
                        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                            for tree in &list.trees {
                                ui.separator();
                                ui.strong(tree.branch.as_deref().unwrap_or(lang.t("HEAD destacado", "Detached HEAD")));
                                ui.add(egui::Label::new(egui::RichText::new(tree.path.display().to_string()).monospace()).wrap());
                                let in_use = self.worktree_in_use(&tree.path);
                                let blocked = self.worktrees.blocked.contains_key(&norm(&tree.path));
                                let status = if tree.missing { lang.t("Pasta indisponível", "Folder unavailable") }
                                    else if tree.main { lang.t("Pasta principal", "Main worktree") }
                                    else if tree.locked { lang.t("Bloqueada no Git", "Locked in Git") }
                                    else if in_use { lang.t("Em uso no Prumo", "In use in Prumo") }
                                    else if blocked { lang.t("A remoção está indisponível. Verifique arquivos locais e submódulos.", "Removal is unavailable. Check local files and submodules.") }
                                    else { lang.t("Disponível", "Available") };
                                ui.weak(status);
                                ui.horizontal_wrapped(|ui| {
                                    if dialog.draft.is_some() && !tree.missing && !tree.main
                                        && ui.button(lang.t("Usar pasta", "Use folder")).clicked()
                                    { choice = Some(Choice::Select(tree.path.clone())); }
                                    if !tree.missing && ui.button(lang.t("Abrir pasta", "Open folder")).clicked()
                                        && let Err(error) = crate::terminal::open_folder(&tree.path)
                                    { dialog.error = Some(error); }
                                    if dialog.draft.is_none() && !tree.main && !tree.missing && !tree.locked && !in_use && !blocked
                                        && ui.button(lang.t("Remover…", "Remove…")).clicked()
                                    { choice = Some(Choice::Remove(tree.clone(), list.common.clone())); }
                                });
                            }
                        });
                    } else if let Some(Err(error)) = self.worktrees.inventories.get(&dialog.project) {
                        ui.label(lang.t("Não foi possível listar as worktrees.", "Could not list worktrees.")).on_hover_text(&error.message);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if dialog.draft.is_some() && inventory.is_some() && ui.button(lang.t("Pasta do projeto", "Project folder")).clicked() {
                            choice = Some(Choice::Select(dialog.project.clone()));
                        }
                        if inventory.is_some() && ui.button(lang.t("Nova worktree…", "New worktree…")).clicked() {
                            dialog.page = Page::Create;
                            dialog.error = None;
                        }
                        if ui.button(lang.t("Atualizar", "Refresh")).clicked() { choice = Some(Choice::Refresh); }
                        if ui.button(lang.t("Fechar", "Close")).clicked() { choice = Some(Choice::Close); }
                    });
                }
                Page::Cleanup(page) => {
                    let height = (ctx.content_rect().height() - 190.0).clamp(85.0, 380.0);
                    let in_use = |path: &Path| self.worktree_in_use(path);
                    choice = cleanup::draw(ui, page, height, busy, &in_use, lang);
                }
                Page::Create => {
                    ui.strong(lang.t("Nova worktree", "New worktree"));
                    for (label, value) in [
                        (lang.t("Nova branch", "New branch"), &mut dialog.branch),
                        (lang.t("Referência local de origem", "Local starting ref"), &mut dialog.base),
                        (lang.t("Pasta de destino", "Destination folder"), &mut dialog.path),
                    ] {
                        let label = ui.label(label);
                        ui.text_edit_singleline(value).labelled_by(label.id);
                    }
                    ui.horizontal(|ui| {
                        if ui.button(lang.t("Cancelar", "Cancel")).clicked() { dialog.page = Page::List; dialog.error = None; }
                        let filled = [&dialog.branch,&dialog.base,&dialog.path].iter().all(|value| !value.trim().is_empty());
                        if ui.add_enabled(filled, egui::Button::new(lang.t("Criar worktree", "Create worktree"))).clicked() { choice = Some(Choice::Create); }
                    });
                }
                Page::Remove(tree) => {
                    ui.strong(lang.t("Remover worktree?", "Remove worktree?"));
                    if let Some(branch) = &tree.branch { ui.monospace(branch); }
                    ui.add(egui::Label::new(egui::RichText::new(tree.path.display().to_string()).monospace()).wrap());
                    ui.label(lang.t("A pasta será removida. A branch e as conversas serão mantidas.", "The folder will be removed. The branch and conversations will be kept."));
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        cancel = ui.button(lang.t("Cancelar", "Cancel")).clicked();
                        if !self.worktree_in_use(&tree.path) && let Some(list) = inventory
                            && style::danger_button(ui, lang.t("Remover worktree", "Remove worktree")).clicked()
                        { choice = Some(Choice::Remove(tree.clone(), list.common.clone())); }
                    });
                    if cancel { dialog.page = Page::List; dialog.error = None; }
                }
            });
            if busy { ui.spinner(); }
            if let Some(error) = &dialog.error {
                ui.colored_label(style::RED, lang.t("A operação falhou.", "The operation failed.")).on_hover_text(error);
                ui.add(egui::Label::new(error).wrap());
            }
        });
        if !busy && (matches!(choice, Some(Choice::Close)) || response.should_close()) {
            return;
        }
        match choice {
            Some(Choice::Select(path)) => {
                if let Some(id) = &dialog.draft {
                    self.select_worktree(id, &dialog.project, path);
                }
                return;
            }
            Some(Choice::Refresh) => {
                self.worktrees
                    .request(dialog.project.clone(), Command::List);
            }
            Some(Choice::Scan) => {
                dialog.page = Page::Cleanup(cleanup::Page::default());
                self.worktrees
                    .request(dialog.project.clone(), Command::Scan);
            }
            Some(Choice::Toggle(path)) => {
                if let Page::Cleanup(page) = &mut dialog.page {
                    page.toggle(&path);
                }
            }
            Some(Choice::Clean) => {
                if let Page::Cleanup(page) = &dialog.page {
                    // O uso pode ter mudado desde o quadro em que a caixa foi marcada.
                    let items = page.selected(&|path: &Path| self.worktree_in_use(path));
                    let paths = items.iter().map(|item| item.tree.path.clone()).collect();
                    if !items.is_empty()
                        && self
                            .worktrees
                            .request(dialog.project.clone(), Command::Clean(items))
                    {
                        self.worktrees.removing = paths;
                    }
                }
            }
            Some(Choice::Create) => {
                dialog.error = None;
                self.worktrees.request(
                    dialog.project.clone(),
                    Command::Create {
                        branch: dialog.branch.trim().into(),
                        base: dialog.base.trim().into(),
                        path: PathBuf::from(dialog.path.trim()),
                    },
                );
            }
            Some(Choice::Remove(tree, common)) => {
                dialog.error = None;
                if matches!(dialog.page, Page::Remove(_)) {
                    let path = tree.path.clone();
                    if self
                        .worktrees
                        .request(dialog.project.clone(), Command::Remove { tree, common })
                    {
                        self.worktrees.removing = vec![path];
                    }
                } else {
                    dialog.page = Page::Remove(tree);
                }
            }
            _ => {}
        }
        self.worktrees.modal = Some(dialog);
    }

    pub(crate) fn worktree_draft_project(&self, id: &str) -> Option<PathBuf> {
        let chat = self.chats.get(id)?;
        if !chat.is_new || chat.running || chat.pending_send.is_some() {
            return None;
        }
        let project = self
            .binding(id)
            .map(|binding| binding.project.clone())
            .or_else(|| {
                self.config
                    .find_project(&chat.cwd)
                    .map(|cfg| cfg.path.clone())
            })?;
        self.worktrees.inventory(&project)?;
        Some(project)
    }
}
