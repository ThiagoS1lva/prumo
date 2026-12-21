//! Sessões do Claude Code lidas de `~/.claude/projects/<cwd-codificado>/<sessionId>.jsonl`.
//!
//! Os arquivos somam centenas de MB, então cada linha é filtrada por texto antes de virar JSON, e
//! o resultado fica em cache por (mtime, tamanho). Registros usados:
//! - `custom-title` (título dado pelo usuário) e `ai-title` (gerado e refeito pelo Claude): vale
//!   o último dos dois no arquivo;
//! - `cost-state`: `totalCostUSD` acumulado da sessão (vale o último), usado só quando não há
//!   `usage` por resposta;
//! - `user`/`assistant`: `cwd`, `timestamp`, primeira mensagem, `message.model` e `message.usage`.
//!
//! O Claude Code grava a mesma resposta em várias linhas (uma por bloco de conteúdo), repetindo o
//! `usage`: o gasto é deduplicado pelo `requestId`. Os subagentes ficam em
//! `<sessionId>/subagents/*.jsonl` e somam no gasto da sessão-mãe e das janelas.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use super::claude_cost::{self, Usage};
use crate::model::{Provider, Thread, UsageEvent};

/// `CLAUDE_CONFIG_DIR` ou `~/.claude`.
pub fn claude_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|b| b.home_dir().join(".claude"))
}

/// Resultado de uma varredura: as conversas e o gasto de todas as respostas (com subagentes).
#[derive(Debug, Default)]
pub struct ClaudeScan {
    pub threads: Vec<Thread>,
    pub costs: Vec<UsageEvent>,
}

#[derive(Default)]
pub struct ClaudeSessionCache {
    entries: HashMap<PathBuf, CacheEntry>,
}

struct CacheEntry {
    modified: SystemTime,
    len: u64,
    /// Para arquivos de subagente, o ID da sessão-mãe.
    parent: Option<String>,
    parsed: ParsedFile,
}

/// O que se extrai de um arquivo JSONL.
#[derive(Debug, Default)]
pub struct ParsedFile {
    pub thread: Option<Thread>,
    pub costs: Vec<UsageEvent>,
}

impl ClaudeSessionCache {
    /// Relê só os arquivos que mudaram desde a última chamada.
    pub fn scan(&mut self, projects_dir: &Path) -> ClaudeScan {
        let mut seen = Vec::new();
        for (file, parent) in session_files(projects_dir) {
            let Ok(meta) = file.metadata() else { continue };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let len = meta.len();
            let fresh = self
                .entries
                .get(&file)
                .is_some_and(|e| e.modified == modified && e.len == len);
            if !fresh {
                let parsed = read_file(&file, modified).unwrap_or_default();
                self.entries.insert(
                    file.clone(),
                    CacheEntry {
                        modified,
                        len,
                        parent,
                        parsed,
                    },
                );
            }
            seen.push(file);
        }
        self.entries.retain(|path, _| seen.contains(path));
        self.collect()
    }

    fn collect(&self) -> ClaudeScan {
        let mut subagent_cost: HashMap<&str, f64> = HashMap::new();
        let mut costs = Vec::new();
        for e in self.entries.values() {
            if let Some(parent) = &e.parent {
                *subagent_cost.entry(parent.as_str()).or_default() +=
                    e.parsed.costs.iter().filter_map(|c| c.usd).sum::<f64>();
                // Subagente soma na conversa da sessão-mãe.
                let session: Arc<str> = Arc::from(parent.as_str());
                costs.extend(e.parsed.costs.iter().cloned().map(|mut c| {
                    c.session = session.clone();
                    c
                }));
            } else {
                costs.extend_from_slice(&e.parsed.costs);
            }
        }
        let threads = self
            .entries
            .values()
            .filter(|e| e.parent.is_none())
            .filter_map(|e| e.parsed.thread.clone())
            .map(|mut t| {
                if let Some(extra) = subagent_cost.get(t.id.as_str()) {
                    t.cost_usd = Some(t.cost_usd.unwrap_or(0.0) + extra);
                }
                t
            })
            .collect();
        ClaudeScan { threads, costs }
    }
}

/// `projects/*/*.jsonl` (sessões) e `projects/*/<sessão>/subagents/*.jsonl` (com a sessão-mãe).
fn session_files(projects_dir: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(projects_dir) else {
        return out;
    };
    for project in dirs
        .flatten()
        .filter(|d| d.file_type().is_ok_and(|t| t.is_dir()))
    {
        let Ok(items) = std::fs::read_dir(project.path()) else {
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            if path.extension().is_some_and(|e| e == "jsonl") && path.is_file() {
                out.push((path, None));
            } else if path.is_dir() {
                let session = item.file_name().to_string_lossy().into_owned();
                let Ok(subs) = std::fs::read_dir(path.join("subagents")) else {
                    continue;
                };
                for sub in subs.flatten() {
                    let sp = sub.path();
                    if sp.extension().is_some_and(|e| e == "jsonl") {
                        out.push((sp, Some(session.clone())));
                    }
                }
            }
        }
    }
    out
}

fn read_file(path: &Path, modified: SystemTime) -> Option<ParsedFile> {
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let file = File::open(path).ok()?;
    Some(parse_file(&id, BufReader::new(file), modified.into()))
}

/// Só a conversa (sem os eventos de gasto). Usado nos testes.
#[cfg(test)]
pub fn parse_session(id: &str, reader: impl BufRead, modified: DateTime<Utc>) -> Option<Thread> {
    parse_file(id, reader, modified).thread
}

#[derive(Deserialize)]
struct AssistantLine {
    timestamp: Option<DateTime<Utc>>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<AssistantMessage>,
}

#[derive(Deserialize)]
struct AssistantMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

pub fn parse_file(id: &str, mut reader: impl BufRead, modified: DateTime<Utc>) -> ParsedFile {
    let mut title: Option<String> = None;
    let mut last_cost_line: Option<String> = None;
    let mut cwd: Option<PathBuf> = None;
    // Pasta da última linha da conversa, no texto cru, e já lida do JSON.
    let mut last_dir: Option<(String, PathBuf)> = None;
    let mut first_ts: Option<String> = None;
    let mut last_ts: Option<String> = None;
    let mut first_prompt: Option<String> = None;
    let mut model: Option<String> = None;
    // Gasto por resposta, deduplicado (a última linha de cada resposta vence).
    let mut costs: HashMap<String, UsageEvent> = HashMap::new();
    let session: Arc<str> = Arc::from(id);
    let mut model_arc: Option<Arc<str>> = None;

    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end();

        // `custom-title` (renomeado pelo usuário) e `ai-title` (gerado e refeito pelo Claude
        // conforme a conversa avança): vale o que aparece por último no arquivo.
        let title_key = if line.starts_with(r#"{"type":"custom-title""#) {
            Some("customTitle")
        } else if line.starts_with(r#"{"type":"ai-title""#) {
            Some("aiTitle")
        } else {
            None
        };
        if let Some(key) = title_key {
            if let Some(t) = json_str(line, key) {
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
        // Subagentes (`isSidechain`) podem rodar em pasta própria. O JSON só é interpretado
        // quando a pasta muda.
        if let Some(raw) = raw_str_field(line, "cwd")
            && last_dir.as_ref().is_none_or(|(last, _)| last != raw)
            && !line.contains(r#""isSidechain":true"#)
            && let Some(dir) = json_str(line, "cwd")
        {
            last_dir = Some((raw.to_string(), PathBuf::from(dir)));
        }
        if first_prompt.is_none() && line.contains(r#""type":"user""#) {
            first_prompt = prompt_from_user_line(line);
        }
        if line.contains(r#""type":"assistant""#)
            && let Ok(a) = serde_json::from_str::<AssistantLine>(line)
            && let Some(msg) = a.message
            && let Some(m) = msg.model
            && !m.starts_with('<')
        {
            if let (Some(usage), Some(at)) = (&msg.usage, a.timestamp) {
                let model_arc = match &model_arc {
                    Some(arc) if **arc == *m => arc.clone(),
                    _ => {
                        let arc: Arc<str> = Arc::from(m.as_str());
                        model_arc = Some(arc.clone());
                        arc
                    }
                };
                let key = a.request_id.or(msg.id).unwrap_or_else(|| at.to_rfc3339());
                costs.insert(
                    key,
                    UsageEvent {
                        at,
                        provider: Provider::Claude,
                        usd: claude_cost::message_cost(&m, usage),
                        tokens: usage.tokens(),
                        model: model_arc,
                        session: session.clone(),
                        project: Arc::from(""),
                    },
                );
            }
            model = Some(m);
        }
    }

    let mut costs: Vec<UsageEvent> = costs.into_values().collect();
    costs.sort_by_key(|c| c.at);
    if let Some(cwd) = &cwd {
        let project: Arc<str> = Arc::from(cwd.to_string_lossy().as_ref());
        for c in &mut costs {
            c.project = project.clone();
        }
    }
    let Some(cwd) = cwd else {
        return ParsedFile {
            thread: None,
            costs,
        };
    };
    // Gasto da sessão: a soma por resposta; sem `usage`, o `cost-state` do próprio Claude.
    let cost_usd = if costs.iter().all(|c| c.usd.is_none()) {
        last_cost_line.and_then(|l| {
            serde_json::from_str::<Value>(&l)
                .ok()?
                .get("totalCostUSD")?
                .as_f64()
        })
    } else {
        Some(costs.iter().filter_map(|c| c.usd).sum())
    };
    let work_dir = last_dir.map(|(_, dir)| dir).filter(|dir| *dir != cwd);
    let parse_ts = |s: &str| DateTime::parse_from_rfc3339(s).ok().map(|d| d.to_utc());

    let thread = Thread {
        provider: Provider::Claude,
        account_id: None,
        id: id.to_string(),
        // Vazio sem título nem primeira mensagem: o app traduz (`model::localize_untitled`).
        title: title.or(first_prompt).unwrap_or_default(),
        cwd,
        created_at: first_ts.as_deref().and_then(parse_ts),
        last_activity: last_ts.as_deref().and_then(parse_ts).unwrap_or(modified),
        model,
        cost_usd,
        work_dir,
    };
    ParsedFile {
        thread: Some(thread),
        costs,
    }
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
        || v.get("isSynthetic").and_then(Value::as_bool) == Some(true)
        || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || v.get("sourceToolUseID").and_then(Value::as_str).is_some()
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
    } else if text.starts_with('<') || text.starts_with("Base directory for this skill:") {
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
    fn ai_title_mais_recente_vence_a_primeira_mensagem() {
        let com_ai: String = SESSAO
            .lines()
            .filter(|l| !l.contains("custom-title"))
            .chain([
                r#"{"type":"ai-title","aiTitle":"Primeiro título","sessionId":"s1"}"#,
                r#"{"type":"ai-title","aiTitle":"Título refeito","sessionId":"s1"}"#,
            ])
            .map(|l| format!("{l}\n"))
            .collect();
        let t = parse_session("s1", com_ai.as_bytes(), mtime()).unwrap();
        assert_eq!(t.title, "Título refeito");
    }

    #[test]
    fn guarda_a_ultima_pasta_do_agente_sem_mudar_a_da_conversa() {
        let linha = |cwd: &str, extra: &str| {
            let cwd = cwd.replace('\\', r"\\");
            format!(
                r#"{{"parentUuid":null,{extra}"type":"user","cwd":"{cwd}","timestamp":"2026-12-01T10:00:00Z","message":{{"role":"user","content":"oi"}}}}"#
            )
        };
        let ler = |linhas: &[String]| {
            parse_file("s", linhas.join("\n").as_bytes(), Utc::now())
                .thread
                .unwrap()
        };
        let (raiz, tarefa) = (r"C:\proj", r"C:\tarefa");
        let mut linhas = vec![linha(raiz, "")];
        assert_eq!(ler(&linhas).work_dir, None);
        linhas.push(linha(tarefa, ""));
        let thread = ler(&linhas);
        assert_eq!(
            thread.cwd,
            PathBuf::from(raiz),
            "retomar usa a pasta inicial"
        );
        assert_eq!(thread.work_dir, Some(PathBuf::from(tarefa)));
        // Subagente em outra pasta não move a conversa; voltar para a inicial desfaz.
        linhas.push(linha(r"C:\outra", r#""isSidechain":true,"#));
        assert_eq!(ler(&linhas).work_dir, Some(PathBuf::from(tarefa)));
        linhas.push(linha(raiz, ""));
        assert_eq!(ler(&linhas).work_dir, None);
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

    #[test]
    fn gasto_por_resposta_deduplicado_pelo_request_id() {
        let linha = |req: &str, out: u64| {
            format!(
                r#"{{"parentUuid":"x","type":"assistant","requestId":"{req}","message":{{"id":"m{req}","model":"claude-sonnet-5-5","usage":{{"input_tokens":0,"output_tokens":{out}}}}},"timestamp":"2026-11-20T10:05:00.000Z","cwd":"D:/x","sessionId":"s"}}"#
            )
        };
        // A resposta "a" aparece duas vezes (dois blocos); vale a última.
        let texto = [
            linha("a", 100_000),
            linha("a", 200_000),
            linha("b", 100_000),
        ]
        .join("\n");
        let parsed = parse_file("s", texto.as_bytes(), mtime());
        assert_eq!(parsed.costs.len(), 2);
        // 300 mil tokens de saída do Sonnet a $10/MTok = $3.
        let total: f64 = parsed.costs.iter().filter_map(|c| c.usd).sum();
        assert!((total - 3.0).abs() < 1e-9, "{total}");
        assert_eq!(parsed.thread.unwrap().cost_usd, Some(total));
    }

    #[test]
    fn evento_traz_tokens_modelo_sessao_e_projeto() {
        let linha = r#"{"parentUuid":"x","type":"assistant","requestId":"r1","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":300,"cache_creation_input_tokens":40,"cache_creation":{"ephemeral_5m_input_tokens":15,"ephemeral_1h_input_tokens":25}}},"timestamp":"2026-11-20T10:05:00.000Z","cwd":"D:/projeto-exemplo","sessionId":"s"}"#;
        let parsed = parse_file("sessao-1", linha.as_bytes(), mtime());
        let [e] = parsed.costs.as_slice() else {
            panic!("esperava 1 evento");
        };
        assert_eq!(
            (
                e.tokens.input,
                e.tokens.output,
                e.tokens.cache_read,
                e.tokens.cache_write
            ),
            (10, 20, 300, 40)
        );
        assert_eq!(&*e.model, "claude-opus-5-5");
        assert_eq!(&*e.session, "sessao-1");
        assert_eq!(&*e.project, "D:/projeto-exemplo");
        assert_eq!(e.provider, Provider::Claude);
        assert!(e.usd.is_some());
    }

    #[test]
    fn modelo_sem_preco_vira_evento_sem_usd_e_usa_o_cost_state() {
        let linhas = [
            r#"{"type":"cost-state","totalCostUSD":1.5}"#,
            r#"{"parentUuid":"x","type":"assistant","requestId":"r1","message":{"id":"m1","model":"modelo-desconhecido","usage":{"input_tokens":5,"output_tokens":6}},"timestamp":"2026-11-20T10:05:00.000Z","cwd":"D:/x","sessionId":"s"}"#,
        ]
        .join("
");
        let parsed = parse_file("s", linhas.as_bytes(), mtime());
        assert_eq!(parsed.costs.len(), 1);
        assert_eq!(parsed.costs[0].usd, None);
        assert_eq!(
            parsed.costs[0].tokens.input + parsed.costs[0].tokens.output,
            11
        );
        assert_eq!(parsed.thread.unwrap().cost_usd, Some(1.5));
    }
}
