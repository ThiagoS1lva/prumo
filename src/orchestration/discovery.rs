//! Descoberta da etapa 2 do `docs/orquestracao.md`, sem gastar cota: cada agente instalado
//! recebe a ponte privada como coordenador e conecta com a credencial da sessão, sem nenhum
//! prompt. Mede também a credencial revogada (o agente não pode listar as ferramentas).
//!
//! `cargo test dados_reais_orquestracao_descoberta -- --ignored --nocapture`
//!
//! - Codex: `codex app-server` com os `-c` da ponte e `mcpServerStatus/list`.
//! - OpenCode: `session/new` com a ponte em `mcpServers`, depois `session/delete`.
//! - Antigravity: só com `PRUMO_ORQUESTRACAO_AGY=1`, num terminal comum (sob harness o `agy
//!   acp` cai em `Authentication required`). Cria uma conversa vazia que o ACP do `agy` não
//!   deixa apagar.
//!
//! O Claude não precisa de sonda: a etapa 1 já provou a ponte no `--mcp-config`.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use serde_json::{Value, json};

use super::bridge::Bridge;
use super::domain::SessionKey;
use super::mcp;
use crate::chat::acp::manage::probe_private_mcp;
use crate::chat::codex::private_mcp;
use crate::model::Provider;
use crate::sources::codex_rpc::CodexRpc;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "prumo-orquestracao-descoberta-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Lista de ferramentas da ponte vista pelo Codex, ou o erro de descoberta.
fn codex_status(bridge: &Bridge, session: SessionKey, revoke: bool) -> anyhow::Result<Value> {
    let grant = bridge.grant(session);
    if revoke {
        bridge.revoke(session);
    }
    let (args, env) = private_mcp::overrides(&[grant])?;
    let dir = temp_dir(&format!("codex-{}", session.0));
    let ctx = egui::Context::default();
    let mut rpc = CodexRpc::spawn_with(None, &args, &env, &dir, &ctx)?;
    rpc.initialize(
        "prumo",
        "Prumo",
        env!("CARGO_PKG_VERSION"),
        Duration::from_secs(20),
    )?;
    let r = rpc.request(
        "mcpServerStatus/list",
        json!({ "serverName": mcp::SERVER_NAME }),
        Duration::from_secs(60),
    );
    drop(rpc);
    let _ = std::fs::remove_dir_all(&dir);
    let r = r?;
    let row = r["data"]
        .as_array()
        .and_then(|rows| rows.iter().find(|s| s["name"] == mcp::SERVER_NAME))
        .cloned()
        .unwrap_or(Value::Null);
    let mut tools: Vec<String> = row["tools"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    tools.sort();
    Ok(json!({
        "listado": !row.is_null(),
        "ferramentas": tools,
        "erro": row["toolsError"],
        "auth": row["authStatus"],
        "conectou_na_ponte": bridge.has_listed(session),
    }))
}

fn probe_codex() -> bool {
    let bridge = Bridge::start().unwrap();
    let good = codex_status(&bridge, SessionKey(1), false);
    let bad = codex_status(&bridge, SessionKey(2), true);
    println!("Codex com credencial: {good:?}");
    println!("Codex com credencial revogada: {bad:?}");
    let ok_good = good.as_ref().is_ok_and(|v| {
        v["conectou_na_ponte"] == true
            && v["ferramentas"]
                .as_array()
                .is_some_and(|t| t.len() == super::mcp::TOOLS.len())
    });
    let ok_bad = match &bad {
        Ok(v) => v["conectou_na_ponte"] == false && v["ferramentas"] == json!([]),
        Err(_) => true,
    };
    ok_good && ok_bad
}

fn probe_acp(provider: Provider) -> bool {
    let bridge = Bridge::start().unwrap();
    let run = |session: SessionKey, revoke: bool| {
        let grant = bridge.grant(session);
        if revoke {
            bridge.revoke(session);
        }
        let dir = temp_dir(&format!("{}-{}", provider.label(), session.0));
        let mut connected = || bridge.has_listed(session);
        let r = probe_private_mcp(
            provider,
            &dir,
            &[grant],
            &mut connected,
            Duration::from_secs(20),
        );
        let _ = std::fs::remove_dir_all(&dir);
        r
    };
    let good = run(SessionKey(1), false);
    let bad = run(SessionKey(2), true);
    println!("{} com credencial: {good:?}", provider.label());
    println!("{} com credencial revogada: {bad:?}", provider.label());
    good.as_ref().is_ok_and(|r| r.http && r.connected)
        && bad.as_ref().map_or(true, |r| !r.connected)
}

#[test]
#[ignore = "dados reais: sobe os agentes instalados, sem prompt e sem gastar cota"]
fn dados_reais_orquestracao_descoberta() {
    let mut results = vec![("Codex", probe_codex())];
    if crate::sources::opencode_bin::find(None).is_some() {
        results.push(("OpenCode", probe_acp(Provider::Opencode)));
    } else {
        println!("OpenCode não instalado: pulado");
    }
    if std::env::var("PRUMO_ORQUESTRACAO_AGY").as_deref() == Ok("1") {
        results.push(("Antigravity", probe_acp(Provider::Antigravity)));
    } else {
        println!("Antigravity pulado: defina PRUMO_ORQUESTRACAO_AGY=1 num terminal comum");
    }
    println!("resumo: {results:?}");
    assert!(results.iter().all(|(_, ok)| *ok), "{results:?}");
}
