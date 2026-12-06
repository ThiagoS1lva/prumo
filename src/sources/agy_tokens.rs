//! Contadores por geração no SQLite local do Antigravity, aberto somente para leitura.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, types::ValueRef};

use super::protobuf::{Value, fields};
use crate::model::{Provider, Thread, Tokens, UsageEvent};

#[derive(PartialEq, Eq)]
struct Revision {
    database: (SystemTime, u64),
    wal: Option<(SystemTime, u64)>,
}

impl Revision {
    fn read(path: &Path) -> Option<Self> {
        fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
            let meta = path.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len()))
        }
        Some(Self {
            database: stamp(path)?,
            wal: stamp(&path.with_extension("db-wal")),
        })
    }
}

struct Generation {
    at: DateTime<Utc>,
    model: Arc<str>,
    tokens: Tokens,
    usd: Option<f64>,
}

#[derive(Default)]
pub struct AgyTokenCache {
    entries: HashMap<PathBuf, (Revision, Vec<Generation>)>,
}

impl AgyTokenCache {
    pub fn scan(&mut self, summaries: &[PathBuf], threads: &[Thread]) -> Vec<UsageEvent> {
        let dirs: Vec<_> = summaries
            .iter()
            .filter_map(|p| p.parent())
            .map(|p| p.join("conversations"))
            .collect();
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for thread in threads {
            if thread.id.is_empty()
                || !thread
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            {
                continue;
            }
            let file = format!("{}.db", thread.id);
            let mut candidates = Vec::new();
            for dir in &dirs {
                let path = dir.join(&file);
                let Some(revision) = Revision::read(&path) else {
                    continue;
                };
                if !self.entries.get(&path).is_some_and(|(r, _)| *r == revision) {
                    match read_db(&path) {
                        Ok(generations) if Revision::read(&path).as_ref() == Some(&revision) => {
                            self.entries.insert(path.clone(), (revision, generations));
                        }
                        _ => {} // Em caso de concorrência, tenta de novo na próxima leitura.
                    }
                }
                if self.entries.contains_key(&path) {
                    seen.insert(path.clone());
                    candidates.push(path);
                }
            }
            // IDE e CLI podem ter cópias do mesmo ID.
            let best = candidates
                .iter()
                .map(|p| &self.entries[p].1)
                .max_by_key(|g| (g.iter().map(|r| r.at).max(), g.len()));
            if let Some(generations) = best {
                let session: Arc<str> = Arc::from(thread.id.as_str());
                let project: Arc<str> = Arc::from(thread.cwd.to_string_lossy().as_ref());
                all.extend(generations.iter().map(|g| UsageEvent {
                    at: g.at,
                    provider: Provider::Antigravity,
                    model: g.model.clone(),
                    session: session.clone(),
                    project: project.clone(),
                    tokens: g.tokens,
                    usd: g.usd,
                }));
            }
        }
        self.entries.retain(|path, _| seen.contains(path));
        all.sort_by_key(|e| e.at);
        all
    }
}

fn read_db(path: &Path) -> rusqlite::Result<Vec<Generation>> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(100))?;
    read_generations(&conn)
}

fn read_generations(conn: &Connection) -> rusqlite::Result<Vec<Generation>> {
    let has_tables: bool = conn.query_row(
        "SELECT count(*) = 2 FROM sqlite_schema WHERE type = 'table' AND name IN ('steps', 'gen_metadata')",
        [],
        |row| row.get(0),
    )?;
    if !has_tables {
        return Ok(Vec::new());
    }
    let mut metadata = conn.prepare("SELECT data FROM gen_metadata ORDER BY idx")?;
    let mut steps = conn.prepare("SELECT metadata FROM steps WHERE idx = ?1 AND step_type = 15")?;
    let mut generations = Vec::new();
    let mut rows = metadata.query([])?;
    while let Some(row) = rows.next()? {
        let ValueRef::Blob(data) = row.get_ref(0)? else {
            continue;
        };
        let Some((model, tokens, step)) = decode(data) else {
            continue;
        };
        let at = steps
            .query_row([step], |r| {
                Ok(match r.get_ref(0)? {
                    ValueRef::Blob(blob) => step_time(blob),
                    _ => None,
                })
            })
            .optional()?
            .flatten();
        let Some(at) = at else { continue };
        generations.push(Generation {
            at,
            model: Arc::from(model),
            tokens,
            usd: super::agy_cost::request_cost(model, at, &tokens),
        });
    }
    Ok(generations)
}

fn decode(data: &[u8]) -> Option<(&str, Tokens, i64)> {
    let generation = bytes(data, 1)?;
    let counters = bytes(generation, 4)?;
    let model = std::str::from_utf8(bytes(generation, 19)?).ok()?;
    if model.is_empty()
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return None;
    }
    let step: i64 = fields(generation).find_map(|(id, field)| match field {
        Value::Bytes(entry) if id == 20 && bytes(entry, 1) == Some(b"last_step_index") => {
            std::str::from_utf8(bytes(entry, 2)?).ok()?.parse().ok()
        }
        _ => None,
    })?;

    // Saída e raciocínio já estão somados no campo 3. Uma divergência indica outro formato.
    let output = integer(counters, 3).unwrap_or_default();
    let parts = integer(counters, 9)
        .unwrap_or_default()
        .checked_add(integer(counters, 10).unwrap_or_default())?;
    let input = integer(counters, 2)?;
    let cache_read = integer(counters, 5).unwrap_or_default();
    if output != parts || input.checked_add(cache_read)?.checked_add(output)? == 0 {
        return None;
    }
    Some((
        model,
        Tokens {
            input,
            output,
            cache_read,
            cache_write: 0,
        },
        step.checked_add(1)?,
    ))
}

fn step_time(metadata: &[u8]) -> Option<DateTime<Utc>> {
    let timestamp = bytes(metadata, 7).or_else(|| bytes(metadata, 1))?;
    let seconds = i64::try_from(integer(timestamp, 1)?).ok()?;
    let nanos = u32::try_from(integer(timestamp, 2).unwrap_or_default()).ok()?;
    DateTime::from_timestamp(seconds, nanos)
}

fn bytes(buf: &[u8], number: u64) -> Option<&[u8]> {
    fields(buf).find_map(|(id, value)| match value {
        Value::Bytes(bytes) if id == number => Some(bytes),
        _ => None,
    })
}

fn integer(buf: &[u8], number: u64) -> Option<u64> {
    fields(buf).find_map(|(id, value)| match value {
        Value::Integer(value) if id == number => Some(value),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_contadores_modelo_e_hora_por_geracao() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../tests/fixtures/agy-usage.sql"))
            .unwrap();
        let rows = read_generations(&conn).unwrap();
        let [first, second] = rows.as_slice() else {
            panic!("esperava duas gerações válidas");
        };
        assert_eq!(&*first.model, "gemini-3.8-flash-n");
        assert_eq!(first.at.timestamp(), 1796558400);
        assert_eq!(first.tokens.input, 2400);
        assert_eq!(first.tokens.cache_read, 7800);
        assert_eq!(first.tokens.output, 1000);
        assert!((first.usd.unwrap() - 0.006135).abs() < 1e-12);
        assert_eq!(second.at.timestamp(), 1796559400);
        assert_eq!(second.usd, None);
    }

    #[test]
    #[ignore = "depende de conversas locais do Antigravity"]
    fn dados_reais_tokens_agy_apenas_em_agregado() {
        let paths = crate::sources::agy_sessions::db_paths();
        let threads = crate::sources::agy_sessions::read_all(&paths).unwrap();
        let events = AgyTokenCache::default().scan(&paths, &threads);
        assert!(!events.is_empty());
        assert!(events.iter().any(|e| e.usd.is_some()));
        println!("Antigravity: {} gerações válidas", events.len());
    }
}
