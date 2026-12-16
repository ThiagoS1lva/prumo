//! A reserva acompanha o checkout até o chat fechar e o artefato estar em disco.
use super::*;
use eframe::egui;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub writers: u8,
    pub cleanup: bool,
    pub keep_failed: bool,
    pub retain_candidates: u8,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            writers: 3,
            cleanup: true,
            keep_failed: true,
            retain_candidates: 0,
        }
    }
}

#[derive(Default)]
struct Bank {
    busy: [usize; 2],
    idle: [Vec<PathBuf>; 2],
    saving: usize,
    last_idle: Option<std::time::Instant>,
    errors: Vec<String>,
}

#[derive(Default)]
pub(super) struct Shared {
    bank: Mutex<Bank>,
    cleanup: bool,
    base: std::sync::OnceLock<(BaseSnapshot, PathBuf)>,
}
impl Shared {
    fn clean(&self, force: bool) {
        if !self.cleanup {
            return;
        }
        let Some((base, dir)) = self.base.get() else {
            return;
        };
        let mut bank = self.bank.lock().unwrap();
        if !force
            && (bank.busy != [0, 0]
                || bank
                    .last_idle
                    .is_none_or(|last| last.elapsed() < std::time::Duration::from_secs(30)))
        {
            return;
        }
        bank.last_idle = None;
        let idle = std::mem::take(&mut bank.idle);
        if idle.iter().all(Vec::is_empty) {
            return;
        }
        let (base, dir) = (base.clone(), dir.clone());
        let _ = std::thread::Builder::new()
            .name("pool-limpeza".into())
            .spawn(move || {
                for path in idle.into_iter().flatten() {
                    let _ = remove_idle(&base, &dir, &path);
                }
            });
    }
}

fn remove_idle(base: &BaseSnapshot, dir: &Path, path: &Path) -> Result<()> {
    check_owner(base, dir, path)?;
    pristine(base, path)?;
    let _guard = workspace::GIT_COMMON_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("lock Git"))?;
    workspace::git_on_worktree(
        &base.repo_root,
        path,
        &["worktree", "remove", &path.to_string_lossy()],
    )?;
    Ok(())
}
impl Drop for Shared {
    fn drop(&mut self) {
        self.clean(true);
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::orchestration) struct Pool {
    id: String,
    pub options: Options,
    #[serde(skip)]
    shared: Arc<Shared>,
    #[serde(skip)]
    pub active: HashMap<SessionKey, Lease>,
}
impl Default for Pool {
    fn default() -> Self {
        Self::new(Options::default())
    }
}
impl Pool {
    pub fn new(options: Options) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            options,
            shared: Arc::new(Shared {
                cleanup: options.cleanup,
                bank: Default::default(),
                base: Default::default(),
            }),
            active: HashMap::new(),
        }
    }
    pub fn restore(raw: &str) -> Result<Self> {
        let mut pool: Self = serde_json::from_str(raw)?;
        pool.id = uuid::Uuid::parse_str(&pool.id)?.to_string();
        pool.shared = Arc::new(Shared {
            cleanup: pool.options.cleanup,
            bank: Default::default(),
            base: Default::default(),
        });
        Ok(pool)
    }
    /// Recupera só vagas já devolvidas. Pastas de turnos interrompidos permanecem intactas.
    pub fn recover_idle(&self, base: &BaseSnapshot) {
        let dir = self.dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        self.shared.base.get_or_init(|| (base.clone(), dir.clone()));
        let mut bank = self.shared.bank.lock().unwrap();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(label) = name.to_str().and_then(|s| s.strip_prefix("idle-")) else {
                continue;
            };
            let Some((kind, n)) = label.split_once("-s") else {
                continue;
            };
            if !matches!(kind, "0" | "1")
                || n.parse::<u64>().is_err()
                || !entry.path().join(".git").is_file()
            {
                continue;
            }
            let idx = usize::from(kind == "1");
            if bank.idle[idx].len() < self.limit(idx == 1) {
                bank.idle[idx].push(entry.path());
                bank.last_idle = Some(std::time::Instant::now());
            }
        }
    }
    pub fn clean_idle(&self) {
        self.shared.clean(false)
    }
    pub fn dir(&self) -> PathBuf {
        crate::config::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("orchestration")
            .join("pools")
            .join(&self.id)
    }
    pub fn artifact(&self, s: SessionKey) -> PathBuf {
        self.dir().join(format!("{}.bin", s.0))
    }
    pub fn limit(&self, writer: bool) -> usize {
        if writer {
            self.options.writers.clamp(1, 16) as usize
        } else {
            1
        }
    }
    pub fn reserve(&self, writer: bool, ctx: &egui::Context) -> Option<Lease> {
        let kind = usize::from(writer);
        let mut bank = self.shared.bank.lock().unwrap();
        if bank.busy[kind] >= self.limit(writer) {
            return None;
        }
        bank.busy[kind] += 1;
        Some(Lease {
            kind,
            shared: self.shared.clone(),
            idle: bank.idle[kind].pop(),
            saving: false,
            ctx: ctx.clone(),
        })
    }
    pub fn status(&self) -> (usize, usize, usize, Option<String>) {
        let bank = self.shared.bank.lock().unwrap();
        (
            bank.busy[1] + bank.idle[1].len(),
            bank.busy[0] + bank.idle[0].len(),
            bank.saving,
            bank.errors.last().cloned(),
        )
    }
    pub fn finish(
        &mut self,
        base: BaseSnapshot,
        path: PathBuf,
        task: TaskId,
        session: SessionKey,
        scope: Vec<String>,
        failed: bool,
    ) {
        let Some(mut lease) = self.active.remove(&session) else {
            return;
        };
        lease.saving = true;
        lease.shared.bank.lock().unwrap().saving += 1;
        let dir = self.dir();
        let artifact = self.artifact(session);
        let keep_failed = self.options.keep_failed;
        let shared = self.shared.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("pool-preservar".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    save(&base, &path, task, session, &scope, &artifact)?;
                    let idle = recycle(&base, &dir, &path, &artifact)?;
                    lease.idle = Some(idle);
                    if failed && !keep_failed && decode(&artifact, &base)?.1.changes.is_empty() {
                        fs::remove_file(&artifact)?;
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    lease
                        .shared
                        .bank
                        .lock()
                        .unwrap()
                        .errors
                        .push(format!("{session} · {} · {e:#}", dir.display()));
                }
                drop(lease);
            })
        {
            shared.bank.lock().unwrap().errors.push(e.to_string());
        }
    }
}

pub(in crate::orchestration) struct Lease {
    kind: usize,
    shared: Arc<Shared>,
    idle: Option<PathBuf>,
    saving: bool,
    ctx: egui::Context,
}
impl Lease {
    pub fn prepare(
        &mut self,
        base: &BaseSnapshot,
        dir: &Path,
        session: SessionKey,
    ) -> Result<PathBuf> {
        self.shared
            .base
            .get_or_init(|| (base.clone(), dir.to_path_buf()));
        let idle = self.idle.take().filter(|old| old.exists());
        let path = checkout(base, dir, idle, session)?;
        self.idle = Some(path.clone());
        Ok(path)
    }
    pub fn attach(&mut self) {
        self.idle = None;
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut bank = self.shared.bank.lock().unwrap();
        bank.busy[self.kind] -= 1;
        if self.saving {
            bank.saving -= 1;
        }
        if let Some(path) = self.idle.take() {
            bank.idle[self.kind].push(path);
            bank.last_idle = Some(std::time::Instant::now());
            self.ctx
                .request_repaint_after(std::time::Duration::from_secs(31));
        }
        drop(bank);
        self.ctx.request_repaint();
    }
}
