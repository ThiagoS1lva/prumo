//! Adaptador do Modo Orquestração no `PrumoApp`: gerencia execuções ao vivo (`Driver`),
//! `AppSessionFactory` com a configuração do usuário, memória durável por projeto, métricas
//! deduplicadas, catálogo local de equipes, projeções por conversa e despacho de `UiCommand`.

mod accounts;
mod commands;
mod delivery;
mod delivery_jobs;
#[cfg(test)]
mod lifecycle_tests;
mod memory_metrics;
mod panels;
mod rekey;
mod reopen;
mod review;
mod run;
mod source_fetch;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::chat::session::ChatSession;
use crate::config::Config;
use crate::model::Provider;
use crate::orchestration::domain::TaskId;
use crate::orchestration::driver::{AccountStatus, Driver, SessionFactory};
use crate::orchestration::links::LinkIndex;
use crate::orchestration::memory::MemoryStore;
use crate::orchestration::metrics::MetricsLedger;
use crate::orchestration::projection::{OrchestrationView, RunStatus, UiCommand};
use crate::orchestration::store::{self, SavedRunInfo};
use crate::orchestration::teams::{FrozenTeam, TeamRegistry};
use crate::ui::orchestration::OrchUiState;
use crate::ui::orchestration_teams::TeamEditorState;

/// Milissegundos desde a época Unix (validade da memória e carimbo das métricas).
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Modo de permissão dos subagentes (executores e revisão): Acesso total, sem pedir aprovação.
/// O Codex da revisão troca para o modo só leitura (`REVIEW_MODE`) depois de aberto.
pub(crate) const FULL_ACCESS: &str = "bypassPermissions";

/// Fábrica de sessões reais ligada à configuração do Prumo (modelos, esforços, contas e binários).
pub(crate) struct AppSessionFactory {
    config: Config,
    opencode_binary: Option<PathBuf>,
    accounts: accounts::AccountCache,
}

impl AppSessionFactory {
    pub fn new(
        config: Config,
        opencode_binary: Option<PathBuf>,
        accounts: accounts::AccountCache,
    ) -> Self {
        Self {
            config,
            opencode_binary,
            accounts,
        }
    }
}

impl SessionFactory for AppSessionFactory {
    /// Nunca sobe processo: Claude e Codex vêm do cache lido em segundo plano.
    fn account(&self, provider: Provider, _cwd: &Path) -> anyhow::Result<String> {
        match provider {
            Provider::Claude | Provider::Codex => match self.accounts.status(provider) {
                AccountStatus::Known(account) => Ok(account),
                AccountStatus::Pending => {
                    anyhow::bail!("conta de {} ainda em verificação", provider.label())
                }
                AccountStatus::Unavailable(reason) => anyhow::bail!("{reason}"),
            },
            Provider::Antigravity => Ok(self
                .config
                .agy_default_account
                .clone()
                .unwrap_or_else(|| "padrao".into())),
            Provider::Opencode => Ok("local".into()),
        }
    }

    fn account_status(&self, provider: Provider, cwd: &Path) -> AccountStatus {
        match provider {
            Provider::Claude | Provider::Codex => self.accounts.status(provider),
            _ => match self.account(provider, cwd) {
                Ok(account) => AccountStatus::Known(account),
                Err(e) => AccountStatus::Unavailable(format!("{e:#}")),
            },
        }
    }

    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
        self.open_with_overrides(provider, cwd, None, None)
    }

    fn open_with_overrides(
        &mut self,
        provider: Provider,
        cwd: &Path,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> anyhow::Result<ChatSession> {
        let id = uuid::Uuid::new_v4().to_string();
        let dir = cwd.to_path_buf();
        let ov_model = model.map(str::to_string);
        let ov_effort = effort.map(str::to_string);
        match provider {
            Provider::Claude => Ok(ChatSession::new_claude(
                id,
                dir,
                true,
                Vec::new(),
                ov_model.or_else(|| self.config.model.clone()),
                ov_effort.or_else(|| self.config.effort.clone()),
                FULL_ACCESS.into(),
            )),
            Provider::Codex => Ok(ChatSession::new_codex(
                id,
                dir,
                true,
                Vec::new(),
                ov_model.or_else(|| self.config.codex_model.clone()),
                ov_effort.or_else(|| self.config.codex_effort.clone()),
                FULL_ACCESS.into(),
                self.config.codex_binary.clone(),
            )),
            Provider::Antigravity => Ok(ChatSession::new_antigravity(
                id,
                dir,
                true,
                Vec::new(),
                ov_model.or_else(|| self.config.agy_model.clone()),
                ov_effort.or_else(|| self.config.agy_effort.clone()),
                FULL_ACCESS.into(),
                self.config.agy_default_account.clone(),
            )),
            Provider::Opencode => {
                let binary = self
                    .opencode_binary
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("OpenCode não encontrado"))?;
                let mut cfg = self.config.clone();
                if let Some(m) = ov_model {
                    cfg.opencode_model = Some(m);
                }
                if let Some(e) = ov_effort {
                    cfg.opencode_effort = Some(e);
                }
                Ok(crate::chat::opencode::session(
                    binary,
                    &cfg,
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
    /// Identidade da execução nos vínculos da sidebar (`ChildLink::run`).
    pub run_tag: String,
}

/// Identidade estável de uma execução: o nome do banco, ou um id novo quando roda em memória.
pub(crate) fn run_tag(db_path: Option<&Path>) -> String {
    db_path
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

/// Tipo de origem escolhido no lançador antes de iniciar a orquestração.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LaunchSourceKind {
    #[default]
    Objective,
    Issue,
    PullRequest,
}

/// Rascunho de entrada no lançador acima do compositor.
#[derive(Debug, Clone, Default)]
pub(crate) struct LaunchDraft {
    pub kind: LaunchSourceKind,
    pub number: String,
}

/// Escolhas explícitas do usuário para reconciliar tarefas/entregas incertas antes de retomar.
#[derive(Debug, Clone, Default)]
pub(crate) struct RecoveryChoices {
    pub retry_tasks: BTreeSet<TaskId>,
    pub redeliver: bool,
}

pub(crate) struct OrchController {
    pub teams: TeamRegistry,
    pub teams_path: Option<PathBuf>,
    pub team_editor: TeamEditorState,
    pub links: LinkIndex,
    pub links_path: Option<PathBuf>,
    /// Conversas coordenadoras cujo dropdown de subagentes está aberto na sidebar.
    pub expanded_groups: HashSet<String>,
    pub saved_runs: Vec<SavedRunInfo>,
    pub recovery_choices: HashMap<String, RecoveryChoices>,
    pub delivery: HashMap<String, delivery::DeliveryState>,
    pub views: HashMap<String, OrchestrationView>,
    pub live: HashMap<String, LiveRun>,
    pub ui_state: HashMap<String, OrchUiState>,
    /// Conversas armadas no compositor: `chat_id -> team_id`.
    pub armed: HashMap<String, String>,
    /// Rascunho da origem (objetivo, issue ou PR) por conversa quando armado.
    pub draft_objective: HashMap<String, LaunchDraft>,
    pub pending: Vec<UiCommand>,
    pub memory: Option<MemoryStore>,
    pub memory_ui: memory_metrics::MemoryUiState,
    pub metrics: MetricsLedger,
    /// `metrics.jsonl`: o histórico das medições sobrevive ao fechar o app.
    pub metrics_path: Option<PathBuf>,
    /// Conversa de tarefa aberta para inspeção/orientação no painel lateral.
    pub inspecting_task: Option<(String, TaskId)>,
    pub guidance_draft: String,
    pub errors: HashMap<String, String>,
    pub teams_warning: Option<String>,
    /// Contas dos agentes lidas em segundo plano.
    pub accounts: accounts::AccountCache,
    /// Início ou reabertura esperando as contas ficarem conhecidas.
    pub deferred: Option<Deferred>,
    /// Histórico da raiz de uma execução reaberta sem a conversa carregada (vira o chat).
    pub root_history: Option<crate::transcript::Transcript>,
    /// Mensagens do usuário que entraram na fila da conversa raiz ocupada: o núcleo só é
    /// avisado quando o turno delas começa de fato.
    /// Leitura de Issue/PR pelo `gh` em andamento e as já lidas, por conversa.
    pub source_fetch: Option<source_fetch::SourceFetch>,
    pub fetched_sources: HashMap<String, crate::orchestration::github_flow::RunSource>,
    pub queued_root_messages: HashMap<String, std::collections::VecDeque<String>>,
}

/// Ação que espera a leitura das contas para não bloquear a interface.
#[derive(Debug, Clone)]
pub(crate) enum Deferred {
    Start {
        chat_id: String,
        team_id: String,
        objective: String,
    },
    Reopen {
        selected: Option<String>,
        path: PathBuf,
    },
}

impl Default for OrchController {
    fn default() -> Self {
        let orch_dir = crate::config::data_dir().map(|d| d.join("orchestration"));
        let teams_path = orch_dir.as_ref().map(|d| d.join("teams.json"));
        let teams = teams_path
            .as_deref()
            .map(TeamRegistry::load_or_default)
            .unwrap_or_else(TeamRegistry::with_defaults);
        let teams_warning = teams.load_warning.clone();
        let links_path = orch_dir.as_ref().map(|d| d.join("links.json"));
        let links = links_path
            .as_deref()
            .map(LinkIndex::load_or_empty)
            .unwrap_or_default();
        let metrics_path = orch_dir.as_ref().map(|d| d.join("metrics.jsonl"));
        let metrics = metrics_path
            .as_deref()
            .map(MetricsLedger::load)
            .unwrap_or_default();
        let memory = orch_dir
            .map(|d| d.join("memory.sqlite"))
            .and_then(|p| MemoryStore::open(&p).ok());
        Self {
            teams,
            teams_path,
            team_editor: TeamEditorState::default(),
            links,
            links_path,
            expanded_groups: HashSet::new(),
            saved_runs: store::list_saved_runs(),
            recovery_choices: HashMap::new(),
            delivery: HashMap::new(),
            views: HashMap::new(),
            live: HashMap::new(),
            ui_state: HashMap::new(),
            armed: HashMap::new(),
            draft_objective: HashMap::new(),
            pending: Vec::new(),
            memory,
            memory_ui: memory_metrics::MemoryUiState::default(),
            metrics,
            metrics_path,
            inspecting_task: None,
            guidance_draft: String::new(),
            errors: HashMap::new(),
            teams_warning,
            accounts: accounts::AccountCache::default(),
            deferred: None,
            root_history: None,
            queued_root_messages: HashMap::new(),
            source_fetch: None,
            fetched_sources: HashMap::new(),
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
            let mut view = v.clone();
            if view.storage_error.is_none() {
                view.storage_error = self.errors.get(chat_id).cloned();
            }
            return view;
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
            status: RunStatus::Idle,
            tasks: Vec::new(),
            approvals: Vec::new(),
            storage_error: self
                .errors
                .get(chat_id)
                .or(self.teams_warning.as_ref())
                .cloned(),
            recovery_summary: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::domain::{AttemptId, SessionKey, TaskId, TaskState};
    use crate::orchestration::projection::{BoardColumn, TaskView};

    #[test]
    fn conversa_sem_execucao_fica_ociosa_e_barra_cabe_os_cinco_botoes() {
        let ctrl = OrchController::default();
        let view = ctrl.view_or_idle("sem-execucao", Provider::Claude, PathBuf::from("."));
        assert_eq!(view.status, RunStatus::Idle, "não é uma execução pausada");
        let width = crate::ui::rail::toolbar_width;
        assert_eq!(width(4), 118.0, "largura antiga com quatro botões");
        assert_eq!(width(crate::ui::rail::toolbar_buttons(true)), 148.0);
    }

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
