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
/// Só entram bancos de execuções e worktrees/candidatas que nenhuma execução aberta usa;
/// `teams.json`, `links.json`, `memory.sqlite` e arquivos desconhecidos nunca entram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPreview {
    pub files: Vec<PathBuf>,
    /// Worktrees de tarefa (`worktrees/`) e candidatas (`candidates/`) órfãs.
    pub worktrees: Vec<PathBuf>,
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

/// Trecho do pedido com as decisões aprovadas e válidas do projeto. As obsoletas entram só
/// como aviso: não podem ser reutilizadas sem revalidar. `None` quando não há nada a dizer.
pub fn prompt_section(lookup: &MemoryLookup) -> Option<String> {
    if lookup.valid.is_empty() && lookup.stale.is_empty() {
        return None;
    }
    let mut text = String::from("Decisões aprovadas deste projeto (memória do Prumo):");
    for e in &lookup.valid {
        text.push_str(&format!("\n- {} (fonte: {})", e.rationale.trim(), e.source));
        if !e.files.is_empty() {
            text.push_str(&format!(" · arquivos: {}", e.files.join(", ")));
        }
    }
    if !lookup.stale.is_empty() {
        text.push_str("\nObsoletas, não reutilize sem revalidar:");
        for (e, reason) in &lookup.stale {
            text.push_str(&format!("\n- {} ({reason})", e.rationale.trim()));
        }
    }
    Some(text)
}

/// Sufixos dos arquivos auxiliares do SQLite ao lado de um banco.
const SQLITE_SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Banco de execução (`<id>.sqlite`) a que o arquivo pertence: o próprio banco ou um auxiliar
/// dele. `memory.sqlite` e qualquer outro arquivo dão `None`.
fn run_database_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let base = SQLITE_SIDECARS
        .iter()
        .find_map(|s| name.strip_suffix(s))
        .unwrap_or(name);
    let stem = base.strip_suffix(".sqlite")?;
    if stem.is_empty() || stem.eq_ignore_ascii_case("memory") {
        return None;
    }
    Some(path.with_file_name(base))
}

fn canonical_set(paths: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    paths
        .iter()
        .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()))
        .collect()
}

fn is_in_use(path: &Path, in_use: &BTreeSet<PathBuf>) -> bool {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    in_use.contains(&canon)
}

/// Prévia de limpeza dos artefatos locais do Prumo dentro da pasta de dados da orquestração.
/// `in_use` traz os bancos, worktrees e candidatas das execuções abertas, que ficam de fora.
pub fn preview_cleanup(
    prumo_orch_dir: &Path,
    in_use: &BTreeSet<PathBuf>,
) -> Result<CleanupPreview> {
    let in_use = canonical_set(in_use);
    let mut files = Vec::new();
    let mut worktrees = Vec::new();
    let mut total_bytes = 0u64;
    if prumo_orch_dir.is_dir() {
        for entry in std::fs::read_dir(prumo_orch_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(db) = run_database_of(&path) else {
                continue;
            };
            if is_in_use(&db, &in_use) {
                continue;
            }
            total_bytes += entry.metadata()?.len();
            files.push(path);
        }
        for sub in ["worktrees", "candidates"] {
            let Ok(entries) = std::fs::read_dir(prumo_orch_dir.join(sub)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && !is_in_use(&path, &in_use) {
                    worktrees.push(path);
                }
            }
        }
    }
    files.sort();
    worktrees.sort();
    Ok(CleanupPreview {
        files,
        worktrees,
        total_bytes,
    })
}

/// Remove só o que a prévia confirmada listou, dentro da pasta do Prumo, pulando o que passou a
/// ser usado por uma execução aberta depois da prévia. Continua nos itens seguintes quando um
/// falha e devolve o erro com o que não saiu.
pub fn confirm_cleanup(
    prumo_orch_dir: &Path,
    preview: &CleanupPreview,
    in_use: &BTreeSet<PathBuf>,
) -> Result<usize> {
    let root = prumo_orch_dir.canonicalize()?;
    let in_use = canonical_set(in_use);
    let mut removed = 0;
    let mut failed = Vec::new();
    let inside = |p: &Path| -> Result<PathBuf> {
        let canon = p.canonicalize()?;
        ensure!(
            canon.starts_with(&root) && canon != root,
            "recusado: {} fora da pasta de artefatos do Prumo",
            p.display()
        );
        Ok(canon)
    };
    for file in &preview.files {
        if !file.exists() || run_database_of(file).is_none_or(|db| is_in_use(&db, &in_use)) {
            continue;
        }
        match inside(file).and_then(|c| Ok(std::fs::remove_file(c)?)) {
            Ok(()) => removed += 1,
            Err(e) => failed.push(format!("{}: {e:#}", file.display())),
        }
    }
    for wt in &preview.worktrees {
        if !wt.exists() || is_in_use(wt, &in_use) {
            continue;
        }
        match inside(wt).and_then(|c| super::workspace::remove_worktree(&c)) {
            Ok(()) => removed += 1,
            Err(e) => failed.push(format!("{}: {e:#}", wt.display())),
        }
    }
    ensure!(
        failed.is_empty(),
        "{removed} itens removidos; falharam: {}",
        failed.join("; ")
    );
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limpeza_preserva_configuracao_e_execucoes_abertas_e_lista_worktrees_orfas() {
        let dir = std::env::temp_dir().join(format!("prumo-limpeza-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("worktrees/aberta-s3")).unwrap();
        std::fs::create_dir_all(dir.join("worktrees/orfa-s4")).unwrap();
        std::fs::create_dir_all(dir.join("candidates/velha")).unwrap();
        for f in [
            "teams.json",
            "links.json",
            "teams.json.tmp",
            "memory.sqlite",
            "memory.sqlite-wal",
            "aberta.sqlite",
            "aberta.sqlite-wal",
            "antiga.sqlite",
            "antiga.sqlite-shm",
            "notas.txt",
        ] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let in_use: BTreeSet<PathBuf> =
            [dir.join("aberta.sqlite"), dir.join("worktrees/aberta-s3")]
                .into_iter()
                .collect();

        let prev = preview_cleanup(&dir, &in_use).unwrap();
        let names: Vec<String> = prev
            .files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["antiga.sqlite", "antiga.sqlite-shm"]);
        assert_eq!(
            prev.worktrees,
            vec![dir.join("candidates/velha"), dir.join("worktrees/orfa-s4")]
        );

        assert_eq!(confirm_cleanup(&dir, &prev, &in_use).unwrap(), 4);
        for kept in [
            "teams.json",
            "links.json",
            "memory.sqlite",
            "memory.sqlite-wal",
            "aberta.sqlite",
            "aberta.sqlite-wal",
            "notas.txt",
            "worktrees/aberta-s3",
        ] {
            assert!(dir.join(kept).exists(), "{kept} não pode sair");
        }
        assert!(!dir.join("antiga.sqlite").exists());
        assert!(!dir.join("worktrees/orfa-s4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn trecho_do_pedido_traz_aprovadas_e_avisa_as_obsoletas() {
        let entry = |id: &str, rationale: &str| MemoryEntry {
            id: id.into(),
            project_id: "p".into(),
            source: "PR #12".into(),
            rationale: rationale.into(),
            files: vec!["src/a.rs".into()],
            revision: "abc".into(),
            expires_at_ms: None,
            status: MemoryStatus::Approved,
        };
        assert_eq!(
            prompt_section(&MemoryLookup {
                valid: vec![],
                stale: vec![],
            }),
            None
        );
        let text = prompt_section(&MemoryLookup {
            valid: vec![entry("m1", "Use a fila única de eventos")],
            stale: vec![(
                entry("m2", "Cache em disco"),
                "arquivo fonte alterado".into(),
            )],
        })
        .unwrap();
        assert!(text.contains("Use a fila única de eventos") && text.contains("PR #12"));
        assert!(text.contains("não reutilize") && text.contains("Cache em disco"));
        let frozen = super::super::teams::TeamTemplate::development()
            .freeze(Path::new("."), &super::super::teams::TeamLimits::default());
        let kickoff = frozen.coordinator_kickoff_with_memory(&[], "Corrigir", Some(&text));
        let hidden = kickoff.split("<prumo-orchestration>").nth(1).unwrap();
        assert!(
            hidden.contains("Use a fila única de eventos"),
            "fica no bloco oculto"
        );
        assert_eq!(
            super::super::teams::strip_coordinator_kickoff(&kickoff),
            "Corrigir"
        );
    }
}
