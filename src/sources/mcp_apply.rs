//! Executa o que o planejador (`mcp_sync`) decidiu (`docs/mcp-sync.md`).
//!
//! Toda escrita segue a mesma sequência: reler o destino, fazer cópia de segurança, chamar o CLI
//! e reler para confirmar. O código de saída não basta, e o `agy` e o `codex` sobrescreveriam um
//! nome existente sem avisar. Tudo aqui bloqueia: rodar fora da thread da UI.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::mcp::{
    self, CodexAdd, CodexCli, McpScope, McpServer, McpTransport, copy_block_reason,
    edit_block_reason,
};
use super::mcp_sync::{ProviderMcps, SyncAction, SyncState, fingerprint, plan, record};
use super::{SourceError, probe};
use crate::model::Provider;

const CLI_TIMEOUT: Duration = Duration::from_secs(20);
/// Cópias de segurança guardadas por provider.
const BACKUPS_KEPT: usize = 5;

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

/// A primeira sincronização, aprovada pelo usuário. O que abre o navegador continua pendente.
pub fn approve(providers: &mut impl Providers, state: &mut SyncState) -> SyncReport {
    state.approved = true;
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

// ---------------------------------------------------------------------------
// Os providers de verdade
// ---------------------------------------------------------------------------

/// Os arquivos e CLIs desta máquina. Os caminhos e o ambiente são campos para dar para apontar
/// tudo a uma pasta descartável.
pub struct SystemProviders {
    pub claude_json: PathBuf,
    pub agy_config: PathBuf,
    pub codex: Option<CodexCli>,
    /// Variáveis extras para o `claude` e o `agy`.
    pub envs: Vec<(String, OsString)>,
    /// Pasta de trabalho dos CLIs.
    pub cwd: PathBuf,
    pub backup_dir: PathBuf,
}

impl SystemProviders {
    pub fn discover(codex_binary: Option<&Path>) -> Option<Self> {
        Some(Self {
            claude_json: mcp::claude_json_path()?,
            agy_config: mcp::agy_mcp_config_path()?,
            codex: CodexCli::discover(codex_binary).ok(),
            envs: Vec::new(),
            cwd: crate::config::probe_dir(),
            backup_dir: sync_dir().join("backup"),
        })
    }

    fn run(&self, binary: &str, args: Vec<String>) -> Result<(), SourceError> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let envs: Vec<(&str, &std::ffi::OsStr)> = self
            .envs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_os_str()))
            .collect();
        let out = probe::run_with(
            binary,
            &refs,
            &self.cwd,
            &envs,
            CLI_TIMEOUT,
            probe::OnTimeout::KillTree,
        )
        .map_err(|e| e.into_source_error(binary))?;
        if out.success {
            Ok(())
        } else {
            Err(SourceError::new(format!(
                "`{binary} mcp` terminou com erro"
            )))
        }
    }

    fn codex(&self) -> Result<&CodexCli, SourceError> {
        self.codex
            .as_ref()
            .ok_or_else(|| SourceError::new("`codex` não encontrado"))
    }

    fn claude_add(&self, name: &str, transport: &McpTransport) -> Result<(), SourceError> {
        let args = mcp::claude_add_json_args(name, McpScope::User, transport)
            .map_err(|e| SourceError::new(e.to_string()))?;
        self.run("claude", args)
    }

    fn agy_add(&self, name: &str, transport: &McpTransport) -> Result<(), SourceError> {
        let args =
            mcp::agy_add_args(name, transport).map_err(|e| SourceError::new(e.to_string()))?;
        self.run("agy", args)
    }
}

/// Um provider cuja configuração ainda não existe conta como vazio, desde que o CLI esteja
/// instalado e o histórico nunca tenha visto nada nele. Senão, sumir o arquivo pareceria a
/// remoção de tudo.
fn absent_is_empty(state: &SyncState, provider: Provider, installed: bool) -> bool {
    installed
        && !state
            .servers
            .values()
            .any(|h| h.seen.contains_key(&provider))
}

/// `mcpServers` globais do Claude ou do `agy`. `None` quando não dá para confiar na leitura.
fn read_json_provider(
    provider: Provider,
    path: &Path,
    state: &SyncState,
    installed: bool,
) -> Option<ProviderMcps> {
    let empty = ProviderMcps {
        provider,
        servers: Vec::new(),
        unreadable: Vec::new(),
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => return absent_is_empty(state, provider, installed).then_some(empty),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return absent_is_empty(state, provider, installed).then_some(empty);
        }
        Err(_) => return None,
    };
    let root: Value = serde_json::from_str(&text).ok()?;
    let root_object = root.as_object()?;
    let Some(section) = root_object.get("mcpServers") else {
        return Some(empty);
    };
    let names: Vec<&String> = section.as_object()?.keys().collect();
    let servers = if provider == Provider::Claude {
        mcp::parse_claude_local_configs(Some(&root), None, None)
    } else {
        mcp::parse_agy_mcp_config(&root)
    };
    let unreadable = names
        .into_iter()
        .filter(|name| !servers.iter().any(|s| s.name == **name))
        .cloned()
        .collect();
    Some(ProviderMcps {
        provider,
        servers,
        unreadable,
    })
}

fn on_path(binary: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|dir| dir.join(format!("{binary}.exe")).is_file() || dir.join(binary).is_file())
    })
}

impl Providers for SystemProviders {
    fn read(&mut self, state: &SyncState) -> Vec<ProviderMcps> {
        let claude = read_json_provider(
            Provider::Claude,
            &self.claude_json,
            state,
            on_path("claude"),
        );
        let agy = read_json_provider(
            Provider::Antigravity,
            &self.agy_config,
            state,
            on_path("agy"),
        );
        let codex = self.codex.as_ref().and_then(|cli| {
            if !cli.config.exists() {
                return absent_is_empty(state, Provider::Codex, true).then(|| ProviderMcps {
                    provider: Provider::Codex,
                    servers: Vec::new(),
                    unreadable: Vec::new(),
                });
            }
            let config = mcp::read_codex_mcp_config(&cli.config).ok()?;
            Some(ProviderMcps {
                provider: Provider::Codex,
                servers: config.servers,
                unreadable: config.unreadable,
            })
        });
        [claude, agy, codex].into_iter().flatten().collect()
    }

    /// Do Claude vai só o bloco `mcpServers`: o resto do `~/.claude.json` tem dados da conta.
    fn backup(&mut self, provider: Provider) -> Result<(), SourceError> {
        let (source, extension) = match provider {
            Provider::Claude => (self.claude_json.clone(), "json"),
            Provider::Antigravity => (self.agy_config.clone(), "json"),
            Provider::Codex => (self.codex()?.config.clone(), "toml"),
        };
        if !source.exists() {
            return Ok(());
        }
        let fail = || SourceError::new("Não foi possível fazer a cópia de segurança");
        let mut content = std::fs::read(&source).map_err(|_| fail())?;
        if provider == Provider::Claude {
            let root: Value = serde_json::from_slice(&content).map_err(|_| fail())?;
            content = serde_json::to_vec_pretty(&json!({ "mcpServers": root.get("mcpServers") }))
                .map_err(|_| fail())?;
        }
        write_backup(&self.backup_dir, provider.slug(), extension, &content).map_err(|_| fail())
    }

    fn add(
        &mut self,
        provider: Provider,
        name: &str,
        transport: &McpTransport,
    ) -> Result<bool, SourceError> {
        match provider {
            Provider::Claude => self.claude_add(name, transport)?,
            Provider::Antigravity => self.agy_add(name, transport)?,
            Provider::Codex => {
                let added = self.codex()?.add(name, transport, &self.cwd)?;
                return Ok(added == CodexAdd::LoginPending);
            }
        }
        Ok(false)
    }

    fn replace(&mut self, old: &McpServer, transport: &McpTransport) -> Result<bool, SourceError> {
        let name = old.name.as_str();
        match old.provider {
            Provider::Claude => {
                // O `add-json` recusa nome existente: remove, adiciona e devolve se falhar.
                mcp::claude_add_json_args(name, McpScope::User, transport)
                    .map_err(|e| SourceError::new(e.to_string()))?;
                self.remove(Provider::Claude, name)?;
                if let Err(e) = self.claude_add(name, transport) {
                    let _ = self.claude_add(name, &old.transport);
                    return Err(e);
                }
            }
            Provider::Antigravity => {
                self.agy_add(name, transport)?;
                // O `add` reativa o que estava desligado.
                if !old.enabled {
                    self.run("agy", mcp::agy_toggle_args(name, false))?;
                }
            }
            Provider::Codex => {
                let added = self.codex()?.replace(name, transport, &self.cwd)?;
                return Ok(added == CodexAdd::LoginPending);
            }
        }
        Ok(false)
    }

    fn remove(&mut self, provider: Provider, name: &str) -> Result<(), SourceError> {
        match provider {
            Provider::Claude => self.run("claude", mcp::claude_remove_args(name, McpScope::User)),
            Provider::Antigravity => self.run("agy", mcp::agy_remove_args(name)),
            Provider::Codex => self.codex()?.remove(name, &self.cwd),
        }
    }
}

/// `<provider>-<data>.<ext>`, mantendo só as últimas.
fn write_backup(dir: &Path, prefix: &str, extension: &str, content: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    std::fs::write(dir.join(format!("{prefix}-{stamp}.{extension}")), content)?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&format!("{prefix}-")))
        })
        .collect();
    old.sort();
    let excess = old.len().saturating_sub(BACKUPS_KEPT);
    for path in &old[..excess] {
        std::fs::remove_file(path)?;
    }
    Ok(())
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

    fn server(provider: Provider, name: &str, transport: McpTransport) -> McpServer {
        McpServer {
            name: name.into(),
            provider,
            scope: McpScope::User,
            transport,
            enabled: true,
            status: McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        }
    }

    /// Providers em memória, com falhas que dá para ligar.
    #[derive(Default)]
    struct Fake {
        servers: Vec<McpServer>,
        writes: Vec<String>,
        backups: Vec<Provider>,
        fail_add: Option<Provider>,
        silent_add: Option<Provider>,
        fail_backup: bool,
        /// Aparece depois de N leituras, como se instalado por fora.
        appears: Option<(usize, McpServer)>,
        reads: usize,
    }

    impl Fake {
        fn with(servers: &[(Provider, &str, &str)]) -> Self {
            Self {
                servers: servers
                    .iter()
                    .map(|(p, n, c)| server(*p, n, stdio(c)))
                    .collect(),
                ..Default::default()
            }
        }

        fn get(&self, provider: Provider, name: &str) -> Option<&McpTransport> {
            self.servers
                .iter()
                .find(|s| s.provider == provider && s.name == name)
                .map(|s| &s.transport)
        }

        fn drop_server(&mut self, provider: Provider, name: &str) {
            self.servers
                .retain(|s| !(s.provider == provider && s.name == name));
        }
    }

    impl Providers for Fake {
        fn read(&mut self, _: &SyncState) -> Vec<ProviderMcps> {
            self.reads += 1;
            if self.appears.as_ref().is_some_and(|(n, _)| self.reads >= *n) {
                let (_, server) = self.appears.take().unwrap();
                self.servers.push(server);
            }
            Provider::ALL
                .into_iter()
                .map(|provider| ProviderMcps {
                    provider,
                    servers: self
                        .servers
                        .iter()
                        .filter(|s| s.provider == provider)
                        .cloned()
                        .collect(),
                    unreadable: Vec::new(),
                })
                .collect()
        }

        fn backup(&mut self, provider: Provider) -> Result<(), SourceError> {
            if self.fail_backup {
                return Err(SourceError::new("sem cópia"));
            }
            self.backups.push(provider);
            Ok(())
        }

        fn add(&mut self, p: Provider, name: &str, t: &McpTransport) -> Result<bool, SourceError> {
            self.writes.push(format!("add {} {name}", p.slug()));
            if self.fail_add == Some(p) {
                return Err(SourceError::new("o CLI falhou"));
            }
            if self.silent_add != Some(p) {
                self.servers.push(server(p, name, t.clone()));
            }
            Ok(false)
        }

        fn replace(&mut self, old: &McpServer, t: &McpTransport) -> Result<bool, SourceError> {
            self.writes
                .push(format!("replace {} {}", old.provider.slug(), old.name));
            self.drop_server(old.provider, &old.name);
            self.servers
                .push(server(old.provider, &old.name, t.clone()));
            Ok(false)
        }

        fn remove(&mut self, p: Provider, name: &str) -> Result<(), SourceError> {
            self.writes.push(format!("remove {} {name}", p.slug()));
            self.drop_server(p, name);
            Ok(())
        }
    }

    /// `a` e `b` no Claude, já aprovados e copiados.
    fn synced() -> (Fake, SyncState) {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        let mut state = SyncState::default();
        approve(&mut fake, &mut state);
        fake.writes.clear();
        fake.backups.clear();
        (fake, state)
    }

    #[test]
    fn observador_copia_o_novo_so_depois_da_aprovacao() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        let mut state = SyncState::default();
        let mut last = None;
        assert_eq!(watched(&mut fake, &mut state, &mut last), Watched::Changed);
        assert_eq!(
            watched(&mut fake, &mut state, &mut last),
            Watched::Unchanged
        );
        assert!(fake.writes.is_empty());
        assert_eq!(state, SyncState::default());

        approve(&mut fake, &mut state);
        fake.writes.clear();
        fake.servers.push(server(Agy, "b", stdio("v2")));
        let Watched::Synced(report) = watched(&mut fake, &mut state, &mut last) else {
            panic!("devia sincronizar");
        };
        assert_eq!(report.done.len(), 2);
        assert_eq!(fake.writes, ["add claude b", "add codex b"]);

        // A própria escrita é conferida na passada seguinte, sem escrever de novo.
        assert_eq!(
            watched(&mut fake, &mut state, &mut last),
            Watched::Synced(SyncReport::default())
        );
        assert_eq!(
            watched(&mut fake, &mut state, &mut last),
            Watched::Unchanged
        );
        assert_eq!(fake.writes.len(), 2);
    }

    #[test]
    fn observador_nao_repete_falha_nem_propaga_remocao() {
        let (mut fake, mut state) = synced();
        let mut last = None;
        fake.fail_add = Some(Codex);
        fake.servers.push(server(Claude, "b", stdio("v2")));
        watched(&mut fake, &mut state, &mut last);
        let writes = fake.writes.len();
        // O `agy` recebeu a cópia, então há uma passada de conferência; ela tenta o Codex mais
        // uma vez e depois para.
        watched(&mut fake, &mut state, &mut last);
        let retried = fake.writes.len();
        assert!(retried <= writes + 1);
        assert_eq!(
            watched(&mut fake, &mut state, &mut last),
            Watched::Unchanged
        );
        assert_eq!(fake.writes.len(), retried);

        fake.writes.clear();
        fake.drop_server(Claude, "a");
        let Watched::Synced(report) = watched(&mut fake, &mut state, &mut last) else {
            panic!("devia sincronizar");
        };
        assert!(!fake.writes.iter().any(|w| w.ends_with(" a")));
        assert!(
            report
                .pending
                .iter()
                .any(|a| matches!(a, SyncAction::Removed { name, .. } if name == "a"))
        );
    }

    #[test]
    fn desligado_o_observador_nao_escreve_e_ligar_copia_o_pendente() {
        let (mut fake, mut state) = synced();
        let mut last = None;
        let off = Decision::SetAutomatic(false);
        decide(&mut fake, &mut state, &off);
        fake.servers.push(server(Claude, "b", stdio("v2")));
        assert_eq!(watched(&mut fake, &mut state, &mut last), Watched::Changed);
        assert!(fake.writes.is_empty());

        // O clique continua valendo com o interruptor desligado.
        let report = run_automatic(&mut fake, &mut state);
        assert_eq!(report.done.len(), 2);

        fake.servers.push(server(Claude, "c", stdio("v3")));
        fake.writes.clear();
        refresh(&mut fake, &mut state);
        assert!(fake.writes.is_empty());
        let report = decide(&mut fake, &mut state, &Decision::SetAutomatic(true));
        assert!(!state.auto_off);
        assert_eq!(report.done.len(), 2);
        assert_eq!(fake.writes, ["add antigravity c", "add codex c"]);
    }

    #[test]
    fn nada_e_escrito_antes_da_aprovacao() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        let mut state = SyncState::default();
        let report = run_automatic(&mut fake, &mut state);
        assert!(fake.writes.is_empty() && fake.backups.is_empty());
        assert_eq!(report.pending.len(), 2);

        let report = approve(&mut fake, &mut state);
        assert_eq!(fake.writes, ["add antigravity a", "add codex a"]);
        assert_eq!(fake.backups, [Agy, Codex]);
        assert_eq!(report.done.len(), 2);
        assert!(report.pending.is_empty() && report.failed.is_empty());

        let again = run_automatic(&mut fake, &mut state);
        assert_eq!(again, SyncReport::default());
        assert_eq!(fake.writes.len(), 2);
    }

    #[test]
    fn uma_copia_de_seguranca_por_provider_em_cada_rodada() {
        let mut fake = Fake::with(&[(Claude, "a", "v1"), (Claude, "b", "v2")]);
        approve(&mut fake, &mut SyncState::default());
        assert_eq!(fake.writes.len(), 4);
        assert_eq!(fake.backups, [Agy, Codex]);
    }

    #[test]
    fn falha_parcial_aparece_e_e_tentada_de_novo() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        fake.fail_add = Some(Codex);
        let mut state = SyncState::default();
        let report = approve(&mut fake, &mut state);
        assert_eq!(report.done, [("a".to_string(), Agy)]);
        assert_eq!(
            report.failed,
            [("a".to_string(), Codex, "o CLI falhou".to_string())]
        );
        assert!(!state.servers["a"].seen.contains_key(&Codex));

        fake.fail_add = None;
        let report = run_automatic(&mut fake, &mut state);
        assert_eq!(report.done, [("a".to_string(), Codex)]);
        assert!(report.pending.is_empty());
    }

    #[test]
    fn escrita_que_nao_aparece_na_releitura_e_falha() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        fake.silent_add = Some(Agy);
        let report = approve(&mut fake, &mut SyncState::default());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].1, Agy);
    }

    #[test]
    fn nome_que_surgiu_depois_do_plano_nao_e_sobrescrito() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        // A 1ª leitura é a do plano; na 2ª, antes de escrever, o `agy` já tem o nome.
        fake.appears = Some((2, server(Agy, "a", stdio("de-fora"))));
        let report = approve(&mut fake, &mut SyncState::default());
        assert_eq!(fake.get(Agy, "a"), Some(&stdio("de-fora")));
        assert!(!fake.writes.contains(&"add antigravity a".to_string()));
        assert!(report.failed.iter().any(|(_, p, _)| *p == Agy));
        assert!(matches!(report.pending[..], [SyncAction::Conflict { .. }]));
    }

    #[test]
    fn sem_copia_de_seguranca_nao_escreve() {
        let mut fake = Fake::with(&[(Claude, "a", "v1")]);
        fake.fail_backup = true;
        let report = approve(&mut fake, &mut SyncState::default());
        assert!(fake.writes.is_empty());
        assert_eq!(report.failed.len(), 2);
    }

    #[test]
    fn http_para_o_codex_so_com_clique() {
        let mut fake = Fake::default();
        let http = McpTransport::Http {
            url: "https://example.com/mcp".into(),
            headers: BTreeMap::new(),
        };
        fake.servers.push(server(Claude, "h", http.clone()));
        let mut state = SyncState::default();
        approve(&mut fake, &mut state);
        assert_eq!(fake.writes, ["add antigravity h"]);
        let report = add_one(&mut fake, &mut state, "h", Codex);
        assert_eq!(fake.get(Codex, "h"), Some(&http));
        assert!(report.pending.is_empty());
    }

    #[test]
    fn usar_uma_versao_resolve_a_edicao() {
        let (mut fake, mut state) = synced();
        fake.drop_server(Agy, "a");
        fake.servers.push(server(Agy, "a", stdio("v2")));
        assert!(run_automatic(&mut fake, &mut state).done.is_empty());
        assert!(fake.writes.is_empty());

        let decision = Decision::UseVersion {
            name: "a".into(),
            source: Agy,
        };
        let report = decide(&mut fake, &mut state, &decision);
        assert_eq!(fake.writes, ["replace claude a", "replace codex a"]);
        assert!(report.pending.is_empty());
    }

    #[test]
    fn remocao_restaura_propaga_ou_mantem() {
        let name = || "a".to_string();

        let (mut fake, mut state) = synced();
        fake.drop_server(Claude, "a");
        assert!(run_automatic(&mut fake, &mut state).done.is_empty());
        let report = decide(&mut fake, &mut state, &Decision::Restore { name: name() });
        assert_eq!(fake.get(Claude, "a"), Some(&stdio("v1")));
        assert!(report.pending.is_empty());

        let (mut fake, mut state) = synced();
        fake.drop_server(Claude, "a");
        let decision = Decision::RemoveEverywhere { name: name() };
        let report = decide(&mut fake, &mut state, &decision);
        assert_eq!(fake.writes, ["remove antigravity a", "remove codex a"]);
        assert!(fake.servers.is_empty() && state.servers.is_empty());
        assert!(report.pending.is_empty());

        let (mut fake, mut state) = synced();
        fake.drop_server(Claude, "a");
        let decision = Decision::KeepRemoval { name: name() };
        let report = decide(&mut fake, &mut state, &decision);
        assert!(fake.writes.is_empty() && report.pending.is_empty());
        assert!(run_automatic(&mut fake, &mut state).done.is_empty());
        assert_eq!(fake.get(Claude, "a"), None);
    }

    // -----------------------------------------------------------------------
    // Ponta a ponta com os CLIs de verdade
    // -----------------------------------------------------------------------

    const TEST_SERVER: &str = "prumo-teste";

    /// Só enxerga o servidor de teste: nenhum outro MCP entra no plano nem é escrito.
    struct Only(SystemProviders);

    impl Providers for Only {
        fn read(&mut self, state: &SyncState) -> Vec<ProviderMcps> {
            let mut read = self.0.read(state);
            for provider in &mut read {
                provider.servers.retain(|s| s.name == TEST_SERVER);
                provider.unreadable.retain(|n| n == TEST_SERVER);
            }
            read
        }
        fn backup(&mut self, p: Provider) -> Result<(), SourceError> {
            self.0.backup(p)
        }
        fn add(&mut self, p: Provider, name: &str, t: &McpTransport) -> Result<bool, SourceError> {
            assert_eq!(name, TEST_SERVER);
            self.0.add(p, name, t)
        }
        fn replace(&mut self, old: &McpServer, t: &McpTransport) -> Result<bool, SourceError> {
            assert_eq!(old.name, TEST_SERVER);
            self.0.replace(old, t)
        }
        fn remove(&mut self, p: Provider, name: &str) -> Result<(), SourceError> {
            assert_eq!(name, TEST_SERVER);
            self.0.remove(p, name)
        }
    }

    /// Com espaço, `=`, flag e argumento começando por `-`, que cada CLI trata de um jeito.
    fn test_transport(last: &str) -> McpTransport {
        McpTransport::Stdio {
            command: "cmd".into(),
            args: ["/c", "echo", "com espaço", "-y", "--flag=a b", last]
                .map(String::from)
                .to_vec(),
            env: BTreeMap::from([("PRUMO_CHAVE".into(), "a=b c".into())]),
        }
    }

    fn all_have(providers: &mut Only, state: &SyncState, expected: Option<&McpTransport>) {
        let read = providers.read(state);
        assert_eq!(read.len(), 3, "os três precisam ser lidos");
        for p in Provider::ALL {
            assert_eq!(
                server_in(&read, p, TEST_SERVER).map(|s| &s.transport),
                expected,
                "{}",
                p.label()
            );
        }
    }

    /// Copiar, repetir sem mudança, editar e aplicar, remover e propagar. Começa e termina sem o
    /// servidor de teste em nenhum provider.
    fn full_cycle(providers: &mut Only) {
        let mut state = SyncState::default();
        all_have(providers, &state, None);

        let first = test_transport("v1");
        providers.add(Claude, TEST_SERVER, &first).unwrap();

        assert!(run_automatic(providers, &mut state).done.is_empty());
        let report = approve(providers, &mut state);
        println!("cópia: {report:?}");
        assert!(report.failed.is_empty() && report.pending.is_empty());
        assert_eq!(report.done.len(), 2);
        all_have(providers, &state, Some(&first));
        assert_eq!(run_automatic(providers, &mut state), SyncReport::default());

        let second = test_transport("v2");
        let read = providers.read(&state);
        let old = server_in(&read, Claude, TEST_SERVER).unwrap().clone();
        providers.replace(&old, &second).unwrap();
        let decision = Decision::UseVersion {
            name: TEST_SERVER.into(),
            source: Claude,
        };
        assert!(matches!(
            run_automatic(providers, &mut state).pending[..],
            [SyncAction::Changed { .. }]
        ));
        let report = decide(providers, &mut state, &decision);
        println!("edição: {report:?}");
        assert!(report.failed.is_empty() && report.pending.is_empty());
        all_have(providers, &state, Some(&second));

        providers.remove(Claude, TEST_SERVER).unwrap();
        assert!(matches!(
            run_automatic(providers, &mut state).pending[..],
            [SyncAction::Removed { .. }]
        ));
        let decision = Decision::RemoveEverywhere {
            name: TEST_SERVER.into(),
        };
        let report = decide(providers, &mut state, &decision);
        println!("remoção: {report:?}");
        assert!(report.failed.is_empty() && report.pending.is_empty());
        all_have(providers, &state, None);
    }

    /// `cargo test ponta_a_ponta_isolado -- --ignored --nocapture`: os três CLIs numa pasta
    /// descartável.
    #[test]
    #[ignore]
    fn ponta_a_ponta_isolado() {
        let temp = Temp::new("e2e");
        let (claude, home, codex) = (
            temp.0.join("claude"),
            temp.0.join("home"),
            temp.0.join("codex"),
        );
        for dir in [&claude, &home, &codex] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let env = |key: &str, value: &Path| (key.to_string(), value.as_os_str().to_owned());
        full_cycle(&mut Only(SystemProviders {
            claude_json: claude.join(".claude.json"),
            agy_config: home.join(".gemini").join("config").join("mcp_config.json"),
            codex: Some(CodexCli {
                binary: crate::sources::codex_bin::find(None).expect("codex instalado"),
                config: codex.join("config.toml"),
            }),
            envs: vec![
                env("CLAUDE_CONFIG_DIR", &claude),
                env("USERPROFILE", &home),
                env("HOME", &home),
            ],
            cwd: temp.0.clone(),
            backup_dir: temp.0.join("backup"),
        }));
    }

    /// Nas configurações de verdade, só com o servidor `prumo-teste`. Exige
    /// `PRUMO_MCP_REAL=1`, para um `cargo test -- --ignored` não escrever nelas.
    #[test]
    #[ignore]
    fn ponta_a_ponta_real() {
        if std::env::var("PRUMO_MCP_REAL").as_deref() != Ok("1") {
            println!("pulado: defina PRUMO_MCP_REAL=1");
            return;
        }
        let mut system = SystemProviders::discover(None).unwrap();
        std::fs::create_dir_all(&system.cwd).unwrap();
        // Os passos manuais do cenário não passam pelo executor: copiar os três antes de tudo.
        for provider in Provider::ALL {
            system.backup(provider).unwrap();
        }
        println!("cópias de segurança em {}", system.backup_dir.display());
        full_cycle(&mut Only(system));
    }

    /// Pasta descartável.
    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("prumo-mcp-apply-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn historico_vai_para_o_disco_e_o_invalido_e_guardado() {
        let temp = Temp::new("estado");
        let path = temp.0.join("sync.json");
        assert_eq!(load_state(&path), SyncState::default());
        let (_, state) = synced();
        save_state(&path, &state).unwrap();
        assert_eq!(load_state(&path), state);

        std::fs::write(&path, "{ quebrado").unwrap();
        assert_eq!(load_state(&path), SyncState::default());
        assert!(temp.0.join("sync.json.invalido").exists());
    }

    #[test]
    fn leitura_duvidosa_tira_o_provider_do_ciclo() {
        let temp = Temp::new("leitura");
        let path = temp.0.join("mcp_config.json");
        let (_, seen) = synced();
        let fresh = SyncState::default();
        let read = |state: &SyncState, installed| read_json_provider(Agy, &path, state, installed);

        // Sem arquivo: vazio só para quem está instalado e nunca teve nada.
        assert!(read(&fresh, true).is_some_and(|p| p.servers.is_empty()));
        assert!(read(&fresh, false).is_none());
        assert!(read(&seen, true).is_none());
        std::fs::write(&path, "").unwrap();
        assert!(read(&seen, true).is_none());

        for broken in ["{ \"mcpServers\": {", "[]", "{ \"mcpServers\": 1 }"] {
            std::fs::write(&path, broken).unwrap();
            assert!(read(&fresh, true).is_none(), "{broken}");
        }
        std::fs::write(
            &path,
            r#"{ "mcpServers": { "ok": { "command": "cmd" }, "estranho": {} } }"#,
        )
        .unwrap();
        let provider = read(&seen, true).unwrap();
        assert_eq!(provider.servers.len(), 1);
        assert_eq!(provider.unreadable, ["estranho"]);
    }

    #[test]
    fn copia_de_seguranca_do_claude_leva_so_os_mcps_e_guarda_poucas() {
        let temp = Temp::new("backup");
        let claude_json = temp.0.join(".claude.json");
        std::fs::write(
            &claude_json,
            r#"{ "oauthAccount": { "email": "x@y" }, "mcpServers": { "a": { "command": "c" } } }"#,
        )
        .unwrap();
        let mut system = SystemProviders {
            claude_json,
            agy_config: temp.0.join("nao-existe.json"),
            codex: None,
            envs: Vec::new(),
            cwd: temp.0.clone(),
            backup_dir: temp.0.join("backup"),
        };
        for _ in 0..BACKUPS_KEPT + 2 {
            system.backup(Claude).unwrap();
            std::thread::sleep(Duration::from_millis(3));
        }
        system.backup(Agy).unwrap();
        let files: Vec<_> = std::fs::read_dir(&system.backup_dir)
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(files.len(), BACKUPS_KEPT);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(text.contains("mcpServers") && !text.contains("oauthAccount"));
    }
}
