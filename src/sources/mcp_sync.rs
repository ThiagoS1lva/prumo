//! Planejador da sincronização de MCPs entre os providers (`docs/mcp-sync.md`).
//!
//! Puro: recebe o que foi lido de cada provider e o histórico, e devolve o que fazer. Não lê
//! arquivos nem chama CLIs. Duas regras atravessam tudo: um provider que não pôde ser lido fica
//! de fora (falha de leitura não é remoção), e nada que já existe é sobrescrito sem o usuário.
//!
//! Fluxo: `plan` → executar as ações → reler → `record` com o plano do que foi relido.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::mcp::{McpScope, McpServer, McpTransport, copy_block_reason};
use crate::model::Provider;

/// Servidores que são parte do próprio provider e não fazem sentido nos outros.
const INTERNAL: &[&str] = &["node_repl"];

/// MCPs lidos de um provider. Quem falhou na leitura (ou não está instalado) não entra na lista.
#[derive(Debug, Clone)]
pub struct ProviderMcps {
    pub provider: Provider,
    /// Só os globais contam; locais de projeto e `.mcp.json` são ignorados aqui.
    pub servers: Vec<McpServer>,
    /// Nomes presentes que não puderam ser interpretados.
    pub unreadable: Vec<String>,
}

/// O que já foi sincronizado e o que o usuário decidiu. Não guarda comando, URL, `env` nem
/// headers: só a impressão digital de cada configuração.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncState {
    /// A primeira sincronização foi aprovada; sem isso nada é automático.
    pub approved: bool,
    pub servers: BTreeMap<String, History>,
    /// Nomes que o usuário tirou da sincronização.
    pub ignored: BTreeSet<String>,
    /// Pares que o usuário disse serem servidores diferentes.
    pub distinct: BTreeSet<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// Providers que tinham o servidor, com a impressão digital da configuração de cada um.
    pub seen: BTreeMap<Provider, u64>,
    /// Providers em que o usuário não quer este servidor.
    pub skip: BTreeSet<Provider>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    /// Copiar para quem não tem. `automatic` diz se dispensa o usuário.
    Add {
        name: String,
        from: Provider,
        to: Provider,
        automatic: bool,
    },
    /// Não dá para copiar. Só informativo.
    Blocked {
        name: String,
        to: Provider,
        reason: String,
    },
    /// Configurações diferentes e não há como saber qual vale.
    Conflict {
        name: String,
        providers: Vec<Provider>,
    },
    /// Um provider mudou: perguntar se aplica nos outros.
    Changed {
        name: String,
        source: Provider,
        targets: Vec<Provider>,
    },
    /// Sumiu de onde estava: perguntar o que fazer.
    Removed {
        name: String,
        gone: Vec<Provider>,
        remaining: Vec<Provider>,
    },
    /// Parecem o mesmo servidor com nomes diferentes: nenhum é copiado até o usuário decidir.
    Duplicate { first: String, second: String },
}

type View<'a> = BTreeMap<&'a str, BTreeMap<Provider, &'a McpServer>>;

struct Inputs<'a> {
    readable: BTreeSet<Provider>,
    view: View<'a>,
    unreadable: BTreeSet<(Provider, &'a str)>,
}

impl<'a> Inputs<'a> {
    fn new(read: &'a [ProviderMcps]) -> Self {
        let mut view: View<'a> = BTreeMap::new();
        let mut unreadable = BTreeSet::new();
        for provider in read {
            for server in &provider.servers {
                if server.scope == McpScope::User {
                    view.entry(server.name.as_str())
                        .or_default()
                        .insert(provider.provider, server);
                }
            }
            for name in &provider.unreadable {
                unreadable.insert((provider.provider, name.as_str()));
            }
        }
        Self {
            readable: read.iter().map(|p| p.provider).collect(),
            view,
            unreadable,
        }
    }

    /// Estava no histórico, o provider foi lido e o nome não está mais lá.
    fn gone(&self, name: &str, history: Option<&History>) -> Vec<Provider> {
        let present = self.view.get(name);
        history
            .into_iter()
            .flat_map(|h| h.seen.keys().copied())
            .filter(|p| {
                self.readable.contains(p)
                    && !present.is_some_and(|m| m.contains_key(p))
                    && !self.unreadable.contains(&(*p, name))
            })
            .collect()
    }

    /// Providers lidos que ainda não têm o nome e onde o usuário não o recusou.
    fn missing(&self, name: &str, history: Option<&History>) -> Vec<Provider> {
        let present = self.view.get(name);
        self.readable
            .iter()
            .copied()
            .filter(|p| {
                !present.is_some_and(|m| m.contains_key(p))
                    && !self.unreadable.contains(&(*p, name))
                    && !history.is_some_and(|h| h.skip.contains(p))
            })
            .collect()
    }
}

fn is_left_out(state: &SyncState, name: &str) -> bool {
    INTERNAL.contains(&name) || state.ignored.contains(name)
}

/// FNV-1a: estável entre versões do Rust, ao contrário do `DefaultHasher`.
pub fn fingerprint(transport: &McpTransport) -> u64 {
    let bytes = serde_json::to_vec(transport).unwrap_or_default();
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Mesmo comando com os mesmos argumentos, ou mesma URL.
fn same_target(a: &McpTransport, b: &McpTransport) -> bool {
    use McpTransport::{Http, Sse, Stdio};
    match (a, b) {
        (
            Stdio { command, args, .. },
            Stdio {
                command: other,
                args: other_args,
                ..
            },
        ) => command == other && args == other_args,
        (Http { url, .. } | Sse { url, .. }, Http { url: other, .. } | Sse { url: other, .. }) => {
            url == other
        }
        _ => false,
    }
}

fn normalized(name: &str) -> String {
    name.to_lowercase().replace('_', "-")
}

fn duplicates(inputs: &Inputs, state: &SyncState) -> Vec<(String, String)> {
    let names: Vec<&str> = inputs
        .view
        .keys()
        .copied()
        .filter(|name| !is_left_out(state, name))
        .collect();
    let mut out = Vec::new();
    for (i, first) in names.iter().enumerate() {
        for second in &names[i + 1..] {
            let similar = normalized(first) == normalized(second)
                || inputs.view[first].values().any(|a| {
                    inputs.view[second]
                        .values()
                        .any(|b| same_target(&a.transport, &b.transport))
                });
            // Se nenhum dos dois tem para onde ir, não há o que decidir.
            let would_copy = [first, second]
                .iter()
                .any(|n| !inputs.missing(n, state.servers.get(**n)).is_empty());
            let pair = (first.to_string(), second.to_string());
            if similar && would_copy && !state.distinct.contains(&pair) {
                out.push(pair);
            }
        }
    }
    out
}

/// O que fazer para os providers ficarem iguais.
pub fn plan(read: &[ProviderMcps], state: &SyncState) -> Vec<SyncAction> {
    let inputs = Inputs::new(read);
    let mut actions = Vec::new();
    let mut held = BTreeSet::new();
    for (first, second) in duplicates(&inputs, state) {
        held.insert(first.clone());
        held.insert(second.clone());
        actions.push(SyncAction::Duplicate { first, second });
    }
    let names: BTreeSet<&str> = inputs
        .view
        .keys()
        .copied()
        .chain(state.servers.keys().map(String::as_str))
        .filter(|name| !is_left_out(state, name))
        .collect();
    for name in names {
        plan_name(&inputs, state, name, held.contains(name), &mut actions);
    }
    actions
}

fn plan_name(
    inputs: &Inputs,
    state: &SyncState,
    name: &str,
    held: bool,
    actions: &mut Vec<SyncAction>,
) {
    let Some(present) = inputs.view.get(name) else {
        return;
    };
    let history = state.servers.get(name);
    let gone = inputs.gone(name, history);
    if !gone.is_empty() {
        actions.push(SyncAction::Removed {
            name: name.into(),
            gone,
            remaining: present.keys().copied().collect(),
        });
        return;
    }
    let now: BTreeMap<Provider, u64> = present
        .iter()
        .map(|(p, s)| (*p, fingerprint(&s.transport)))
        .collect();
    let before = |p: &Provider| history.and_then(|h| h.seen.get(p)).copied();
    if now.values().collect::<BTreeSet<_>>().len() > 1 {
        // Diferentes, mas como o usuário já aceitou: nada a fazer, e não há de onde copiar.
        if now.iter().all(|(p, fp)| before(p) == Some(*fp)) {
            return;
        }
        let changed: Vec<Provider> = now
            .iter()
            .filter(|(p, fp)| before(p).is_some_and(|old| old != **fp))
            .map(|(p, _)| *p)
            .collect();
        // Só é "um mudou" se os outros seguem iguais ao que o que mudou era antes.
        if let [source] = changed[..]
            && now
                .iter()
                .filter(|(p, _)| **p != source)
                .all(|(p, fp)| before(p) == Some(*fp) && before(&source) == Some(*fp))
        {
            actions.push(SyncAction::Changed {
                name: name.into(),
                source,
                targets: now.keys().copied().filter(|p| *p != source).collect(),
            });
        } else {
            actions.push(SyncAction::Conflict {
                name: name.into(),
                providers: now.keys().copied().collect(),
            });
        }
        return;
    }
    if held {
        return;
    }
    for to in inputs.missing(name, history) {
        let mut enabled = present.iter().filter(|(_, s)| s.enabled).peekable();
        let Some(&(_, first)) = enabled.peek() else {
            actions.push(SyncAction::Blocked {
                name: name.into(),
                to,
                reason: "Desativado na origem".into(),
            });
            continue;
        };
        match enabled.find(|(_, s)| copy_block_reason(s, to).is_none()) {
            Some((&from, server)) => {
                // O `add` HTTP do Codex pode abrir o navegador: espera um clique.
                let opens_browser =
                    to == Provider::Codex && matches!(server.transport, McpTransport::Http { .. });
                actions.push(SyncAction::Add {
                    name: name.into(),
                    from,
                    to,
                    automatic: state.approved && !opens_browser,
                });
            }
            None => actions.push(SyncAction::Blocked {
                name: name.into(),
                to,
                reason: copy_block_reason(first, to).unwrap_or_default(),
            }),
        }
    }
}

/// Anota no histórico o que existe, menos nos nomes com pergunta em aberto (conflito, edição e
/// remoção), para a resposta não se perder. `actions` é o plano de `read`: chame depois de
/// executar e reler. Uma cópia pendente não segura o registro: se o usuário remover o que já foi
/// copiado, isso vira pergunta em vez de o servidor voltar sozinho.
pub fn record(state: &mut SyncState, read: &[ProviderMcps], actions: &[SyncAction]) {
    let inputs = Inputs::new(read);
    let pending: BTreeSet<&str> = actions
        .iter()
        .filter_map(|action| match action {
            SyncAction::Conflict { name, .. }
            | SyncAction::Changed { name, .. }
            | SyncAction::Removed { name, .. } => Some(name.as_str()),
            SyncAction::Add { .. } | SyncAction::Blocked { .. } | SyncAction::Duplicate { .. } => {
                None
            }
        })
        .collect();
    let names: BTreeSet<String> = inputs
        .view
        .keys()
        .map(|n| n.to_string())
        .chain(state.servers.keys().cloned())
        .filter(|n| !is_left_out(state, n) && !pending.contains(n.as_str()))
        .collect();
    for name in names {
        // Sumiu de todos os lidos, mas pode estar num que não foi lido: guardar como está,
        // para perguntar quando ele voltar em vez de recriar o que foi removido.
        let history = state.servers.get(&name);
        if !inputs.view.contains_key(name.as_str())
            && history.is_some_and(|h| h.seen.keys().any(|p| !inputs.readable.contains(p)))
        {
            continue;
        }
        remember(state, &inputs, &name);
    }
}

/// Passa o histórico do nome a refletir o que está nos providers lidos.
fn remember(state: &mut SyncState, inputs: &Inputs, name: &str) {
    let present = inputs.view.get(name);
    let entry = state.servers.entry(name.to_string()).or_default();
    for &provider in &inputs.readable {
        match present.and_then(|m| m.get(&provider)) {
            Some(server) => {
                entry.seen.insert(provider, fingerprint(&server.transport));
                entry.skip.remove(&provider);
            }
            None if !inputs.unreadable.contains(&(provider, name)) => {
                entry.seen.remove(&provider);
            }
            None => {}
        }
    }
    if entry.seen.is_empty() {
        state.servers.remove(name);
    }
}

// Decisões do usuário. As demais (aplicar, restaurar, remover dos outros) mexem nos providers, e
// o histórico as acompanha no `record` seguinte.
impl SyncState {
    pub fn ignore(&mut self, name: &str) {
        self.ignored.insert(name.to_string());
        self.servers.remove(name);
    }

    pub fn dismiss_duplicate(&mut self, first: &str, second: &str) {
        let (a, b) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        self.distinct.insert((a.to_string(), b.to_string()));
    }

    /// Resposta a um conflito ou edição: cada provider fica com a sua configuração.
    pub fn keep_different(&mut self, read: &[ProviderMcps], name: &str) {
        remember(self, &Inputs::new(read), name);
    }

    /// Resposta a uma remoção: quem ainda tem fica com o servidor, quem removeu não o recebe.
    pub fn keep_removal(&mut self, read: &[ProviderMcps], name: &str) {
        let inputs = Inputs::new(read);
        let gone = inputs.gone(name, self.servers.get(name));
        remember(self, &inputs, name);
        if let Some(entry) = self.servers.get_mut(name) {
            entry.skip.extend(gone);
        }
    }
}

#[cfg(test)]
mod tests {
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
        Provider::ALL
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
        for p in Provider::ALL {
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
        for p in Provider::ALL {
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
        use crate::sources::mcp;
        let codex = mcp::read_codex_mcp_config(&mcp::codex_config_path().unwrap()).unwrap();
        let read = [
            (Claude, mcp::discover_claude_local(None), Vec::new()),
            (Agy, mcp::discover_agy_local(), Vec::new()),
            (Codex, codex.servers, codex.unreadable),
        ]
        .map(|(provider, servers, unreadable)| ProviderMcps {
            provider,
            servers,
            unreadable,
        });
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
}
