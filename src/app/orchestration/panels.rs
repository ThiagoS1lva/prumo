//! Faixa acima do compositor e painel lateral de Orquestração no `PrumoApp`.

use eframe::egui;

use crate::model::Provider;
use crate::orchestration::domain::AgentInfo;
use crate::ui::orchestration::{OrchTab, panel_with_body, strip};
use crate::ui::orchestration_teams::{ProviderModelCatalog, apply_team_actions, teams_editor};

use crate::app::PrumoApp;

impl PrumoApp {
    /// Desenha a faixa de orquestração (ou o ativador pré-execução) acima do compositor quando o
    /// modo está ligado.
    pub(crate) fn orchestration_strip(&mut self, ui: &mut egui::Ui, chat_id: &str) {
        if !self.config.orchestration_enabled {
            return;
        }
        let lang = self.config.language;
        if let Some(view) = self.orch.views.get(chat_id).cloned() {
            let finished = matches!(
                view.status,
                crate::orchestration::projection::RunStatus::Completed
                    | crate::orchestration::projection::RunStatus::Canceled
            );
            let state = self.orch.ui_state.entry(chat_id.to_string()).or_default();
            strip(ui, &view, state, &mut self.orch.pending, lang);
            if let Some(note) = self
                .orch
                .live
                .get(chat_id)
                .and_then(|r| r.notice.as_deref())
            {
                ui.label(
                    egui::RichText::new(note)
                        .size(11.0)
                        .color(crate::ui::style::TEXT_MUTED),
                );
            }
            ui.add_space(6.0);
            // Execução terminada libera a conversa: o chip de armar volta logo abaixo.
            if !finished {
                return;
            }
        }

        // Conversa comum com o modo habilitado: oferece chip para armar e revisar o escopo antes
        // de iniciar uma execução real.
        let armed_team = self.orch.armed.get(chat_id).cloned();
        // Equipe usada ao armar: a padrão do projeto desta conversa (nunca uma arquivada).
        let armed_default = self
            .chats
            .get(chat_id)
            .map(|c| c.cwd.clone())
            .or_else(|| self.active_cwd(chat_id))
            .and_then(|cwd| self.orch.teams.default_for(&cwd))
            .or_else(|| self.orch.teams.active_teams().first().copied())
            .map(|t| t.id.clone());
        let max_outer_w = ui.available_width();
        egui::Frame::new()
            .fill(crate::ui::style::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, crate::ui::style::BORDER))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                let inner_w = (max_outer_w - 24.0).max(160.0);
                ui.set_width(inner_w);
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    let is_armed = armed_team.is_some();
                    let label = if is_armed {
                        lang.t("Orquestração armada", "Orchestration armed")
                    } else {
                        lang.t("Orquestrar com equipe", "Orchestrate with team")
                    };
                    if ui
                        .selectable_label(
                            is_armed,
                            egui::RichText::new(label).size(12.0).color(if is_armed {
                                crate::ui::style::PRUMO
                            } else {
                                crate::ui::style::TEXT_SECONDARY
                            }),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        if is_armed {
                            self.orch.armed.remove(chat_id);
                        } else if let Some(default_id) = armed_default.clone() {
                            self.orch.armed.insert(chat_id.to_string(), default_id);
                        } else {
                            self.orch.errors.insert(chat_id.to_string(),
                                lang.t(
                                    "Nenhuma equipe ativa: restaure ou crie uma na aba Equipes.",
                                    "No active team: restore or create one in the Teams tab.",
                                )
                                .into(),
                            );
                        }
                    }

                    if let Some(team_id) = self.orch.armed.get(chat_id).cloned() {
                        let active_teams: Vec<(String, String)> = self
                            .orch
                            .teams
                            .active_teams()
                            .into_iter()
                            .map(|t| (t.id.clone(), t.name.clone()))
                            .collect();
                        let selected_name = active_teams
                            .iter()
                            .find(|(tid, _)| tid == &team_id)
                            .map(|(_, name)| name.as_str())
                            .unwrap_or("Desenvolvimento");
                        let combo_w = (inner_w - 180.0).clamp(110.0, 220.0);
                        egui::ComboBox::from_id_salt(("orch_team_pick", chat_id))
                            .width(combo_w)
                            .selected_text(egui::RichText::new(selected_name).size(11.5))
                            .show_ui(ui, |ui| {
                                for (tid, tname) in &active_teams {
                                    if ui
                                        .selectable_label(
                                            tid == &team_id,
                                            egui::RichText::new(tname).size(11.5),
                                        )
                                        .clicked()
                                    {
                                        self.orch.armed.insert(chat_id.to_string(), tid.clone());
                                    }
                                }
                            });
                    }
                });

                if let Some(team_id) = self.orch.armed.get(chat_id).cloned() {
                    let cwd = self
                        .active_cwd(chat_id)
                        .or_else(|| self.current_working_directory())
                        .unwrap_or_default();
                    let limits = self
                        .orch
                        .teams
                        .get(&team_id)
                        .map(|t| t.limits.clone())
                        .unwrap_or_default();
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "{} · {} {} {} · {} ≤ {}",
                                cwd.display(),
                                lang.t("máx.", "max"),
                                limits.max_tasks,
                                lang.t("tarefas", "tasks"),
                                lang.t("nível", "depth"),
                                limits.max_depth
                            ))
                            .size(11.0)
                            .color(crate::ui::style::TEXT_MUTED),
                        )
                        .wrap(),
                    );
                    let draft = self
                        .orch
                        .draft_objective
                        .entry(chat_id.to_string())
                        .or_default();
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        use super::LaunchSourceKind;
                        for (kind, label) in [
                            (LaunchSourceKind::Objective, lang.t("Objetivo", "Objective")),
                            (LaunchSourceKind::Issue, "Issue #"),
                            (LaunchSourceKind::PullRequest, "PR #"),
                        ] {
                            if ui.selectable_label(draft.kind == kind, label).clicked() {
                                draft.kind = kind;
                            }
                        }
                        if draft.kind != LaunchSourceKind::Objective {
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.number)
                                    .desired_width(60.0)
                                    .hint_text("123"),
                            );
                        }
                    });
                    // O compositor é a única entrada: a próxima mensagem enviada
                    // vira o objetivo (ou o resumo da issue/PR) da equipe.
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(lang.t(
                                "Escreva o objetivo no campo de mensagem e envie para iniciar a equipe.",
                                "Write the objective in the message box and send it to start the team.",
                            ))
                            .size(11.0)
                            .color(crate::ui::style::TEXT_SECONDARY),
                        )
                        .wrap(),
                    );
                    let waiting = if matches!(
                        &self.orch.deferred,
                        Some(super::Deferred::Start { chat_id: id, .. }) if id == chat_id
                    ) {
                        Some(lang.t(
                            "Verificando as contas dos agentes...",
                            "Checking the agents' accounts...",
                        ))
                    } else if self
                        .orch
                        .source_fetch
                        .as_ref()
                        .is_some_and(|f| f.chat_id == chat_id)
                    {
                        Some(lang.t(
                            "Lendo a issue/PR no GitHub...",
                            "Reading the issue/PR from GitHub...",
                        ))
                    } else {
                        None
                    };
                    if let Some(text) = waiting {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                egui::RichText::new(text)
                                    .size(11.0)
                                    .color(crate::ui::style::TEXT_SECONDARY),
                            );
                        });
                    }
                    if let Some(err) = self.orch.errors.get(chat_id).or(self.orch.teams_warning.as_ref()) {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(err)
                                    .size(11.0)
                                    .color(crate::ui::style::RED),
                            )
                            .wrap(),
                        );
                    }
                }
            });
        ui.add_space(6.0);
    }

    /// Desenha o painel lateral de Orquestração para a conversa em foco.
    pub(in crate::app) fn orchestration_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let (provider, chat_id) = self
            .selected()
            .map(|(p, id)| (*p, id.clone()))
            .unwrap_or_else(|| (self.config.last_provider, "nova".to_string()));
        let cwd = self.current_working_directory().unwrap_or_default();
        // Painel aberto: as contas começam a ser lidas antes de alguém iniciar.
        let providers = self.orchestration_providers(provider);
        self.orch.accounts.request_all(providers, &cwd, ui.ctx());
        let view = self.orch.view_or_idle(&chat_id, provider, cwd.clone());
        let teams = self.orch.teams.teams.clone();
        let mut state = self
            .orch
            .ui_state
            .get(&chat_id)
            .cloned()
            .unwrap_or_default();
        let mut pending = Vec::new();

        panel_with_body(
            ui,
            &view,
            &teams,
            &mut state,
            &mut pending,
            lang,
            |ui, tab| {
                self.orchestration_panel_body(ui, tab, &chat_id, provider, &cwd, &teams, lang);
            },
        );

        self.orch.ui_state.insert(chat_id, state);
        self.orch.pending.extend(pending);
    }

    #[allow(clippy::too_many_arguments)]
    fn orchestration_panel_body(
        &mut self,
        ui: &mut egui::Ui,
        tab: OrchTab,
        chat_id: &str,
        provider: Provider,
        cwd: &std::path::Path,
        teams: &[crate::orchestration::teams::TeamTemplate],
        lang: crate::i18n::Language,
    ) {
        // Complementos interativos ligados ao TeamRegistry, MemoryStore e MetricsLedger reais,
        // renderizados dentro da mesma ScrollArea vertical do painel.
        match tab {
            OrchTab::Teams => {
                let default_id = self.orch.teams.default_for(cwd).map(|t| t.id.clone());
                let catalog = self.build_provider_model_catalog(ui.ctx(), chat_id, provider, lang);
                let mut actions = Vec::new();
                teams_editor(
                    ui,
                    teams,
                    default_id.as_deref(),
                    &catalog,
                    &mut self.orch.team_editor,
                    &mut actions,
                    lang,
                );
                if !actions.is_empty() {
                    let available: Vec<AgentInfo> =
                        Provider::chat_providers(self.opencode_executable.is_some())
                            .iter()
                            .map(|&p| AgentInfo {
                                provider: p,
                                model: self.model_for_provider(p),
                            })
                            .collect();
                    apply_team_actions(
                        &mut self.orch.teams,
                        self.orch.teams_path.as_deref(),
                        &mut self.orch.team_editor,
                        actions,
                        provider,
                        &available,
                        cwd,
                        lang,
                    );
                }
            }
            OrchTab::Memory => {
                self.memory_tab_section(ui, cwd, lang);
            }
            OrchTab::Delivery => {
                // Reconciliação explícita de tarefas/entregas incertas em execução reaberta.
                let recovery_info = self.orch.live.get(chat_id).and_then(|run| {
                    if !run.driver.orchestrator().paused() {
                        return None;
                    }
                    let uncertain = run.driver.orchestrator().uncertain_tasks();
                    let has_delivery = run.driver.orchestrator().uncertain_delivery().is_some();
                    if uncertain.is_empty() && !has_delivery {
                        return None;
                    }
                    Some((uncertain, has_delivery))
                });
                if let Some((uncertain, has_delivery)) = recovery_info {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.t(
                            "Reconciliação antes de retomar (escolha o que repetir):",
                            "Reconciliation before resuming (choose what to retry):",
                        ))
                        .size(11.5)
                        .strong()
                        .color(crate::ui::style::AMBER),
                    );
                    let choices = self
                        .orch
                        .recovery_choices
                        .entry(chat_id.to_string())
                        .or_default();
                    for tid in uncertain {
                        let mut retry = choices.retry_tasks.contains(&tid);
                        if ui
                            .checkbox(
                                &mut retry,
                                format!(
                                    "{} {tid}",
                                    lang.t("Repetir tarefa incerta", "Retry uncertain task")
                                ),
                            )
                            .changed()
                        {
                            if retry {
                                choices.retry_tasks.insert(tid);
                            } else {
                                choices.retry_tasks.remove(&tid);
                            }
                        }
                    }
                    if has_delivery {
                        ui.checkbox(
                            &mut choices.redeliver,
                            lang.t(
                                "Reenviar entrega incerta à raiz (desmarcado = dispensar)",
                                "Redeliver uncertain delivery to root (unchecked = dismiss)",
                            ),
                        );
                    }
                    if ui
                        .button(lang.t("Confirmar retomada", "Confirm resume"))
                        .clicked()
                    {
                        self.confirm_recovery_resume(chat_id);
                    }
                }

                // Lista de execuções `.sqlite` salvas em disco para reabertura após reiniciar o Prumo.
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(
                            lang.t("Execuções salvas (.sqlite)", "Saved runs (.sqlite)"),
                        )
                        .size(11.5)
                        .strong(),
                    );
                    if ui.small_button(lang.t("Atualizar", "Refresh")).clicked() {
                        self.orch.saved_runs = crate::orchestration::store::list_saved_runs();
                    }
                });
                let mut reopen_path = None;
                for info in self.orch.saved_runs.iter().take(6) {
                    let open = self
                        .orch
                        .live
                        .values()
                        .any(|run| run.db_path.as_deref() == Some(info.path.as_path()));
                    ui.horizontal_wrapped(|ui| {
                        let button = ui
                            .add_enabled(
                                !open,
                                egui::Button::new(lang.t("Reabrir", "Reopen")).small(),
                            )
                            .on_disabled_hover_text(
                                lang.t(
                                    "Esta execução já está aberta.",
                                    "This run is already open.",
                                ),
                            );
                        if button.clicked() {
                            reopen_path = Some(info.path.clone());
                        }
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(saved_run_label(info, lang))
                                    .size(11.0)
                                    .color(crate::ui::style::TEXT_MUTED),
                            )
                            .truncate(),
                        )
                        .on_hover_text(info.path.display().to_string());
                    });
                }
                if let Some(path) = reopen_path {
                    let ctx = ui.ctx().clone();
                    let selected = self.selected().map(|(_, id)| id.clone());
                    self.reopen_saved_run(selected, &path, &ctx);
                }

                self.delivery_metrics_section(ui, chat_id, cwd, lang);
                if let Some(run) = self.orch.live.get(chat_id)
                    && !run.driver.routing_log().is_empty()
                {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.t("Decisões de roteamento", "Routing decisions"))
                            .size(11.5)
                            .strong(),
                    );
                    for entry in run.driver.routing_log().iter().rev().take(6) {
                        ui.label(
                            egui::RichText::new(entry)
                                .size(11.0)
                                .color(crate::ui::style::TEXT_MUTED),
                        );
                    }
                }
                self.delivery_workspace_section(ui, chat_id, lang);
            }
            _ => {}
        }

        // Conversa da tarefa aberta ao lado (OpenTaskChat) com transcrição viva e envio de orientação.
        // Só nas abas da execução: em Equipes, Memória e Entrega ela ficava colada no rodapé.
        if let Some((ref run_id, task_id)) = self.orch.inspecting_task.clone()
            && run_id == chat_id
            && matches!(tab, OrchTab::Tree | OrchTab::Board | OrchTab::Approvals)
        {
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {task_id}",
                        lang.t("Conversa da tarefa", "Task conversation")
                    ))
                    .size(12.0)
                    .strong()
                    .color(crate::ui::style::PRUMO),
                );
                if ui.small_button(lang.t("Fechar", "Close")).clicked() {
                    self.orch.inspecting_task = None;
                }
            });
            if let Some(run) = self.orch.live.get(run_id)
                && let Some((prov, task_cwd, lines, running)) = run.driver.task_transcript(task_id)
            {
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} · {}",
                        prov.label(),
                        task_cwd.display(),
                        if running {
                            lang.t("em andamento", "running")
                        } else {
                            lang.t("livre", "idle")
                        }
                    ))
                    .size(11.0)
                    .color(crate::ui::style::TEXT_MUTED),
                );
                egui::ScrollArea::vertical()
                    .id_salt(("orch_task_chat", run_id, task_id.0))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(
                                egui::RichText::new(lang.t(
                                    "Sem mensagens nesta sessão ainda.",
                                    "No messages in this session yet.",
                                ))
                                .size(11.0)
                                .color(crate::ui::style::TEXT_MUTED),
                            );
                        } else {
                            for line in lines {
                                ui.label(egui::RichText::new(line).size(11.5));
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.orch.guidance_draft)
                            .desired_width((ui.available_width() - 120.0).max(100.0))
                            .hint_text(lang.t("Enviar orientação...", "Send guidance...")),
                    );
                    if ui.small_button(lang.t("Enviar", "Send")).clicked()
                        && let Some(run_mut) = self.orch.live.get_mut(run_id)
                    {
                        // O rascunho só some quando a orientação entrou na fila.
                        match run_mut
                            .driver
                            .send_task_guidance(task_id, &self.orch.guidance_draft)
                        {
                            Ok(()) => self.orch.guidance_draft.clear(),
                            Err(e) => {
                                self.orch.errors.insert(chat_id.to_string(), e);
                            }
                        }
                    }
                });
            } else {
                ui.label(
                    egui::RichText::new(lang.t(
                        "Sessão da tarefa encerrada ou sem transcrição ativa.",
                        "Task session closed or without active transcript.",
                    ))
                    .size(11.0)
                    .color(crate::ui::style::TEXT_MUTED),
                );
            }
        }
    }

    fn build_provider_model_catalog(
        &mut self,
        ctx: &egui::Context,
        chat_id: &str,
        root_provider: Provider,
        lang: crate::i18n::Language,
    ) -> ProviderModelCatalog {
        use crate::chat::backend::SelectOption;
        use crate::ui::model_picker::{
            agy_default_models, claude_default_models, default_efforts, oc_models,
        };

        let mut catalog = ProviderModelCatalog {
            root_provider: Some(root_provider),
            ..Default::default()
        };

        let claude_live = self
            .chats
            .values()
            .find(|c| c.provider == Provider::Claude && !c.available_models().is_empty())
            .map(|c| c.available_models())
            .unwrap_or_default();
        catalog.models.insert(
            Provider::Claude,
            if claude_live.is_empty() {
                claude_default_models(lang)
            } else {
                claude_live
            },
        );
        catalog
            .efforts
            .insert(Provider::Claude, default_efforts(lang, Provider::Claude));

        let agy_live = self
            .chats
            .values()
            .find(|c| c.provider == Provider::Antigravity && !c.available_models().is_empty())
            .map(|c| c.available_models())
            .unwrap_or_default();
        catalog.models.insert(
            Provider::Antigravity,
            if agy_live.is_empty() {
                agy_default_models(lang)
            } else {
                agy_live
            },
        );
        catalog.efforts.insert(
            Provider::Antigravity,
            default_efforts(lang, Provider::Antigravity),
        );

        let codex_opts = crate::chat::codex::model_options(&self.codex_models);
        for opt in &codex_opts {
            if let Some(id) = &opt.value {
                let effs = crate::chat::codex::effort_options(&self.codex_models, Some(id));
                if !effs.is_empty() {
                    catalog
                        .model_efforts
                        .insert((Provider::Codex, id.clone()), effs);
                }
            }
        }
        catalog.models.insert(Provider::Codex, codex_opts);

        if self.opencode_executable.is_some() {
            let (oc_cat, _) = self.opencode_catalog(ctx, chat_id);
            let oc_opts = oc_models(oc_cat.as_deref(), &[]);
            if let Some(cat) = oc_cat.as_deref() {
                for (id, model) in &cat.models {
                    if !model.variants.is_empty() {
                        let effs = model
                            .variants
                            .iter()
                            .map(|v| SelectOption {
                                value: Some(v.clone()),
                                label: v.clone(),
                            })
                            .collect();
                        catalog
                            .model_efforts
                            .insert((Provider::Opencode, id.clone()), effs);
                    }
                }
            }
            catalog.models.insert(Provider::Opencode, oc_opts);
        }

        catalog
    }
}

/// Rótulo de uma execução salva: data, equipe e pasta do projeto (ou o início do id).
fn saved_run_label(
    info: &crate::orchestration::store::SavedRunInfo,
    lang: crate::i18n::Language,
) -> String {
    let when = chrono::DateTime::from_timestamp(info.modified_secs as i64, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d/%m %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    match (&info.team_name, &info.project) {
        (Some(team), Some(project)) => {
            let folder = project
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| project.display().to_string());
            format!("{when} · {team} · {folder}")
        }
        _ => format!(
            "{when} · {} {}",
            lang.t("execução", "run"),
            &info.id[..info.id.len().min(8)]
        ),
    }
}
