//! Memória durável por projeto, separada das informações temporárias de cada execução.
//!
//! Um membro propõe uma decisão; só o usuário aprova a promoção. Fontes alteradas ou validade
//! vencida sinalizam obsolescência e impedem reutilização automática. Worktrees herdam a
//! identidade do projeto cadastrado e equipes não transportam memória entre projetos.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryStatus {
    Proposed,
    Approved,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: String,
    pub project_id: String,
    pub source: String,
    pub rationale: String,
    pub files: Vec<String>,
    pub revision: String,
    pub expires_at_ms: Option<u64>,
    pub status: MemoryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryLookup {
    pub valid: Vec<MemoryEntry>,
    pub stale: Vec<(MemoryEntry, String)>,
}

/// Prévia de limpeza de dados/artefatos gerados pelo Prumo (preserva arquivos do usuário).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPreview {
    pub files: Vec<PathBuf>,
    pub total_bytes: u64,
}

pub struct MemoryStore {
    db: Connection,
}

impl MemoryStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        Self::init(db)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS project_memory (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                source TEXT NOT NULL,
                rationale TEXT NOT NULL,
                files TEXT NOT NULL,
                revision TEXT NOT NULL,
                expires_at_ms INTEGER,
                status TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_memory_project ON project_memory(project_id);",
        )?;
        Ok(Self { db })
    }

    /// Resolve a identidade estável do projeto (worktrees herdam o projeto cadastrado).
    pub fn project_identity(registered_project: &Path) -> String {
        registered_project
            .canonicalize()
            .unwrap_or_else(|_| registered_project.to_path_buf())
            .to_string_lossy()
            .to_lowercase()
    }

    pub fn propose(&self, mut entry: MemoryEntry) -> Result<MemoryEntry> {
        ensure!(!entry.id.trim().is_empty(), "id da memória vazio");
        ensure!(!entry.project_id.trim().is_empty(), "projeto ausente");
        ensure!(!entry.rationale.trim().is_empty(), "justificativa vazia");
        entry.status = MemoryStatus::Proposed;
        self.db.execute(
            "INSERT INTO project_memory(id, project_id, source, rationale, files, revision, expires_at_ms, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.id,
                entry.project_id,
                entry.source,
                entry.rationale,
                serde_json::to_string(&entry.files)?,
                entry.revision,
                entry.expires_at_ms.map(|v| v as i64),
                serde_json::to_string(&entry.status)?,
            ],
        )?;
        Ok(entry)
    }

    pub fn approve(&self, id: &str) -> Result<()> {
        self.set_status(id, MemoryStatus::Approved)
    }

    pub fn revoke(&self, id: &str) -> Result<()> {
        self.set_status(id, MemoryStatus::Revoked)
    }

    pub fn correct(&self, id: &str, new_rationale: &str, new_revision: &str) -> Result<()> {
        ensure!(!new_rationale.trim().is_empty(), "justificativa vazia");
        let n = self.db.execute(
            "UPDATE project_memory SET rationale = ?1, revision = ?2 WHERE id = ?3",
            params![new_rationale, new_revision, id],
        )?;
        ensure!(n == 1, "entrada de memória não encontrada");
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let n = self
            .db
            .execute("DELETE FROM project_memory WHERE id = ?1", params![id])?;
        ensure!(n == 1, "entrada de memória não encontrada");
        Ok(())
    }

    fn set_status(&self, id: &str, status: MemoryStatus) -> Result<()> {
        let n = self.db.execute(
            "UPDATE project_memory SET status = ?1 WHERE id = ?2",
            params![serde_json::to_string(&status)?, id],
        )?;
        ensure!(n == 1, "entrada de memória não encontrada");
        Ok(())
    }

    /// Lista todas as entradas do projeto (sem vazar dados de outro projeto, mesmo com o mesmo
    /// nome de pasta).
    pub fn list_project(&self, project_id: &str) -> Result<Vec<MemoryEntry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, project_id, source, rationale, files, revision, expires_at_ms, status
             FROM project_memory WHERE project_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![project_id], |r| {
            let files_json: String = r.get(4)?;
            let status_json: String = r.get(7)?;
            let exp: Option<i64> = r.get(6)?;
            Ok(MemoryEntry {
                id: r.get(0)?,
                project_id: r.get(1)?,
                source: r.get(2)?,
                rationale: r.get(3)?,
                files: serde_json::from_str(&files_json).unwrap_or_default(),
                revision: r.get(5)?,
                expires_at_ms: exp.and_then(|v| u64::try_from(v).ok()),
                status: serde_json::from_str(&status_json).unwrap_or(MemoryStatus::Proposed),
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Retorna apenas decisões aprovadas e válidas para reutilização automática, separando as
    /// obsoletas (validade vencida ou arquivo fonte alterado).
    pub fn lookup_reusable(
        &self,
        project_id: &str,
        changed_files: &BTreeSet<String>,
        now_ms: u64,
    ) -> Result<MemoryLookup> {
        let mut valid = Vec::new();
        let mut stale = Vec::new();
        for entry in self.list_project(project_id)? {
            if entry.status != MemoryStatus::Approved {
                continue;
            }
            if let Some(exp) = entry.expires_at_ms
                && now_ms >= exp
            {
                stale.push((entry, "validade expirada".into()));
                continue;
            }
            if let Some(reason) = entry
                .files
                .iter()
                .find(|f| changed_files.contains(*f))
                .map(|f| format!("arquivo fonte alterado ({f})"))
            {
                stale.push((entry, reason));
                continue;
            }
            valid.push(entry);
        }
        Ok(MemoryLookup { valid, stale })
    }
}

/// Prévia de limpeza dos artefatos locais do Prumo dentro da pasta de dados da orquestração.
pub fn preview_cleanup(prumo_orch_dir: &Path) -> Result<CleanupPreview> {
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    if prumo_orch_dir.is_dir() {
        for entry in std::fs::read_dir(prumo_orch_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                total_bytes += entry.metadata()?.len();
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(CleanupPreview { files, total_bytes })
}

/// Remove apenas os arquivos listados na prévia confirmada dentro da pasta do Prumo.
pub fn confirm_cleanup(prumo_orch_dir: &Path, preview: &CleanupPreview) -> Result<usize> {
    let root = prumo_orch_dir.canonicalize()?;
    let mut removed = 0;
    for file in &preview.files {
        if file.exists() {
            let canon = file.canonicalize()?;
            ensure!(
                canon.starts_with(&root),
                "recusado: arquivo fora da pasta de artefatos do Prumo"
            );
            std::fs::remove_file(&canon)?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memoria_isola_projetos_de_mesmo_nome_e_bloqueia_obsoleta() {
        let store = MemoryStore::in_memory().unwrap();
        let proj_a = r"d:\clientes\a\app".to_string();
        let proj_b = r"d:\clientes\b\app".to_string();

        store
            .propose(MemoryEntry {
                id: "m1".into(),
                project_id: proj_a.clone(),
                source: "run-1".into(),
                rationale: "Eventos usam enum NotificationEvent".into(),
                files: vec!["src/events.rs".into()],
                revision: "abc123".into(),
                expires_at_ms: Some(10_000),
                status: MemoryStatus::Proposed,
            })
            .unwrap();
        // Proposta não aprovada não entra na reutilização.
        assert!(
            store
                .lookup_reusable(&proj_a, &BTreeSet::new(), 1_000)
                .unwrap()
                .valid
                .is_empty()
        );

        store.approve("m1").unwrap();
        // Projeto B (mesmo nome de pasta) não vê memória do projeto A.
        assert!(
            store
                .lookup_reusable(&proj_b, &BTreeSet::new(), 1_000)
                .unwrap()
                .valid
                .is_empty()
        );
        // Projeto A vê enquanto válida.
        assert_eq!(
            store
                .lookup_reusable(&proj_a, &BTreeSet::new(), 1_000)
                .unwrap()
                .valid
                .len(),
            1
        );

        // Arquivo fonte alterado torna a memória obsoleta.
        let changed: BTreeSet<String> = ["src/events.rs".into()].into_iter().collect();
        let look = store.lookup_reusable(&proj_a, &changed, 1_000).unwrap();
        assert!(look.valid.is_empty());
        assert_eq!(look.stale.len(), 1);

        // Revogar remove da reutilização.
        store.revoke("m1").unwrap();
        assert!(
            store
                .lookup_reusable(&proj_a, &BTreeSet::new(), 1_000)
                .unwrap()
                .valid
                .is_empty()
        );
    }
}
