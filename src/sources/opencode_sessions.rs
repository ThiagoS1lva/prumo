//! Índice do OpenCode. Uma migração pode deixar a mesma sessão nos dois esquemas.
use crate::model::{Provider, Thread};
use anyhow::Result;
use chrono::DateTime;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn db_path() -> Option<PathBuf> {
    Some(
        directories::BaseDirs::new()?
            .home_dir()
            .join(".local/share/opencode/opencode.db"),
    )
}

pub(super) fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(350))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN DEFERRED")?;
    Ok(db)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Format {
    Current,
    Legacy,
}

impl Format {
    fn table(self) -> &'static str {
        match self {
            Self::Current => "session_v2",
            Self::Legacy => "session",
        }
    }
    pub(super) fn exists(self, db: &Connection) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
            [self.table()],
            |r| r.get(0),
        )?)
    }
    pub(super) fn owns(self, db: &Connection, id: &str) -> Result<bool> {
        Ok(self.exists(db)?
            && db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {} WHERE id=?1)", self.table()),
                [id],
                |r| r.get(0),
            )?)
    }
}

fn model(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::String(s)) => Some(s),
        Ok(v) => {
            let id = v["id"].as_str().or_else(|| v["modelID"].as_str())?;
            Some(match v["providerID"].as_str() {
                Some(provider) => format!("{provider}/{id}"),
                None => id.to_owned(),
            })
        }
        Err(_) if !raw.trim().is_empty() && !raw.starts_with('{') => Some(raw),
        _ => None,
    }
}

pub(super) fn directory(raw: &str) -> PathBuf {
    let path = crate::chat::acp_protocol::normalize_path(raw);
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    if let Some(unc) = path.strip_prefix(r"UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    PathBuf::from(path.replace('/', "\\"))
        .components()
        .collect()
}

fn first_message(db: &Connection, format: Format, id: &str) -> Option<String> {
    let query = match format {
        Format::Current => {
            "SELECT json_extract(data,'$.text') FROM session_message WHERE session_id=?1 AND type='user' AND json_valid(data) ORDER BY seq LIMIT 1"
        }
        Format::Legacy => {
            "SELECT json_extract(p.data,'$.text') FROM message m JOIN part p ON p.message_id=m.id WHERE m.session_id=?1 AND json_valid(m.data) AND json_extract(m.data,'$.role')='user' AND json_valid(p.data) AND json_extract(p.data,'$.type')='text' ORDER BY m.time_created,m.id,p.id LIMIT 1"
        }
    };
    let text: String = db.query_row(query, [id], |r| r.get(0)).ok()?;
    Some(
        text.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())?
            .chars()
            .take(100)
            .collect(),
    )
}

/// Só recorrer a ACP se o esquema mudar. Bancos ocupados mantêm o último índice.
#[derive(Debug)]
struct Incompatible;

impl std::fmt::Display for Incompatible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Esquema do OpenCode incompatível")
    }
}
impl std::error::Error for Incompatible {}

pub(crate) fn incompatible(err: &anyhow::Error) -> bool {
    err.is::<Incompatible>()
}

/// O CLI 2.0.28 pode omitir o marcador de subagente. Se nem o vínculo
/// pai/filho estiver disponível, manter o último índice válido na interface.
pub(crate) fn from_acp(path: &Path, rows: Vec<Value>) -> Result<Vec<Thread>> {
    let db = open(path)?;
    let format = if Format::Current.exists(&db)? {
        Format::Current
    } else {
        Format::Legacy
    };
    let table = format.table();
    let fields = columns(&db, table)?;
    anyhow::ensure!(
        fields.contains("parent_id") && fields.contains("id"),
        Incompatible
    );
    let archived = if fields.contains("time_archived") {
        "AND time_archived IS NULL"
    } else {
        ""
    };
    let sql = format!("SELECT id FROM {table} WHERE parent_id IS NULL {archived}");
    let mut roots: HashSet<String> = db
        .prepare(&sql)?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|v| {
            if !v["_meta"]["opencode/child-session"].is_null() {
                return None;
            }
            let id = v["sessionId"].as_str()?;
            let dir = v["cwd"].as_str()?;
            let last_activity = DateTime::parse_from_rfc3339(v["updatedAt"].as_str()?)
                .ok()?
                .to_utc();
            if dir.is_empty() || id.is_empty() || !roots.remove(id) {
                return None;
            }
            let title = match v["title"].as_str().unwrap_or_default().trim() {
                s if s.is_empty() || s.starts_with("New session - ") => {
                    first_message(&db, format, id)?
                }
                s => s.to_owned(),
            };
            Some(Thread {
                provider: Provider::Opencode,
                account_id: None,
                id: id.into(),
                title,
                cwd: directory(dir),
                created_at: None,
                last_activity,
                model: None,
                cost_usd: None,
                work_dir: None,
            })
        })
        .collect())
}

pub fn read_db(path: &Path) -> Result<Vec<Thread>> {
    let db = open(path)?;
    let mut threads = Vec::new();
    let current = Format::Current.exists(&db)?;
    let legacy = Format::Legacy.exists(&db)?;
    anyhow::ensure!(current || legacy, Incompatible);
    if current {
        scan(&db, Format::Current, false, &mut threads)?;
    }
    if legacy {
        scan(&db, Format::Legacy, current, &mut threads)?;
    }
    threads.sort_by_key(|t| std::cmp::Reverse(t.last_activity));
    Ok(threads)
}

pub(super) fn columns(db: &Connection, table: &str) -> Result<HashSet<String>> {
    Ok(db
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn scan(db: &Connection, format: Format, shadowed: bool, out: &mut Vec<Thread>) -> Result<()> {
    let table = format.table();
    let session_columns = columns(db, table)?;
    anyhow::ensure!(
        ["id", "directory", "time_updated"]
            .iter()
            .all(|k| session_columns.contains(*k)),
        Incompatible
    );
    let optional = |column: &'static str| {
        if session_columns.contains(column) {
            column
        } else {
            "NULL"
        }
    };
    let (messages, role) = match format {
        Format::Current => ("session_message", "m.type"),
        Format::Legacy => (
            "message",
            "CASE WHEN json_valid(m.data) THEN json_extract(m.data,'$.role') END",
        ),
    };
    let message_columns = columns(db, messages)?;
    let role_field = if format == Format::Current {
        "type"
    } else {
        "data"
    };
    anyhow::ensure!(
        message_columns.contains("session_id") && message_columns.contains(role_field),
        Incompatible
    );
    // Filtrar pela existência do registro v2 antes de considerar arquivamento ou conteúdo.
    let exclude = if shadowed {
        "AND NOT EXISTS (SELECT 1 FROM session_v2 v WHERE v.id=s.id)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT id,directory,{}, {},time_updated,{},{} FROM {table} s
        WHERE {} IS NULL AND {} IS NULL {exclude}
        AND EXISTS (SELECT 1 FROM {messages} m WHERE m.session_id=s.id AND {role} IN ('user','assistant'))",
        optional("title"), optional("time_created"), optional("model"), optional("cost"),
        optional("parent_id"),optional("time_archived")
    );
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let (Ok(id), Ok(dir), Ok(ms)) = (
            row.get::<_, String>(0),
            row.get::<_, String>(1),
            row.get::<_, i64>(4),
        ) else {
            continue;
        };
        let Some(last_activity) = DateTime::from_timestamp_millis(ms) else {
            continue;
        };
        if id.is_empty() || dir.trim().is_empty() {
            continue;
        }
        let title = row.get::<_, String>(2).unwrap_or_default();
        let title = if title.trim().is_empty() || title.starts_with("New session - ") {
            first_message(db, format, &id).unwrap_or_else(|| "OpenCode".into())
        } else {
            title
        };
        out.push(Thread {
            provider: Provider::Opencode,
            account_id: None,
            id,
            title,
            cwd: directory(&dir),
            created_at: row.get(3).ok().and_then(DateTime::from_timestamp_millis),
            last_activity,
            model: model(row.get(5).ok()),
            cost_usd: row.get::<_, f64>(6).ok().filter(|v| *v > 0.0),
            work_dir: None,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
