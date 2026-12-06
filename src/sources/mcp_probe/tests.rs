use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::super::mcp;
use super::diagnose::{NPM_REGISTRY, Reach, diagnose, is_npm, prepare, reach, registry_host};
use super::http::curl_option;
use super::stdio::resolve_command;
use super::*;
use crate::model::Provider;

mod fake_mcp_http;
mod fake_mcp_server;

fn run(mode: &str, timeout: Duration, cancel: &AtomicBool) -> ProbeResult {
    let (command, args, env) = fake_mcp_server::command(mode);
    probe_stdio(
        &command,
        &args,
        &env,
        &std::env::temp_dir(),
        timeout,
        cancel,
    )
}

fn go(mode: &str) -> ProbeResult {
    run(mode, Duration::from_secs(20), &AtomicBool::new(false))
}

fn failure(result: ProbeResult) -> Failure {
    match result {
        ProbeResult::Failed(f) => f,
        other => panic!("devia falhar: {other:?}"),
    }
}

#[test]
fn conecta_e_conta_as_ferramentas_de_todas_as_paginas() {
    assert_eq!(go("ok"), ProbeResult::Connected { tools: Some(3) });
}

#[test]
fn conecta_sem_contagem_quando_nao_ha_lista() {
    assert_eq!(go("sem-lista"), ProbeResult::Connected { tools: None });
}

#[test]
fn diz_que_encerrou_com_o_codigo_e_o_erro() {
    let f = failure(go("sai"));
    assert_eq!(f.reason, Reason::Exited(Some(3)));
    assert!(f.output.iter().any(|l| l.contains("faltou a chave")));
}

#[test]
fn repassa_o_erro_do_initialize() {
    let f = failure(go("recusa"));
    assert_eq!(f.reason, Reason::Refused("versão não aceita".into()));
}

#[test]
fn comando_inexistente() {
    let result = probe_stdio(
        "comando-que-nao-existe",
        &[],
        &BTreeMap::new(),
        &std::env::temp_dir(),
        Duration::from_secs(5),
        &AtomicBool::new(false),
    );
    assert_eq!(
        failure(result).reason,
        Reason::NotFound("comando-que-nao-existe".into())
    );
}

#[test]
fn prazo_estourado_encerra_a_arvore() {
    let pid_file =
        std::env::temp_dir().join(format!("prumo-mcp-neto-{}.pid", uuid::Uuid::new_v4()));
    let (command, args, mut env) = fake_mcp_server::command("mudo");
    env.insert(
        fake_mcp_server::PID_FILE.into(),
        pid_file.display().to_string(),
    );
    let timeout = Duration::from_secs(4);
    let result = probe_stdio(
        &command,
        &args,
        &env,
        &std::env::temp_dir(),
        timeout,
        &AtomicBool::new(false),
    );
    assert_eq!(failure(result).reason, Reason::Timeout(timeout));
    let pid = std::fs::read_to_string(&pid_file).expect("o falso gravou o PID do neto");
    let _ = std::fs::remove_file(&pid_file);
    #[cfg(windows)]
    {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {}", pid.trim()), "/NH"])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&out.stdout);
        assert!(!listed.contains(pid.trim()), "o neto ficou vivo: {listed}");
    }
}

#[test]
fn cancelar_para_a_espera() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        flag.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    assert_eq!(
        run("mudo", Duration::from_secs(60), &cancel),
        ProbeResult::Cancelled
    );
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[cfg(windows)]
#[test]
fn acha_o_cmd_e_ignora_o_script_sem_extensao() {
    let dir = std::env::temp_dir().join(format!("prumo-resolve-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("npx"), "#!/bin/sh").unwrap();
    std::fs::write(dir.join("npx.cmd"), "@echo off").unwrap();
    let path = Some(dir.as_os_str());
    let found = resolve_command("npx", path, &dir).unwrap();
    assert!(found.to_string_lossy().ends_with("npx.cmd"));
    assert!(resolve_command("npx.cmd", path, &dir).is_some());
    assert!(resolve_command("outro", path, &dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

fn stdio(args: &[&str], env: &[(&str, &str)]) -> McpTransport {
    McpTransport::Stdio {
        command: "npx".into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

fn server(provider: Provider, transport: McpTransport) -> McpServer {
    McpServer {
        name: "s".into(),
        provider,
        scope: mcp::McpScope::User,
        transport,
        enabled: true,
        status: mcp::McpStatus::Enabled,
        tools: Vec::new(),
        non_portable: Vec::new(),
    }
}

fn timeout_with(lines: &[&str]) -> Failure {
    Failure {
        reason: Reason::Timeout(TIMEOUT),
        output: lines.iter().map(|l| l.to_string()).collect(),
        hint: None,
    }
}

#[test]
fn so_culpa_o_ipv6_quando_o_ipv4_responde_e_o_ipv6_nao() {
    let broken = |_: &str| Reach {
        ipv4: Some(true),
        ipv6: Some(false),
    };
    let healthy = |_: &str| Reach {
        ipv4: Some(true),
        ipv6: Some(true),
    };
    let offline = |_: &str| Reach {
        ipv4: Some(false),
        ipv6: None,
    };
    // Saída real (anonimizada) do `npm` sem alcançar o registro.
    let npm =
        "npm http fetch GET https://registry.npmjs.org/pacote attempt 1 failed with ETIMEDOUT";
    let host = || NPM_REGISTRY.to_string();
    assert_eq!(
        diagnose(timeout_with(&[]), NPM_REGISTRY, broken).hint,
        Some(Hint::Ipv6Broken(host()))
    );
    assert_eq!(
        diagnose(timeout_with(&[npm]), NPM_REGISTRY, healthy).hint,
        Some(Hint::NpmUnreachable(host()))
    );
    assert_eq!(
        diagnose(timeout_with(&[npm]), NPM_REGISTRY, offline).hint,
        Some(Hint::NpmUnreachable(host()))
    );
    assert_eq!(
        diagnose(timeout_with(&[]), NPM_REGISTRY, healthy).hint,
        None
    );
    // Quem encerrou por outro motivo não é problema de rede.
    let exited = Failure {
        reason: Reason::Exited(Some(1)),
        output: vec!["faltou a chave".into()],
        hint: None,
    };
    assert_eq!(diagnose(exited, NPM_REGISTRY, broken).hint, None);
}

#[test]
fn reconhece_o_npm_direto_ou_pelo_cmd() {
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(is_npm("npx", &[]));
    assert!(is_npm("C:\\nodejs\\npx.cmd", &[]));
    assert!(is_npm("cmd", &args(&["/c", "npx", "-y", "x"])));
    assert!(is_npm("cmd.exe", &args(&["/c", "npx -y x"])));
    assert!(!is_npm("cmd", &args(&["/c", "node", "x.js"])));
    assert!(!is_npm("python", &args(&["npx"])));
    let registry = BTreeMap::from([(
        "npm_config_registry".to_string(),
        "https://npm.example.com:8443/api/".to_string(),
    )]);
    assert_eq!(registry_host(&registry, &|_| None), "npm.example.com");
    assert_eq!(registry_host(&BTreeMap::new(), &|_| None), NPM_REGISTRY);
}

#[test]
fn nenhum_segredo_sai_na_mensagem() {
    let transport = stdio(
        &[
            "--access-token",
            "sbp_segredo_um",
            "--api-key=chave-dois",
            "--project-ref=projeto-exemplo",
        ],
        &[("SENHA", "valor-tres")],
    );
    let output = vec![
        "falhou com sbp_segredo_um e chave-dois".to_string(),
        "env valor-tres no projeto-exemplo".to_string(),
    ];
    let shown = shown_output(&output, &secrets(&transport)).join("\n");
    for secret in ["sbp_segredo_um", "chave-dois", "valor-tres"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(shown.contains("projeto-exemplo"));

    let http = McpTransport::Http {
        url: "https://example.com/mcp?token=chave-na-url".into(),
        headers: BTreeMap::from([("Authorization".into(), "Bearer chave-no-header".into())]),
    };
    let line = mask_line("401 chave-no-header chave-na-url", &secrets(&http));
    assert_eq!(line, "401 •••• ••••");
}

#[test]
fn expande_variaveis_so_no_claude_e_recusa_o_que_nao_da_para_reproduzir() {
    let lookup = |name: &str| (name == "CHAVE").then(|| "abc".to_string());
    let transport = stdio(&["${CHAVE}", "${OUTRA:-padrao}"], &[]);
    let claude = prepare(&server(Provider::Claude, transport.clone()), &lookup).unwrap();
    assert_eq!(claude, stdio(&["abc", "padrao"], &[]));
    let codex = prepare(&server(Provider::Codex, transport.clone()), &lookup).unwrap();
    assert_eq!(codex, transport);
    let missing = server(Provider::Claude, stdio(&["${NADA}"], &[]));
    assert!(prepare(&missing, &lookup).unwrap_err().contains("NADA"));
    let mut codex_only = server(Provider::Codex, transport);
    codex_only.non_portable = vec!["env_vars"];
    assert!(prepare(&codex_only, &lookup).is_ok());
    codex_only.non_portable = vec!["env_vars", "cwd"];
    assert!(prepare(&codex_only, &lookup).unwrap_err().contains("cwd"));
}

fn http(mode: &'static str) -> ProbeResult {
    let url = fake_mcp_http::start(mode);
    let headers = BTreeMap::from([(
        "Authorization".to_string(),
        "Bearer chave-de-teste".to_string(),
    )]);
    probe_http(
        &url,
        &headers,
        Duration::from_secs(20),
        &AtomicBool::new(false),
    )
}

#[test]
fn http_conecta_com_headers_sessao_e_sse_aberto() {
    let started = Instant::now();
    assert_eq!(http("ok"), ProbeResult::Connected { tools: Some(2) });
    // O falso deixa o SSE aberto: não se espera o fim da conexão.
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn http_explica_login_erro_redirecionamento_e_pagina_comum() {
    assert_eq!(http("login"), ProbeResult::NeedsLogin);
    let error = failure(http("erro"));
    assert_eq!(error.reason, Reason::Http(500));
    assert!(error.output.iter().any(|l| l.contains("quebrou")));
    assert_eq!(failure(http("redireciona")).reason, Reason::Redirect(302));
    assert_eq!(failure(http("pagina")).reason, Reason::NotMcp);
}

#[test]
fn http_recusa_url_estranha_e_valor_com_quebra_de_linha() {
    let go = |url: &str, headers: &BTreeMap<String, String>| {
        failure(probe_http(
            url,
            headers,
            Duration::from_secs(5),
            &AtomicBool::new(false),
        ))
        .reason
    };
    let none = BTreeMap::new();
    assert_eq!(go("file:///c:/windows/win.ini", &none), Reason::InvalidUrl);
    let injected = BTreeMap::from([("X".to_string(), "a\nurl = \"b\"".to_string())]);
    assert!(matches!(
        go("http://127.0.0.1:1", &injected),
        Reason::Spawn(_)
    ));
    assert_eq!(
        curl_option("header", "a\\b\"c").unwrap(),
        "header = \"a\\\\b\\\"c\"\n"
    );
    assert!(matches!(
        go("http://127.0.0.1:1", &none),
        Reason::Unreachable(_)
    ));
}

/// `cargo test http_real -- --ignored --nocapture`: um servidor público, sem chave.
#[test]
#[ignore = "usa a rede"]
fn http_real() {
    let result = probe_http(
        "https://mcp.context7.com/mcp",
        &BTreeMap::new(),
        Duration::from_secs(60),
        &AtomicBool::new(false),
    );
    println!("{result:#?}");
}

/// `cargo test rede_real -- --ignored --nocapture`: o que esta máquina alcança.
#[test]
#[ignore = "usa a rede"]
fn rede_real() {
    println!("{NPM_REGISTRY}: {:?}", reach(NPM_REGISTRY));
}

/// `cargo test npx_real -- --ignored --nocapture`: usa a rede e o `npm` desta máquina.
#[test]
#[ignore = "baixa um pacote pelo npx"]
fn npx_real() {
    let target = server(
        Provider::Codex,
        stdio(&["-y", "@upstash/context7-mcp"], &[]),
    );
    let result = test_server(&target, &std::env::temp_dir(), &AtomicBool::new(false));
    if let ProbeResult::Failed(failure) = &result {
        println!("{}", describe(failure));
    }
    println!("{result:#?}");
}

#[test]
fn describe_explica_todos_os_motivos_e_dicas() {
    let make = |reason, hint| Failure {
        reason,
        hint,
        output: Vec::new(),
    };
    assert!(
        describe(&make(
            Reason::Timeout(Duration::from_secs(10)),
            Some(Hint::Ipv6Broken("api.dev".into()))
        ))
        .contains("IPv6")
    );
    assert!(
        describe(&make(
            Reason::Timeout(Duration::from_secs(10)),
            Some(Hint::NpmUnreachable("registry.npmjs.org".into()))
        ))
        .contains("npm")
    );
    assert!(describe(&make(Reason::NotFound("npx".into()), None)).contains("npx"));
    assert!(describe(&make(Reason::Spawn("perm".into()), None)).contains("perm"));
    assert!(describe(&make(Reason::Exited(Some(2)), None)).contains("código 2"));
    assert!(describe(&make(Reason::Exited(None), None)).contains("Encerrou"));
    assert!(describe(&make(Reason::Timeout(Duration::from_secs(5)), None)).contains("5 s"));
    assert!(describe(&make(Reason::Refused("oops".into()), None)).contains("oops"));
    assert!(describe(&make(Reason::InvalidUrl, None)).contains("http"));
    assert!(describe(&make(Reason::Unreachable("dns".into()), None)).contains("dns"));
    assert!(describe(&make(Reason::Redirect(302), None)).contains("302"));
    assert!(describe(&make(Reason::Http(503), None)).contains("503"));
    assert!(describe(&make(Reason::NotMcp, None)).contains("MCP"));
}
