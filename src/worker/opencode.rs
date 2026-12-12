//! Acompanhar apenas o banco e o WAL. O próprio leitor pode alterar o arquivo -shm.
use crate::model::Thread;
use crate::sources::{SourceError, opencode_bin, opencode_sessions};
use crossbeam_channel::Sender;
use notify::Watcher;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

type Snapshot = Result<Vec<Thread>, SourceError>;

#[derive(Default)]
pub(super) struct Index {
    binary: Option<PathBuf>,
    watcher: Option<notify::RecommendedWatcher>,
    dirty: Arc<AtomicBool>,
    cached: Option<(Instant, Snapshot)>,
    fallback: bool,
}

impl Index {
    pub(super) fn configure(&mut self, binary: Option<PathBuf>) {
        self.binary = binary;
        self.cached = None;
    }

    pub(super) fn scan(&mut self, tx: &Sender<notify::Result<notify::Event>>) -> Snapshot {
        let dirty = self.dirty.swap(false, Ordering::Relaxed);
        if (!dirty || self.fallback)
            && let Some((time, rows)) = &self.cached
            && time.elapsed() < super::SESSIONS_POLL
        {
            return rows.clone();
        }
        self.fallback = false;
        let result = self.refresh(tx);
        self.cached = Some((Instant::now(), result.clone()));
        result
    }

    fn refresh(&mut self, tx: &Sender<notify::Result<notify::Event>>) -> Snapshot {
        let Some(path) = opencode_sessions::db_path() else {
            return Ok(Vec::new());
        };
        if !path.is_file() || opencode_bin::find(self.binary.as_deref()).is_none() {
            self.watcher = None;
            return Ok(Vec::new());
        }
        if self.watcher.is_none()
            && let Some(parent) = path.parent()
        {
            let dirty = self.dirty.clone();
            let tx = tx.clone();
            if let Ok(mut watcher) =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    if let Ok(e) = &event
                        && !e.kind.is_access()
                        && e.paths.iter().any(|p| {
                            matches!(
                                p.file_name().and_then(|n| n.to_str()),
                                Some("opencode.db" | "opencode.db-wal")
                            )
                        })
                        && !dirty.swap(true, Ordering::Relaxed)
                    {
                        let _ = tx.send(event);
                    }
                })
                && watcher
                    .watch(parent, notify::RecursiveMode::NonRecursive)
                    .is_ok()
            {
                self.watcher = Some(watcher);
            }
        }
        match opencode_sessions::read_db(&path) {
            Ok(list) => Ok(list),
            Err(e) if opencode_sessions::incompatible(&e) => {
                self.fallback = true;
                crate::chat::opencode::list_all(self.binary.as_deref())
                    .and_then(|rows| opencode_sessions::from_acp(&path, rows))
                    .map_err(|_| SourceError::new(e.to_string()))
            }
            Err(e) => Err(SourceError::new(e.to_string())),
        }
    }
}
