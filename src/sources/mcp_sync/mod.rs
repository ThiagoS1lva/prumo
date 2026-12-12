//! Planejador da sincronização de MCPs entre os providers (`docs/mcp-sync.md`).
//!
//! Puro: recebe o que foi lido de cada provider e o histórico, e devolve o que fazer. Não lê
//! arquivos nem chama CLIs. Duas regras atravessam tudo: um provider que não pôde ser lido fica
//! de fora (falha de leitura não é remoção), e nada que já existe é sobrescrito sem o usuário.
//!
//! Fluxo: `plan` → executar as ações → reler → `record` com o plano do que foi relido.

#[cfg(test)]
mod tests;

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
    /// O usuário desligou a cópia automática; as cópias passam a esperar um clique.
    pub auto_off: bool,
    pub servers: BTreeMap<String, History>,
    /// Nomes que o usuário tirou da sincronização.
    pub ignored: BTreeSet<String>,
    /// Pares que o usuário disse serem servidores diferentes.
    pub distinct: BTreeSet<(String, String)>,
    /// Destinos das cópias automáticas, anotados a cada aprovação. Um provider que aparece
    /// depois (o OpenCode, ou um agente instalado mais tarde) espera nova aprovação. Vazio num
    /// histórico de antes do campo: valem os três primeiros providers.
    pub joined: BTreeSet<Provider>,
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
                    // Origem e destino aprovados: um provider que entrou depois não recebe
                    // nem espalha cópias antes da aprovação dele.
                    automatic: state.joined(from) && state.joined(to) && !opens_browser,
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
    /// O provider recebe as cópias automáticas (a sincronização foi aprovada para ele).
    pub fn joined(&self, provider: Provider) -> bool {
        self.approved
            && if self.joined.is_empty() {
                Provider::ENABLED.contains(&provider)
            } else {
                self.joined.contains(&provider)
            }
    }

    /// Aprova a sincronização para estes providers, mantendo os de um histórico antigo.
    pub fn join(&mut self, providers: impl IntoIterator<Item = Provider>) {
        if self.approved && self.joined.is_empty() {
            self.joined.extend(Provider::ENABLED);
        }
        self.approved = true;
        self.joined.extend(providers);
    }

    /// Providers lidos agora que ainda esperam aprovação, depois da primeira.
    pub fn waiting(&self, read: &[ProviderMcps]) -> Vec<Provider> {
        if !self.approved {
            return Vec::new();
        }
        read.iter()
            .map(|p| p.provider)
            .filter(|p| !self.joined(*p))
            .collect()
    }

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
