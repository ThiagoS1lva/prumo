//! Acompanhar apenas o banco e o WAL. O próprio leitor pode alterar o arquivo -shm.
use crate::model::{Thread, UsageEvent};
use crate::sources::{SourceError, opencode_bin, opencode_sessions, opencode_usage};
use crossbeam_channel::Sender;
use notify::Watcher;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// Ler o gasto de todas as mensagens leva ~0,5 s num banco grande: no máximo uma vez por minuto,
/// e só depois de o banco mudar.
const EVENTS_EVERY: Duration = Duration::from_secs(60);

type Snapshot = Result<Vec<Thread>, SourceError>;

#[derive(Default)]
pub(super) struct Index {
    binary: Option<PathBuf>,
    watcher: Option<notify::RecommendedWatcher>,
    dirty: Arc<AtomicBool>,
    cached: Option<(Instant, Snapshot)>,
    fallback: bool,
    events: Option<(Instant, Vec<UsageEvent>)>,
    events_stale: bool,
}

impl Index {
    pub(super) fn configure(&mut self, binary: Option<PathBuf>) {
        self.binary = binary;
        self.cached = None;
        self.events = None;
    }

    /// Eventos de uso do modal de tokens (uma linha por mensagem, sem duplicar esquemas).
    pub(super) fn usage_events(&mut self) -> Vec<UsageEvent> {
        if opencode_bin::find(self.binary.as_deref()).is_none() {
            self.events = None;
            return Vec::new();
        }
        let due = match &self.events {
            None => true,
            Some((at, _)) => self.events_stale && at.elapsed() >= EVENTS_EVERY,
        };
        if due {
            let events = opencode_sessions::db_path()
                .filter(|p| p.is_file())
                .and_then(|p| opencode_usage::read_events(&p).ok());
            // Falha temporária (banco travado): mantém a leitura anterior.
            if let Some(events) = events.or_else(|| self.events.take().map(|(_, e)| e)) {
                self.events = Some((Instant::now(), events));
            }
            self.events_stale = false;
        }
        self.events
            .as_ref()
            .map(|(_, e)| e.clone())
            .unwrap_or_default()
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
        self.events_stale = true;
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
