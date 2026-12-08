//! Tokens por turno do Codex, lidos dos `rollout-*.jsonl` em `~/.codex/sessions/AAAA/MM/DD/` (e
//! `archived_sessions`). Só leitura; o `auth.json` da mesma pasta nunca é aberto.
//!
//! Registros usados:
//! - `session_meta`: `id` e `cwd` da conversa;
//! - `turn_context`: `model` do turno (vale o último antes do evento);
//! - `event_msg` com `payload.type == "token_count"`: `last_token_usage` do turno. O evento às
//!   vezes se repete idêntico, então só conta quando o `total_token_usage` acumulado muda; com
//!   `info: null` o evento só traz a cota e é ignorado.
//!
//! Some-se `last_token_usage`, não o total acumulado: numa conversa bifurcada o primeiro evento já
//! traz o total herdado da conversa-mãe (verificado nos dados reais: 1,86 M de tokens a mais
//! num único arquivo), que seria contado duas vezes.
//!
//! No Codex o `input_tokens` **inclui** o cache (`total = input + output`, e o raciocínio já está
//! em `output`). Por isso a entrada "nova" é `input − cache lido − cache escrito`. O `usd` vem de
//! `codex_cost` (custo equivalente em API) e fica `None` para modelo sem preço.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::model::{Provider, Tokens, UsageEvent};

/// `CODEX_HOME` ou `~/.codex`.
pub fn codex_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CODEX_HOME") {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|b| b.home_dir().join(".codex"))
}

#[derive(Default)]
pub struct CodexTokenCache {
    entries: HashMap<PathBuf, (SystemTime, u64, Vec<UsageEvent>)>,
}

impl CodexTokenCache {
    /// Relê só os rollouts que mudaram desde a última chamada.
    pub fn scan(&mut self, codex_dir: &Path) -> Vec<UsageEvent> {
        let mut seen = Vec::new();
        for dir in ["sessions", "archived_sessions"] {
            for file in rollout_files(&codex_dir.join(dir)) {
                let Ok(meta) = file.metadata() else { continue };
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                let fresh = self
                    .entries
                    .get(&file)
                    .is_some_and(|(m, len, _)| *m == modified && *len == meta.len());
                if !fresh {
                    let events = File::open(&file)
                        .map(|f| parse_rollout(&stem(&file), BufReader::new(f)))
                        .unwrap_or_default();
                    self.entries
                        .insert(file.clone(), (modified, meta.len(), events));
                }
                seen.push(file);
            }
        }
        self.entries.retain(|path, _| seen.contains(path));
        let mut all: Vec<UsageEvent> = self
            .entries
            .values()
            .flat_map(|(_, _, e)| e.iter().cloned())
            .collect();
        all.sort_by_key(|e| e.at);
        all
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `rollout-*.jsonl` em qualquer profundidade (as pastas são `AAAA/MM/DD`).
fn rollout_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(items) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            let is_rollout = path.extension().is_some_and(|e| e == "jsonl")
                && path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("rollout-"));
            if is_rollout {
                out.push(path);
            } else if path.is_dir() {
                pending.push(path);
            }
        }
    }
    out
}

#[derive(Deserialize)]
struct Line {
    timestamp: Option<DateTime<Utc>>,
    payload: Option<Payload>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    info: Option<Info>,
}

#[derive(Deserialize)]
struct Info {
    total_token_usage: Option<RawUsage>,
    last_token_usage: Option<RawUsage>,
    model_context_window: Option<u64>,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(default)]
struct RawUsage {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
}

impl RawUsage {
    fn tokens(self) -> Tokens {
        Tokens {
            input: self
                .input_tokens
                .saturating_sub(self.cached_input_tokens + self.cache_write_input_tokens),
            output: self.output_tokens,
            cache_read: self.cached_input_tokens,
            cache_write: self.cache_write_input_tokens,
        }
    }
}

pub fn parse_rollout(file_id: &str, reader: impl BufRead) -> Vec<UsageEvent> {
    let mut session: Arc<str> = Arc::from(file_id);
    let mut project: Arc<str> = Arc::from("");
    let mut model: Arc<str> = Arc::from("");
    let mut last_total: Option<u64> = None;
    let mut out = Vec::new();

    for line in reader.lines().map_while(Result::ok) {
        // Filtro barato: os rollouts têm dezenas de MB e quase tudo é conteúdo de conversa.
        let interesting = line.contains(r#""type":"token_count""#)
            || line.starts_with(r#"{"timestamp":"#)
                && (line.contains(r#","type":"session_meta""#)
                    || line.contains(r#","type":"turn_context""#));
        if !interesting {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            continue;
        };
        let Some(payload) = parsed.payload else {
            continue;
        };
        if line.contains(r#","type":"session_meta""#) && payload.kind.is_empty() {
            if let Some(id) = payload.id {
                session = Arc::from(id.as_str());
            }
            if let Some(cwd) = payload.cwd {
                project = Arc::from(cwd.as_str());
            }
            continue;
        }
        if line.contains(r#","type":"turn_context""#) && payload.kind.is_empty() {
            if let Some(m) = payload.model {
                model = Arc::from(m.as_str());
            }
            if let Some(cwd) = payload.cwd {
                project = Arc::from(cwd.as_str());
            }
            continue;
        }
        if payload.kind != "token_count" {
            continue;
        }
        let (Some(at), Some(info)) = (parsed.timestamp, payload.info) else {
            continue;
        };
        let (Some(total), Some(last)) = (info.total_token_usage, info.last_token_usage) else {
            continue;
        };
        if last_total == Some(total.total_tokens) {
            continue;
        }
        last_total = Some(total.total_tokens);
        let tokens = last.tokens();
        out.push(UsageEvent {
            at,
            provider: Provider::Codex,
            usd: super::codex_cost::turn_cost(&model, &tokens),
            tokens,
            model: model.clone(),
            session: session.clone(),
            project: project.clone(),
        });
    }
    out
}

/// Lê o último `(tokens_usados, janela)` de um rollout do Codex pelo `thread_id` (só leitura).
pub fn read_thread_context(codex_dir: &Path, thread_id: &str) -> Option<(u64, u64)> {
    if thread_id.is_empty() {
        return None;
    }
    for dir in ["sessions", "archived_sessions"] {
        for file in rollout_files(&codex_dir.join(dir)) {
            if file
                .file_name()
                .is_some_and(|n| n.to_string_lossy().contains(thread_id))
                && let Ok(f) = File::open(&file)
                && let Some(ctx) = parse_rollout_context(BufReader::new(f))
            {
                return Some(ctx);
            }
        }
    }
    None
}

pub fn parse_rollout_context(reader: impl BufRead) -> Option<(u64, u64)> {
    let mut last_ctx = None;
    for line in reader.lines().map_while(Result::ok) {
        if !line.contains(r#""type":"token_count""#) {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            continue;
        };
        let Some(payload) = parsed.payload else {
            continue;
        };
        if payload.kind != "token_count" {
            continue;
        }
        let Some(info) = payload.info else {
            continue;
        };
        if let (Some(last), Some(window)) = (info.last_token_usage, info.model_context_window)
            && window > 0
            && last.total_tokens > 0
        {
            last_ctx = Some((last.total_tokens, window));
        }
    }
    last_ctx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<UsageEvent> {
        let texto = include_str!("../../tests/fixtures/codex/rollout-tokens.jsonl");
        parse_rollout("arquivo", texto.as_bytes())
    }

    #[test]
    fn ignora_info_nulo_e_evento_repetido() {
        assert_eq!(fixture().len(), 2);
    }

    #[test]
    fn separa_o_cache_da_entrada() {
        let e = &fixture()[0];
        // input 1000 inclui 400 de cache lido e 100 de escrita.
        assert_eq!(
            (
                e.tokens.input,
                e.tokens.output,
                e.tokens.cache_read,
                e.tokens.cache_write
            ),
            (500, 50, 400, 100)
        );
        assert_eq!(e.tokens.total(), 1050);
    }

    #[test]
    fn soma_dos_turnos_fecha_com_o_total_acumulado() {
        let total: u64 = fixture().iter().map(|e| e.tokens.total()).sum();
        assert_eq!(total, 1050 + 2150);
    }

    #[test]
    fn traz_sessao_projeto_e_o_modelo_do_turno() {
        let eventos = fixture();
        assert_eq!(&*eventos[0].session, "sessao-codex-1");
        assert_eq!(&*eventos[0].project, "D:\\projeto-exemplo");
        assert_eq!(&*eventos[0].model, "gpt-exemplo");
        assert_eq!(&*eventos[1].model, "gpt-exemplo-mini");
        assert_eq!(eventos[0].provider, Provider::Codex);
        // `gpt-exemplo` não tem preço conhecido: o turno fica sem custo.
        assert_eq!(eventos[0].usd, None);
    }

    #[test]
    fn modelo_com_preco_conhecido_ganha_custo() {
        let texto = include_str!("../../tests/fixtures/codex/rollout-tokens.jsonl")
            .replace("gpt-exemplo-mini", "gpt-6-luna");
        let eventos = parse_rollout("arquivo", texto.as_bytes());
        let t = eventos[1].tokens;
        let esperado = (t.input + t.cache_write) as f64 * 0.10 / 1e6
            + t.cache_read as f64 * 0.01 / 1e6
            + t.output as f64 * 0.50 / 1e6;
        assert!((eventos[1].usd.unwrap() - esperado).abs() < 1e-12);
        assert!(eventos[1].usd.unwrap() > 0.0);
    }

    #[test]
    fn cache_so_relê_arquivos_alterados() {
        let dir = std::env::temp_dir().join(format!("prumo-codex-tokens-{}", std::process::id()));
        let dia = dir.join("sessions/2026/11/20");
        std::fs::create_dir_all(&dia).unwrap();
        let arquivo = dia.join("rollout-2026-11-20T10-00-00-abc.jsonl");
        std::fs::write(
            &arquivo,
            include_str!("../../tests/fixtures/codex/rollout-tokens.jsonl"),
        )
        .unwrap();
        std::fs::write(dia.join("outro.jsonl"), "{}").unwrap();
        let mut cache = CodexTokenCache::default();
        assert_eq!(cache.scan(&dir).len(), 2);
        assert_eq!(cache.scan(&dir).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(cache.scan(&dir).is_empty());
    }
}
