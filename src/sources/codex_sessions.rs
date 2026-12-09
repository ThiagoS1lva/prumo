//! Lista conversas do Codex pela API pública do app-server.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::model::{Provider, Thread};
use crate::sources::SourceError;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ThreadPage {
    data: Vec<CodexThread>,
    next_cursor: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CodexThread {
    id: String,
    cwd: String,
    name: Option<String>,
    preview: String,
    created_at: Option<i64>,
    updated_at: Option<i64>,
    model: Option<String>,
    source: Value,
    ephemeral: bool,
}

pub fn parse_page(value: Value) -> Result<(Vec<Thread>, Option<String>), SourceError> {
    let page: ThreadPage = serde_json::from_value(value).map_err(|error| {
        SourceError::new(format!("Lista de conversas do Codex inválida: {error}"))
    })?;
    let threads = page
        .data
        .into_iter()
        .filter_map(|thread| {
            let is_subagent = thread
                .source
                .as_str()
                .is_some_and(|source| source.to_ascii_lowercase().starts_with("subagent"))
                || thread.source.get("subagent").is_some()
                || thread.source.get("subAgent").is_some();
            if thread.ephemeral || is_subagent || thread.id.is_empty() {
                return None;
            }
            let cwd = std::path::PathBuf::from(thread.cwd);
            if cwd.as_os_str().is_empty() {
                return None;
            }
            let created_at = thread
                .created_at
                .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0));
            let last_activity = thread
                .updated_at
                .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0))
                .or(created_at)
                .unwrap_or_else(Utc::now);
            let title = thread
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| thread.preview.trim());
            Some(Thread {
                provider: Provider::Codex,
                account_id: None,
                id: thread.id,
                title: if title.is_empty() {
                    "Conversa Codex"
                } else {
                    title
                }
                .to_string(),
                cwd,
                created_at,
                last_activity,
                model: thread.model,
                cost_usd: None,
            })
        })
        .collect();
    Ok((threads, page.next_cursor))
}

pub fn list(rpc: &mut crate::sources::codex_rpc::CodexRpc) -> Result<Vec<Thread>, SourceError> {
    let mut cursor: Option<String> = None;
    let mut seen_cursors = std::collections::HashSet::new();
    let mut seen_threads = std::collections::HashSet::new();
    let mut all = Vec::new();
    for page_index in 0..100 {
        let mut params = serde_json::json!({ "limit": 100, "sortKey": "updated_at" });
        if let Some(value) = &cursor {
            params["cursor"] = Value::String(value.clone());
        }
        let response = rpc
            .request("thread/list", params, std::time::Duration::from_secs(15))
            .map_err(|error| SourceError::new(error.to_string()).check_login(Provider::Codex))?;
        let (page, next) = parse_page(response)?;
        all.extend(
            page.into_iter()
                .filter(|thread| seen_threads.insert(thread.id.clone())),
        );
        let Some(next) = next.filter(|value| !value.is_empty()) else {
            break;
        };
        if page_index == 99 {
            return Err(SourceError::new(
                "A lista de conversas do Codex excedeu 100 páginas",
            ));
        }
        if !seen_cursors.insert(next.clone()) {
            return Err(SourceError::new(
                "O Codex repetiu o cursor ao listar conversas",
            ));
        }
        cursor = Some(next);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtra_conversas_efemeras_e_subagentes_e_mantem_paginacao() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/codex/thread-list.json"))
                .unwrap();
        let (threads, cursor) = parse_page(fixture["result"].clone()).unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].provider, Provider::Codex);
        assert_eq!(threads[0].title, "Conversa de exemplo");
        assert_eq!(threads[0].key(), "codex:thread_example");
        assert_eq!(cursor.as_deref(), Some("cursor-2"));
    }

    #[test]
    fn lista_conversas_sem_titulo_e_com_source_estruturado() {
        let (threads, _) = parse_page(serde_json::json!({
            "data": [
                {"id": "nova", "cwd": "C:/prumo", "name": null, "preview": "Olá", "source": "vscode"},
                {"id": "antiga", "cwd": "C:/prumo", "name": "Histórico", "source": {"custom": "appServer"}},
                {"id": "agente", "cwd": "C:/prumo", "name": null, "source": {"subagent": "review"}}
            ]
        }))
        .unwrap();
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].title, "Olá");
        assert_eq!(threads[1].title, "Histórico");
    }
}
