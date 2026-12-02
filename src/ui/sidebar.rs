//! Sidebar: busca, projetos com suas threads, sugestões de pastas e o painel de cotas no rodapé.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText, Sense};

use crate::app::{Action, PrumoApp};
use crate::model::Thread;
use crate::projects::{self, project_name};
use crate::ui::widgets::{self, RowStyle};

const THREADS_PER_PROJECT: usize = 10;
const MAX_SUGGESTIONS: usize = 6;

impl PrumoApp {
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Prumo")
                .on_hover_text(concat!("Prumo v", env!("CARGO_PKG_VERSION")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+").on_hover_text("Adicionar projeto").clicked() {
                    self.actions.push(Action::PickProjectFolder);
                }
            });
        });
        if let Some((version, _)) = &self.update_ready {
            let text = format!("Versão {version} pronta · Reiniciar para atualizar");
            if ui.button(text).clicked() {
                self.actions.push(Action::ApplyUpdate);
            }
        }
        ui.add_space(4.0);
        self.search_box(ui);
        ui.add_space(6.0);

        egui::Panel::bottom("cotas")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
            .show(ui, |ui| self.usage_panel(ui));

        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.project_list(ui);
                    if self.search.trim().is_empty() {
                        self.suggestion_list(ui);
                    }
                });
        });
    }

    /// Campo de busca: Ctrl+F foca, Esc limpa.
    fn search_box(&mut self, ui: &mut egui::Ui) {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Buscar conversas (Ctrl+F)")
                .desired_width(f32::INFINITY),
        );
        let (ctrl_f, esc) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if ctrl_f {
            resp.request_focus();
        }
        if esc && resp.has_focus() {
            self.search.clear();
            resp.surrender_focus();
        }
    }

    fn project_list(&mut self, ui: &mut egui::Ui) {
        let now = Utc::now();
        if self.config.projects.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("Adicione uma pasta de projeto (+) ou escolha uma das sugestões.")
                    .weak(),
            );
            return;
        }
        if !self.threads_loaded {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Lendo conversas…").weak());
            });
        }
        if let Some(err) = &self.antigravity_error {
            let resp = ui.colored_label(crate::ui::style::RED, &err.message);
            if let Some(raw) = &err.raw {
                resp.on_hover_text(raw);
            }
        }

        let pinned: HashSet<String> = self.config.pinned.iter().cloned().collect();
        let archived: HashSet<String> = self.config.archived.iter().cloned().collect();
        let query = self.search.trim().to_string();
        let searching = !query.is_empty();
        let selected = self.selected.clone();
        let mut any_match = false;

        for view in &self.views {
            let listing = projects::arrange(&view.threads, &pinned, &archived, &query);
            if searching && listing.is_empty() {
                continue;
            }
            any_match = true;
            // Na busca, todo projeto com resultado aparece aberto.
            let collapsed = view.collapsed && !searching;

            // Cabeçalho do projeto: monograma + nome. Clique recolhe; botão direito abre o menu.
            let header = ui
                .horizontal(|ui| {
                    widgets::monogram(ui, &view.name, 20.0);
                    ui.add(egui::Label::new(RichText::new(&view.name).strong()).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::collapse_arrow(ui, collapsed);
                        if collapsed && listing.visible_len() > 0 {
                            ui.label(RichText::new(listing.visible_len().to_string()).weak());
                        }
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_text(view.path.display().to_string());
            if header.clicked() && !searching {
                self.actions.push(Action::ToggleCollapse(view.config_index));
            }
            header.context_menu(|ui| {
                if ui.button("Abrir pasta").clicked() {
                    self.actions.push(Action::OpenFolder(view.path.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.button("Mover para cima").clicked() {
                    self.actions
                        .push(Action::MoveProject(view.config_index, -1));
                    ui.close();
                }
                if ui.button("Mover para baixo").clicked() {
                    self.actions.push(Action::MoveProject(view.config_index, 1));
                    ui.close();
                }
                if self.config.manual_project_order
                    && ui.button("Voltar a ordenar por atividade").clicked()
                {
                    self.actions.push(Action::ResetProjectOrder);
                    ui.close();
                }
                ui.separator();
                if ui.button("Remover projeto").clicked() {
                    self.actions.push(Action::RemoveProject(view.config_index));
                    ui.close();
                }
            });
            if collapsed {
                ui.add_space(6.0);
                continue;
            }

            if listing.is_empty() {
                ui.label(RichText::new("    Nenhuma conversa ainda").weak().small());
            }
            let expanded = searching || self.show_more.contains(&view.path);
            let limit = if expanded {
                usize::MAX
            } else {
                THREADS_PER_PROJECT
            };
            let visible = listing.pinned.iter().map(|t| (*t, true));
            let visible = visible.chain(listing.normal.iter().map(|t| (*t, false)));
            for (thread, is_pinned) in visible.take(limit) {
                thread_entry(
                    ui,
                    thread,
                    is_pinned,
                    false,
                    &selected,
                    now,
                    &mut self.actions,
                );
            }
            if !searching && listing.visible_len() > THREADS_PER_PROJECT {
                let text = if expanded {
                    "Mostrar menos".to_string()
                } else {
                    format!(
                        "Mostrar mais ({})",
                        listing.visible_len() - THREADS_PER_PROJECT
                    )
                };
                small_link(ui, text, || {
                    self.actions.push(Action::ToggleShowMore(view.path.clone()))
                });
            }

            // Arquivadas: na busca aparecem junto (esmaecidas); fora dela, atrás de um link.
            if !listing.archived.is_empty() {
                let open = searching || self.show_archived.contains(&view.path);
                if !searching {
                    let text = if open {
                        "Esconder arquivadas".to_string()
                    } else {
                        format!("Arquivadas ({})", listing.archived.len())
                    };
                    small_link(ui, text, || {
                        self.actions
                            .push(Action::ToggleShowArchived(view.path.clone()))
                    });
                }
                if open {
                    for thread in &listing.archived {
                        thread_entry(ui, thread, false, true, &selected, now, &mut self.actions);
                    }
                }
            }
            ui.add_space(6.0);
        }

        if searching && !any_match {
            ui.add_space(8.0);
            ui.label(RichText::new("Nenhuma conversa encontrada.").weak());
        }
    }

    fn suggestion_list(&mut self, ui: &mut egui::Ui) {
        let ignored = self.config.ignored_suggestions.len();
        if self.suggestions.is_empty() && ignored == 0 {
            return;
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("Sugestões").weak())
            .id_salt("sugestoes")
            .default_open(self.config.projects.is_empty())
            .show(ui, |ui| {
                for s in self.suggestions.iter().take(MAX_SUGGESTIONS) {
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("+")
                            .on_hover_text("Adicionar como projeto")
                            .clicked()
                        {
                            self.actions.push(Action::AddProject(s.path.clone()));
                        }
                        let conversas = if s.thread_count == 1 {
                            "1 conversa".to_string()
                        } else {
                            format!("{} conversas", s.thread_count)
                        };
                        if ui
                            .small_button("×")
                            .on_hover_text("Ignorar esta pasta")
                            .clicked()
                        {
                            self.actions.push(Action::IgnoreSuggestion(s.path.clone()));
                        }
                        ui.add(
                            egui::Label::new(format!("{} · {conversas}", project_name(&s.path)))
                                .truncate(),
                        )
                        .on_hover_text(s.path.display().to_string());
                    });
                }
                if ignored > 0 {
                    small_link(ui, format!("Mostrar ignoradas ({ignored})"), || {
                        self.actions.push(Action::RestoreSuggestions)
                    });
                }
            });
    }
}

/// Uma conversa na lista, com o menu de contexto (fixar, arquivar, terminal, pasta).
fn thread_entry(
    ui: &mut egui::Ui,
    thread: &Thread,
    pinned: bool,
    archived: bool,
    selected: &Option<(crate::model::Provider, String)>,
    now: DateTime<Utc>,
    actions: &mut Vec<Action>,
) {
    let style = RowStyle {
        selected: selected
            .as_ref()
            .is_some_and(|(p, id)| *p == thread.provider && *id == thread.id),
        pinned,
        dimmed: archived,
    };
    let resp = widgets::thread_row(ui, thread, style, now);
    if resp.clicked() {
        actions.push(Action::Select(thread.provider, thread.id.clone()));
    }
    resp.context_menu(|ui| {
        let key = thread.key();
        if ui
            .button(if pinned { "Desafixar" } else { "Fixar no topo" })
            .clicked()
        {
            actions.push(Action::TogglePin(key.clone()));
            ui.close();
        }
        if ui
            .button(if archived { "Desarquivar" } else { "Arquivar" })
            .clicked()
        {
            actions.push(Action::ToggleArchive(key));
            ui.close();
        }
        ui.separator();
        if ui.button("Continuar no terminal").clicked() {
            actions.push(Action::Resume(thread.clone()));
            ui.close();
        }
        if ui.button("Abrir pasta").clicked() {
            actions.push(Action::OpenFolder(thread.cwd.clone()));
            ui.close();
        }
    });
}

fn small_link(ui: &mut egui::Ui, text: String, on_click: impl FnOnce()) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        if ui.link(RichText::new(text).small()).clicked() {
            on_click();
        }
    });
}
