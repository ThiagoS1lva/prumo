//! Sessões do Claude Code lidas de `~/.claude/projects/<cwd-codificado>/<sessionId>.jsonl`.
//!
//! Os arquivos somam centenas de MB, então cada linha é filtrada por texto antes de virar JSON, e
//! o resultado fica em cache por (mtime, tamanho). Registros usados:
//! - `custom-title`: título gerado pelo Claude (vale o último);
//! - `cost-state`: `totalCostUSD` acumulado da sessão (vale o último);
//! - `user`/`assistant`: `cwd`, `timestamp`, primeira mensagem e `message.model`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::model::{Provider, Thread};

/// `CLAUDE_CONFIG_DIR` ou `~/.claude`.
pub fn claude_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|b| b.home_dir().join(".claude"))
}

#[derive(Default)]
pub struct ClaudeSessionCache {
    entries: HashMap<PathBuf, CacheEntry>,
}

struct CacheEntry {
    modified: SystemTime,
    len: u64,
    thread: Option<Thread>,
}

impl ClaudeSessionCache {
    /// Relê só os arquivos que mudaram desde a última chamada.
    pub fn scan(&mut self, projects_dir: &Path) -> Vec<Thread> {
        let mut seen = Vec::new();
        for file in session_files(projects_dir) {
            let Ok(meta) = file.metadata() else { continue };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let len = meta.len();
            let fresh = self
                .entries
                .get(&file)
                .is_some_and(|e| e.modified == modified && e.len == len);
            if !fresh {
                let thread = read_session(&file, modified);
                self.entries.insert(
                    file.clone(),
                    CacheEntry {
                        modified,
                        len,
                        thread,
                    },
                );
            }
            seen.push(file);
        }
        self.entries.retain(|path, _| seen.contains(path));
        self.entries
            .values()
            .filter_map(|e| e.thread.clone())
            .collect()
    }
}

/// `projects/*/*.jsonl`, sem descer em `subagents/`.
fn session_files(projects_dir: &Path) -> Vec<PathBuf> {
    let Ok(dirs) = std::fs::read_dir(projects_dir) else {
        return Vec::new();
    };
    dirs.flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|d| std::fs::read_dir(d.path()).ok())
        .flat_map(|files| files.flatten())
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl") && p.is_file())
        .collect()
}

fn read_session(path: &Path, modified: SystemTime) -> Option<Thread> {
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let file = File::open(path).ok()?;
    parse_session(&id, BufReader::new(file), modified.into())
}

pub fn parse_session(
    id: &str,
    mut reader: impl BufRead,
    modified: DateTime<Utc>,
) -> Option<Thread> {
    let mut title: Option<String> = None;
    let mut last_cost_line: Option<String> = None;
    let mut cwd: Option<PathBuf> = None;
    let mut first_ts: Option<String> = None;
    let mut last_ts: Option<String> = None;
    let mut first_prompt: Option<String> = None;
    let mut model: Option<String> = None;

    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end();

        if line.starts_with(r#"{"type":"custom-title""#) {
            if let Some(t) = json_str(line, "customTitle") {
                let t = t.trim();
                if !t.is_empty() {
                    title = Some(t.to_string());
                }
            }
            continue;
        }
        if line.starts_with(r#"{"type":"cost-state""#) {
            last_cost_line = Some(line.to_string());
            continue;
        }

        if let Some(ts) = raw_str_field(line, "timestamp") {
            if first_ts.is_none() {
                first_ts = Some(ts.to_string());
            }
            last_ts = Some(ts.to_string());
        }
        if cwd.is_none() && line.contains(r#""cwd":""#) {
            cwd = json_str(line, "cwd").map(PathBuf::from);
        }
        if first_prompt.is_none() && line.contains(r#""type":"user""#) {
            first_prompt = prompt_from_user_line(line);
        }
        if line.contains(r#""type":"assistant""#)
            && let Some(m) = raw_str_field(line, "model")
            && !m.starts_with('<')
        {
            model = Some(m.to_string());
        }
    }

    let cwd = cwd?;
    let cost_usd = last_cost_line.and_then(|l| {
        serde_json::from_str::<Value>(&l)
            .ok()?
            .get("totalCostUSD")?
            .as_f64()
    });
    let parse_ts = |s: &str| DateTime::parse_from_rfc3339(s).ok().map(|d| d.to_utc());

    Some(Thread {
        provider: Provider::Claude,
        id: id.to_string(),
        title: title
            .or(first_prompt)
            .unwrap_or_else(|| "(sem título)".into()),
        cwd,
        created_at: first_ts.as_deref().and_then(parse_ts),
        last_activity: last_ts.as_deref().and_then(parse_ts).unwrap_or(modified),
        model,
        cost_usd,
    })
}

/// Lê um campo string de primeiro nível de uma linha JSON.
fn json_str(line: &str, key: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    v.get(key)?.as_str().map(str::to_string)
}

/// Busca barata de `"key":"valor"` sem interpretar o JSON. Só serve para valores sem aspas
/// escapadas (timestamps, nomes de modelo). Dentro de strings aninhadas as aspas vêm escapadas
/// (`\"key\"`), então a primeira ocorrência é a de um campo de verdade.
fn raw_str_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":\"");
    let start = line.find(&needle)? + needle.len();
    let len = line[start..].find('"')?;
    Some(&line[start..start + len])
}

fn prompt_from_user_line(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .find(|b| b.get("type").and_then(Value::as_str) == Some("text"))?
            .get("text")?
            .as_str()?
            .to_string(),
        _ => return None,
    };
    clean_prompt(&text)
}

/// Transforma a primeira mensagem num título: comandos viram "/nome args", blocos internos
/// (`<local-command-caveat>` etc.) são ignorados, e o resto vira uma linha só.
fn clean_prompt(text: &str) -> Option<String> {
    let text = text.trim();
    let text = if text.starts_with("<command-message>") {
        let name = between(text, "<command-name>", "</command-name>").unwrap_or("");
        let args = between(text, "<command-args>", "</command-args>").unwrap_or("");
        format!("{name} {args}")
    } else if text.starts_with('<') {
        return None;
    } else {
        text.to_string()
    };
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return None;
    }
    Some(one_line.chars().take(120).collect())
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let s = text.find(start)? + start.len();
    let e = text[s..].find(end)? + s;
    Some(text[s..e].trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn mtime() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    const SESSAO: &str = concat!(
        r#"{"type":"custom-title","customTitle":"$grill-me agora a tropa ...","sessionId":"s1"}"#,
        "\n",
        r#"{"parentUuid":null,"isSidechain":false,"type":"user","message":{"role":"user","content":"<local-command-caveat>x</local-command-caveat>"},"isMeta":true,"timestamp":"2026-11-20T10:00:00.000Z","cwd":"D:\\Documents\\GitHub\\rio-dominion","sessionId":"s1"}"#,
        "\n",
        r#"{"parentUuid":"a","isSidechain":false,"type":"user","message":{"role":"user","content":"<command-message>grill-me</command-message>\n<command-name>/grill-me</command-name>\n<command-args>como deixar a tropa realista?</command-args>"},"timestamp":"2026-11-20T10:00:01.000Z","cwd":"D:\\Documents\\GitHub\\rio-dominion","sessionId":"s1"}"#,
        "\n",
        r#"{"parentUuid":"b","type":"assistant","message":{"model":"claude-sonnet-5-5","content":[{"type":"text","text":"ok \"model\":\"falso\""}]},"timestamp":"2026-11-20T10:05:00.000Z","sessionId":"s1"}"#,
        "\n",
        r#"{"type":"custom-title","customTitle":"Realismo das tropas no modo WAR","sessionId":"s1"}"#,
        "\n",
        r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":1.5}"#,
        "\n",
        r#"{"type":"cost-state","sessionId":"s1","totalCostUSD":9.0675}"#,
        "\n",
    );

    #[test]
    fn le_titulo_cwd_datas_modelo_e_custo() {
        let t = parse_session("s1", SESSAO.as_bytes(), mtime()).unwrap();
        assert_eq!(t.title, "Realismo das tropas no modo WAR");
        assert_eq!(t.cwd, PathBuf::from(r"D:\Documents\GitHub\rio-dominion"));
        assert_eq!(
            t.created_at.unwrap().to_rfc3339(),
            "2026-11-20T10:00:00+00:00"
        );
        assert_eq!(t.last_activity.to_rfc3339(), "2026-11-20T10:05:00+00:00");
        assert_eq!(t.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(t.cost_usd, Some(9.0675));
        assert_eq!(t.provider, Provider::Claude);
    }

    #[test]
    fn sem_titulo_usa_o_comando_da_primeira_mensagem() {
        let sem_titulo: String = SESSAO
            .lines()
            .filter(|l| !l.contains("custom-title"))
            .map(|l| format!("{l}\n"))
            .collect();
        let t = parse_session("s1", sem_titulo.as_bytes(), mtime()).unwrap();
        assert_eq!(t.title, "/grill-me como deixar a tropa realista?");
    }

    #[test]
    fn sessao_sem_cwd_e_ignorada() {
        let so_titulo = r#"{"type":"custom-title","customTitle":"x","sessionId":"s"}"#;
        assert!(parse_session("s", so_titulo.as_bytes(), mtime()).is_none());
    }

    #[test]
    fn mensagem_comum_vira_uma_linha_truncada() {
        let longa = format!("Primeira linha\n\nsegunda {}", "a".repeat(300));
        let t = clean_prompt(&longa).unwrap();
        assert!(t.starts_with("Primeira linha segunda aaa"));
        assert_eq!(t.chars().count(), 120);
    }
}
