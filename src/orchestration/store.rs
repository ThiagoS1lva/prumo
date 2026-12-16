//! Um banco por execução. A conexão mantém a trava exclusiva inclusive entre os lotes.
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::journal::{self, Journal, Record};
use crate::model::Provider;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

const SCHEMA_VERSION: i64 = 2;

/// Metadados leves de um arquivo `.sqlite` de execução salvo em disco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRunInfo {
    pub id: String,
    pub path: PathBuf,
    pub modified_secs: u64,
    /// Equipe e projeto gravados nos metadados (`None` em execuções antigas ou ilegíveis).
    pub team_name: Option<String>,
    pub project: Option<PathBuf>,
}

/// Quantas execuções salvas têm os metadados lidos (as mais recentes; a lista mostra poucas).
const DESCRIBED_RUNS: usize = 12;

/// Equipe e projeto de uma execução salva, lidos só para leitura.
fn describe(path: &Path) -> Option<(String, PathBuf)> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let raw: String = db
        .query_row("SELECT value FROM metadata WHERE key = 'team'", [], |r| {
            r.get(0)
        })
        .ok()?;
    let team: super::teams::FrozenTeam = serde_json::from_str(&raw).ok()?;
    Some((team.team_name, team.project))
}

pub fn new_path() -> Result<PathBuf> {
    let dir = crate::config::data_dir()
        .context("pasta de dados indisponível")?
        .join("orchestration");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("{}.sqlite", uuid::Uuid::new_v4())))
}

/// Lista execuções `.sqlite` salvas na pasta de dados do Prumo (mais recentes primeiro).
pub fn list_saved_runs() -> Vec<SavedRunInfo> {
    let Some(dir) = crate::config::data_dir().map(|d| d.join("orchestration")) else {
        return Vec::new();
    };
    list_saved_runs_in(&dir)
}

/// Lista execuções `.sqlite` em uma pasta específica, ignorando `memory.sqlite`.
pub fn list_saved_runs_in(dir: &Path) -> Vec<SavedRunInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("sqlite") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if stem.is_empty() || stem.eq_ignore_ascii_case("memory") {
            continue;
        }
        let modified_secs = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        out.push(SavedRunInfo {
            id: stem.to_string(),
            path,
            modified_secs,
            team_name: None,
            project: None,
        });
    }
    out.sort_by(|a, b| {
        b.modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| a.id.cmp(&b.id))
    });
    for info in out.iter_mut().take(DESCRIBED_RUNS) {
        if let Some((team, project)) = describe(&info.path) {
            info.team_name = Some(team);
            info.project = Some(project);
        }
    }
    out
}

pub(super) struct Store {
    pub(super) db: Connection,
    pub(super) saved: usize,
}

impl Store {
    fn connect(path: &Path, create: bool) -> Result<Connection> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        db.execute_batch("PRAGMA locking_mode=EXCLUSIVE; PRAGMA synchronous=FULL;")?;
        Ok(db)
    }

    pub(super) fn create(path: &Path, provider: Provider, journal: &Journal) -> Result<Self> {
        let mut db = Self::connect(path, true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version == 0
                && tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
                    .get::<_, i64>(0))?
                    == 0,
            "banco já inicializado"
        );
        tx.execute_batch(
            "CREATE TABLE execution(provider TEXT NOT NULL);
            CREATE TABLE events(seq INTEGER PRIMARY KEY, record TEXT NOT NULL);
            CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            PRAGMA user_version=2;",
        )?;
        tx.execute(
            "INSERT INTO execution VALUES (?)",
            [serde_json::to_string(&provider)?],
        )?;
        Self::insert(&tx, journal.records())?;
        tx.commit()?;
        Ok(Self {
            db,
            saved: journal.records().len(),
        })
    }

    pub(super) fn open(path: &Path) -> Result<(Self, Provider, Journal)> {
        let mut db = Self::connect(path, false)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .context("não foi possível reservar a execução para esta instância")?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            (1..=SCHEMA_VERSION).contains(&version),
            "versão de diário incompatível ({version})"
        );
        if version == 1 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                PRAGMA user_version=2;",
            )?;
        }
        let provider: String = tx.query_row("SELECT provider FROM execution", [], |r| r.get(0))?;
        let mut journal = Journal::default();
        {
            let mut stmt = tx.prepare("SELECT seq, record FROM events ORDER BY seq")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let seq = u64::try_from(row.get::<_, i64>(0)?)?;
                let record: Record = serde_json::from_str(&row.get::<_, String>(1)?)?;
                ensure!(
                    seq == journal.records().len() as u64 + 1 && record.seq == seq,
                    "sequência inválida"
                );
                journal.records.push(record);
            }
        }
        ensure!(
            journal::check(journal.records()).is_empty(),
            "diário inconsistente"
        );
        tx.commit()?;
        Ok((
            Self {
                db,
                saved: journal.records().len(),
            },
            serde_json::from_str(&provider)?,
            journal,
        ))
    }

    fn insert(db: &Connection, records: &[Record]) -> Result<()> {
        let mut stmt = db.prepare("INSERT INTO events VALUES (?, ?)")?;
        for record in records {
            stmt.execute(params![
                i64::try_from(record.seq)?,
                serde_json::to_string(record)?
            ])?;
        }
        Ok(())
    }

    pub(super) fn append(&mut self, journal: &Journal) -> Result<()> {
        let pending = &journal.records()[self.saved..];
        if !pending.is_empty() {
            let tx = self.db.transaction()?;
            Self::insert(&tx, pending)?;
            tx.commit()?;
            self.saved += pending.len();
        }
        Ok(())
    }

    pub(super) fn set_metadata(&mut self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO metadata(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub(super) fn get_metadata(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT value FROM metadata WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        Ok(rows.next()?.map(|r| r.get(0)).transpose()?)
    }
}
