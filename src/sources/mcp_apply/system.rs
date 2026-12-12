//! Implementação real de `Providers` usando os arquivos e CLIs desta máquina.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::mcp::opencode::{self, Edit, OpencodeMcp};
use super::super::mcp::{self, CodexAdd, CodexCli, McpScope, McpServer, McpTransport};
use super::super::mcp_sync::{ProviderMcps, SyncState};
use super::super::{SourceError, probe};
use super::{Providers, sync_dir};
use crate::model::Provider;

const CLI_TIMEOUT: Duration = Duration::from_secs(20);
/// Cópias de segurança guardadas por provider.
pub(super) const BACKUPS_KEPT: usize = 5;

/// Os arquivos e CLIs desta máquina. Os caminhos e o ambiente são campos para dar para apontar
/// tudo a uma pasta descartável.
pub struct SystemProviders {
    pub claude_json: PathBuf,
    pub agy_config: PathBuf,
    pub codex: Option<CodexCli>,
    /// `opencode` e a pasta global (`~/.config/opencode`); `None` sem o executável.
    pub opencode: Option<OpencodeMcp>,
    /// Variáveis extras para o `claude` e o `agy`.
    pub envs: Vec<(String, OsString)>,
    /// Pasta de trabalho dos CLIs.
    pub cwd: PathBuf,
    pub backup_dir: PathBuf,
}

impl SystemProviders {
    pub fn discover(codex_binary: Option<&Path>, opencode_binary: Option<&Path>) -> Option<Self> {
        let cwd = crate::config::probe_dir();
        let opencode = crate::sources::opencode_bin::find(opencode_binary)
            .map(|binary| OpencodeMcp::new(binary, &cwd, crate::i18n::Language::PtBr));
        Some(Self {
            claude_json: mcp::claude_json_path()?,
            agy_config: mcp::agy_mcp_config_path()?,
            codex: CodexCli::discover(codex_binary).ok(),
            opencode,
            envs: Vec::new(),
            cwd,
            backup_dir: sync_dir().join("backup"),
        })
    }

    fn opencode(&self) -> Result<&OpencodeMcp, SourceError> {
        self.opencode
            .as_ref()
            .filter(|oc| oc.global.is_some())
            .ok_or_else(mcp::opencode_unavailable)
    }

    /// O servidor global como está agora, para a edição conferir que nada mudou.
    fn opencode_server(&self, name: &str) -> Result<McpServer, SourceError> {
        let global = self.opencode()?.global.clone().unwrap_or_default();
        opencode::read_global(&global)
            .ok()
            .flatten()
            .and_then(|(servers, _)| servers.into_iter().find(|s| s.name == name))
            .ok_or_else(|| SourceError::new("O servidor não está mais na configuração do OpenCode"))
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
pub(super) fn read_json_provider(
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
        let opencode = self.opencode().ok().and_then(|oc| {
            let global = oc.global.as_deref()?;
            let (servers, unreadable) = match opencode::read_global(global) {
                Ok(Some(found)) => found,
                Ok(None) if absent_is_empty(state, Provider::Opencode, true) => Default::default(),
                _ => return None,
            };
            Some(ProviderMcps {
                provider: Provider::Opencode,
                servers,
                unreadable,
            })
        });
        [claude, agy, codex, opencode]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Do Claude vai só o bloco `mcpServers`: o resto do `~/.claude.json` tem dados da conta.
    fn backup(&mut self, provider: Provider) -> Result<(), SourceError> {
        let (source, extension) = match provider {
            Provider::Claude => (self.claude_json.clone(), "json"),
            Provider::Antigravity => (self.agy_config.clone(), "json"),
            Provider::Opencode => {
                // Cada arquivo global que existe (em geral, só um).
                let global = self.opencode()?.global.clone().unwrap_or_default();
                for path in opencode::config_files(McpScope::User, Some(&global), None) {
                    let Ok(content) = std::fs::read(&path) else {
                        continue;
                    };
                    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("json");
                    write_backup(&self.backup_dir, "opencode", extension, &content).map_err(
                        |_| SourceError::new("Não foi possível fazer a cópia de segurança"),
                    )?;
                }
                return Ok(());
            }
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
            Provider::Opencode => {
                let oc = self.opencode()?;
                oc.add(name, McpScope::User, transport)?;
                // Um reload que falha não desfaz: a próxima sessão já lê o arquivo novo.
                let _ = oc.reload();
            }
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
            Provider::Opencode => {
                let oc = self.opencode()?;
                oc.edit(old, &Edit::Replace(transport.clone()))?;
                let _ = oc.reload();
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
            Provider::Opencode => {
                let server = self.opencode_server(name)?;
                let oc = self.opencode()?;
                oc.edit(&server, &Edit::Remove)?;
                let _ = oc.reload();
                Ok(())
            }
            Provider::Codex => self.codex()?.remove(name, &self.cwd),
        }
    }
}

/// `<provider>-<data>.<ext>`, mantendo só as últimas.
pub(crate) fn write_backup(
    dir: &Path,
    prefix: &str,
    extension: &str,
    content: &[u8],
) -> std::io::Result<()> {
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
