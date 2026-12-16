use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::super::{SourceError, codex_bin, probe};
use super::cli::{add_or_restore, build_claude_strict_config, validate_server_name};
use super::codex::{
    CODEX_LOGIN_TIMEOUT, codex_add, codex_add_args, codex_auth_status, codex_remove, confirmed,
};
use super::discover::{parse_agy_mcp_list, parse_codex_config};
use super::*;

#[test]
fn mascara_segredos_no_comando() {
    assert_eq!(
        mask_command("npx -y @upstash/context7-mcp --api-key ctx7sk-abcdefghij1234"),
        "npx -y @upstash/context7-mcp --api-key ••••1234"
    );
    assert_eq!(
        mask_command("node srv.js --token=abcdefghijkl9999 --port=3000"),
        "node srv.js --token=••••9999 --port=3000"
    );
    assert_eq!(
        mask_command("https://mcp.exemplo.com/sse?apiKey=segredo123456&x=1"),
        "https://mcp.exemplo.com/sse?apiKey=••••3456&x=1"
    );
    assert_eq!(
        mask_command("uvx servidor --verbose"),
        "uvx servidor --verbose"
    );
}

#[test]
fn parse_fixture_claude_mcp_status() {
    let raw = include_str!("../../../tests/fixtures/mcp/claude-mcp-status.json");
    let root: Value = serde_json::from_str(raw).unwrap();

    let default_list = parse_claude_mcp_status_response(&root["default"]["response"]);
    assert_eq!(default_list.len(), 1);
    assert_eq!(default_list[0].name, "supabase");
    assert_eq!(default_list[0].status, McpStatus::Pending);
    assert_eq!(default_list[0].transport.as_deref(), Some("http"));
    assert_eq!(default_list[0].scope.as_deref(), Some("user"));
    assert_eq!(
        default_list[0].url_host.as_deref(),
        Some("mcp.supabase.com")
    );

    let empty_list = parse_claude_mcp_status_response(&root["strict_empty"]["response"]);
    assert!(empty_list.is_empty());
}

#[test]
fn parse_fixture_agy_mcp_list() {
    let raw = include_str!("../../../tests/fixtures/mcp/agy-mcp-list.txt");
    let list = parse_agy_mcp_list(raw);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "supabase");
    assert_eq!(list[0].provider, Provider::Antigravity);
    assert!(list[0].enabled);
    assert_eq!(
        list[0].transport,
        McpTransport::Stdio {
            command: "npx.cmd".into(),
            args: vec![
                "-y".into(),
                "@supabase/mcp-server-supabase@latest".into(),
                "--project-ref".into(),
                "projeto-exemplo-1".into(),
            ],
            env: BTreeMap::new(),
        }
    );
    assert_eq!(list[1].name, "supabase-app");
}

#[test]
fn monta_args_do_codex_add_e_recusa_o_que_ele_nao_aceita() {
    let stdio = McpTransport::Stdio {
        command: "cmd".into(),
        args: vec!["/c".into(), "--flag".into()],
        env: BTreeMap::from([("CHAVE".into(), "valor".into())]),
    };
    assert_eq!(
        codex_add_args("meu.srv", &stdio).unwrap(),
        [
            "mcp",
            "add",
            "meu.srv",
            "--env",
            "CHAVE=valor",
            "--",
            "cmd",
            "/c",
            "--flag"
        ]
    );
    for name in ["", "com espaço", "acentuação", "-flag"] {
        assert!(codex_add_args(name, &stdio).is_err(), "{name}");
    }
    let http = |headers| McpTransport::Http {
        url: "https://example.com/mcp".into(),
        headers,
    };
    assert_eq!(
        codex_add_args("h", &http(BTreeMap::new())).unwrap(),
        ["mcp", "add", "h", "--url", "https://example.com/mcp"]
    );
    let with_header = http(BTreeMap::from([("X".into(), "1".into())]));
    assert!(codex_add_args("h", &with_header).is_err());
    let sse = McpTransport::Sse {
        url: "https://example.com/sse".into(),
        headers: BTreeMap::new(),
    };
    assert!(codex_add_args("s", &sse).is_err());
}

/// `config.toml` descartável.
struct TempConfig(PathBuf);

impl TempConfig {
    fn new(tag: &str, text: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("prumo-codex-mcp-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        Self(path)
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn exited(success: bool) -> Result<probe::ProbeOutput, probe::SpawnError> {
    Ok(probe::ProbeOutput {
        code: Some(i32::from(!success)),
        success,
        stdout: String::new(),
        stderr: String::new(),
    })
}

fn listed(status: &str) -> Result<probe::ProbeOutput, probe::SpawnError> {
    Ok(probe::ProbeOutput {
        code: Some(0),
        success: true,
        stdout: format!(
            r#"[{{"name": "outro", "auth_status": "unsupported"}},
                    {{"name": "remoto", "auth_status": "{status}"}}]"#
        ),
        stderr: String::new(),
    })
}

#[test]
fn login_do_codex_so_recusa_quem_segue_sem_login() {
    // Estado desconhecido ou novo não derruba um login que saiu com código 0.
    for status in [
        "o_auth",
        "oauth",
        "bearer_token",
        "unsupported",
        "unknown",
        "",
    ] {
        assert!(confirmed(&listed(status).unwrap(), "remoto"));
    }
    assert!(!confirmed(&listed("not_logged_in").unwrap(), "remoto"));
    // Lista que falhou não serve de prova: vale o código de saída do login.
    let mut failed = listed("not_logged_in").unwrap();
    failed.success = false;
    assert!(confirmed(&failed, "remoto"));
    assert_eq!(
        codex_auth_status(&listed("o_auth").unwrap().stdout, "remoto").as_deref(),
        Some("o_auth")
    );
    assert_eq!(codex_auth_status("não é json", "remoto"), None);
    assert_eq!(codex_auth_status("[]", "remoto"), None);
    let cli = super::CodexCli {
        binary: "codex.exe".into(),
        config: "projeto-exemplo/config.toml".into(),
    };
    assert!(cli.login_command("-x", std::path::Path::new(".")).is_err());
    let command = cli
        .login_command("supabase-app", std::path::Path::new("."))
        .unwrap();
    assert!(command.get_args().eq(["mcp", "login", "supabase-app"]));
    assert_eq!(
        command.get_envs().next().unwrap().1.unwrap(),
        "projeto-exemplo"
    );
}

#[test]
fn codex_nao_escreve_sobre_nome_existente_nem_remove_o_que_nao_existe() {
    let config = TempConfig::new(
        "recusa",
        "[mcp_servers.a]\ncommand = \"cmd\"\n[mcp_servers.b]\nenabled = false",
    );
    let stdio = McpTransport::Stdio {
        command: "outro".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    for name in ["a", "b"] {
        assert!(
            codex_add(&config.0, name, &stdio, false, |_| panic!(
                "não devia rodar"
            ))
            .is_err()
        );
    }
    assert!(codex_remove(&config.0, "c", |_| panic!("não devia rodar")).is_err());

    std::fs::write(&config.0, "isto não é toml").unwrap();
    assert!(codex_add(&config.0, "c", &stdio, false, |_| panic!("não devia rodar")).is_err());
}

#[test]
fn codex_confirma_o_resultado_pela_releitura() {
    let config = TempConfig::new("releitura", "");
    let stdio = McpTransport::Stdio {
        command: "cmd".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    let http = McpTransport::Http {
        url: "https://example.com/mcp".into(),
        headers: BTreeMap::new(),
    };
    // Código 0 sem gravar é falha.
    assert!(codex_add(&config.0, "a", &stdio, false, |_| exited(true)).is_err());
    assert!(codex_remove_after_noop(&config.0).is_err());

    // Gravado e preso no login: fica pendente, não é erro.
    let pending = codex_add(&config.0, "h", &http, false, |_| {
        std::fs::write(
            &config.0,
            "[mcp_servers.h]\nurl = \"https://example.com/mcp\"",
        )
        .unwrap();
        Err(probe::SpawnError::Timeout(CODEX_LOGIN_TIMEOUT))
    });
    assert_eq!(pending.unwrap(), CodexAdd::LoginPending);
}

/// `remove` que sai com código 0 e deixa o servidor lá.
fn codex_remove_after_noop(config: &Path) -> Result<(), SourceError> {
    std::fs::write(config, "[mcp_servers.x]\ncommand = \"cmd\"").unwrap();
    let result = codex_remove(config, "x", |_| exited(true));
    std::fs::write(config, "").unwrap();
    result
}

/// Ciclo com o `codex` instalado, numa pasta temporária:
/// `cargo test codex_cli_isolado -- --ignored --nocapture`.
#[test]
#[ignore]
fn codex_cli_isolado() {
    let temp = TempConfig::new("cli", "");
    let cli = CodexCli {
        binary: codex_bin::find(None).expect("codex instalado"),
        config: temp.0.clone(),
    };
    let cwd = temp.0.parent().unwrap();
    let stdio = McpTransport::Stdio {
        command: "cmd".into(),
        args: vec!["/c".into(), "echo".into(), "com espaço".into()],
        env: BTreeMap::from([("CHAVE".into(), "a=b c".into())]),
    };
    assert_eq!(cli.add("teste", &stdio, cwd).unwrap(), CodexAdd::Added);
    assert_eq!(
        read_codex_mcp_config(&temp.0).unwrap().servers[0].transport,
        stdio
    );
    assert!(cli.add("teste", &stdio, cwd).is_err());
    cli.remove("teste", cwd).unwrap();
    assert!(read_codex_mcp_config(&temp.0).unwrap().servers.is_empty());
    assert!(cli.remove("teste", cwd).is_err());
}

#[test]
fn edicao_no_claude_devolve_o_anterior_quando_o_novo_nao_entra() {
    let server = |command: &str| McpTransport::Stdio {
        command: command.into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    };
    let (new, old) = (server("novo"), server("antigo"));
    let mut added = Vec::new();
    let result = add_or_restore(&new, &old, |t| {
        added.push(t.clone());
        if *t == new {
            Err(SourceError::new("recusado"))
        } else {
            Ok(())
        }
    });
    assert!(result.unwrap_err().message.contains("anterior foi mantido"));
    assert_eq!(added, [new.clone(), old.clone()]);
    assert!(add_or_restore(&new, &old, |_| Ok(())).is_ok());
}

#[test]
fn diz_o_que_nao_da_para_copiar_nem_editar() {
    let raw = include_str!("../../../tests/fixtures/mcp/sync-codex-config.toml");
    let config = parse_codex_config(raw).unwrap();
    let get = |name: &str| config.servers.iter().find(|s| s.name == name).unwrap();
    let ok = get("teste-stdio");
    assert!(
        Provider::ENABLED
            .iter()
            .all(|p| copy_block_reason(ok, *p).is_none())
    );
    assert!(copy_block_reason(ok, Provider::Opencode).is_none());
    assert!(edit_block_reason(ok).is_none());
    assert!(copy_block_reason(get("intocado"), Provider::Claude).is_some());
    assert!(edit_block_reason(get("intocado")).is_some());
    assert!(edit_block_reason(get("desligado")).is_some());

    let sse = McpTransport::Sse {
        url: "https://example.com/sse".into(),
        headers: BTreeMap::new(),
    };
    assert!(unsupported_reason(&sse, Provider::Claude).is_none());
    assert!(unsupported_reason(&sse, Provider::Antigravity).is_some());
    assert!(unsupported_reason(&sse, Provider::Opencode).is_some());
    let header = McpTransport::Http {
        url: "https://example.com/mcp".into(),
        headers: BTreeMap::from([("X".into(), "1".into())]),
    };
    assert!(unsupported_reason(&header, Provider::Antigravity).is_none());
    assert!(unsupported_reason(&header, Provider::Codex).is_some());
}

#[test]
fn le_fixture_do_config_do_codex() {
    let raw = include_str!("../../../tests/fixtures/mcp/sync-codex-config.toml");
    let config = parse_codex_config(raw).unwrap();
    assert!(config.unreadable.is_empty());
    let get = |name: &str| config.servers.iter().find(|s| s.name == name).unwrap();
    assert_eq!(config.servers.len(), 5);
    assert!(config.servers.iter().all(|s| s.provider == Provider::Codex));

    let stdio = get("teste-stdio");
    assert_eq!(
        stdio.transport,
        McpTransport::Stdio {
            command: "cmd".into(),
            args: vec!["/c".into(), "echo".into(), "um".into()],
            env: BTreeMap::from([("CHAVE".into(), "valor".into())]),
        }
    );
    assert!(stdio.enabled && stdio.non_portable.is_empty());

    // Prazos próprios não impedem a cópia; `env_vars` impede.
    assert_eq!(get("intocado").non_portable, ["env_vars"]);
    let off = get("desligado");
    assert!(!off.enabled && off.non_portable.is_empty());
    assert_eq!(off.status, McpStatus::Disabled);

    let http = get("com-header");
    assert_eq!(
        http.transport,
        McpTransport::Http {
            url: "https://example.com/mcp".into(),
            headers: BTreeMap::from([("X-Teste".into(), "abc".into())]),
        }
    );
    assert_eq!(http.non_portable, ["bearer_token_env_var"]);
}

#[test]
fn config_do_codex_separa_falha_de_leitura_de_lista_vazia() {
    assert_eq!(
        parse_codex_config("model = \"x\"").unwrap(),
        CodexMcpConfig::default()
    );
    let parcial = parse_codex_config("[mcp_servers.so-ligado]\nenabled = false").unwrap();
    assert!(parcial.servers.is_empty());
    assert_eq!(parcial.unreadable, ["so-ligado"]);

    let erro = parse_codex_config("[mcp_servers.a]\nenv = { TOKEN = \"segredo-abc").unwrap_err();
    assert!(!format!("{erro:#}").contains("segredo-abc"));
    assert!(parse_codex_config("mcp_servers = 1").is_err());
    assert!(read_codex_mcp_config(Path::new("nao-existe/config.toml")).is_err());
}

/// Confere o leitor com o `config.toml` desta máquina, sem mostrar valores:
/// `cargo test codex_mcp_real -- --ignored --nocapture`.
#[test]
#[ignore]
fn codex_mcp_real() {
    let config = read_codex_mcp_config(&codex_config_path().unwrap()).unwrap();
    for s in &config.servers {
        println!(
            "{} | {} | ativo: {} | só do Codex: {:?}",
            s.name,
            s.transport.kind_label(),
            s.enabled,
            s.non_portable
        );
    }
    println!("sem command/url: {:?}", config.unreadable);
}

#[test]
fn parse_fixture_agy_mcp_config() {
    let raw = include_str!("../../../tests/fixtures/mcp/agy-mcp-config.json");
    let val: Value = serde_json::from_str(raw).unwrap();
    let list = parse_agy_mcp_config(&val);
    assert_eq!(list.len(), 2);
    let supa = list.iter().find(|s| s.name == "supabase").unwrap();
    assert!(supa.enabled);
    match &supa.transport {
        McpTransport::Stdio { command, args, env } => {
            assert_eq!(command, "npx.cmd");
            assert_eq!(args.len(), 4);
            assert_eq!(
                env.get("SUPABASE_ACCESS_TOKEN").map(String::as_str),
                Some("token-exemplo")
            );
        }
        other => panic!("esperava stdio, veio {other:?}"),
    }
}

#[test]
fn descobre_escopos_claude_local_e_mcpjson() {
    let claude_json = json!({
        "mcpServers": {
            "global-http": { "type": "http", "url": "https://example.com/mcp" }
        },
        "projects": {
            "C:\\Projetos\\MeuApp": {
                "mcpServers": {
                    "local-stdio": { "command": "node", "args": ["server.js"] }
                },
                "enabledMcpjsonServers": ["aprovado"],
                "disabledMcpjsonServers": ["desligado"]
            }
        }
    });
    let proj_mcp = json!({
        "mcpServers": {
            "aprovado": { "command": "npx", "args": ["-y", "srv-a"] },
            "desligado": { "command": "npx", "args": ["-y", "srv-b"] },
            "novo": { "command": "npx", "args": ["-y", "srv-c"] }
        }
    });
    // Case-insensitive + barra invertida vs barra normal no Windows.
    let list = parse_claude_local_configs(
        Some(&claude_json),
        Some(&proj_mcp),
        Some(Path::new("c:/projetos/meuapp/")),
    );
    assert_eq!(list.len(), 5);
    let find = |n: &str| list.iter().find(|s| s.name == n).unwrap();
    assert_eq!(find("global-http").scope, McpScope::User);
    assert_eq!(find("local-stdio").scope, McpScope::Local);
    assert_eq!(find("aprovado").status, McpStatus::Enabled);
    assert!(find("aprovado").enabled);
    assert_eq!(find("desligado").status, McpStatus::Disabled);
    assert!(!find("desligado").enabled);
    assert_eq!(find("novo").status, McpStatus::PendingApproval);
    assert!(!find("novo").enabled);
}

#[test]
fn importa_json_em_tres_formatos() {
    // 1. Envelope mcpServers
    let r1 = parse_import_json(
        r#"{"mcpServers":{"supa":{"command":"npx","args":["-y","pkg"],"env":{"TOKEN":"123"}}}}"#,
    )
    .unwrap();
    assert_eq!(r1.len(), 1);
    assert_eq!(r1[0].0.as_deref(), Some("supa"));

    // 2. Objeto único
    let r2 = parse_import_json(r#"{"type":"http","url":"https://mcp.exemplo.dev"}"#).unwrap();
    assert_eq!(r2.len(), 1);
    assert_eq!(r2[0].0, None);
    assert_eq!(r2[0].1.kind_label(), "http");

    // 3. Mapa direto nome -> servidor
    let r3 = parse_import_json(r#"{"sentry":{"url":"https://mcp.sentry.dev/mcp"}}"#).unwrap();
    assert_eq!(r3.len(), 1);
    assert_eq!(r3[0].0.as_deref(), Some("sentry"));
}

#[test]
fn mascara_segredos_corretamente() {
    assert!(is_sensitive_key("SUPABASE_ACCESS_TOKEN"));
    assert!(is_sensitive_key("Authorization"));
    assert!(is_sensitive_key("X-Api-Key"));
    assert!(!is_sensitive_key("NODE_ENV"));

    assert_eq!(mask_secret(""), "");
    assert_eq!(mask_secret("curto"), "••••");
    assert_eq!(mask_secret("sbp_1234567890abcd"), "••••abcd");
}

#[test]
fn formata_nomes_de_ferramentas_mcp_claude_e_acp() {
    assert_eq!(
        format_mcp_tool_name("mcp__supabase__execute_sql", None),
        Some(("supabase".into(), "execute_sql".into()))
    );
    // Captura real da Fase 0 (`tests/fixtures/mcp/acp-mcp.ndjson`).
    assert_eq!(
        format_mcp_tool_name("mcp_prumo-teste_ping", None),
        Some(("prumo-teste".into(), "ping".into()))
    );
    let lazy_args = json!({ "ServerName": "supabase", "ToolName": "list_tables" });
    assert_eq!(
        format_mcp_tool_name("call_mcp_tool", Some(&lazy_args)),
        Some(("supabase".into(), "list_tables".into()))
    );
    assert_eq!(format_mcp_tool_name("Bash", None), None);
}

#[test]
fn monta_args_cli_claude_e_agy() {
    let mut env = BTreeMap::new();
    env.insert("API_KEY".into(), "segredo".into());
    let stdio = McpTransport::Stdio {
        command: "npx.cmd".into(),
        args: vec!["-y".into(), "@pkg/mcp".into()],
        env,
    };
    let agy = agy_add_args("meu-mcp", &stdio).unwrap();
    // Flags do agy precisam vir antes de <name>, e `--` antes do comando quando há `-y`.
    assert_eq!(
        agy,
        vec![
            "mcp",
            "add",
            "-t",
            "stdio",
            "-e",
            "API_KEY=segredo",
            "meu-mcp",
            "--",
            "npx.cmd",
            "-y",
            "@pkg/mcp"
        ]
    );

    let sse = McpTransport::Sse {
        url: "https://ex.com/sse".into(),
        headers: BTreeMap::new(),
    };
    assert!(agy_add_args("srv", &sse).is_err());

    let claude = claude_add_json_args("srv", McpScope::Project, &sse).unwrap();
    assert_eq!(claude[..5], ["mcp", "add-json", "-s", "project", "srv"]);
    let parsed: Value = serde_json::from_str(&claude[5]).unwrap();
    assert_eq!(parsed["type"], "sse");
}

#[test]
fn gera_configs_por_projeto_claude_e_acp() {
    let mut env = BTreeMap::new();
    env.insert("TOKEN".into(), "abc".into());
    let servers = vec![
        McpServer {
            name: "supa".into(),
            provider: Provider::Claude,
            scope: McpScope::User,
            transport: McpTransport::Http {
                url: "https://mcp.supabase.com/mcp".into(),
                headers: BTreeMap::new(),
            },
            enabled: true,
            status: McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        },
        McpServer {
            name: "outro".into(),
            provider: Provider::Claude,
            scope: McpScope::User,
            transport: McpTransport::Http {
                url: "https://outro.dev/mcp".into(),
                headers: BTreeMap::new(),
            },
            enabled: true,
            status: McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        },
        McpServer {
            name: "supa-app".into(),
            provider: Provider::Antigravity,
            scope: McpScope::User,
            transport: McpTransport::Stdio {
                command: "npx.cmd".into(),
                args: vec!["-y".into(), "srv".into()],
                env,
            },
            enabled: false,
            status: McpStatus::Disabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        },
    ];

    // Claude: exclui `outro`.
    let claude_cfg = build_claude_strict_config(&servers, &["outro".into()]);
    let map = claude_cfg["mcpServers"].as_object().unwrap();
    assert_eq!(map.len(), 1);
    assert!(map.contains_key("supa"));

    // ACP: injeta `supa-app` (desabilitado globalmente, mas pedido no projeto).
    let acp_list = build_acp_mcp_servers(&servers, &["supa-app".into()]);
    assert_eq!(acp_list.len(), 1);
    assert_eq!(acp_list[0]["name"], "supa-app");
    assert_eq!(acp_list[0]["env"][0]["name"], "TOKEN");
    assert_eq!(acp_list[0]["env"][0]["value"], "abc");

    // Sessão com servidor privado: entra junto dos do Claude e vence um nome repetido.
    let headers = BTreeMap::from([("Authorization".to_string(), "Bearer t".to_string())]);
    let private = vec![(
        "supa".to_string(),
        McpTransport::Http {
            url: "http://127.0.0.1:1/mcp".into(),
            headers,
        },
    )];
    let session = super::cli::claude_session_config(&servers, &[], &private);
    let map = session["mcpServers"].as_object().unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(map["supa"]["type"], "http");
    assert_eq!(map["supa"]["headers"]["Authorization"], "Bearer t");
    assert!(map.contains_key("outro"));
}

#[test]
fn parse_saida_claude_mcp_list() {
    let sample = "\
Checking MCP server health...

supabase: https://mcp.supabase.com/mcp (HTTP) - ✓ Connected
local-srv: node srv.js - ✗ Failed to connect
proj-srv: npx srv - ⏸ Pending approval
oauth-srv: https://api.dev/mcp - Needs authentication
";
    let res = parse_claude_mcp_list(sample);
    assert_eq!(res.len(), 4);
    assert_eq!(res[0], ("supabase".into(), McpStatus::Connected));
    assert!(matches!(res[1].1, McpStatus::Error(_)));
    assert_eq!(res[2], ("proj-srv".into(), McpStatus::PendingApproval));
    assert_eq!(res[3], ("oauth-srv".into(), McpStatus::NeedsAuth));
}

#[test]
fn valida_nome_e_incompatibilidades_de_transporte() {
    assert!(validate_server_name("meu-mcp").is_ok());
    assert!(validate_server_name("").is_err());
    assert!(validate_server_name("   ").is_err());
    assert!(validate_server_name("com espaco").is_err());

    let sse = McpTransport::Sse {
        url: "https://example.com/sse".into(),
        headers: BTreeMap::new(),
    };
    assert!(unsupported_reason(&sse, Provider::Claude).is_none());
    assert!(unsupported_reason(&sse, Provider::Antigravity).is_some());
    assert!(unsupported_reason(&sse, Provider::Codex).is_some());

    let http_headers = McpTransport::Http {
        url: "https://example.com/mcp".into(),
        headers: BTreeMap::from([("Authorization".into(), "Bearer x".into())]),
    };
    assert!(unsupported_reason(&http_headers, Provider::Claude).is_none());
    assert!(unsupported_reason(&http_headers, Provider::Antigravity).is_none());
    assert!(unsupported_reason(&http_headers, Provider::Codex).is_some());
}

#[test]
fn so_pede_login_quem_o_prumo_consegue_autenticar() {
    let live = |name: &str, status: McpStatus| LiveMcpStatus {
        name: name.into(),
        status,
        transport: None,
        scope: None,
        url_host: None,
    };
    let list = [
        live("supabase-app", McpStatus::NeedsAuth),
        live("claude.ai Gmail", McpStatus::NeedsAuth),
        live("local", McpStatus::Connected),
    ];
    assert_eq!(needs_login(&list), ["supabase-app"]);
}
