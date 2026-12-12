//! "Salvar", "Copiar para" e "Remover" da página de MCPs, executados fora da thread da UI.

use std::path::{Path, PathBuf};

use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::SourceError;
use crate::sources::mcp::{self, McpScope, McpServer, McpTransport};

pub(super) fn remove_from(
    provider: Provider,
    name: &str,
    scope: McpScope,
    codex_binary: Option<&Path>,
    cwd: &Path,
) -> Result<(), SourceError> {
    if provider == Provider::Codex {
        mcp::CodexCli::discover(codex_binary)?.remove(name, cwd)
    } else {
        mcp::remove_server(provider, name, scope, cwd)
    }
}

/// Um "Salvar" ou "Copiar para", executado fora da thread da UI.
pub(super) struct SaveJob {
    pub entries: Vec<(String, McpTransport)>,
    pub targets: Vec<Provider>,
    pub scope: McpScope,
    /// O servidor sendo editado.
    pub original: Option<McpServer>,
    pub codex_binary: Option<PathBuf>,
    pub cwd: PathBuf,
    pub lang: Language,
}

impl SaveJob {
    /// Tenta todos os destinos e diz o que entrou e o que falhou.
    pub fn run(&self) -> Result<String, SourceError> {
        // Relido agora: o `agy` sobrescreveria um nome existente sem avisar.
        let current = mcp::discover_all_local(Some(&self.cwd));
        let mut saved: Vec<Provider> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut login_pending = false;
        for (name, transport) in &self.entries {
            for &provider in &self.targets {
                match self.save_one(&current, provider, name, transport) {
                    Ok(pending) => {
                        login_pending |= pending;
                        if !saved.contains(&provider) {
                            saved.push(provider);
                        }
                    }
                    Err(e) => {
                        let raw = e.raw.as_deref().map(str::trim).filter(|r| !r.is_empty());
                        let detail = raw.map_or(String::new(), |r| format!(": {r}"));
                        let who = provider.label();
                        failed.push(format!("{who} (`{name}`): {}{detail}", e.message));
                    }
                }
            }
        }
        // Renomeado ou mudado de escopo: o antigo só sai depois que o novo entrou.
        if let Some(old) = &self.original
            && failed.is_empty()
            && !self
                .entries
                .iter()
                .any(|(name, _)| self.is_in_place(old.provider, name))
        {
            remove_from(
                old.provider,
                &old.name,
                old.scope,
                self.codex_binary.as_deref(),
                &self.cwd,
            )?;
        }
        let names: Vec<&str> = saved.iter().map(|p| p.label()).collect();
        let message = i18n::saved_in(self.lang, &names.join(", "), login_pending);
        if failed.is_empty() {
            return Ok(message);
        }
        if !saved.is_empty() {
            failed.insert(0, message);
        }
        Err(SourceError::new(failed.join("\n")))
    }

    fn is_in_place(&self, provider: Provider, name: &str) -> bool {
        self.original.as_ref().is_some_and(|old| {
            old.provider == provider
                && old.name == name
                && (provider != Provider::Claude || old.scope == self.scope)
        })
    }

    /// Devolve `true` quando o login OAuth ficou pendente.
    fn save_one(
        &self,
        current: &[McpServer],
        provider: Provider,
        name: &str,
        transport: &McpTransport,
    ) -> Result<bool, SourceError> {
        if let Some(reason) = mcp::unsupported_reason_for(transport, provider, self.lang) {
            return Err(SourceError::new(reason));
        }
        let in_place = self
            .original
            .as_ref()
            .filter(|_| self.is_in_place(provider, name));
        match provider {
            Provider::Claude => match in_place {
                Some(old) => mcp::replace_claude_server(
                    name,
                    self.scope,
                    transport,
                    &old.transport,
                    &self.cwd,
                )?,
                None => mcp::add_server(provider, name, self.scope, transport, &self.cwd)?,
            },
            Provider::Antigravity => {
                let exists = current
                    .iter()
                    .any(|s| s.provider == provider && s.name == name);
                if exists && in_place.is_none() {
                    return Err(SourceError::new(self.lang.t(
                        "já existe um servidor com este nome",
                        "a server with this name already exists",
                    )));
                }
                mcp::add_server(provider, name, McpScope::User, transport, &self.cwd)?;
                // O `add` reativa: um servidor desligado continua desligado depois de editado.
                if in_place.is_some_and(|old| !old.enabled) {
                    mcp::set_agy_enabled(name, false, &self.cwd)?;
                }
            }
            Provider::Opencode => return Err(mcp::opencode_unavailable()),
            Provider::Codex => {
                let cli = mcp::CodexCli::discover(self.codex_binary.as_deref())?;
                let outcome = match in_place {
                    Some(_) => cli.replace(name, transport, &self.cwd)?,
                    None => cli.add(name, transport, &self.cwd)?,
                };
                return Ok(outcome == mcp::CodexAdd::LoginPending);
            }
        }
        Ok(false)
    }
}
