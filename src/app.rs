//! Estado do app e o loop de desenho. Os painéis ficam em `ui/`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use eframe::egui;

use crate::config::Config;
use crate::model::{CostEvent, Provider, ProviderUsage, Thread};
use crate::projects::{self, ProjectView, Suggestion};
use crate::sources::SourceError;
use crate::worker::{Update, Workers};

#[derive(Default)]
pub struct UsageState {
    pub loading: bool,
    pub result: Option<Result<ProviderUsage, SourceError>>,
    pub at: Option<DateTime<Utc>>,
}

/// Ações disparadas pela UI e aplicadas depois do desenho, para não brigar com o borrow do estado.
pub enum Action {
    ToggleCollapse(usize),
    RemoveProject(usize),
    MoveProject(usize, isize),
    ResetProjectOrder,
    IgnoreSuggestion(PathBuf),
    RestoreSuggestions,
    AddProject(PathBuf),
    PickProjectFolder,
    ToggleShowMore(PathBuf),
    ToggleShowArchived(PathBuf),
    TogglePin(String),
    ToggleArchive(String),
    Select(Provider, String),
    OpenFolder(PathBuf),
    Resume(Thread),
    RefreshUsage,
    ToggleNotifications,
    ToggleShowThinking,
    SetRefreshMinutes(u64),
    OpenSettings,
    CloseSettings,
    TestNotification,
    ApplyUpdate,
}

pub struct PrumoApp {
    pub config: Config,
    workers: Workers,
    pub threads: Vec<Thread>,
    pub claude_costs: Vec<CostEvent>,
    pub antigravity_error: Option<SourceError>,
    pub threads_loaded: bool,
    pub views: Vec<ProjectView>,
    pub suggestions: Vec<Suggestion>,
    pub usage: HashMap<Provider, UsageState>,
    pub selected: Option<(Provider, String)>,
    pub show_more: HashSet<PathBuf>,
    pub show_archived: HashSet<PathBuf>,
    /// Texto da busca na sidebar.
    pub search: String,
    pub status: Option<String>,
    pub actions: Vec<Action>,
    /// Versão nova já baixada, esperando o usuário reiniciar.
    pub update_ready: Option<(String, Box<velopack::UpdateInfo>)>,
    /// Transcrição da conversa do Claude selecionada.
    pub transcript: Option<crate::transcript::Transcript>,
    pub markdown: egui_commonmark::CommonMarkCache,
    pub settings_open: bool,
    ignored_dirs: Vec<PathBuf>,
    alerts: crate::alerts::AlertTracker,
    toast_app_id: String,
}

impl PrumoApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        crate::ui::style::apply(&cc.egui_ctx);

        let config = Config::load();
        let probe_dir = crate::config::probe_dir();
        let ignored_dirs = vec![probe_dir.clone(), std::env::temp_dir()];
        let workers = Workers::start(cc.egui_ctx.clone(), config.refresh_minutes, probe_dir);
        Self {
            config,
            workers,
            threads: Vec::new(),
            claude_costs: Vec::new(),
            antigravity_error: None,
            threads_loaded: false,
            views: Vec::new(),
            suggestions: Vec::new(),
            usage: HashMap::new(),
            selected: None,
            show_more: HashSet::new(),
            show_archived: HashSet::new(),
            search: String::new(),
            status: None,
            actions: Vec::new(),
            update_ready: None,
            transcript: None,
            markdown: Default::default(),
            settings_open: false,
            ignored_dirs,
            alerts: Default::default(),
            toast_app_id: crate::updater::toast_app_id(),
        }
    }

    pub fn selected_thread(&self) -> Option<&Thread> {
        let (provider, id) = self.selected.as_ref()?;
        self.threads
            .iter()
            .find(|t| t.provider == *provider && &t.id == id)
    }

    fn drain_updates(&mut self) {
        let mut regroup = false;
        while let Ok(update) = self.workers.updates.try_recv() {
            match update {
                Update::Threads {
                    claude,
                    claude_costs,
                    antigravity,
                } => {
                    self.threads = claude;
                    self.claude_costs = claude_costs;
                    match antigravity {
                        Ok(list) => {
                            self.threads.extend(list);
                            self.antigravity_error = None;
                        }
                        Err(e) => self.antigravity_error = Some(e),
                    }
                    self.threads_loaded = true;
                    regroup = true;
                }
                Update::AppUpdateReady { version, info } => {
                    self.update_ready = Some((version, info));
                }
                Update::UsageStarted(provider) => {
                    self.usage.entry(provider).or_default().loading = true;
                }
                Update::Usage {
                    provider,
                    result,
                    at,
                } => {
                    if let Ok(usage) = &result {
                        // O rastreador observa sempre (para não acumular avisos velhos), mas só
                        // notifica com a opção ligada.
                        for alert in self.alerts.observe(provider, usage, at) {
                            if self.config.notifications {
                                crate::alerts::show(&self.toast_app_id, alert);
                            }
                        }
                    }
                    let state = self.usage.entry(provider).or_default();
                    state.loading = false;
                    state.result = Some(result);
                    state.at = Some(at);
                }
            }
        }
        if regroup {
            self.regroup();
        }
    }

    fn regroup(&mut self) {
        self.views = projects::group(
            &self.config.projects,
            &self.threads,
            self.config.manual_project_order,
        );
        let ignored: Vec<PathBuf> = self
            .ignored_dirs
            .iter()
            .chain(&self.config.ignored_suggestions)
            .cloned()
            .collect();
        self.suggestions =
            projects::suggestions(&self.config.projects, &self.threads, &ignored, |p| {
                p.is_dir()
            });
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.status = Some(format!("Não foi possível salvar a configuração: {e}"));
        }
        self.regroup();
    }

    fn apply_actions(&mut self) {
        for action in std::mem::take(&mut self.actions) {
            match action {
                Action::ToggleCollapse(i) => {
                    if let Some(p) = self.config.projects.get_mut(i) {
                        p.collapsed = !p.collapsed;
                        self.save_config();
                    }
                }
                Action::RemoveProject(i) => {
                    if i < self.config.projects.len() {
                        self.config.projects.remove(i);
                        self.save_config();
                    }
                }
                Action::MoveProject(index, delta) => {
                    let order: Vec<usize> = self.views.iter().map(|v| v.config_index).collect();
                    self.config.move_project(&order, index, delta);
                    self.save_config();
                }
                Action::ResetProjectOrder => {
                    self.config.manual_project_order = false;
                    self.save_config();
                }
                Action::IgnoreSuggestion(path) => {
                    self.config.ignored_suggestions.push(path);
                    self.save_config();
                }
                Action::RestoreSuggestions => {
                    self.config.ignored_suggestions.clear();
                    self.save_config();
                }
                Action::AddProject(path) => {
                    if self.config.add_project(&path) {
                        self.save_config();
                    }
                }
                Action::PickProjectFolder => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Adicionar projeto")
                        .pick_folder()
                        && self.config.add_project(&path)
                    {
                        self.save_config();
                    }
                }
                Action::ToggleShowMore(path) => {
                    if !self.show_more.remove(&path) {
                        self.show_more.insert(path);
                    }
                }
                Action::ToggleShowArchived(path) => {
                    if !self.show_archived.remove(&path) {
                        self.show_archived.insert(path);
                    }
                }
                Action::TogglePin(key) => {
                    Config::toggle(&mut self.config.pinned, &key);
                    self.save_config();
                }
                Action::ToggleArchive(key) => {
                    Config::toggle(&mut self.config.archived, &key);
                    self.save_config();
                }
                Action::Select(provider, id) => self.selected = Some((provider, id)),
                Action::OpenFolder(path) => {
                    self.status = crate::terminal::open_folder(&path).err();
                }
                Action::Resume(thread) => {
                    self.status = crate::terminal::resume(&thread).err();
                }
                Action::RefreshUsage => self.workers.refresh_usage(),
                Action::ToggleNotifications => {
                    self.config.notifications = !self.config.notifications;
                    self.save_config();
                }
                Action::ToggleShowThinking => {
                    self.config.show_thinking = !self.config.show_thinking;
                    self.save_config();
                }
                Action::SetRefreshMinutes(m) => {
                    self.config.refresh_minutes = m;
                    self.workers.set_usage_interval(m);
                    self.save_config();
                }
                Action::OpenSettings => self.settings_open = true,
                Action::CloseSettings => self.settings_open = false,
                Action::TestNotification => crate::alerts::show(
                    &self.toast_app_id,
                    crate::alerts::Alert {
                        title: "Prumo · aviso de teste".into(),
                        body: "Assim aparecem os avisos de ritmo e de cota no fim.".into(),
                    },
                ),
                Action::ApplyUpdate => {
                    if let Some((_, info)) = &self.update_ready {
                        // Em caso de sucesso o processo termina aqui e o Velopack reabre o app.
                        self.status = crate::updater::apply_and_restart(info).err();
                    }
                }
            }
        }
    }
}

impl eframe::App for PrumoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_updates();

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(300.0)
            .size_range(220.0..=520.0)
            .frame(crate::ui::style::sidebar_frame(ui.ctx()))
            .show(ui, |ui| self.sidebar(ui));

        if self.settings_open {
            self.settings(ui.ctx());
        }

        egui::CentralPanel::default().show(ui, |ui| match self.selected_thread().cloned() {
            Some(thread) if thread.provider == Provider::Claude => {
                if self.transcript.as_ref().is_none_or(|t| t.id != thread.id) {
                    self.transcript = Some(crate::transcript::Transcript::new(&thread));
                }
                self.conversation(ui, &thread);
            }
            _ => self.detail(ui),
        });

        self.apply_actions();
        // Os tempos relativos ("26m", "reseta em 2d 17h") andam sozinhos.
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }
}
