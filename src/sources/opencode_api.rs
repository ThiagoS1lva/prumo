//! Catálogo do diretório pelo CLI oficial. Descartamos as configurações privadas da resposta.
use super::probe;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(Debug, Default)]
pub struct Catalog {
    pub models: BTreeMap<String, Model>,
    pub agents: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct Model {
    pub label: String,
    pub variants: Vec<String>,
}

fn field<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    row.get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn rows(v: &Value) -> Option<&[Value]> {
    Some(v.get("data").unwrap_or(v).as_array()?.as_slice())
}

fn parse(models: &Value, agents: &Value) -> Option<Catalog> {
    let mut catalog = Catalog::default();
    for row in rows(models)? {
        let (Some(provider), Some(id)) = (
            field(row, "providerID"),
            field(row, "id").or_else(|| field(row, "modelID")),
        ) else {
            continue;
        };
        if row["enabled"] == false || row["hidden"] == true || row["disabled"] == true {
            continue;
        }
        let mut variants = Vec::new();
        for v in row["variants"].as_array().into_iter().flatten() {
            if let Some(key) = field(v, "id").or_else(|| v.as_str())
                && !key.is_empty()
                && key != "default"
                && v["disabled"] != true
                && !variants.iter().any(|s| s == key)
            {
                variants.push(key.to_owned());
            }
        }
        catalog
            .models
            .entry(format!("{provider}/{id}"))
            .or_insert(Model {
                label: field(row, "name").unwrap_or(id).to_owned(),
                variants,
            });
    }
    for row in rows(agents)? {
        let Some(id) = field(row, "id") else { continue };
        if !matches!(field(row, "mode"), Some("primary" | "all"))
            || row["hidden"] == true
            || row["disabled"] == true
            || catalog.agents.iter().any(|(key, _)| key == id)
        {
            continue;
        }
        catalog
            .agents
            .push((id.into(), field(row, "name").unwrap_or(id).into()));
    }
    Some(catalog)
}

pub fn load(binary: &Path, cwd: &Path) -> Option<Catalog> {
    if !cwd.is_absolute() || !binary.is_absolute() {
        return None;
    }
    let header = format!("x-opencode-directory:{}", cwd.to_str()?);
    let get = |route: &str| -> Option<Value> {
        let output = probe::run_raw(
            binary.to_str()?,
            &["api", "get", route, "-H", &header],
            cwd,
            Duration::from_secs(12),
        )
        .ok()?;
        if !output.success {
            return None;
        }
        serde_json::from_str(&output.stdout).ok()
    };
    parse(&get("/api/model")?, &get("/api/agent")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opencode_catalogo_filtra_e_preserva_ids_e_variantes() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/opencode/catalogo-simulado.json"
        ))
        .unwrap();
        let c = parse(&fixture["models"], &fixture["agents"]).unwrap();
        assert_eq!(c.models.len(), 3);
        assert_eq!(c.models["local/texto-fast"].variants, ["low", "high"]);
        assert!(c.models["local/texto"].variants.is_empty());
        assert!(c.models.contains_key("outro/org/texto"));
        assert_eq!(
            c.agents.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            ["build", "plan", "revisor"]
        );
        assert!(parse(&Value::Null, &fixture["agents"]).is_none());
    }

    #[test]
    #[ignore = "consulta o catálogo pelo CLI instalado, sem abrir sessão"]
    fn dados_reais_opencode_catalogo() {
        let bin = crate::sources::opencode_bin::find(None).unwrap();
        let c = load(&bin, &std::env::current_dir().unwrap()).unwrap();
        println!(
            "{} modelos, {} agentes visíveis",
            c.models.len(),
            c.agents.len()
        );
        assert!(!c.models.is_empty() && !c.agents.is_empty());
    }
}
