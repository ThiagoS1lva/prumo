use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;

const CONFIG: &str = r#"{
  // configuração de exemplo
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "docs-exemplo": { "type": "remote", "url": "https://mcp.exemplo.invalid/mcp" }, // remoto
      "banco-exemplo": {
        "type": "local",
        "command": ["npx", "-y", "pacote-exemplo"],
        "environment": { "API_TOKEN": "{env:API_TOKEN}" },
        "disabled": true,
      },
      "com-extra": { "type": "remote", "url": "https://x.invalid", "oauth": false, "outro": 1 },
      "sem-tipo": { "url": "https://y.invalid" },
      "ignora-enabled": { "type": "local", "command": ["a"], "enabled": false },
      "repetido": { "type": "local", "command": ["novo"] },
    },
    // formato antigo, ainda lido pela v2.0.28
    "antigo": { "type": "local", "command": ["node", "srv.js"], "enabled": false },
    "antigo-ignora-disabled": { "type": "local", "command": ["b"], "disabled": true },
    "repetido": { "type": "local", "command": ["antigo"] },
  },
  "provider": {},
}
"#;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("prumo-opencode-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn http(url: &str) -> McpTransport {
    McpTransport::Http {
        url: url.into(),
        headers: BTreeMap::new(),
    }
}

fn stdio(command: &str, args: &[&str]) -> McpTransport {
    McpTransport::Stdio {
        command: command.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        env: BTreeMap::new(),
    }
}

#[test]
fn opencode_mcp_le_servidores_validos_e_marca_campos_extras() {
    let entries = parse_servers(&jsonc::to_value(CONFIG).unwrap());
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "docs-exemplo",
            "banco-exemplo",
            "com-extra",
            "ignora-enabled",
            "repetido",
            "antigo",
            "antigo-ignora-disabled"
        ]
    );
    assert!(entries[0].enabled && entries[0].extra.is_empty());
    let banco = &entries[1];
    assert!(!banco.enabled);
    let McpTransport::Stdio { command, args, env } = &banco.transport else {
        panic!("esperava local");
    };
    assert_eq!((command.as_str(), args.len()), ("npx", 2));
    assert_eq!(env["API_TOKEN"], "{env:API_TOKEN}");
    assert_eq!(entries[2].extra, ["oauth", "…"]);
    // Cada formato só respeita a própria chave, como o `opencode mcp list`.
    assert!(
        entries[3].enabled,
        "enabled: false não desliga em mcp.servers"
    );
    let by_name = |n: &str| entries.iter().find(|e| e.name == n).unwrap();
    assert!(!by_name("antigo").enabled && by_name("antigo").legacy);
    assert!(by_name("antigo-ignora-disabled").enabled);
    // No mesmo arquivo, `mcp.servers` ganha do formato antigo.
    let repetido = by_name("repetido");
    assert_eq!(
        (repetido.transport.clone(), repetido.legacy),
        (stdio("novo", &[]), false)
    );
    assert_eq!(names.iter().filter(|n| **n == "repetido").count(), 1);
}

#[test]
fn opencode_mcp_descobre_global_e_projeto_com_precedencia() {
    let temp = Temp::new("descobre");
    let global = temp.0.join("global");
    let parent = temp.0.join("pai");
    let project = parent.join("projeto");
    std::fs::create_dir_all(&global).unwrap();
    std::fs::create_dir_all(project.join(".opencode")).unwrap();
    std::fs::create_dir_all(parent.join(".opencode")).unwrap();
    let one = |name: &str, url: &str| {
        json!({ "mcp": { "servers": { name: { "type": "remote", "url": url } } } }).to_string()
    };
    // O `config.json` antigo não é lido pela v2.
    std::fs::write(
        global.join("config.json"),
        one("velho", "https://velho.invalid"),
    )
    .unwrap();
    // Pastas acima do projeto também valem: o arquivo direto do pai perde para o do projeto,
    // e qualquer `.opencode` vale mais que um arquivo direto.
    std::fs::write(
        parent.join("opencode.json"),
        one("do-pai", "https://pai.invalid"),
    )
    .unwrap();
    std::fs::write(
        parent.join(".opencode/opencode.json"),
        one("b", "https://pai-oculto.invalid"),
    )
    .unwrap();
    std::fs::write(
        project.join("opencode.jsonc"),
        one("b", "https://direto.invalid"),
    )
    .unwrap();
    std::fs::write(global.join("opencode.jsonc"), CONFIG).unwrap();
    // O formato antigo de um arquivo mais próximo vale mais que `mcp.servers` de um distante.
    std::fs::write(
        project.join("opencode.json"),
        json!({ "mcp": {
            "servers": { "a": { "type": "remote", "url": "https://projeto.invalid" } },
            "do-pai": { "type": "remote", "url": "https://projeto-antigo.invalid" },
        } })
        .to_string(),
    )
    .unwrap();
    std::fs::write(project.join(".opencode/opencode.jsonc"), "{ quebrado").unwrap();

    let servers = discover(Some(&global), Some(&project));
    let global_a: Vec<_> = servers
        .iter()
        .filter(|s| s.scope == McpScope::User)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(global_a.len(), 7);
    assert!(global_a.contains(&"antigo"));
    let project_one = |name: &str| {
        servers
            .iter()
            .find(|s| s.scope == McpScope::Project && s.name == name)
            .unwrap()
            .transport
            .clone()
    };
    assert_eq!(project_one("a"), http("https://projeto.invalid"));
    assert_eq!(
        project_one("do-pai"),
        http("https://projeto-antigo.invalid")
    );
    assert_eq!(project_one("b"), http("https://pai-oculto.invalid"));
    assert!(servers.iter().all(|s| s.provider == Provider::Opencode));
    let banco = servers.iter().find(|s| s.name == "banco-exemplo").unwrap();
    assert_eq!(banco.status, McpStatus::Disabled);
    assert!(discover(None, None).is_empty());
}

#[test]
fn opencode_mcp_leitura_global_da_sincronizacao_inclui_o_formato_antigo() {
    let temp = Temp::new("global-sync");
    assert_eq!(read_global(&temp.0), Ok(None));
    std::fs::write(temp.0.join("opencode.jsonc"), CONFIG).unwrap();
    let (servers, unreadable) = read_global(&temp.0).unwrap().unwrap();
    let names: Vec<&str> = servers.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), 7);
    assert!(names.contains(&"antigo") && names.contains(&"repetido"));
    assert_eq!(unreadable, ["sem-tipo"]);
    let antigo = servers.iter().find(|s| s.name == "antigo").unwrap();
    assert!(!antigo.enabled);
    std::fs::write(temp.0.join("opencode.json"), r#"{"mcp":{"servers":[]}}"#).unwrap();
    assert_eq!(read_global(&temp.0), Err(()));
}

#[test]
fn opencode_mcp_status_do_servico_local() {
    let v = json!({ "data": [
        { "name": "a", "status": { "status": "connected" } },
        { "name": "b", "status": { "status": "failed", "error": "getaddrinfo ENOTFOUND" } },
        { "name": "c", "status": { "status": "needs_auth", "error": "" } },
        { "name": "d", "status": { "status": "disabled" } },
        { "name": "e", "status": { "status": "novo" } },
        { "status": { "status": "connected" } },
    ]});
    let list = parse_live_status(&v);
    assert_eq!(
        list,
        [
            ("a".into(), McpStatus::Connected),
            ("b".into(), McpStatus::Error("getaddrinfo ENOTFOUND".into())),
            ("c".into(), McpStatus::NeedsAuth),
            ("d".into(), McpStatus::Disabled),
            ("e".into(), McpStatus::Unknown),
        ]
    );
}

#[test]
fn opencode_mcp_argumentos_do_add() {
    let mut env = BTreeMap::new();
    env.insert("K".into(), "v=1".into());
    let local = McpTransport::Stdio {
        command: "npx".into(),
        args: vec!["-y".into(), "pacote".into()],
        env,
    };
    assert_eq!(
        add_args("srv", McpScope::Project, &local).unwrap(),
        [
            "mcp", "add", "--env", "K=v=1", "srv", "--", "npx", "-y", "pacote"
        ]
    );
    let mut headers = BTreeMap::new();
    headers.insert("X-Org".into(), "exemplo".into());
    let remote = McpTransport::Http {
        url: "https://h.invalid/mcp".into(),
        headers,
    };
    assert_eq!(
        add_args("srv", McpScope::User, &remote).unwrap(),
        [
            "mcp",
            "add",
            "--global",
            "--url",
            "https://h.invalid/mcp",
            "--header",
            "X-Org=exemplo",
            "srv"
        ]
    );
    let sse = McpTransport::Sse {
        url: "https://h.invalid".into(),
        headers: BTreeMap::new(),
    };
    assert!(add_args("srv", McpScope::User, &sse).is_err());
    assert!(add_args("com espaço", McpScope::User, &remote).is_err());
}

#[test]
fn opencode_mcp_edicoes_preservam_comentarios_e_o_resto() {
    let check = |edit: Edit, name: &str| {
        let out = apply_edit(CONFIG, name, &edit).unwrap();
        validate(CONFIG, &out, name, &edit).unwrap();
        assert!(out.contains("// configuração de exemplo"));
        out
    };
    let out = check(Edit::SetEnabled(false), "docs-exemplo");
    assert!(out.contains("\"docs-exemplo\": { \"disabled\": true, \"type\""));
    assert!(out.contains("// remoto"));

    let out = check(Edit::SetEnabled(true), "banco-exemplo");
    assert!(out.contains("\"disabled\": false,"));
    // No formato antigo a chave é `enabled`.
    let out = check(Edit::SetEnabled(true), "antigo");
    assert!(out.contains("\"enabled\": true"));
    let out = check(Edit::SetEnabled(false), "antigo-ignora-disabled");
    assert!(out.contains("\"antigo-ignora-disabled\": { \"enabled\": false,"));
    assert_eq!(check(Edit::SetEnabled(true), "ignora-enabled"), CONFIG);

    let out = check(Edit::Remove, "banco-exemplo");
    assert!(!out.contains("pacote-exemplo") && out.contains("\"antigo\""));
    let out = check(Edit::Remove, "antigo");
    assert!(!out.contains("srv.js") && out.contains("\"antigo-ignora-disabled\""));
    let antigo = check(Edit::Replace(stdio("uvx", &["srv-exemplo"])), "antigo");
    let entry = parse_servers(&jsonc::to_value(&antigo).unwrap())
        .into_iter()
        .find(|e| e.name == "antigo")
        .unwrap();
    assert!(
        entry.legacy && !entry.enabled,
        "continua desligado no formato antigo"
    );
    let out = check(Edit::Remove, "docs-exemplo");
    assert!(!out.contains("// remoto"));

    // A edição mantém o servidor desligado.
    let novo = stdio("uvx", &["srv-exemplo"]);
    let out = check(Edit::Replace(novo.clone()), "banco-exemplo");
    let entry = parse_servers(&jsonc::to_value(&out).unwrap())
        .into_iter()
        .find(|e| e.name == "banco-exemplo")
        .unwrap();
    assert_eq!((entry.transport, entry.enabled), (novo, false));

    assert!(apply_edit(CONFIG, "inexistente", &Edit::Remove).is_err());
    assert!(apply_edit("{}", "x", &Edit::Remove).is_err());
}

#[test]
fn opencode_mcp_validacao_recusa_efeito_errado_e_mudanca_fora_do_servidor() {
    let removed = apply_edit(CONFIG, "antigo", &Edit::Remove).unwrap();
    assert!(validate(CONFIG, &removed, "antigo", &Edit::SetEnabled(true)).is_err());
    let schema = CONFIG.replace("config.json\"", "outro.json\"");
    let out = apply_edit(&schema, "antigo", &Edit::Remove).unwrap();
    assert!(validate(CONFIG, &out, "antigo", &Edit::Remove).is_err());
    let provider = removed.replace("\"provider\": {}", "\"provider\": { \"x\": 1 }");
    assert!(validate(CONFIG, &provider, "antigo", &Edit::Remove).is_err());
    let broken = removed.replace(
        "\"type\": \"remote\", \"url\": \"https://x",
        "\"url\": \"https://x",
    );
    assert!(validate(CONFIG, &broken, "antigo", &Edit::Remove).is_err());
}

fn tool(temp: &Path) -> OpencodeMcp {
    OpencodeMcp {
        binary: PathBuf::from("opencode-inexistente.exe"),
        global: Some(temp.join("global")),
        cwd: temp.join("projeto"),
        backup_dir: temp.join("backup"),
        lang: Language::PtBr,
    }
}

#[test]
fn opencode_mcp_edita_com_copia_e_recusa_arquivo_mudado() {
    let temp = Temp::new("edita");
    let oc = tool(&temp.0);
    std::fs::create_dir_all(oc.global.as_ref().unwrap()).unwrap();
    std::fs::create_dir_all(&oc.cwd).unwrap();
    let file = oc.global.as_ref().unwrap().join("opencode.jsonc");
    let crlf = CONFIG.replace('\n', "\r\n");
    std::fs::write(&file, &crlf).unwrap();

    let servers = discover(oc.global.as_deref(), Some(&oc.cwd));
    let seen = servers.iter().find(|s| s.name == "docs-exemplo").unwrap();
    assert_eq!(oc.edit(seen, &Edit::SetEnabled(false)).unwrap(), file);
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("// remoto\r\n") && !written.contains(".prumo.tmp"));
    let backups: Vec<_> = std::fs::read_dir(&oc.backup_dir)
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), crlf);

    // A página ainda mostra o servidor ligado: a edição seguinte é recusada.
    let err = oc.edit(seen, &Edit::Remove).unwrap_err();
    assert!(err.message.contains("recarregue"), "{}", err.message);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);

    // Escrita só se o arquivo ainda tem o conteúdo lido.
    assert!(matches!(
        write_checked(&file, "outro", "{}"),
        Err(WriteError::Changed)
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);

    // Servidor que não existe mais.
    let mut gone = seen.clone();
    gone.name = "sumiu".into();
    assert!(oc.edit(&gone, &Edit::Remove).is_err());
}

#[test]
fn opencode_mcp_add_recusa_nome_existente_sem_chamar_o_cli() {
    let temp = Temp::new("add");
    let oc = tool(&temp.0);
    std::fs::create_dir_all(&oc.cwd).unwrap();
    std::fs::write(oc.cwd.join("opencode.json"), CONFIG).unwrap();
    let err = oc
        .add("antigo", McpScope::Project, &http("https://z.invalid"))
        .unwrap_err();
    assert!(err.message.contains("já existe"));
    // Nome novo: o binário inexistente falha e nada é gravado.
    assert!(
        oc.add("novo", McpScope::Project, &http("https://z.invalid"))
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(oc.cwd.join("opencode.json")).unwrap(),
        CONFIG
    );
}

#[test]
fn opencode_mcp_logout_recusa_nome_invalido_e_binario_ausente() {
    let temp = Temp::new("logout");
    let oc = tool(&temp.0);
    // Nome que viraria argumento extra: recusado antes de chamar o CLI.
    assert!(oc.logout("--help").is_err());
    // Binário inexistente: erro, sem a nova tentativa (que só vale para "not found").
    let started = std::time::Instant::now();
    assert!(oc.logout("docs-exemplo").is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
#[ignore = "lê a configuração e o status reais do OpenCode, sem alterar nada"]
fn dados_reais_opencode_mcp() {
    let bin = crate::sources::opencode_bin::find(None).unwrap();
    let cwd = std::env::current_dir().unwrap();
    let servers = discover(global_dir().as_deref(), Some(&cwd));
    let oc = OpencodeMcp::new(bin, &cwd, Language::PtBr);
    let live = oc.live_status().unwrap_or_default();
    println!(
        "{} servidores na configuração, {} no serviço local",
        servers.len(),
        live.len()
    );
    for s in &servers {
        let status = live.iter().find(|(n, _)| *n == s.name).map(|(_, st)| st);
        println!(
            "  {:?} {} ativo={} status={:?}",
            s.scope,
            s.transport.kind_label(),
            s.enabled,
            status.map(|st| st.label())
        );
    }
}
