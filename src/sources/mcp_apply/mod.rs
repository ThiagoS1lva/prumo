//! Executa o que o planejador (`mcp_sync`) decidiu (`docs/mcp-sync.md`).
//!
//! Toda escrita segue a mesma sequência: reler o destino, fazer cópia de segurança, chamar o CLI
//! e reler para confirmar. O código de saída não basta, e o `agy` e o `codex` sobrescreveriam um
//! nome existente sem avisar. Tudo aqui bloqueia: rodar fora da thread da UI.

mod system;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::SourceError;
use super::mcp::{self, McpScope, McpServer, McpTransport, copy_block_reason, edit_block_reason};
use super::mcp_sync::{ProviderMcps, SyncAction, SyncState, fingerprint, plan, record};
use crate::model::Provider;

pub use system::SystemProviders;
pub(crate) use system::write_backup;

/// O acesso aos providers, separado para os testes usarem um falso.
pub trait Providers {
    /// Quem pôde ser lido agora.
    fn read(&mut self, state: &SyncState) -> Vec<ProviderMcps>;
    /// Guarda a configuração antes de escrever nela.
    fn backup(&mut self, provider: Provider) -> Result<(), SourceError>;
    /// `true` quando gravou, mas o login ficou pendente.
    fn add(
        &mut self,
        provider: Provider,
        name: &str,
        transport: &McpTransport,
    ) -> Result<bool, SourceError>;
    /// Troca a configuração de um servidor que existe.
    fn replace(&mut self, old: &McpServer, transport: &McpTransport) -> Result<bool, SourceError>;
    fn remove(&mut self, provider: Provider, name: &str) -> Result<(), SourceError>;
}

/// Resposta do usuário a uma pendência.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Conflito ou edição: vale a configuração deste provider.
    UseVersion { name: String, source: Provider },
    /// Conflito ou edição: cada um fica com a sua.
    KeepDifferent { name: String },
    /// Remoção: devolver a quem removeu.
    Restore { name: String },
    /// Remoção: tirar também dos outros.
    RemoveEverywhere { name: String },
    /// Remoção: os outros ficam com ele.
    KeepRemoval { name: String },
    /// Fora da sincronização.
    Ignore { name: String },
    /// De volta à sincronização.
    Unignore { name: String },
    /// Não são o mesmo servidor.
    NotDuplicate { first: String, second: String },
    /// Liga ou desliga a cópia automática. Ligar copia o que está pendente.
    SetAutomatic(bool),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Escritas confirmadas pela releitura.
    pub done: Vec<(String, Provider)>,
    pub failed: Vec<(String, Provider, String)>,
    pub login_pending: Vec<(String, Provider)>,
    /// O plano depois de tudo.
    pub pending: Vec<SyncAction>,
}

/// Só relê e replaneja, anotando no histórico o que existe. Não escreve nos providers.
pub fn refresh(providers: &mut impl Providers, state: &mut SyncState) -> SyncReport {
    Run::new(providers, state).finish()
}

/// Copia o que dispensa o usuário. Antes da primeira aprovação, não escreve nada.
pub fn run_automatic(providers: &mut impl Providers, state: &mut SyncState) -> SyncReport {
    let mut run = Run::new(providers, state);
    run.copy_automatic();
    run.finish()
}

/// A primeira sincronização, ou a de um provider que entrou depois, aprovada pelo usuário. O
/// que abre o navegador continua pendente.
pub fn approve(providers: &mut impl Providers, state: &mut SyncState) -> SyncReport {
    let readable: Vec<Provider> = providers.read(state).iter().map(|p| p.provider).collect();
    state.join(readable);
    run_automatic(providers, state)
}

/// Uma cópia pedida com clique (as que não são automáticas).
pub fn add_one(
    providers: &mut impl Providers,
    state: &mut SyncState,
    name: &str,
    to: Provider,
) -> SyncReport {
    let mut run = Run::new(providers, state);
    let source = run.plan().into_iter().find_map(|a| match a {
        SyncAction::Add {
            name: n,
            from,
            to: t,
            ..
        } if n == name && t == to => Some(from),
        _ => None,
    });
    run.attempt(name, to, |run| match source {
        Some(from) => run.copy(name, from, to),
        None => Err(SourceError::new("Não há mais o que copiar")),
    });
    run.finish()
}

pub fn decide(
    providers: &mut impl Providers,
    state: &mut SyncState,
    decision: &Decision,
) -> SyncReport {
    let mut run = Run::new(providers, state);
    match decision {
        Decision::UseVersion { name, source } => {
            let targets: Vec<Provider> = run
                .holders(name)
                .into_iter()
                .filter(|s| s.provider != *source)
                .map(|s| s.provider)
                .collect();
            for target in targets {
                run.attempt(name, target, |run| run.replace(name, *source, target));
            }
        }
        Decision::KeepDifferent { name } => {
            let read = run.read();
            run.state.keep_different(&read, name);
        }
        Decision::Restore { name } => {
            for action in run.plan() {
                if let SyncAction::Removed {
                    name: n,
                    gone,
                    remaining,
                } = action
                    && n == *name
                {
                    for to in gone {
                        run.attempt(name, to, |run| run.restore(name, &remaining, to));
                    }
                }
            }
        }
        Decision::RemoveEverywhere { name } => {
            for server in run.holders(name) {
                run.attempt(name, server.provider, |run| {
                    run.remove(name, server.provider)
                });
            }
        }
        Decision::KeepRemoval { name } => {
            let read = run.read();
            run.state.keep_removal(&read, name);
        }
        Decision::Ignore { name } => run.state.ignore(name),
        Decision::Unignore { name } => {
            run.state.ignored.remove(name);
        }
        Decision::NotDuplicate { first, second } => run.state.dismiss_duplicate(first, second),
        Decision::SetAutomatic(on) => {
            run.state.auto_off = !on;
            if *on {
                run.copy_automatic();
            }
        }
    }
    run.finish()
}

/// Quem escreve nos providers ou no `sync.json` segura esta trava, para o observador não ler o
/// meio de uma edição (remover + adicionar) feita pela página.
pub fn write_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Só a parte de MCPs das configurações: o resto do `~/.claude.json` muda o tempo todo.
pub type Signature = Vec<(Provider, Vec<(String, u64, bool)>, Vec<String>)>;

fn signature(read: &[ProviderMcps]) -> Signature {
    read.iter()
        .map(|p| {
            let mut servers: Vec<(String, u64, bool)> = p
                .servers
                .iter()
                .filter(|s| s.scope == McpScope::User)
                .map(|s| (s.name.clone(), fingerprint(&s.transport), s.enabled))
                .collect();
            servers.sort();
            let mut unreadable = p.unreadable.clone();
            unreadable.sort();
            (p.provider, servers, unreadable)
        })
        .collect()
}

/// O que o observador viu numa passada.
#[derive(Debug, PartialEq, Eq)]
pub enum Watched {
    Unchanged,
    /// Os MCPs mudaram, mas nada é automático: falta a primeira aprovação, ou o usuário
    /// desligou.
    Changed,
    Synced(SyncReport),
}

/// Sincroniza só quando os MCPs mudaram desde a última passada (na primeira, sempre). Guardar o
/// que havia antes da escrita faz a passada seguinte conferir o resultado, sem laço e sem
/// repetir uma cópia que falhou sem mudar nada.
pub fn watched(
    providers: &mut impl Providers,
    state: &mut SyncState,
    last: &mut Option<Signature>,
) -> Watched {
    let now = signature(&providers.read(state));
    if last.as_ref() == Some(&now) {
        return Watched::Unchanged;
    }
    *last = Some(now);
    if !state.approved || state.auto_off {
        return Watched::Changed;
    }
    Watched::Synced(run_automatic(providers, state))
}

fn server_in<'a>(
    read: &'a [ProviderMcps],
    provider: Provider,
    name: &str,
) -> Option<&'a McpServer> {
    read.iter()
        .find(|p| p.provider == provider)?
        .servers
        .iter()
        .find(|s| s.name == name && s.scope == McpScope::User)
}

/// O destino precisa ter sido lido; devolve se o nome já existe lá.
fn taken(read: &[ProviderMcps], provider: Provider, name: &str) -> Result<bool, SourceError> {
    let target = read
        .iter()
        .find(|p| p.provider == provider)
        .ok_or_else(|| {
            SourceError::new(format!(
                "Não foi possível ler a configuração do {}",
                provider.label()
            ))
        })?;
    Ok(server_in(read, provider, name).is_some() || target.unreadable.iter().any(|n| n == name))
}

struct Run<'a, P: Providers> {
    providers: &'a mut P,
    state: &'a mut SyncState,
    backed_up: BTreeSet<Provider>,
    report: SyncReport,
}

impl<'a, P: Providers> Run<'a, P> {
    fn new(providers: &'a mut P, state: &'a mut SyncState) -> Self {
        Self {
            providers,
            state,
            backed_up: BTreeSet::new(),
            report: SyncReport::default(),
        }
    }

    fn read(&mut self) -> Vec<ProviderMcps> {
        self.providers.read(self.state)
    }

    fn plan(&mut self) -> Vec<SyncAction> {
        let read = self.read();
        plan(&read, self.state)
    }

    /// As cópias que o plano marca como dispensando o usuário.
    fn copy_automatic(&mut self) {
        for action in self.plan() {
            if let SyncAction::Add {
                name,
                from,
                to,
                automatic: true,
            } = action
            {
                self.attempt(&name, to, |run| run.copy(&name, from, to));
            }
        }
    }

    fn holders(&mut self, name: &str) -> Vec<McpServer> {
        let read = self.read();
        Provider::ALL
            .into_iter()
            .filter_map(|p| server_in(&read, p, name).cloned())
            .collect()
    }

    fn attempt(
        &mut self,
        name: &str,
        target: Provider,
        write: impl FnOnce(&mut Self) -> Result<bool, SourceError>,
    ) {
        match write(self) {
            Ok(login_pending) => {
                self.report.done.push((name.to_string(), target));
                if login_pending {
                    self.report.login_pending.push((name.to_string(), target));
                }
            }
            // Só a mensagem: a saída crua do CLI pode repetir `env` e headers.
            Err(e) => self
                .report
                .failed
                .push((name.to_string(), target, e.message)),
        }
    }

    fn backup(&mut self, provider: Provider) -> Result<(), SourceError> {
        if !self.backed_up.contains(&provider) {
            self.providers.backup(provider)?;
            self.backed_up.insert(provider);
        }
        Ok(())
    }

    /// Confere pela releitura. O erro do CLI só vale se a configuração não ficou como pedido.
    fn confirm(
        &mut self,
        name: &str,
        target: Provider,
        expected: Option<&McpTransport>,
        result: Result<bool, SourceError>,
    ) -> Result<bool, SourceError> {
        let read = self.read();
        let ok = match expected {
            Some(t) => server_in(&read, target, name)
                .is_some_and(|s| fingerprint(&s.transport) == fingerprint(t)),
            None => !taken(&read, target, name)?,
        };
        if ok {
            return Ok(result.unwrap_or(false));
        }
        Err(result.err().unwrap_or_else(|| {
            SourceError::new(format!(
                "O {} não ficou como esperado depois da escrita",
                target.label()
            ))
        }))
    }

    fn copy(&mut self, name: &str, from: Provider, to: Provider) -> Result<bool, SourceError> {
        let read = self.read();
        if taken(&read, to, name)? {
            return Err(SourceError::new(
                "Já existe um servidor com este nome; nada foi sobrescrito",
            ));
        }
        let source = server_in(&read, from, name)
            .filter(|s| s.enabled)
            .ok_or_else(|| SourceError::new("O servidor de origem mudou"))?;
        if let Some(reason) = copy_block_reason(source, to) {
            return Err(SourceError::new(reason));
        }
        self.backup(to)?;
        let result = self.providers.add(to, name, &source.transport);
        self.confirm(name, to, Some(&source.transport), result)
    }

    fn restore(
        &mut self,
        name: &str,
        remaining: &[Provider],
        to: Provider,
    ) -> Result<bool, SourceError> {
        let read = self.read();
        let from = remaining
            .iter()
            .copied()
            .find(|p| {
                server_in(&read, *p, name)
                    .is_some_and(|s| s.enabled && copy_block_reason(s, to).is_none())
            })
            .ok_or_else(|| SourceError::new("Nenhum provider tem uma versão que dê para copiar"))?;
        self.copy(name, from, to)
    }

    fn replace(
        &mut self,
        name: &str,
        source: Provider,
        target: Provider,
    ) -> Result<bool, SourceError> {
        let read = self.read();
        let new = server_in(&read, source, name)
            .ok_or_else(|| SourceError::new("O servidor de origem mudou"))?;
        let old = server_in(&read, target, name)
            .ok_or_else(|| SourceError::new("O servidor de destino não está mais lá"))?;
        if old.transport == new.transport {
            return Ok(false);
        }
        if let Some(reason) = copy_block_reason(new, target) {
            return Err(SourceError::new(reason));
        }
        if let Some(reason) = edit_block_reason(old) {
            return Err(SourceError::new(reason));
        }
        self.backup(target)?;
        let result = self.providers.replace(old, &new.transport);
        self.confirm(name, target, Some(&new.transport), result)
    }

    fn remove(&mut self, name: &str, provider: Provider) -> Result<bool, SourceError> {
        self.backup(provider)?;
        let result = self.providers.remove(provider, name).map(|()| false);
        self.confirm(name, provider, None, result)
    }

    fn finish(mut self) -> SyncReport {
        let read = self.read();
        let actions = plan(&read, self.state);
        record(self.state, &read, &actions);
        // Replanejado: o histórico novo pode ter resolvido pendências.
        self.report.pending = plan(&read, self.state);
        self.report
    }
}

// ---------------------------------------------------------------------------
// Histórico em disco
// ---------------------------------------------------------------------------

/// `%LOCALAPPDATA%\prumo\mcp`.
pub fn sync_dir() -> PathBuf {
    mcp::session_mcp_dir()
}

/// Sem arquivo, começa do zero. Um arquivo inválido é guardado de lado e também começa do zero,
/// o que volta a pedir a aprovação da primeira sincronização.
pub fn load_state(path: &Path) -> SyncState {
    let Ok(text) = std::fs::read_to_string(path) else {
        return SyncState::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        let _ = std::fs::rename(path, path.with_extension("json.invalido"));
        SyncState::default()
    })
}

/// Grava por um temporário, para um encerramento no meio não truncar o histórico.
pub fn save_state(path: &Path, state: &SyncState) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec_pretty(state)?)?;
    std::fs::rename(&temp, path)
}
