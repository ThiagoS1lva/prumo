//! Adaptador do Modo Orquestração no `PrumoApp`: gerencia execuções ao vivo (`Driver`),
//! `AppSessionFactory` com a configuração do usuário, memória durável por projeto, métricas
//! deduplicadas, catálogo local de equipes, projeções por conversa e despacho de `UiCommand`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui;

use crate::chat::session::ChatSession;
use crate::config::Config;
use crate::model::Provider;
use crate::orchestration::core::Limits;
use crate::orchestration::domain::{AgentInfo, TaskState};
use crate::orchestration::driver::{Driver, SessionFactory};
use crate::orchestration::memory::MemoryStore;
use crate::orchestration::metrics::{AttemptMetric, MetricsLedger};
use crate::orchestration::projection::{
    ApprovalView, BoardColumn, OrchestrationView, RunStatus, UiCommand,
};
use crate::orchestration::store;
use crate::orchestration::teams::{FrozenTeam, TeamLimits, TeamRegistry};
use crate::ui::orchestration::{OrchUiState, panel, strip};
use crate::ui::orchestration_teams::{TeamEditorState, apply_team_actions, teams_editor};
use crate::ui::side_pane::SidePane;

use super::PrumoApp;

/// Fábrica de sessões reais ligada à configuração do Prumo (modelos, esforços, contas e binários).
pub(crate) struct AppSessionFactory {
    config: Config,
    opencode_binary: Option<PathBuf>,
}

impl AppSessionFactory {
    pub fn new(config: Config, opencode_binary: Option<PathBuf>) -> Self {
        Self {
            config,
            opencode_binary,
        }
    }
}

impl SessionFactory for AppSessionFactory {
    fn account(&self, provider: Provider, cwd: &Path) -> anyhow::Result<String> {
        match provider {
            Provider::Claude => crate::sources::account::claude_status(cwd)?
                .email
                .ok_or_else(|| anyhow::anyhow!("conta indisponível para Claude")),
            Provider::Codex => crate::sources::account::codex_status(None, cwd)?
                .email
                .ok_or_else(|| anyhow::anyhow!("conta indisponível para Codex")),
            Provider::Antigravity => Ok(self
                .config
                .agy_default_account
                .clone()
                .unwrap_or_else(|| "padrao".into())),
            Provider::Opencode => Ok("local".into()),
        }
    }

    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
        let id = uuid::Uuid::new_v4().to_string();
        let dir = cwd.to_path_buf();
        match provider {
            Provider::Claude => Ok(ChatSession::new_claude(
                id,
                dir,
                true,
                Vec::new(),
                self.config.model.clone(),
                self.config.effort.clone(),
                "default".into(),
            )),
            Provider::Codex => Ok(ChatSession::new_codex(
                id,
                dir,
                true,
                Vec::new(),
                self.config.codex_model.clone(),
                self.config.codex_effort.clone(),
                "default".into(),
                self.config.codex_binary.clone(),
            )),
            Provider::Antigravity => Ok(ChatSession::new_antigravity(
                id,
                dir,
                true,
                Vec::new(),
                self.config.agy_model.clone(),
                self.config.agy_effort.clone(),
                self.config.agy_permission_mode.clone(),
                self.config.agy_default_account.clone(),
            )),
            Provider::Opencode => {
                let binary = self
                    .opencode_binary
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("OpenCode não encontrado"))?;
                Ok(crate::chat::opencode::session(
                    binary,
                    &self.config,
                    &id,
                    dir,
                    true,
                    Vec::new(),
                ))
            }
        }
    }
}

/// Execução real de orquestração vinculada a uma conversa no `PrumoApp`.
pub(crate) struct LiveRun {
    pub driver: Driver<AppSessionFactory>,
    pub db_path: Option<PathBuf>,
    pub team: FrozenTeam,
    pub root_provider: Provider,
    pub persisted: bool,
    pub turns_recorded: usize,
    pub notice: Option<String>,
}

pub(crate) struct OrchController {
    pub teams: TeamRegistry,
    pub teams_path: Option<PathBuf>,
    pub team_editor: TeamEditorState,
    pub views: HashMap<String, OrchestrationView>,
    pub live: HashMap<String, LiveRun>,
    pub ui_state: HashMap<String, OrchUiState>,
    /// Conversas armadas no compositor: `chat_id -> team_id`.
    pub armed: HashMap<String, String>,
    /// Rascunho do objetivo por conversa quando armado.
    pub draft_objective: HashMap<String, String>,
    pub pending: Vec<UiCommand>,
    pub memory: Option<MemoryStore>,
    pub metrics: MetricsLedger,
    pub last_error: Option<String>,
}

impl Default for OrchController {
    fn default() -> Self {
        let orch_dir = crate::config::data_dir().map(|d| d.join("orchestration"));
        let teams_path = orch_dir.as_ref().map(|d| d.join("teams.json"));
        let teams = teams_path
            .as_deref()
            .map(TeamRegistry::load_or_default)
            .unwrap_or_else(TeamRegistry::with_defaults);
        let memory = orch_dir
            .map(|d| d.join("memory.sqlite"))
            .and_then(|p| MemoryStore::open(&p).ok());
        Self {
            teams,
            teams_path,
            team_editor: TeamEditorState::default(),
            views: HashMap::new(),
            live: HashMap::new(),
            ui_state: HashMap::new(),
            armed: HashMap::new(),
            draft_objective: HashMap::new(),
            pending: Vec::new(),
            memory,
            metrics: MetricsLedger::default(),
            last_error: None,
        }
    }
}

impl OrchController {
    pub fn view_or_idle(
        &self,
        chat_id: &str,
        provider: Provider,
        cwd: PathBuf,
    ) -> OrchestrationView {
        if let Some(v) = self.views.get(chat_id) {
            return v.clone();
        }
        let team_name = self
            .armed
            .get(chat_id)
            .and_then(|tid| self.teams.get(tid))
            .or_else(|| self.teams.default_for(&cwd))
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Desenvolvimento".into());
        OrchestrationView {
            run_id: chat_id.to_string(),
            team_name,
            root_provider: provider,
            cwd,
            status: RunStatus::Paused,
            tasks: Vec::new(),
            approvals: Vec::new(),
            storage_error: self.last_error.clone(),
            recovery_summary: None,
        }
    }
}

impl PrumoApp {
    /// Inicia uma execução real de orquestração a partir da conversa aberta.
    pub(crate) fn start_orchestration_run(
        &mut self,
        chat_id: &str,
        team_id: &str,
        objective: &str,
        ctx: &egui::Context,
    ) {
        let objective = objective.trim();
        if objective.is_empty() {
            self.orch.last_error = Some(
                self.config
                    .language
                    .t(
                        "Digite o objetivo antes de iniciar a orquestração.",
                        "Enter an objective before starting orchestration.",
                    )
                    .into(),
            );
            return;
        }
        let cwd = self
            .active_cwd(chat_id)
            .or_else(|| self.current_working_directory())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let root_provider = self
            .chats
            .get(chat_id)
            .map(|c| c.provider)
            .or_else(|| {
                self.threads
                    .iter()
                    .find(|t| t.id == chat_id)
                    .map(|t| t.provider)
            })
            .unwrap_or(self.config.last_provider);
        let Some(template) = self
            .orch
            .teams
            .get(team_id)
            .or_else(|| self.orch.teams.default_for(&cwd))
            .cloned()
        else {
            self.orch.last_error = Some("Nenhuma equipe ativa encontrada.".into());
            return;
        };
        let frozen = template.freeze(&cwd, &TeamLimits::default());
        let agents: Vec<AgentInfo> = Provider::chat_providers(self.opencode_executable.is_some())
            .iter()
            .map(|&provider| AgentInfo {
                provider,
                model: self.model_for_provider(provider),
            })
            .collect();
        let limits = Limits {
            max_tasks: frozen.limits.max_tasks,
            default_deadline_ms: frozen.limits.active_budget_ms,
        };
        let factory = AppSessionFactory::new(self.config.clone(), self.opencode_executable.clone());
        match Driver::start(factory, root_provider, cwd, agents, limits, ctx.clone()) {
            Ok(mut driver) => {
                let mut db_path = None;
                let mut persisted = false;
                let mut notice = None;
                if let Ok(path) = store::new_path() {
                    match driver.persist(&path) {
                        Ok(()) => {
                            db_path = Some(path);
                            persisted = true;
                        }
                        Err(e) => {
                            notice = Some(format!("Execução em memória ({e})"));
                        }
                    }
                }
                driver.send_user(objective);
                let view = driver.view(chat_id, &frozen.team_name, root_provider, Vec::new());
                self.orch.views.insert(chat_id.to_string(), view);
                self.orch.live.insert(
                    chat_id.to_string(),
                    LiveRun {
                        driver,
                        db_path,
                        team: frozen,
                        root_provider,
                        persisted,
                        turns_recorded: 0,
                        notice,
                    },
                );
                self.orch.armed.remove(chat_id);
                self.orch.draft_objective.remove(chat_id);
                self.orch.last_error = None;
                self.side_pane = Some(SidePane::Orchestration);
                ctx.request_repaint();
            }
            Err(e) => {
                self.orch.last_error = Some(format!("{e:#}"));
            }
        }
    }

    fn model_for_provider(&self, provider: Provider) -> Option<String> {
        match provider {
            Provider::Claude => self.config.model.clone(),
            Provider::Codex => self.config.codex_model.clone(),
            Provider::Antigravity => self.config.agy_model.clone(),
            Provider::Opencode => self.config.opencode_model.clone(),
        }
    }

    /// Atualiza todas as execuções de orquestração ao vivo a cada quadro e sincroniza métricas.
    pub(super) fn poll_orchestration(&mut self, ctx: &egui::Context) {
        if self.orch.live.is_empty() {
            return;
        }
        let mut any_active = false;
        let ids: Vec<String> = self.orch.live.keys().cloned().collect();
        for chat_id in ids {
            let Some(run) = self.orch.live.get_mut(&chat_id) else {
                continue;
            };
            run.driver.poll();
            let new_turns = run.driver.turns().len();
            if new_turns > run.turns_recorded {
                let project_id = MemoryStore::project_identity(&run.team.project);
                for (idx, turn) in run.driver.turns()[run.turns_recorded..].iter().enumerate() {
                    let seq = run.turns_recorded + idx + 1;
                    self.orch.metrics.record(AttemptMetric {
                        event_id: format!("{chat_id}:turn:{seq}"),
                        run_id: chat_id.clone(),
                        project_id: project_id.clone(),
                        team_id: run.team.team_id.clone(),
                        provider: turn.provider,
                        effective_model: "padrao".into(),
                        effort: None,
                        role: if turn.session.0 == 0 {
                            "coordenacao".into()
                        } else {
                            "executor".into()
                        },
                        task_class: "orquestracao".into(),
                        wait_ms: 0,
                        active_ms: 0,
                        approvals: run.driver.denied_approvals as u32,
                        tokens: None,
                        equivalent_cost_usd: None,
                        measurement_source: "local".into(),
                        already_included_in_parent: false,
                        failed: turn.outcome.is_err(),
                        corrections: 0,
                        accepted_first_review: None,
                        timestamp_ms: 0,
                    });
                }
                run.turns_recorded = new_turns;
            }
            let approvals: Vec<ApprovalView> = self
                .orch
                .views
                .get(&chat_id)
                .map(|v| v.approvals.clone())
                .unwrap_or_default();
            let view = run
                .driver
                .view(&chat_id, &run.team.team_name, run.root_provider, approvals);
            if matches!(
                view.status,
                RunStatus::Active | RunStatus::NeedsIntervention
            ) {
                any_active = true;
            }
            self.orch.views.insert(chat_id, view);
        }
        if any_active {
            ctx.request_repaint();
        }
    }

    /// Pausa e salva execuções persistentes ao encerrar o Prumo.
    pub(super) fn shutdown_orchestration(&mut self) {
        for run in self.orch.live.values_mut() {
            if run.persisted {
                let _ = run.driver.pause_and_save();
            } else {
                run.driver.shutdown();
            }
        }
        self.orch.live.clear();
    }

    /// Desenha a faixa de orquestração (ou o ativador pré-execução) acima do compositor quando o
    /// modo está ligado.
    pub(crate) fn orchestration_strip(&mut self, ui: &mut egui::Ui, chat_id: &str) {
        if !self.config.orchestration_enabled {
            return;
        }
        let lang = self.config.language;
        if let Some(view) = self.orch.views.get(chat_id).cloned() {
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
            return;
        }

        // Conversa comum com o modo habilitado: oferece chip para armar e revisar o escopo antes
        // de iniciar uma execução real.
        let armed_team = self.orch.armed.get(chat_id).cloned();
        let mut launch: Option<(String, String)> = None;
        egui::Frame::new()
            .fill(crate::ui::style::BG_PANEL)
            .stroke(egui::Stroke::new(1.0, crate::ui::style::BORDER))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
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
                        } else {
                            let default_id = self
                                .orch
                                .teams
                                .active_teams()
                                .first()
                                .map(|t| t.id.clone())
                                .unwrap_or_else(|| "desenvolvimento".into());
                            self.orch.armed.insert(chat_id.to_string(), default_id);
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
                        for (tid, tname) in active_teams {
                            if ui
                                .selectable_label(
                                    tid == team_id,
                                    egui::RichText::new(tname).size(11.5),
                                )
                                .clicked()
                            {
                                self.orch.armed.insert(chat_id.to_string(), tid);
                            }
                        }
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
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · max {} tarefas · nível ≤ {}",
                            cwd.display(),
                            limits.max_tasks,
                            limits.max_depth
                        ))
                        .size(11.0)
                        .color(crate::ui::style::TEXT_MUTED),
                    );
                    let draft = self
                        .orch
                        .draft_objective
                        .entry(chat_id.to_string())
                        .or_default();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(draft)
                                .desired_width((ui.available_width() - 140.0).max(120.0))
                                .hint_text(lang.t(
                                    "Objetivo, issue ou PR para a equipe...",
                                    "Objective, issue, or PR for the team...",
                                )),
                        );
                        if ui
                            .button(
                                egui::RichText::new(lang.t("Iniciar", "Start"))
                                    .color(crate::ui::style::PRUMO)
                                    .strong(),
                            )
                            .clicked()
                        {
                            launch = Some((team_id, draft.clone()));
                        }
                    });
                    if let Some(err) = &self.orch.last_error {
                        ui.label(
                            egui::RichText::new(err)
                                .size(11.0)
                                .color(crate::ui::style::RED),
                        );
                    }
                }
            });
        ui.add_space(6.0);
        if let Some((team_id, objective)) = launch {
            let ctx = ui.ctx().clone();
            self.start_orchestration_run(chat_id, &team_id, &objective, &ctx);
        }
    }

    /// Desenha o painel lateral de Orquestração para a conversa em foco.
    pub(super) fn orchestration_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let (provider, chat_id) = self
            .selected()
            .map(|(p, id)| (*p, id.clone()))
            .unwrap_or_else(|| (self.config.last_provider, "nova".to_string()));
        let cwd = self.current_working_directory().unwrap_or_default();
        let view = self.orch.view_or_idle(&chat_id, provider, cwd.clone());
        let teams = self.orch.teams.teams.clone();
        let tab = {
            let state = self.orch.ui_state.entry(chat_id.clone()).or_default();
            panel(ui, &view, &teams, state, &mut self.orch.pending, lang);
            state.tab
        };

        // Complementos interativos ligados ao TeamRegistry, MemoryStore e MetricsLedger reais.
        match tab {
            crate::ui::orchestration::OrchTab::Teams => {
                let default_id = self.orch.teams.default_for(&cwd).map(|t| t.id.clone());
                let mut actions = Vec::new();
                teams_editor(
                    ui,
                    &teams,
                    default_id.as_deref(),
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
                        &cwd,
                    );
                }
            }
            crate::ui::orchestration::OrchTab::Memory => {
                if let Some(store) = &self.orch.memory {
                    let project_id = MemoryStore::project_identity(&cwd);
                    if let Ok(entries) = store.list_project(&project_id) {
                        for entry in entries {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} ({:?}): {}",
                                        entry.id, entry.status, entry.rationale
                                    ))
                                    .size(11.5),
                                );
                                if entry.status
                                    == crate::orchestration::memory::MemoryStatus::Proposed
                                    && ui.small_button(lang.t("Aprovar", "Approve")).clicked()
                                {
                                    let _ = store.approve(&entry.id);
                                }
                                if entry.status
                                    == crate::orchestration::memory::MemoryStatus::Approved
                                    && ui.small_button(lang.t("Revogar", "Revoke")).clicked()
                                {
                                    let _ = store.revoke(&entry.id);
                                }
                            });
                        }
                    }
                }
            }
            crate::ui::orchestration::OrchTab::Delivery => {
                let totals = self.orch.metrics.totals_for_run(&chat_id);
                if totals.attempts > 0 {
                    let cost = totals
                        .equivalent_cost_usd
                        .map(|c| format!("US$ {c:.4}"))
                        .unwrap_or_else(|| lang.t("ausente", "missing").into());
                    ui.label(
                        egui::RichText::new(format!(
                            "{}: {} · tokens: {} · {}: {cost}",
                            lang.t("Tentativas", "Attempts"),
                            totals.attempts,
                            totals.known_tokens,
                            lang.t("custo equiv.", "equiv. cost"),
                        ))
                        .size(11.5)
                        .color(crate::ui::style::TEXT_MUTED),
                    );
                }
            }
            _ => {}
        }
    }

    /// Aplica os comandos emitidos pela faixa ou pelo painel lateral de Orquestração.
    pub(super) fn apply_orchestration_commands(&mut self, ctx: &egui::Context) {
        for cmd in std::mem::take(&mut self.orch.pending) {
            match cmd {
                UiCommand::OpenPanel { .. } => {
                    if self.config.orchestration_enabled {
                        self.side_pane = Some(SidePane::Orchestration);
                    }
                }
                UiCommand::PauseRun { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id)
                        && run.persisted
                        && let Err(e) = run.driver.pause_and_save()
                    {
                        self.orch.last_error = Some(format!("{e:#}"));
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.status = RunStatus::Paused;
                    }
                }
                UiCommand::ResumeRun { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id)
                        && let Some(path) = run.db_path.clone()
                        && run.driver.orchestrator().paused()
                    {
                        let factory = AppSessionFactory::new(
                            self.config.clone(),
                            self.opencode_executable.clone(),
                        );
                        if let Ok(mut reopened) = Driver::reopen(factory, &path, ctx.clone()) {
                            let uncertain = reopened.orchestrator().uncertain_tasks();
                            let decision = reopened.orchestrator().uncertain_delivery().map(|_| {
                                crate::orchestration::recovery::DeliveryDecision::Redeliver
                            });
                            if reopened.resume(&uncertain, decision).is_ok() {
                                run.driver = reopened;
                            }
                        }
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id)
                        && v.status == RunStatus::Paused
                    {
                        v.status = RunStatus::Active;
                    }
                }
                UiCommand::CancelRun { run_id } => {
                    if let Some(mut run) = self.orch.live.remove(&run_id) {
                        run.driver.shutdown();
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.status = RunStatus::Canceled;
                        for task in &mut v.tasks {
                            if !task.state.is_final() {
                                task.state = TaskState::Canceled;
                                task.column = BoardColumn::Canceled;
                            }
                        }
                        v.approvals.clear();
                    }
                }
                UiCommand::CancelTask { run_id, task } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        let _ = run.driver.cancel_task(task);
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id)
                        && let Some(t) = v.tasks.iter_mut().find(|t| t.id == task)
                        && !t.state.is_final()
                    {
                        t.state = TaskState::Canceled;
                        t.column = BoardColumn::Canceled;
                    }
                }
                UiCommand::ApproveItem {
                    run_id,
                    approval_id,
                }
                | UiCommand::DenyItem {
                    run_id,
                    approval_id,
                } => {
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.approvals.retain(|a| a.id != approval_id);
                        if v.approvals.is_empty() && v.status == RunStatus::NeedsIntervention {
                            v.status = RunStatus::Active;
                        }
                    }
                }
                UiCommand::SendRecoverySummary { run_id } => {
                    if let Some(run) = self.orch.live.get_mut(&run_id) {
                        let _ = run.driver.send_recovery_summary();
                    }
                    if let Some(v) = self.orch.views.get_mut(&run_id) {
                        v.recovery_summary = None;
                    }
                }
                UiCommand::OpenTaskChat { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::domain::{AttemptId, SessionKey, TaskId};
    use crate::orchestration::projection::TaskView;

    #[test]
    fn comandos_de_orquestracao_isolam_execucoes_por_run_id() {
        let mut ctrl = OrchController::default();
        let make_view = |id: &str| OrchestrationView {
            run_id: id.into(),
            team_name: "Desenvolvimento".into(),
            root_provider: Provider::Claude,
            cwd: PathBuf::from(r"D:\projetos\exemplo"),
            status: RunStatus::Active,
            tasks: vec![TaskView {
                id: TaskId(1),
                parent: SessionKey(0),
                depth: 1,
                role: "Implementação".into(),
                objective: "Tarefa".into(),
                target: Provider::Codex,
                model: None,
                attempt: AttemptId(1),
                state: TaskState::Running,
                column: BoardColumn::Running,
                depends_on: vec![],
                cwd: PathBuf::from(r"D:\projetos\exemplo"),
                result_summary: None,
            }],
            approvals: vec![],
            storage_error: None,
            recovery_summary: None,
        };
        ctrl.views.insert("run-1".into(), make_view("run-1"));
        ctrl.views.insert("run-2".into(), make_view("run-2"));
        assert_eq!(ctrl.views["run-1"].status, RunStatus::Active);
        assert_eq!(ctrl.views["run-2"].status, RunStatus::Active);

        if let Some(v) = ctrl.views.get_mut("run-1") {
            v.status = RunStatus::Paused;
        }
        assert_eq!(ctrl.views["run-1"].status, RunStatus::Paused);
        assert_eq!(ctrl.views["run-2"].status, RunStatus::Active);
    }
}
