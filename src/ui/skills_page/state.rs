//! Estado assíncrono e operações em background da página de Skills.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, bounded, unbounded};
use eframe::egui;
use notify::{RecursiveMode, Watcher};

use crate::model::Provider;
use crate::sources::skills::crud::{
    create_skill, disable_skill, enable_skill, import_skill_dir, import_skill_from_git_url,
    remove_skill, update_markdown_file, update_skill_markdown,
};
use crate::sources::skills::discover::{ProviderSkillRoots, discover_all_skills};
use crate::sources::skills::{SkillEntry, SkillScope};
use crate::sources::skills_apply::{
    apply_copy, apply_update, load_history, save_history, snapshot_provider,
};
use crate::sources::skills_sync::{SkillSyncAction, plan_skill_sync, record_synced_state};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScopeFilter {
    #[default]
    All,
    Global,
    Project,
    Builtin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    Single(Provider),
    All,
}

#[derive(Debug, Clone)]
pub struct SkillEditorState {
    pub is_new: bool,
    pub folder: String,
    pub target: EditorTarget,
    pub content: String,
    /// Caminho direto do `.md` quando editando comando legado (`.claude/commands/*.md`).
    pub legacy_file: Option<PathBuf>,
}

pub(super) struct SkillsSnapshot {
    pub entries: Vec<SkillEntry>,
    pub sync_actions: Vec<SkillSyncAction>,
    pub sync_approved: bool,
    pub mutated: bool,
    pub message: Option<(bool, String)>,
}

#[derive(Default)]
pub struct SkillsUiState {
    pub entries: Vec<SkillEntry>,
    pub sync_actions: Vec<SkillSyncAction>,
    pub sync_approved: bool,
    pub provider_filter: Option<Provider>,
    pub scope_filter: ScopeFilter,
    pub search: String,
    pub git_url_input: String,
    pub show_git_import: bool,
    pub editor: Option<SkillEditorState>,
    pub confirm_remove: Option<(Provider, String, bool)>,
    pub busy: Option<String>,
    pub feedback: Option<(bool, String)>,
    loaded_cwd: Option<Option<PathBuf>>,
    rx: Option<Receiver<SkillsSnapshot>>,
    watch_rx: Option<Receiver<()>>,
}

impl SkillsUiState {
    /// Carrega a lista de skills na primeira abertura ou quando o projeto ativo muda,
    /// iniciando o watcher `notify` nas pastas globais de skills.
    pub fn ensure_loaded(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        if self.watch_rx.is_none() {
            self.watch_rx = Some(spawn_skills_watcher(ctx.clone()));
        }
        if self.rx.is_some() {
            return;
        }
        if let Some(wrx) = &self.watch_rx {
            let mut changed = false;
            while wrx.try_recv().is_ok() {
                changed = true;
            }
            if changed {
                self.spawn_refresh(cwd, ctx);
                return;
            }
        }
        if self.loaded_cwd.as_ref() != Some(&cwd) {
            self.loaded_cwd = Some(cwd.clone());
            self.spawn_refresh(cwd, ctx);
        }
    }

    /// Consome o resultado de operações em background. Devolve `true` se houve mutação em disco.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let Ok(snap) = rx.try_recv() else {
            return false;
        };
        self.rx = None;
        self.busy = None;
        self.entries = snap.entries;
        self.sync_actions = snap.sync_actions;
        self.sync_approved = snap.sync_approved;
        if let Some(msg) = snap.message {
            self.feedback = Some(msg);
        }
        ctx.request_repaint();
        snap.mutated
    }

    pub fn spawn_refresh(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        self.spawn_job("Atualizando skills...", ctx, move || {
            Ok(build_snapshot(cwd.as_deref(), false, None))
        });
    }

    pub fn spawn_create(
        &mut self,
        folder: String,
        target: EditorTarget,
        content: String,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Criando skill...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            let targets: Vec<Provider> = match target {
                EditorTarget::Single(p) => vec![p],
                EditorTarget::All => vec![Provider::Claude, Provider::Antigravity, Provider::Codex],
            };
            for provider in targets {
                if let Some(dirs) = roots.global_skill_dirs(provider) {
                    create_skill(&dirs, &folder, &content, &[])?;
                }
            }
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((true, format!("Skill '{folder}' criada."))),
            ))
        });
    }

    pub fn spawn_update(
        &mut self,
        provider: Provider,
        folder: String,
        content: String,
        legacy_file: Option<PathBuf>,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Salvando skill...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            if let Some(dirs) = roots.global_skill_dirs(provider) {
                if let Some(file) = legacy_file {
                    update_markdown_file(&dirs.backup_root, &file, &content)?;
                } else {
                    update_skill_markdown(&dirs, &folder, &content)?;
                }
            }
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((true, format!("Skill '{folder}' salva com backup."))),
            ))
        });
    }

    pub fn spawn_import_git(
        &mut self,
        url: String,
        target: Provider,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Clonando repositório Git...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            if let Some(dirs) = roots.global_skill_dirs(target) {
                let dst = import_skill_from_git_url(&dirs, &url, None, None)?;
                let name = dst
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("skill")
                    .to_string();
                return Ok(build_snapshot(
                    cwd.as_deref(),
                    true,
                    Some((
                        true,
                        format!("Skill '{name}' importada do Git para {}.", target.label()),
                    )),
                ));
            }
            Ok(build_snapshot(cwd.as_deref(), false, None))
        });
    }

    pub fn spawn_toggle(
        &mut self,
        provider: Provider,
        folder: String,
        currently_enabled: bool,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Atualizando estado da skill...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            if let Some(dirs) = roots.global_skill_dirs(provider) {
                if currently_enabled {
                    disable_skill(&dirs, &folder)?;
                } else {
                    enable_skill(&dirs, &folder)?;
                }
            }
            let verb = if currently_enabled {
                "desativada"
            } else {
                "ativada"
            };
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((true, format!("Skill '{folder}' {verb}."))),
            ))
        });
    }

    pub fn spawn_remove(
        &mut self,
        provider: Provider,
        folder: String,
        enabled: bool,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Removendo skill...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            if let Some(dirs) = roots.global_skill_dirs(provider) {
                remove_skill(&dirs, &folder, enabled)?;
            }
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((true, format!("Skill '{folder}' removida (backup salvo)."))),
            ))
        });
    }

    pub fn spawn_copy(
        &mut self,
        folder: String,
        from: Provider,
        to: Provider,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Copiando skill...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            apply_copy(&roots, &folder, from, to)?;
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((
                    true,
                    format!("Skill '{folder}' copiada para {}.", to.label()),
                )),
            ))
        });
    }

    pub fn spawn_propagate_update(
        &mut self,
        folder: String,
        from: Provider,
        targets: Vec<Provider>,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Propagando atualização...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            for to in targets {
                apply_update(&roots, &folder, from, to)?;
            }
            record_all_and_save(&roots)?;
            Ok(build_snapshot(
                cwd.as_deref(),
                true,
                Some((
                    true,
                    format!("Skill '{folder}' atualizada nos outros providers."),
                )),
            ))
        });
    }

    pub fn spawn_approve_sync(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        self.spawn_job("Sincronizando skills...", ctx, move || {
            let roots = ProviderSkillRoots::from_system();
            let hist_path = roots.prumo_skills_dir.join("sync.json");
            let mut history = load_history(&hist_path).unwrap_or_default();
            let snaps = all_snapshots(&roots);
            let actions = plan_skill_sync(&snaps, &history);
            let mut copied = 0usize;
            for action in actions {
                if let SkillSyncAction::Copy {
                    folder, from, to, ..
                } = action
                    && apply_copy(&roots, &folder, from, to).is_ok()
                {
                    copied += 1;
                }
            }
            history.approved = true;
            let after_snaps = all_snapshots(&roots);
            record_synced_state(&mut history, &after_snaps);
            save_history(&hist_path, &history)?;
            Ok(build_snapshot(
                cwd.as_deref(),
                copied > 0,
                Some((
                    true,
                    format!("Sincronização concluída ({copied} cópia(s))."),
                )),
            ))
        });
    }

    pub fn spawn_import_folder(
        &mut self,
        target: Provider,
        cwd: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.spawn_job("Importando pasta de skill...", ctx, move || {
            let Some(folder_path) = rfd::FileDialog::new().pick_folder() else {
                return Ok(build_snapshot(cwd.as_deref(), false, None));
            };
            let roots = ProviderSkillRoots::from_system();
            if let Some(dirs) = roots.global_skill_dirs(target) {
                let dst = import_skill_dir(&dirs, &folder_path, None)?;
                let name = dst
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("skill")
                    .to_string();
                return Ok(build_snapshot(
                    cwd.as_deref(),
                    true,
                    Some((
                        true,
                        format!("Skill '{name}' importada para {}.", target.label()),
                    )),
                ));
            }
            Ok(build_snapshot(cwd.as_deref(), false, None))
        });
    }

    fn spawn_job<F>(&mut self, label: &str, ctx: &egui::Context, job: F)
    where
        F: FnOnce() -> anyhow::Result<SkillsSnapshot> + Send + 'static,
    {
        let (tx, rx) = bounded(1);
        self.rx = Some(rx);
        self.busy = Some(label.to_string());
        let ctx = ctx.clone();
        thread::spawn(move || {
            let snap = match job() {
                Ok(s) => s,
                Err(err) => SkillsSnapshot {
                    entries: Vec::new(),
                    sync_actions: Vec::new(),
                    sync_approved: false,
                    mutated: false,
                    message: Some((false, err.to_string())),
                },
            };
            let _ = tx.send(snap);
            ctx.request_repaint();
        });
    }
}

fn all_snapshots(
    roots: &ProviderSkillRoots,
) -> Vec<crate::sources::skills_sync::ProviderSkillsSnapshot> {
    [Provider::Claude, Provider::Antigravity, Provider::Codex]
        .into_iter()
        .map(|p| snapshot_provider(roots, p))
        .collect()
}

fn record_all_and_save(roots: &ProviderSkillRoots) -> anyhow::Result<()> {
    let hist_path = roots.prumo_skills_dir.join("sync.json");
    let mut history = load_history(&hist_path).unwrap_or_default();
    let snaps = all_snapshots(roots);
    record_synced_state(&mut history, &snaps);
    save_history(&hist_path, &history)
}

fn build_snapshot(
    cwd: Option<&std::path::Path>,
    mutated: bool,
    message: Option<(bool, String)>,
) -> SkillsSnapshot {
    let roots = ProviderSkillRoots::from_system();
    let entries = discover_all_skills(&roots, cwd);
    let hist_path = roots.prumo_skills_dir.join("sync.json");
    let history = load_history(&hist_path).unwrap_or_default();
    let snaps = all_snapshots(&roots);
    let sync_actions = plan_skill_sync(&snaps, &history);
    SkillsSnapshot {
        entries,
        sync_actions,
        sync_approved: history.approved,
        mutated,
        message,
    }
}

pub fn matches_scope(entry: &SkillEntry, filter: ScopeFilter) -> bool {
    match filter {
        ScopeFilter::All => true,
        ScopeFilter::Global => entry.scope == SkillScope::Global,
        ScopeFilter::Project => entry.scope == SkillScope::Project,
        ScopeFilter::Builtin => entry.scope == SkillScope::Builtin,
    }
}

/// Observa as pastas globais de skills dos três providers com `notify` (debounce de 1 s).
fn spawn_skills_watcher(ctx: egui::Context) -> Receiver<()> {
    let (out_tx, out_rx) = unbounded();
    let _ = thread::Builder::new()
        .name("skills-watcher".into())
        .spawn(move || {
            let roots = ProviderSkillRoots::from_system();
            let mut dirs = Vec::new();
            for p in [Provider::Claude, Provider::Antigravity, Provider::Codex] {
                if let Some(d) = roots.global_skill_dirs(p) {
                    dirs.push(d.active_root);
                }
            }
            if let Some(home) = &roots.home_dir {
                dirs.push(home.join(".agents").join("skills"));
            }

            let (fs_tx, fs_rx) = unbounded::<notify::Result<notify::Event>>();
            let Ok(mut watcher) = notify::recommended_watcher(move |ev| {
                let _ = fs_tx.send(ev);
            }) else {
                return;
            };
            for dir in &dirs {
                if dir.is_dir() {
                    let _ = watcher.watch(dir, RecursiveMode::Recursive);
                }
            }

            let debounce = Duration::from_secs(1);
            let mut pending_until: Option<Instant> = None;
            loop {
                let wait = pending_until
                    .map(|t| t.saturating_duration_since(Instant::now()))
                    .unwrap_or(Duration::from_secs(60));
                crossbeam_channel::select! {
                    recv(fs_rx) -> ev => {
                        if ev.is_err() {
                            return;
                        }
                        pending_until.get_or_insert_with(|| Instant::now() + debounce);
                    }
                    default(wait) => {
                        if pending_until.is_some_and(|t| Instant::now() >= t) {
                            pending_until = None;
                            if out_tx.send(()).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    }
                }
            }
        });
    out_rx
}
