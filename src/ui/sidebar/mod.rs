//! Sidebar: busca, projetos com suas threads, sugestões de pastas e o painel de cotas no rodapé.

use std::collections::HashSet;

use chrono::Utc;
use eframe::egui::{self, RichText, Sense};

use crate::app::{Action, PrumoApp};
use crate::i18n::{self, Language};
use crate::model::Thread;
use crate::projects::{self, project_name};
use crate::ui::style;
use crate::ui::widgets;
mod compact;
mod entry;
mod orchestration_group;
use entry::{Entry, project_menu, thread_entry};

const THREADS_PER_PROJECT: usize = 10;
const MAX_SUGGESTIONS: usize = 6;

impl PrumoApp {
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        self.sidebar_footer(ui);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(lang.t("Projetos", "Projects"))
                    .font(egui::FontId::new(11.5, style::bold_family()))
                    .color(style::TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::icon_button_small(
                    ui,
                    widgets::SolarIcon::Add,
                    lang.t("Adicionar projeto", "Add project"),
                )
                .clicked()
                {
                    self.actions.push(Action::PickProjectFolder);
                }
                if collapse_sidebar_button(ui, lang).clicked() {
                    self.show_sidebar_form(true);
                }
            });
        });
        if let crate::updater::State::Ready(package) = &self.app_update {
            let text = match lang {
                Language::PtBr => format!(
                    "Versão v{} pronta · Reiniciar para atualizar",
                    package.Version
                ),
                Language::En => format!("Version v{} ready · Restart to update", package.Version),
            };
            if style::secondary_button(ui, text).clicked() {
                self.actions.push(Action::ApplyUpdate);
            }
        }
        ui.add_space(4.0);
        self.search_box(ui);
        ui.add_space(6.0);

        // Atalhos da seleção múltipla (Delete exclui, Esc limpa).
        if !self.multi_selected.is_empty() && !ui.ctx().egui_wants_keyboard_input() {
            let (del, esc) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Delete),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if del {
                let keys: Vec<String> = self.multi_selected.iter().cloned().collect();
                self.actions.push(Action::RequestDeleteThreads(keys));
            } else if esc {
                self.actions.push(Action::ClearMultiSelect);
            }
        }

        // Barra de ação em massa no rodapé da sidebar quando há conversas selecionadas.
        if !self.multi_selected.is_empty() {
            let count = self.multi_selected.len();
            egui::Panel::bottom("barra_selecao")
                .resizable(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
                .show(ui, |ui| {
                    egui::Frame::new()
                        .fill(style::BG_SURFACE)
                        .stroke(egui::Stroke::new(1.0, style::BORDER_STRONG))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let label = i18n::sidebar::selected_count(lang, count);
                                ui.label(
                                    RichText::new(label)
                                        .size(12.0)
                                        .strong()
                                        .color(style::TEXT_PRIMARY),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if style::danger_button(ui, lang.t("Excluir", "Delete"))
                                            .clicked()
                                        {
                                            let keys: Vec<String> =
                                                self.multi_selected.iter().cloned().collect();
                                            self.actions.push(Action::RequestDeleteThreads(keys));
                                        }
                                        if style::ghost_button(
                                            ui,
                                            RichText::new(lang.t("Limpar", "Clear"))
                                                .size(12.0)
                                                .color(style::TEXT_SECONDARY),
                                        )
                                        .clicked()
                                        {
                                            self.actions.push(Action::ClearMultiSelect);
                                        }
                                    },
                                );
                            });
                        });
                });
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.project_list(ui);
                });
        });
    }

    /// Pé da sidebar: bloco de cotas (abre o painel de Cotas) e a linha de status dos agentes.
    fn sidebar_footer(&mut self, ui: &mut egui::Ui) {
        use crate::model::Provider;
        use crate::ui::sidebar_quota::{self, UsageView};
        fn view_state(state: Option<&crate::app::UsageState>) -> UsageView<'_> {
            match state.and_then(|s| s.result.as_ref()) {
                Some(Ok(u)) => UsageView::Ready(u),
                Some(Err(_)) => UsageView::Failed,
                None => UsageView::Loading,
            }
        }
        let selected = self.selected();
        let active_agy_account = match selected {
            Some((Provider::Antigravity, id)) => self
                .chats
                .get(id)
                .and_then(|c| c.agy_account.as_deref())
                .or_else(|| {
                    self.threads
                        .iter()
                        .find(|t| t.provider == Provider::Antigravity && t.id == *id)
                        .and_then(|t| t.account_id.as_deref())
                }),
            _ => self.config.agy_default_account.as_deref(),
        };
        let agy_state = match active_agy_account {
            Some(acc_id) => self.agy_account_usage.get(acc_id),
            None => self.usage.get(&Provider::Antigravity),
        };
        let (claude, agy, codex) = (
            view_state(self.usage.get(&Provider::Claude)),
            view_state(agy_state),
            view_state(self.usage.get(&Provider::Codex)),
        );
        let active = style::active_provider(selected.map(|(p, _)| *p), self.config.last_provider);
        let agy_model = match selected {
            Some((Provider::Antigravity, id)) => self.chats.get(id).and_then(|c| c.model.clone()),
            _ => None,
        }
        .or_else(|| self.config.agy_model.clone());
        let lang = self.config.language;
        let mut views = vec![
            (Provider::Claude, claude),
            (Provider::Antigravity, agy),
            (Provider::Codex, codex),
        ];
        if self.opencode_executable.is_some() {
            views.push((
                Provider::Opencode,
                view_state(self.usage.get(&Provider::Opencode)),
            ));
        }
        let rows = sidebar_quota::sidebar_quota_rows(active, agy_model.as_deref(), &views, lang);
        let updated = self.usage.values().filter_map(|s| s.at).max();
        let now = Utc::now();
        self.processes_modal
            .refresh_if_due(std::time::Duration::from_secs(3));
        let proc_snap = self.processes_modal.snapshot().clone();
        let mut click = sidebar_quota::QuotaClick::None;
        let mut open_processes = false;
        egui::Panel::bottom("pe_sidebar")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 8,
                bottom: 0,
            }))
            .show(ui, |ui| {
                click = sidebar_quota::quota_block(ui, &rows, &views, updated, now, lang);
                ui.add_space(6.0);
                open_processes =
                    sidebar_quota::status_line(ui, claude, agy, codex, &proc_snap, lang);
            });
        if open_processes {
            self.processes_modal.force_refresh();
            self.processes_modal.open = true;
        }
        if click == sidebar_quota::QuotaClick::Usage {
            self.actions.push(crate::app::Action::OpenUsage);
        }
        if click == sidebar_quota::QuotaClick::Panel {
            self.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
        }
    }

    /// Campo de busca: Ctrl+F foca, Esc limpa.
    fn search_box(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        // O egui tira o foco no começo do quadro do Esc: vale o foco do quadro anterior. A tecla
        // é consumida para não interromper também o turno da conversa aberta.
        let focus_id = ui.make_persistent_id("busca_sidebar_foco");
        let had_focus = ui.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        if had_focus
            && !self.search.is_empty()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.search.clear();
        }
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(lang.t("Buscar conversas (Ctrl+F)", "Search conversations (Ctrl+F)"))
                .desired_width(f32::INFINITY),
        );
        let focused = resp.has_focus();
        ui.data_mut(|d| d.insert_temp(focus_id, focused));
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
            resp.request_focus();
        }
    }

    fn project_list(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let now = Utc::now();
        if self.config.projects.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new(lang.t(
                    "Adicione uma pasta de projeto (+) ou escolha uma das sugestões.",
                    "Add a project folder (+) or choose one of the suggestions.",
                ))
                .weak(),
            );
            return;
        }
        if !self.threads_loaded {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(lang.t("Lendo conversas…", "Loading conversations…")).weak(),
                );
            });
        }
        if let Some(err) = &self.opencode_error {
            ui.colored_label(
                crate::ui::style::RED,
                crate::i18n::chat::opencode_unavailable(lang),
            )
            .on_hover_text(&err.message);
        }
        self.opencode_threads_ui(ui);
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
        let selected = self.selected().cloned();
        let status = self.chat_statuses();
        let deleted: HashSet<String> = self.config.deleted.iter().cloned().collect();
        let hidden_roots: HashSet<String> = deleted.union(&archived).cloned().collect();
        let existing_roots =
            orchestration_group::existing_root_ids(&self.threads, &self.chats, &hidden_roots);
        let by_key = orchestration_group::threads_by_key(&self.threads, &deleted);
        let live_runs: HashSet<String> =
            self.orch.live.values().map(|r| r.run_tag.clone()).collect();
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
            ui.label(RichText::new(lang.t("Fixadas", "Pinned")).weak().small());
            let empty_order: Vec<String> = Vec::new();
            for (thread, project) in &pinned_threads {
                thread_entry(
                    ui,
                    thread,
                    Entry::Pinned { project },
                    &selected,
                    &self.multi_selected,
                    None,
                    &empty_order,
                    &status,
                    now,
                    lang,
                    &mut self.actions,
                );
                // Na busca os subagentes já aparecem na lista: o grupo os repetiria.
                if !searching {
                    orchestration_group::subagent_dropdown(
                        ui,
                        (thread.provider, &thread.id),
                        &self.orch.links,
                        &existing_roots,
                        &mut self.orch.expanded_groups,
                        &by_key,
                        &selected,
                        &live_runs,
                        now,
                        lang,
                        &mut self.actions,
                        &mut self.orch.pending,
                    );
                }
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
            // Subagentes agrupados sob o pai não contam como conversas do projeto.
            let visible_count = listing
                .normal
                .iter()
                .filter(|t| {
                    !orchestration_group::is_hidden_subagent(
                        &self.orch.links,
                        t,
                        searching,
                        &existing_roots,
                    )
                })
                .count();

            let git_entry = self.git.get(&view.path);
            let git = git_entry.and_then(|e| e.status());
            let mut hover = view.path.display().to_string();
            if let (Some(entry), Some(status)) = (git_entry, git) {
                hover.push_str("\n\n");
                hover.push_str(&status.describe());
                let since = crate::time_fmt::compact_since_for(lang, entry.at, now);
                hover.push('\n');
                hover.push_str(&i18n::sidebar::updated_ago(lang, &since));
            }

            // Cabeçalho do projeto: monograma, nome e estado do Git. Clique recolhe (no crachá do
            // Git, abre as alterações); botão direito abre o menu.
            let mut badge_rect: Option<egui::Rect> = None;
            let mut more_button: Option<(egui::Response, egui::Id)> = None;
            // "+" só aparece com o mouse sobre a linha do projeto.
            let row_hovered = ui.rect_contains_pointer(egui::Rect::from_min_size(
                ui.cursor().min,
                egui::vec2(ui.available_width(), 24.0),
            ));
            let header = ui
                .horizontal(|ui| {
                    widgets::monogram(ui, &view.name, 20.0);
                    // O nome do projeto tem prioridade: a branch fica com o espaço que sobra
                    // depois dele e dos botões da direita (+, contagem, seta).
                    let spacing = ui.spacing().item_spacing.x;
                    let free = ui.available_width() - 64.0;
                    let name_font = egui::TextStyle::Body.resolve(ui.style());
                    let name_natural = ui
                        .painter()
                        .layout_no_wrap(view.name.clone(), name_font, style::TEXT_PRIMARY)
                        .size()
                        .x;
                    let badge = git.map(|s| {
                        let extras = widgets::GitBadge::new(ui, s, 0.0).extras_width();
                        widgets::GitBadge::new(ui, s, free - name_natural - spacing - extras)
                    });
                    let reserved = badge.as_ref().map_or(0.0, |b| b.width + spacing) + 64.0;
                    let name_width = (ui.available_width() - reserved).max(40.0);
                    ui.scope(|ui| {
                        ui.set_max_width(name_width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&view.name)
                                    .font(egui::FontId::new(13.5, style::bold_family()))
                                    .color(style::TEXT_PRIMARY),
                            )
                            .selectable(false)
                            .sense(Sense::hover())
                            .truncate(),
                        );
                    });
                    if let Some(badge) = badge {
                        badge_rect = Some(badge.show(ui).rect);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::collapse_arrow(ui, collapsed);
                        // ⋯ com id fixo: continua desenhado enquanto o menu está aberto, mesmo
                        // com o mouse fora da linha.
                        let more_id = ui.make_persistent_id(("menu_projeto", view.config_index));
                        let popup_id = more_id.with("popup");
                        let menu_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
                        if row_hovered || menu_open {
                            more_button =
                                Some((project_more_button(ui, more_id, menu_open, lang), popup_id));
                        }
                        if row_hovered
                            && view.path.is_dir()
                            && style::icon_button_small(
                                ui,
                                widgets::SolarIcon::Add,
                                lang.t(
                                    "Nova conversa neste projeto (Ctrl+N)",
                                    "New conversation in this project (Ctrl+N)",
                                ),
                            )
                            .clicked()
                        {
                            self.actions.push(Action::NewChat(
                                self.config.last_provider,
                                view.path.clone(),
                            ));
                        }
                        if collapsed && visible_count > 0 {
                            ui.label(
                                RichText::new(visible_count.to_string())
                                    .size(11.5)
                                    .color(style::TEXT_MUTED),
                            );
                        }
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(hover);
            let on_badge = header
                .interact_pointer_pos()
                .zip(badge_rect)
                .is_some_and(|(p, r)| r.expand(3.0).contains(p));
            if header.clicked() && on_badge {
                self.actions.push(Action::OpenChanges(view.path.clone()));
            } else if header.clicked() && !searching {
                self.actions.push(Action::ToggleCollapse(view.config_index));
            }
            let has_git = git.is_some();
            let pr = has_git
                .then(|| {
                    self.github
                        .get(&view.path)
                        .and_then(|g| g.result.as_ref())
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|s| s.pr.as_ref())
                })
                .flatten();
            let manual_order = self.config.manual_project_order;
            header.context_menu(|ui| {
                project_menu(
                    ui,
                    &mut self.actions,
                    self.opencode_executable.is_some(),
                    &view.path,
                    view.config_index,
                    has_git,
                    pr,
                    manual_order,
                    lang,
                );
            });
            if let Some((more, popup_id)) = more_button {
                egui::Popup::menu(&more).id(popup_id).show(|ui| {
                    project_menu(
                        ui,
                        &mut self.actions,
                        self.opencode_executable.is_some(),
                        &view.path,
                        view.config_index,
                        has_git,
                        pr,
                        manual_order,
                        lang,
                    );
                });
            }
            if collapsed {
                ui.add_space(6.0);
                continue;
            }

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
            let expanded = searching || self.show_more.contains(&view.path);
            let limit = if expanded {
                usize::MAX
            } else {
                THREADS_PER_PROJECT
            };
            let archived_open = !listing.archived.is_empty()
                && (searching || self.show_archived.contains(&view.path));
            let visible_normal: Vec<&Thread> = listing
                .normal
                .iter()
                .copied()
                .filter(|t| {
                    !orchestration_group::is_hidden_subagent(
                        &self.orch.links,
                        t,
                        searching,
                        &existing_roots,
                    )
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
                    &selected,
                    &self.multi_selected,
                    Some(&view.path),
                    &project_order,
                    &status,
                    now,
                    lang,
                    &mut self.actions,
                );
                // Na busca os subagentes já aparecem na lista: o grupo os repetiria.
                if !searching {
                    orchestration_group::subagent_dropdown(
                        ui,
                        (thread.provider, &thread.id),
                        &self.orch.links,
                        &existing_roots,
                        &mut self.orch.expanded_groups,
                        &by_key,
                        &selected,
                        &live_runs,
                        now,
                        lang,
                        &mut self.actions,
                        &mut self.orch.pending,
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
                    self.actions.push(Action::ToggleShowMore(view.path.clone()))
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
                        self.actions
                            .push(Action::ToggleShowArchived(view.path.clone()))
                    });
                }
                if archived_open {
                    for thread in &listing.archived {
                        thread_entry(
                            ui,
                            thread,
                            Entry::Archived,
                            &selected,
                            &self.multi_selected,
                            Some(&view.path),
                            &project_order,
                            &status,
                            now,
                            lang,
                            &mut self.actions,
                        );
                    }
                }
            }
            ui.add_space(6.0);
        }

        if searching && !any_match {
            ui.add_space(8.0);
            ui.label(
                RichText::new(lang.t("Nenhuma conversa encontrada.", "No conversations found."))
                    .weak(),
            );
        }
    }

    #[allow(dead_code)]
    fn suggestion_list(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let ignored = self.config.ignored_suggestions.len();
        if self.suggestions.is_empty() && ignored == 0 {
            return;
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new(lang.t("Sugestões", "Suggestions")).weak())
            .id_salt("sugestoes")
            .default_open(self.config.projects.is_empty())
            .show(ui, |ui| {
                for s in self.suggestions.iter().take(MAX_SUGGESTIONS) {
                    ui.horizontal(|ui| {
                        if style::icon_button_small(
                            ui,
                            widgets::SolarIcon::Add,
                            lang.t("Adicionar como projeto", "Add as project"),
                        )
                        .clicked()
                        {
                            self.actions.push(Action::AddProject(s.path.clone()));
                        }
                        let conversas = i18n::sidebar::conversation_count(lang, s.thread_count);
                        if style::icon_button_small(
                            ui,
                            widgets::SolarIcon::Close,
                            lang.t("Ignorar esta pasta", "Ignore this folder"),
                        )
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
                    list_action(
                        ui,
                        format!(
                            "{} ({ignored})",
                            lang.t("Mostrar ignoradas", "Show ignored")
                        ),
                        || self.actions.push(Action::RestoreSuggestions),
                    );
                }
            });
    }
}

/// Ação leve de lista ("Mostrar mais", "Mostrar ignoradas"): botão fantasma pequeno.
fn list_action(ui: &mut egui::Ui, text: String, on_click: impl FnOnce()) {
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        if style::ghost_button_small(ui, &text).clicked() {
            on_click();
        }
    });
}

/// Botão de recolher (ícone de painel) no cabeçalho "Projetos", com id fixo para os testes.
fn collapse_sidebar_button(ui: &mut egui::Ui, lang: Language) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
    let resp = ui
        .interact(rect, egui::Id::unique("sidebar_collapse"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(lang.t(
            "Recolher sidebar (Ctrl+Shift+B)",
            "Collapse sidebar (Ctrl+Shift+B)",
        ));
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), style::BG_HOVER);
    }
    widgets::paint_solar_icon(
        ui,
        widgets::SolarIcon::Sidebar,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(13.0)),
        style::TEXT_SECONDARY,
    );
    resp
}

/// Botão ⋯ do cabeçalho do projeto (24 px), com id fixo para o menu.
fn project_more_button(
    ui: &mut egui::Ui,
    id: egui::Id,
    open: bool,
    lang: Language,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(lang.t("Mais ações do projeto", "More project actions"));
    if resp.hovered() || open {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), style::BG_HOVER);
    }
    widgets::paint_solar_icon(
        ui,
        widgets::SolarIcon::More,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(14.0)),
        style::TEXT_SECONDARY,
    );
    resp
}
