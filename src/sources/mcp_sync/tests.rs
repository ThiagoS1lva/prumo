use std::collections::BTreeMap;

use super::*;
use crate::sources::mcp::McpStatus;
use Provider::{Antigravity as Agy, Claude, Codex};

fn stdio(command: &str) -> McpTransport {
    McpTransport::Stdio {
        command: command.into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    }
}

fn http(url: &str) -> McpTransport {
    McpTransport::Http {
        url: url.into(),
        headers: BTreeMap::new(),
    }
}

/// Os três providers lidos e vazios.
fn world() -> Vec<ProviderMcps> {
    Provider::ENABLED
        .into_iter()
        .map(|provider| ProviderMcps {
            provider,
            servers: Vec::new(),
            unreadable: Vec::new(),
        })
        .collect()
}

fn of(world: &mut [ProviderMcps], provider: Provider) -> &mut ProviderMcps {
    world.iter_mut().find(|p| p.provider == provider).unwrap()
}

fn put(world: &mut [ProviderMcps], provider: Provider, name: &str, transport: McpTransport) {
    let servers = &mut of(world, provider).servers;
    servers.retain(|s| s.name != name);
    servers.push(McpServer {
        name: name.into(),
        provider,
        scope: McpScope::User,
        transport,
        enabled: true,
        status: McpStatus::Enabled,
        tools: Vec::new(),
        non_portable: Vec::new(),
    });
}

fn drop_server(world: &mut [ProviderMcps], provider: Provider, name: &str) {
    of(world, provider).servers.retain(|s| s.name != name);
}

fn add(name: &str, from: Provider, to: Provider, automatic: bool) -> SyncAction {
    SyncAction::Add {
        name: name.into(),
        from,
        to,
        automatic,
    }
}

/// Faz o que um executor faria com os `Add`.
fn apply(world: &mut [ProviderMcps], actions: &[SyncAction]) {
    for action in actions {
        if let SyncAction::Add { name, from, to, .. } = action {
            let transport = of(world, *from)
                .servers
                .iter()
                .find(|s| s.name == *name)
                .unwrap()
                .transport
                .clone();
            put(world, *to, name, transport);
        }
    }
}

/// `plan` + `record`, como depois de uma releitura.
fn settle(world: &[ProviderMcps], state: &mut SyncState) {
    let actions = plan(world, state);
    record(state, world, &actions);
}

/// `a` igual nos três, já aprovado e registrado.
fn synced() -> (Vec<ProviderMcps>, SyncState) {
    let mut w = world();
    for p in Provider::ENABLED {
        put(&mut w, p, "a", stdio("v1"));
    }
    let mut state = SyncState {
        approved: true,
        ..Default::default()
    };
    settle(&w, &mut state);
    (w, state)
}

#[test]
fn nome_novo_vai_para_os_outros_e_a_primeira_vez_pede_aprovacao() {
    let mut w = world();
    put(&mut w, Claude, "a", stdio("v1"));
    let mut state = SyncState::default();
    let actions = plan(&w, &state);
    assert_eq!(
        actions,
        [add("a", Claude, Agy, false), add("a", Claude, Codex, false)]
    );
    // Pendente de aprovação: só o que existe entra no histórico, e o plano não muda.
    record(&mut state, &w, &actions);
    assert_eq!(state.servers["a"].seen.len(), 1);
    assert_eq!(plan(&w, &state), actions);

    state.approved = true;
    let actions = plan(&w, &state);
    assert_eq!(
        actions,
        [add("a", Claude, Agy, true), add("a", Claude, Codex, true)]
    );
    apply(&mut w, &actions);
    settle(&w, &mut state);
    assert!(plan(&w, &state).is_empty());
    assert_eq!(state.servers["a"].seen.len(), 3);
}

#[test]
fn rodar_de_novo_nao_muda_nada() {
    let (w, mut state) = synced();
    assert!(plan(&w, &state).is_empty());
    let before = state.clone();
    settle(&w, &mut state);
    assert_eq!(state, before);
}

#[test]
fn falha_parcial_tenta_de_novo_so_o_que_faltou() {
    let mut w = world();
    put(&mut w, Claude, "a", stdio("v1"));
    let mut state = SyncState {
        approved: true,
        ..Default::default()
    };
    let first = plan(&w, &state);
    apply(&mut w, &first[..1]);
    settle(&w, &mut state);
    assert_eq!(plan(&w, &state), [add("a", Claude, Codex, true)]);

    // Removida a cópia que deu certo, pergunta em vez de recriar.
    drop_server(&mut w, Agy, "a");
    assert!(matches!(plan(&w, &state)[..], [SyncAction::Removed { .. }]));
}

#[test]
fn diferentes_sem_historico_e_conflito_ate_o_usuario_decidir() {
    let mut w = world();
    put(&mut w, Claude, "a", stdio("v1"));
    put(&mut w, Codex, "a", stdio("v2"));
    let mut state = SyncState::default();
    let conflict = SyncAction::Conflict {
        name: "a".into(),
        providers: vec![Claude, Codex],
    };
    assert_eq!(plan(&w, &state), [conflict]);

    state.keep_different(&w, "a");
    assert!(plan(&w, &state).is_empty());
}

#[test]
fn um_que_mudou_pergunta_antes_de_aplicar() {
    let (mut w, mut state) = synced();
    put(&mut w, Agy, "a", stdio("v2"));
    let changed = SyncAction::Changed {
        name: "a".into(),
        source: Agy,
        targets: vec![Claude, Codex],
    };
    let actions = plan(&w, &state);
    assert_eq!(actions, [changed]);
    // Sem resposta, o histórico não muda e a pergunta continua.
    record(&mut state, &w, &actions);
    assert_eq!(plan(&w, &state), actions);

    put(&mut w, Claude, "a", stdio("v2"));
    put(&mut w, Codex, "a", stdio("v2"));
    assert!(plan(&w, &state).is_empty());
}

#[test]
fn dois_que_mudaram_e_conflito() {
    let (mut w, state) = synced();
    put(&mut w, Claude, "a", stdio("v2"));
    put(&mut w, Agy, "a", stdio("v3"));
    assert!(matches!(
        plan(&w, &state)[..],
        [SyncAction::Conflict { .. }]
    ));
}

#[test]
fn remocao_sempre_pergunta_e_pode_ficar_nos_outros() {
    let (mut w, mut state) = synced();
    drop_server(&mut w, Claude, "a");
    let removed = SyncAction::Removed {
        name: "a".into(),
        gone: vec![Claude],
        remaining: vec![Agy, Codex],
    };
    let actions = plan(&w, &state);
    assert_eq!(actions, [removed]);
    record(&mut state, &w, &actions);
    assert_eq!(plan(&w, &state), actions);

    state.keep_removal(&w, "a");
    assert!(plan(&w, &state).is_empty());
    settle(&w, &mut state);
    assert!(plan(&w, &state).is_empty());
    // Se o usuário instalar de novo, volta a acompanhar.
    put(&mut w, Claude, "a", stdio("v1"));
    settle(&w, &mut state);
    assert!(state.servers["a"].skip.is_empty());
}

#[test]
fn removido_de_todos_sai_do_historico() {
    let (mut w, mut state) = synced();
    for p in Provider::ENABLED {
        drop_server(&mut w, p, "a");
    }
    assert!(plan(&w, &state).is_empty());
    settle(&w, &mut state);
    assert!(state.servers.is_empty());
}

#[test]
fn falha_de_leitura_nao_e_remocao() {
    let (mut w, mut state) = synced();
    // Provider inteiro ilegível.
    w.retain(|p| p.provider != Codex);
    assert!(plan(&w, &state).is_empty());
    settle(&w, &mut state);
    assert!(state.servers["a"].seen.contains_key(&Codex));

    // Só a entrada ilegível.
    let (mut w, state) = synced();
    drop_server(&mut w, Codex, "a");
    of(&mut w, Codex).unreadable.push("a".into());
    assert!(plan(&w, &state).is_empty());
}

#[test]
fn removido_com_um_provider_fora_pergunta_quando_ele_volta() {
    let (mut w, mut state) = synced();
    let codex = w.pop().unwrap();
    drop_server(&mut w, Claude, "a");
    drop_server(&mut w, Agy, "a");
    settle(&w, &mut state);
    w.push(codex);
    assert_eq!(
        plan(&w, &state),
        [SyncAction::Removed {
            name: "a".into(),
            gone: vec![Claude, Agy],
            remaining: vec![Codex],
        }]
    );
}

#[test]
fn nomes_parecidos_ou_mesmo_destino_seguram_a_copia() {
    let mut w = world();
    put(&mut w, Claude, "supabase-app", stdio("v1"));
    put(&mut w, Codex, "supabase_app", http("https://example.com/a"));
    put(&mut w, Claude, "docs", http("https://example.com/docs"));
    put(&mut w, Agy, "documentos", http("https://example.com/docs"));
    let mut state = SyncState::default();
    let dup = |first: &str, second: &str| SyncAction::Duplicate {
        first: first.into(),
        second: second.into(),
    };
    assert_eq!(
        plan(&w, &state),
        [
            dup("docs", "documentos"),
            dup("supabase-app", "supabase_app")
        ]
    );

    state.dismiss_duplicate("supabase_app", "supabase-app");
    let actions = plan(&w, &state);
    assert!(actions.contains(&add("supabase-app", Claude, Agy, false)));
    assert!(!actions.contains(&dup("supabase-app", "supabase_app")));
}

#[test]
fn mostra_o_motivo_quando_nao_da_para_copiar() {
    let mut w = world();
    put(
        &mut w,
        Claude,
        "sse",
        McpTransport::Sse {
            url: "https://example.com/sse".into(),
            headers: BTreeMap::new(),
        },
    );
    put(&mut w, Claude, "off", stdio("v1"));
    of(&mut w, Claude).servers[1].enabled = false;
    let state = SyncState::default();
    let actions = plan(&w, &state);
    assert_eq!(actions.len(), 4);
    assert!(actions.iter().all(|a| matches!(
        a,
        SyncAction::Blocked { reason, .. } if !reason.is_empty()
    )));
    // Informativo não segura o histórico nem gera laço.
    let mut state = state;
    record(&mut state, &w, &actions);
    assert_eq!(plan(&w, &state), actions);
}

#[test]
fn http_para_o_codex_nunca_e_automatico() {
    let mut w = world();
    put(&mut w, Claude, "h", http("https://example.com/mcp"));
    let state = SyncState {
        approved: true,
        ..Default::default()
    };
    assert_eq!(
        plan(&w, &state),
        [add("h", Claude, Agy, true), add("h", Claude, Codex, false)]
    );
}

#[test]
fn ignora_internos_locais_e_os_escolhidos() {
    let mut w = world();
    put(&mut w, Codex, "node_repl", stdio("node"));
    put(&mut w, Claude, "local", stdio("v1"));
    of(&mut w, Claude).servers[0].scope = McpScope::Local;
    put(&mut w, Claude, "meu", stdio("v2"));
    let mut state = SyncState::default();
    state.ignore("meu");
    assert!(plan(&w, &state).is_empty());
}

#[test]
fn nome_ilegivel_no_destino_nao_recebe_copia() {
    let mut w = world();
    put(&mut w, Claude, "a", stdio("v1"));
    of(&mut w, Codex).unreadable.push("a".into());
    assert_eq!(
        plan(&w, &SyncState::default()),
        [add("a", Claude, Agy, false)]
    );
}

/// O que a primeira sincronização proporia nesta máquina, sem gravar nada e sem mostrar
/// comandos ou valores: `cargo test plano_real -- --ignored --nocapture`.
#[test]
#[ignore]
fn plano_real() {
    use crate::sources::mcp_apply::{Providers, SystemProviders};
    let state = SyncState::default();
    let mut system = SystemProviders::discover(None, None).unwrap();
    // Nos testes o OpenCode não aponta para a pasta global real; aqui só se lê.
    if let Some(oc) = &mut system.opencode {
        oc.global = crate::sources::mcp::opencode::global_dir();
    }
    let read = system.read(&state);
    println!(
        "lidos: {:?}",
        read.iter().map(|p| p.provider).collect::<Vec<_>>()
    );
    for action in plan(&read, &SyncState::default()) {
        println!("{action:?}");
    }
}

#[test]
fn historico_vai_e_volta_em_json_sem_a_configuracao() {
    let (_, mut state) = synced();
    state.dismiss_duplicate("x", "y");
    let json = serde_json::to_string(&state).unwrap();
    assert!(!json.contains("v1"));
    assert_eq!(serde_json::from_str::<SyncState>(&json).unwrap(), state);
    // Valor fixo: mudar o hash faria todos parecerem editados.
    assert_eq!(fingerprint(&stdio("v1")), 0xc8501658e62d68b0);
    assert_ne!(fingerprint(&stdio("v1")), fingerprint(&stdio("v2")));
}
