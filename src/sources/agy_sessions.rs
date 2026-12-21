//! Conversas do Antigravity lidas de `~/.gemini/*/conversation_summaries.db` (SQLite).
//!
//! Há um banco do IDE (`antigravity`) e um do CLI (`antigravity-cli`). Os dois são abertos só
//! para leitura, já que o `agy` escreve neles enquanto roda. O formato não é documentado: se mudar,
//! o erro fica restrito a esta fonte.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};

use super::SourceError;
use crate::model::{Provider, Thread};

/// Todos os `~/.gemini/*/conversation_summaries.db`, menos backups.
pub fn db_paths() -> Vec<PathBuf> {
    let Some(base) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let gemini = base.home_dir().join(".gemini");
    let Ok(dirs) = std::fs::read_dir(&gemini) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = dirs
        .flatten()
        .filter(|d| !d.file_name().to_string_lossy().contains("backup"))
        .map(|d| d.path().join("conversation_summaries.db"))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    paths
}

/// Bancos da conta padrão (`None`) ou de uma conta isolada (`Some(id)`).
pub fn db_paths_for_account(account_id: Option<&str>) -> Vec<PathBuf> {
    match account_id {
        None => db_paths(),
        Some(id) => {
            let p = super::agy_accounts::account_db_path(id);
            if p.is_file() { vec![p] } else { Vec::new() }
        }
    }
}

/// Todos os bancos do Antigravity: conta padrão (`None`) + contas extras (`Some(id)`).
pub fn db_paths_all(account_ids: &[String]) -> Vec<(Option<String>, PathBuf)> {
    let mut out: Vec<(Option<String>, PathBuf)> =
        db_paths().into_iter().map(|p| (None, p)).collect();
    for id in account_ids {
        let p = super::agy_accounts::account_db_path(id);
        if p.is_file() {
            out.push((Some(id.clone()), p));
        }
    }
    out
}

/// Lê todos os bancos e junta as conversas, ficando com a versão mais recente de cada ID.
#[allow(dead_code)]
pub fn read_all(paths: &[PathBuf]) -> Result<Vec<Thread>, SourceError> {
    let entries: Vec<(Option<String>, PathBuf)> =
        paths.iter().cloned().map(|p| (None, p)).collect();
    read_all_with_accounts(&entries)
}

/// Lê todos os bancos (padrão + contas extras), marcando `Thread::account_id` pela origem.
pub fn read_all_with_accounts(
    entries: &[(Option<String>, PathBuf)],
) -> Result<Vec<Thread>, SourceError> {
    let mut by_id: HashMap<String, Thread> = HashMap::new();
    let mut errors = Vec::new();
    for (account_id, path) in entries {
        match read_db_with_account(path, account_id.clone()) {
            Ok(threads) => {
                for t in threads {
                    match by_id.get(&t.id) {
                        Some(existing) if existing.last_activity >= t.last_activity => {}
                        _ => {
                            by_id.insert(t.id.clone(), t);
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if by_id.is_empty() && !errors.is_empty() {
        return Err(SourceError::with_raw(
            "Não foi possível ler as conversas do Antigravity",
            errors.join("\n"),
        ));
    }
    Ok(by_id.into_values().collect())
}

/// Lê o `last_modified_time` mais recente de `conversation_id` entre os bancos informados.
/// Usado para detectar alterações feitas fora do Prumo (IDE ou terminal).
pub fn last_modified_time(paths: &[PathBuf], conversation_id: &str) -> Option<String> {
    let mut latest: Option<(DateTime<Utc>, String)> = None;
    for path in paths {
        let Ok(conn) = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            continue;
        };
        let _ = conn.busy_timeout(std::time::Duration::from_millis(500));
        let Ok(raw) = conn.query_row(
            "SELECT last_modified_time FROM conversation_summaries WHERE conversation_id = ?1",
            [conversation_id],
            |r| r.get::<_, String>(0),
        ) else {
            continue;
        };
        if let Some(dt) = parse_time(&raw) {
            if latest.as_ref().is_none_or(|(prev, _)| dt > *prev) {
                latest = Some((dt, raw));
            }
        } else if latest.is_none() && !raw.is_empty() {
            latest = Some((DateTime::<Utc>::MIN_UTC, raw));
        }
    }
    latest.map(|(_, raw)| raw)
}

#[allow(dead_code)]
pub fn read_db(path: &Path) -> rusqlite::Result<Vec<Thread>> {
    read_db_with_account(path, None)
}

pub fn read_db_with_account(
    path: &Path,
    account_id: Option<String>,
) -> rusqlite::Result<Vec<Thread>> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    read_conn(&conn, account_id)
}

fn read_conn(conn: &Connection, account_id: Option<String>) -> rusqlite::Result<Vec<Thread>> {
    // nesting_depth > 0 são subagentes; step_count = 0 são conversas vazias criadas por session/new.
    let mut stmt = conn.prepare(
        "SELECT conversation_id, title, preview, last_modified_time, workspace_uris
         FROM conversation_summaries
         WHERE nesting_depth = 0 AND step_count > 0",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;

    let mut threads = Vec::new();
    for row in rows {
        let (id, title, preview, modified, uris) = row?;
        let Some(cwd) = first_workspace(&uris) else {
            continue;
        };
        let Some(last_activity) = parse_time(&modified) else {
            continue;
        };
        threads.push(Thread {
            provider: Provider::Antigravity,
            account_id: account_id.clone(),
            id,
            title: pick_title(&title, &preview),
            cwd,
            created_at: None,
            last_activity,
            model: None,
            cost_usd: None,
            work_dir: None,
        });
    }
    Ok(threads)
}

fn pick_title(title: &str, preview: &str) -> String {
    let source = if title.trim().is_empty() {
        preview
    } else {
        title
    };
    // Vazio quando não há título nem prévia: o app mostra "(sem título)" no idioma da interface.
    let one_line = source.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(120).collect()
}

/// "2026-11-22 13:48:57.6597463+00:00"
fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f%:z")
        .or_else(|_| DateTime::parse_from_rfc3339(s))
        .ok()
        .map(|d| d.to_utc())
}

/// Primeiro item de `["file:///d%3A/Documents/GitHub/x"]` como caminho do Windows.
fn first_workspace(uris_json: &str) -> Option<PathBuf> {
    let uris: Vec<String> = serde_json::from_str(uris_json).ok()?;
    file_uri_to_path(uris.first()?)
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest)?;
    // "/d:/Documents/x" -> "d:\Documents\x"; um caminho "/c:" vira "c:\".
    let trimmed = decoded.strip_prefix('/').unwrap_or(&decoded);
    let mut path = trimmed.replace('/', "\\");
    if path.len() == 2 && path.ends_with(':') {
        path.push('\\');
    }
    // Normaliza a letra do drive para maiúscula, como o Windows mostra.
    let mut chars = path.chars();
    let path = match (chars.next(), chars.next()) {
        (Some(d), Some(':')) => format!("{}{}", d.to_ascii_uppercase(), &path[1..]),
        _ => path,
    };
    Some(PathBuf::from(path))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db_de_teste() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"CREATE TABLE conversation_summaries (
                conversation_id text, title text NOT NULL DEFAULT "", preview text NOT NULL DEFAULT "",
                last_modified_time datetime NOT NULL, workspace_uris text NOT NULL,
                nesting_depth integer NOT NULL DEFAULT 0, step_count integer NOT NULL DEFAULT 1);
            INSERT INTO conversation_summaries VALUES
              ('a', 'Gerenciamento de Favelas', '', '2026-11-22 13:48:57.6597463+00:00', '["file:///d%3A/Documents/GitHub/rio-dominion"]', 0, 5),
              ('b', '', 'Primeira   mensagem', '2026-11-21 21:40:49.4159698+00:00', '["file:///C:/Users/Thiago"]', 0, 2),
              ('c', 'Subagente', '', '2026-11-21 21:40:49+00:00', '["file:///C:/x"]', 1, 3),
              ('d', 'Sem pasta', '', '2026-11-21 21:40:49+00:00', '[]', 0, 1),
              ('e', 'Vazia do session/new', '', '2026-11-21 21:40:49+00:00', '["file:///C:/x"]', 0, 0);"#,
        )
        .unwrap();
        conn
    }

    #[test]
    fn le_conversas_ignorando_subagentes_e_sem_pasta() {
        let mut threads = read_conn(&db_de_teste(), Some("trabalho".into())).unwrap();
        threads.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].account_id.as_deref(), Some("trabalho"));

        assert_eq!(threads[0].title, "Gerenciamento de Favelas");
        assert_eq!(
            threads[0].cwd,
            PathBuf::from(r"D:\Documents\GitHub\rio-dominion")
        );
        assert_eq!(
            threads[0].last_activity.to_rfc3339(),
            "2026-11-22T13:48:57.659746300+00:00"
        );

        assert_eq!(threads[1].title, "Primeira mensagem");
        assert_eq!(threads[1].cwd, PathBuf::from(r"C:\Users\Thiago"));
    }

    #[test]
    fn uri_de_drive_sem_pasta() {
        assert_eq!(
            file_uri_to_path("file:///c%3A"),
            Some(PathBuf::from(r"C:\"))
        );
    }
}
