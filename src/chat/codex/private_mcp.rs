//! Servidores MCP privados da sessão (ponte da orquestração) no `codex app-server`.
//!
//! Entram como servidores novos pelos `-c` (`url`, ferramentas liberadas e aprovadas). Os
//! cabeçalhos, que levam a credencial, vão por `env_http_headers`: o `-c` só traz o nome da
//! variável, e o valor fica no ambiente deste processo, fora da linha de comando.

use crate::chat::backend::PrivateMcp;

/// O Codex usa o nome como chave TOML sem aspas (`mcp_servers.<nome>.url`).
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Argumentos `-c` e variáveis de ambiente (nome, valor) para o processo.
pub(crate) type Overrides = (Vec<String>, Vec<(String, String)>);

/// `-c` e variáveis de ambiente que acrescentam os servidores privados.
pub(crate) fn overrides(list: &[PrivateMcp]) -> anyhow::Result<Overrides> {
    let mut args = Vec::new();
    let mut env = Vec::new();
    for server in list {
        if !valid_name(&server.name) {
            anyhow::bail!("nome de servidor MCP privado inválido: {:?}", server.name);
        }
        let key = format!("mcp_servers.{}", server.name);
        let mut push = |field: &str, value: toml::Value| {
            args.push("-c".to_string());
            args.push(format!("{key}.{field}={value}"));
        };
        push("url", toml::Value::String(server.url.clone()));
        let mut headers = toml::Table::new();
        for (i, (header, value)) in server.headers.iter().enumerate() {
            let var = format!(
                "PRUMO_MCP_{}_{i}",
                server.name.to_ascii_uppercase().replace('-', "_")
            );
            headers.insert(header.clone(), toml::Value::String(var.clone()));
            env.push((var, value.clone()));
        }
        if !headers.is_empty() {
            push("env_http_headers", toml::Value::Table(headers));
        }
        let tools = server
            .tools
            .iter()
            .map(|t| toml::Value::String(t.clone()))
            .collect();
        push("enabled_tools", toml::Value::Array(tools));
        // As ferramentas da ponte já foram autorizadas ao iniciar a execução.
        push(
            "default_tools_approval_mode",
            toml::Value::String("approve".into()),
        );
    }
    Ok((args, env))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> PrivateMcp {
        PrivateMcp {
            name: "ponte_teste".into(),
            url: "http://127.0.0.1:4321/mcp".into(),
            headers: [("Authorization".to_string(), "Bearer segredo".to_string())].into(),
            tools: vec!["delegate_task".into(), "get_status".into()],
        }
    }

    #[test]
    fn credencial_vai_no_ambiente_e_nao_nos_argumentos() {
        let (args, env) = overrides(&[bridge()]).unwrap();
        assert!(args.iter().all(|a| !a.contains("segredo")), "{args:?}");
        assert_eq!(
            env,
            [(
                "PRUMO_MCP_PONTE_TESTE_0".to_string(),
                "Bearer segredo".to_string()
            )]
        );
        let values: Vec<&String> = args.iter().skip(1).step_by(2).collect();
        assert_eq!(
            values,
            [
                r#"mcp_servers.ponte_teste.url="http://127.0.0.1:4321/mcp""#,
                r#"mcp_servers.ponte_teste.env_http_headers={ Authorization = "PRUMO_MCP_PONTE_TESTE_0" }"#,
                r#"mcp_servers.ponte_teste.enabled_tools=["delegate_task", "get_status"]"#,
                r#"mcp_servers.ponte_teste.default_tools_approval_mode="approve""#,
            ]
        );
        assert!(args.iter().step_by(2).all(|a| a == "-c"));
    }

    #[test]
    fn sem_servidor_privado_nada_muda_e_nome_invalido_falha() {
        assert_eq!(overrides(&[]).unwrap(), (vec![], vec![]));
        let mut bad = bridge();
        bad.name = "ponte.teste".into();
        assert!(overrides(&[bad]).is_err());
    }
}
