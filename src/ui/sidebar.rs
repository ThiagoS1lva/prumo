//! Sidebar: busca, projetos com suas threads, sugestões de pastas e o painel de cotas no rodapé.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use eframe::egui::{self, RichText, Sense};

use crate::app::{Action, PrumoApp};
use crate::chat;
use crate::chat::acp::DEFAULT_AGY_MODELS;
use crate::model::{Provider, Thread};
use crate::projects::{self, project_name};
use crate::ui::style;
use crate::ui::widgets::{self, RowStatus, RowStyle};

const THREADS_PER_PROJECT: usize = 10;
const MAX_SUGGESTIONS: usize = 6;

impl PrumoApp {
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        // Ctrl+N: conversa nova no projeto da conversa selecionada (ou no primeiro).
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::N)) {
            let cwd = self
                .selected
                .as_ref()
                .and_then(|(_, id)| {
                    self.views
                        .iter()
                        .find(|v| v.threads.iter().any(|t| &t.id == id))
                        .map(|v| v.path.clone())
                        .or_else(|| self.chats.get(id).map(|c| c.cwd.clone()))
                })
                .or_else(|| self.views.first().map(|v| v.path.clone()));
            if let Some(cwd) = cwd {
                self.actions
                    .push(Action::NewChat(self.config.last_provider, cwd));
            }
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Prumo")
                    .size(17.0)
                    .strong()
                    .color(style::TEXT_PRIMARY),
            )
            .on_hover_text(concat!("Prumo v", env!("CARGO_PKG_VERSION")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::gear_button(ui)
                    .on_hover_text("Configurações")
                    .clicked()
                {
                    self.actions.push(Action::OpenSettings);
                }
                if style::ghost_button(
                    ui,
                    RichText::new("+").size(15.0).color(style::TEXT_SECONDARY),
                )
                .on_hover_text("Adicionar projeto")
                .clicked()
                {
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
        let status: std::collections::HashMap<String, RowStatus> = self
            .chats
            .iter()
            .map(|(id, c)| {
                let s = if !c.approvals.is_empty() {
                    RowStatus::Approval
                } else if c.running {
                    RowStatus::Running
                } else if c.unseen {
                    RowStatus::Unseen
                } else {
                    RowStatus::None
                };
                (id.clone(), s)
            })
            .collect();
        let mut any_match = false;
        let listings: Vec<_> = self
            .views
            .iter()
            .map(|v| projects::arrange(&v.threads, &pinned, &archived, &query))
            .collect();

        // Fixadas: no topo da sidebar, acima dos projetos, mais recentes primeiro.
        let mut pinned_threads: Vec<(&Thread, &str)> = self
            .views
            .iter()
            .zip(&listings)
            .flat_map(|(v, l)| l.pinned.iter().map(move |t| (*t, v.name.as_str())))
            .collect();
        pinned_threads.sort_by_key(|(t, _)| std::cmp::Reverse(t.last_activity));
        if !pinned_threads.is_empty() {
            any_match = true;
            ui.label(RichText::new("Fixadas").weak().small());
            for (thread, project) in &pinned_threads {
                thread_entry(
                    ui,
                    thread,
                    Entry::Pinned { project },
                    &selected,
                    &status,
                    now,
                    &mut self.actions,
                );
            }
            ui.add_space(8.0);
        }

        for (view, listing) in self.views.iter().zip(&listings) {
            let has_rows = !listing.normal.is_empty() || !listing.archived.is_empty();
            if searching && !has_rows {
                continue;
            }
            any_match = true;
            // Na busca, todo projeto com resultado aparece aberto.
            let collapsed = view.collapsed && !searching;

            // Cabeçalho do projeto: monograma + nome. Clique recolhe; botão direito abre o menu.
            let header = ui
                .horizontal(|ui| {
                    widgets::monogram(ui, &view.name, 20.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&view.name)
                                .strong()
                                .color(style::TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::collapse_arrow(ui, collapsed);
                        if view.path.is_dir() {
                            let btn = style::ghost_button(
                                ui,
                                RichText::new("+").size(14.0).color(style::TEXT_SECONDARY),
                            )
                            .on_hover_text("Nova conversa neste projeto (Ctrl+N)");
                            egui::Popup::menu(&btn).show(|ui| {
                                ui.set_min_width(210.0);
                                ui.label(
                                    RichText::new("Nova conversa com")
                                        .size(11.5)
                                        .color(style::TEXT_MUTED),
                                );
                                ui.add_space(4.0);
                                let claude_sub = chat::model_label(self.config.model.as_deref());
                                let agy_sub = self
                                    .config
                                    .agy_model
                                    .as_deref()
                                    .and_then(|id| {
                                        DEFAULT_AGY_MODELS
                                            .iter()
                                            .find(|(v, _)| *v == id)
                                            .map(|(_, l)| *l)
                                    })
                                    .or(self.config.agy_model.as_deref())
                                    .unwrap_or("Padrão do Antigravity");
                                for (provider, sub) in [
                                    (Provider::Claude, claude_sub),
                                    (Provider::Antigravity, agy_sub),
                                ] {
                                    if provider_menu_item(ui, provider, sub).clicked() {
                                        self.actions
                                            .push(Action::NewChat(provider, view.path.clone()));
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if collapsed && !listing.normal.is_empty() {
                            ui.label(
                                RichText::new(listing.normal.len().to_string())
                                    .size(11.5)
                                    .color(style::TEXT_MUTED),
                            );
                        }
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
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

            if !has_rows {
                let text = if listing.pinned.is_empty() {
                    "    Nenhuma conversa ainda"
                } else {
                    "    Só conversas fixadas (no topo)"
                };
                ui.label(RichText::new(text).weak().small());
            }
            let expanded = searching || self.show_more.contains(&view.path);
            let limit = if expanded {
                usize::MAX
            } else {
                THREADS_PER_PROJECT
            };
            for thread in listing.normal.iter().take(limit) {
                thread_entry(
                    ui,
                    thread,
                    Entry::Normal,
                    &selected,
                    &status,
                    now,
                    &mut self.actions,
                );
            }
            if !searching && listing.normal.len() > THREADS_PER_PROJECT {
                let text = if expanded {
                    "Mostrar menos".to_string()
                } else {
                    format!(
                        "Mostrar mais ({})",
                        listing.normal.len() - THREADS_PER_PROJECT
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
                        thread_entry(
                            ui,
                            thread,
                            Entry::Archived,
                            &selected,
                            &status,
                            now,
                            &mut self.actions,
                        );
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

/// Onde a conversa aparece na sidebar.
#[derive(Clone, Copy)]
enum Entry<'a> {
    Normal,
    /// Na seção "Fixadas", com o nome do projeto (mostrado no tooltip).
    Pinned {
        project: &'a str,
    },
    /// Arquivada: título esmaecido.
    Archived,
}

/// Uma conversa na lista, com o menu de contexto (fixar, arquivar, terminal, pasta).
fn thread_entry(
    ui: &mut egui::Ui,
    thread: &Thread,
    entry: Entry<'_>,
    selected: &Option<(crate::model::Provider, String)>,
    status: &std::collections::HashMap<String, RowStatus>,
    now: DateTime<Utc>,
    actions: &mut Vec<Action>,
) {
    let pinned = matches!(entry, Entry::Pinned { .. });
    let archived = matches!(entry, Entry::Archived);
    let style = RowStyle {
        selected: selected
            .as_ref()
            .is_some_and(|(p, id)| *p == thread.provider && *id == thread.id),
        dimmed: archived,
        status: status.get(&thread.id).copied().unwrap_or_default(),
    };
    let mut resp = widgets::thread_row(ui, thread, style, now);
    if let Entry::Pinned { project } = entry {
        resp = resp.on_hover_text(format!("Projeto: {project}"));
    }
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

/// Linha clicável do menu "+" de escolha de provider: logo, nome e modelo padrão discreto.
fn provider_menu_item(ui: &mut egui::Ui, provider: Provider, subtitle: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(200.0), 42.0),
        Sense::click(),
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(7), style::BG_SURFACE_HOVER);
        }
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 18.0, rect.center().y),
            egui::Vec2::splat(18.0),
        );
        widgets::paint_logo(ui, provider, icon_rect);
        let text_x = icon_rect.right() + 10.0;
        ui.painter().text(
            egui::pos2(text_x, rect.top() + 8.0),
            egui::Align2::LEFT_TOP,
            provider.label(),
            egui::FontId::proportional(13.5),
            style::TEXT_PRIMARY,
        );
        ui.painter().text(
            egui::pos2(text_x, rect.top() + 24.0),
            egui::Align2::LEFT_TOP,
            subtitle,
            egui::FontId::proportional(11.5),
            style::TEXT_MUTED,
        );
    }
    resp
}

fn small_link(ui: &mut egui::Ui, text: String, on_click: impl FnOnce()) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        if ui.link(RichText::new(text).small()).clicked() {
            on_click();
        }
    });
}
