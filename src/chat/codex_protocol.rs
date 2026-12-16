//! Tipos e helpers JSON-RPC 2.0 do protocolo experimental `codex app-server`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo<'a> {
    pub name: &'a str,
    pub title: &'a str,
    pub version: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams<'a> {
    pub client_info: ClientInfo<'a>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InitializeResponse {
    pub user_agent: String,
    pub codex_home: String,
    pub platform_family: String,
    pub platform_os: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub supported_reasoning_efforts: Vec<ReasoningEffort>,
    pub default_reasoning_effort: String,
    pub input_modalities: Vec<String>,
    pub is_default: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReasoningEffort {
    pub reasoning_effort: String,
    pub description: String,
}

/// Aceita as duas formas vistas no app-server: lista direta e resposta envelopada em `data`.
pub fn parse_model_list(value: Value) -> Result<Vec<ModelInfo>, serde_json::Error> {
    let models = match &value {
        Value::Object(object) => object
            .get("data")
            .or_else(|| object.get("models"))
            .cloned()
            .unwrap_or(value),
        _ => value,
    };
    serde_json::from_value(models)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInvocation {
    pub name: String,
    pub path: std::path::PathBuf,
}

impl SkillInvocation {
    pub fn matches_draft(&self, draft: &str) -> bool {
        draft
            .split_whitespace()
            .any(|word| word.strip_prefix('$').is_some_and(|name| name == self.name))
    }
}

#[derive(Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub path: std::path::PathBuf,
    pub enabled: bool,
}

#[derive(Deserialize)]
pub struct SkillsList {
    pub data: Vec<ProjectSkills>,
}

#[derive(Deserialize)]
pub struct ProjectSkills {
    pub skills: Vec<SkillInfo>,
    #[serde(default)]
    pub errors: Vec<SkillLoadError>,
}

#[derive(Deserialize)]
pub struct SkillLoadError {
    pub message: String,
}

pub fn parse_context_usage(params: &Value) -> Option<(u64, u64)> {
    let usage = params.get("tokenUsage")?;
    let used = usage.get("last")?.get("totalTokens")?.as_u64()?;
    let window = usage.get("modelContextWindow")?.as_u64()?;
    (window > 0).then_some((used, window))
}

/// Total acumulado da conversa (entrada, inclusive cache, mais saída).
pub fn parse_thread_tokens(params: &Value) -> Option<u64> {
    params
        .get("tokenUsage")?
        .get("total")?
        .get("totalTokens")?
        .as_u64()
}

pub fn request(id: Value, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexto_usa_a_ultima_amostra_e_ignora_o_total_acumulado() {
        let mut params = json!({"tokenUsage": {
            "total": {"totalTokens": 1_460_686},
            "last": {"totalTokens": 80_767},
            "modelContextWindow": 475_000
        }});
        assert_eq!(parse_context_usage(&params), Some((80_767, 475_000)));
        // O total acumulado mede o turno da orquestração (diferença entre o fim e o começo).
        assert_eq!(parse_thread_tokens(&params), Some(1_460_686));
        params["tokenUsage"]["last"] = Value::Null;
        assert_eq!(parse_context_usage(&params), None);
    }

    #[test]
    fn initialize_fixture_e_model_list_sao_desserializados() {
        let init: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/codex/initialize.json"))
                .unwrap();
        let init: InitializeResponse = serde_json::from_value(init["result"].clone()).unwrap();
        assert_eq!(
            init.user_agent,
            "Codex Desktop/0.173.0-alpha.4.1 (Windows; x86_64) client (prumo; 0.7.0)"
        );
        assert_eq!(init.platform_family, "windows");

        let list: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/codex/model-list.json"))
                .unwrap();
        let models = parse_model_list(list["result"].clone()).unwrap();
        assert_eq!(models[0].id, "gpt-6.2-sol");
        assert_eq!(
            models[0].supported_reasoning_efforts[0].reasoning_effort,
            "low"
        );
        assert!(models[0].input_modalities.contains(&"image".to_string()));
    }

    #[test]
    fn helpers_produzem_envelopes_jsonrpc() {
        assert_eq!(request(json!(2), "ping", json!({}))["jsonrpc"], "2.0");
        assert!(notification("initialized", json!({}))["id"].is_null());
        assert_eq!(response(json!(2), json!(true))["result"], true);
        assert_eq!(
            error_response(json!(2), -32600, "inválido")["error"]["code"],
            -32600
        );
    }
}
