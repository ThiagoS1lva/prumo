//! Modelos que os próprios CLIs anunciam, para o seletor não depender de uma lista fixa no código
//! (que deixava de fora modelo novo, como o Gemini Helium do `agy`, até sair outra versão do
//! Prumo). Fontes, sem gastar cota:
//! - Claude: o campo `models` da resposta ao `initialize` do `stream-json`, na mesma sonda dos
//!   comandos `/` (`commands::probe_claude_init`).
//! - Antigravity: `agy models`, que só lista (nenhum turno), na desktop invisível como a sonda de
//!   `/usage`. Ele traz uma linha por modelo e esforço (`gemini-4-neon-high`); o `agy acp` usa o
//!   modelo-base (`gemini-4-neon`) e o esforço à parte (`thought_level`), então os esforços são
//!   juntados.
//!
//! O worker (`worker::models`) grava o resultado aqui no início e a cada "Atualizar" das
//! Configurações; enquanto não chega (ou se a sonda falhar), vale a lista fixa (`chat::MODELS`,
//! `chat::acp::DEFAULT_AGY_MODELS`). O estado de cada leitura (`Status`) vale também para o
//! Codex, cuja lista fica no app (`PrumoApp::codex_models`).

use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use chrono::{DateTime, Local};
use serde_json::Value;

use super::{SourceError, agy_accounts, probe};
use crate::model::Provider;

/// `(id, rótulo)` de cada modelo, na ordem do CLI.
pub type Models = Vec<(String, String)>;

static CLAUDE: RwLock<Models> = RwLock::new(Vec::new());
static AGY: RwLock<Models> = RwLock::new(Vec::new());

fn slot(provider: Provider) -> Option<&'static RwLock<Models>> {
    match provider {
        Provider::Claude => Some(&CLAUDE),
        Provider::Antigravity => Some(&AGY),
        Provider::Codex | Provider::Opencode => None,
    }
}

/// Guarda a lista anunciada pelo CLI. Lista vazia não apaga a anterior.
pub fn set(provider: Provider, models: Models) {
    if models.is_empty() {
        return;
    }
    if let Some(lock) = slot(provider)
        && let Ok(mut guard) = lock.write()
    {
        *guard = models;
    }
}

/// A lista anunciada pelo CLI, ou vazia se ainda não chegou.
pub fn get(provider: Provider) -> Models {
    slot(provider)
        .and_then(|lock| lock.read().ok().map(|guard| guard.clone()))
        .unwrap_or_default()
}

/// Situação da última leitura de modelos de um provider, para as Configurações.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub loading: bool,
    /// Quando a última leitura terminou com sucesso.
    pub at: Option<DateTime<Local>>,
    pub count: usize,
    /// Erro da última leitura; a lista anterior continua valendo.
    pub error: Option<String>,
}

const IDLE: Status = Status {
    loading: false,
    at: None,
    count: 0,
    error: None,
};
static STATUS: Mutex<[Status; 4]> = Mutex::new([IDLE; 4]);

fn index(provider: Provider) -> usize {
    Provider::ALL
        .iter()
        .position(|p| *p == provider)
        .unwrap_or(0)
}

/// Marca o começo de uma leitura (o botão fica desativado até `finish`).
pub fn begin(provider: Provider) {
    if let Ok(mut all) = STATUS.lock() {
        all[index(provider)].loading = true;
    }
}

/// Registra o fim de uma leitura: `Ok(n)` com a quantidade de modelos lidos, ou o erro.
pub fn finish(provider: Provider, result: Result<usize, String>) {
    if let Ok(mut all) = STATUS.lock() {
        let status = &mut all[index(provider)];
        status.loading = false;
        match result {
            Ok(count) => {
                status.at = Some(Local::now());
                status.count = count;
                status.error = None;
            }
            Err(error) => status.error = Some(error),
        }
    }
}

pub fn status(provider: Provider) -> Status {
    STATUS
        .lock()
        .map(|all| all[index(provider)].clone())
        .unwrap_or_default()
}

/// Lê o `models` da resposta ao `initialize` do `claude`. O item `default` fica de fora: o
/// seletor já tem "Padrão do Claude Code" (sem `--model`).
pub fn parse_claude(response: &Value) -> Models {
    let Some(items) = response.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Models = Vec::new();
    for item in items {
        let Some(value) = item.get("value").and_then(Value::as_str) else {
            continue;
        };
        if value.is_empty() || value == "default" || out.iter().any(|(v, _)| v == value) {
            continue;
        }
        let label = item
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|l| !l.is_empty())
            .unwrap_or(value);
        out.push((value.to_string(), label.to_string()));
    }
    out
}

const AGY_EFFORTS: [(&str, &str); 4] = [
    ("-xhigh", " (XHigh)"),
    ("-medium", " (Medium)"),
    ("-high", " (High)"),
    ("-low", " (Low)"),
];

/// Lê a saída do `agy models` (`id<TAB>rótulo` por linha) e junta os esforços no modelo-base.
pub fn parse_agy(stdout: &str) -> Models {
    let mut out: Models = Vec::new();
    for line in stdout.lines() {
        let Some((id, label)) = line.trim().split_once('\t') else {
            continue;
        };
        let (mut id, mut label) = (id.trim(), label.trim());
        for (suffix, label_suffix) in AGY_EFFORTS {
            if let Some(base) = id.strip_suffix(suffix) {
                id = base;
                label = label.strip_suffix(label_suffix).unwrap_or(label);
                break;
            }
        }
        if id.is_empty() || out.iter().any(|(v, _)| v == id) {
            continue;
        }
        let label = if label.is_empty() { id } else { label };
        out.push((id.to_string(), label.to_string()));
    }
    out
}

/// Roda `agy models` (conta padrão). Não abre conversa nem gasta cota.
pub fn fetch_agy(probe_dir: &Path) -> Result<Models, SourceError> {
    let owned_envs = agy_accounts::usage_envs(None);
    let env_refs: Vec<(&str, &std::ffi::OsStr)> = owned_envs
        .iter()
        .map(|(k, v)| (*k, v.as_os_str()))
        .collect();
    let out = probe::run_hidden(
        "agy",
        &["models"],
        probe_dir,
        &env_refs,
        Duration::from_secs(60),
    )?;
    Ok(parse_agy(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_le_os_modelos_do_initialize() {
        let raw = include_str!("../../tests/fixtures/models/claude-initialize.json");
        let response: Value = serde_json::from_str(raw).unwrap();
        let models = parse_claude(&response);
        let ids: Vec<&str> = models.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(ids.len(), 12, "o `default` fica de fora");
        assert_eq!(
            ids[..5],
            ["opus", "sonnet", "fable", "haiku", "claude-fable-5-1"]
        );
        assert_eq!(models[0].1, "Opus 5.5");
        assert_eq!(models[4].1, "Fable 5.1");
    }

    #[test]
    fn claude_sem_models_da_lista_vazia() {
        assert!(parse_claude(&serde_json::json!({"commands": []})).is_empty());
    }

    #[test]
    fn agy_junta_os_esforcos_no_modelo_base() {
        let raw = include_str!("../../tests/fixtures/models/agy-models.txt");
        let models = parse_agy(raw);
        let ids: Vec<&str> = models.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(
            ids,
            [
                "gemini-4-neon",
                "gemini-4-carbon",
                "gemini-helium",
                "gemini-4-hydrogen",
                "gemini-pro-orchestrator-neon",
                "gemini-pro-orchestrator",
                "claude-opus-5-5",
                "claude-sonnet-5-5",
            ]
        );
        assert_eq!(models[2].1, "Gemini Helium");
        assert_eq!(models[5].1, "Orchestrator (Carbon)");
    }

    /// Sondagens reais (0 tokens): `initialize` do `claude` e `agy models`.
    #[test]
    #[ignore]
    fn dados_reais_modelos_dos_clis() {
        let dir = std::env::temp_dir().join("prumo-modelos-teste");
        std::fs::create_dir_all(&dir).unwrap();
        let response = super::super::commands::probe_claude_init(&dir).unwrap();
        println!("claude: {:#?}", response.as_ref().map(parse_claude));
        println!("agy: {:#?}", fetch_agy(&dir));
    }

    #[test]
    fn codex_e_opencode_nao_usam_este_cache() {
        set(Provider::Codex, vec![("x".into(), "X".into())]);
        assert!(get(Provider::Codex).is_empty());
    }
}
