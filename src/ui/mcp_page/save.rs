//! "Salvar", "Copiar para" e "Remover" da página de MCPs, executados fora da thread da UI.

use std::path::{Path, PathBuf};

use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::SourceError;
use crate::sources::mcp::opencode::Edit;
use crate::sources::mcp::{self, McpScope, McpServer, McpTransport};

use super::opencode;

/// Executáveis escolhidos nas configurações do Prumo.
#[derive(Debug, Clone, Default)]
pub(super) struct Binaries {
    pub codex: Option<PathBuf>,
    pub opencode: Option<PathBuf>,
}

pub(super) fn remove_from(
    server: &McpServer,
    bins: &Binaries,
    cwd: &Path,
    lang: Language,
) -> Result<(), SourceError> {
    match server.provider {
        Provider::Codex => {
            mcp::CodexCli::discover(bins.codex.as_deref())?.remove(&server.name, cwd)
        }
        Provider::Opencode => opencode::edit(bins, server, &Edit::Remove, cwd, lang),
        provider => mcp::remove_server(provider, &server.name, server.scope, cwd),
    }
}

/// Um "Salvar" ou "Copiar para", executado fora da thread da UI.
pub(super) struct SaveJob {
    pub entries: Vec<(String, McpTransport)>,
    pub targets: Vec<Provider>,
    pub scope: McpScope,
    /// O servidor sendo editado.
    pub original: Option<McpServer>,
    pub bins: Binaries,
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
            remove_from(old, &self.bins, &self.cwd, self.lang)?;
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
                && (provider != Provider::Opencode || old.scope == opencode::scope_for(self.scope))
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
            Provider::Opencode => {
                let oc = opencode::tool(self.bins.opencode.as_deref(), &self.cwd, self.lang)?;
                match in_place {
                    Some(old) => {
                        oc.edit(old, &Edit::Replace(transport.clone()))?;
                    }
                    None => oc.add(name, opencode::scope_for(self.scope), transport)?,
                }
                // Recarregar é cortesia: a próxima sessão já lê o arquivo novo.
                let _ = oc.reload();
            }
            Provider::Codex => {
                let cli = mcp::CodexCli::discover(self.bins.codex.as_deref())?;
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

#[cfg(test)]
mod tests {
    use super::{Binaries, SaveJob, remove_from};
    use crate::i18n::Language;
    use crate::model::Provider;
    use crate::sources::mcp::opencode::discover;
    use crate::sources::mcp::{McpScope, McpTransport};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp(tag: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("prumo-mcp-save-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    const PROJECT: &str = "{\n  // do projeto\n  \"mcp\": {\n    \"servers\": {\n      \"a\": { \"type\": \"remote\", \"url\": \"https://a.invalid\" },\n      \"b\": { \"type\": \"remote\", \"url\": \"https://b.invalid\" }\n    }\n  }\n}\n";

    fn http() -> McpTransport {
        McpTransport::Http {
            url: "https://novo.invalid".into(),
            headers: BTreeMap::new(),
        }
    }

    #[test]
    fn opencode_sem_executavel_nao_grava() {
        let dir = temp("sem-exe");
        let job = SaveJob {
            entries: vec![("novo".into(), http())],
            targets: vec![Provider::Opencode],
            scope: McpScope::Project,
            original: None,
            bins: Binaries::default(),
            cwd: dir.0.clone(),
            lang: Language::PtBr,
        };
        let err = job.run().unwrap_err();
        assert!(
            err.message.contains("OpenCode não encontrado"),
            "{}",
            err.message
        );
        assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none());
    }

    #[test]
    fn opencode_remove_e_edita_so_no_arquivo_do_projeto() {
        let dir = temp("projeto");
        let file = dir.0.join("opencode.jsonc");
        std::fs::write(&file, PROJECT).unwrap();
        let servers = discover(None, Some(&dir.0));
        let bins = Binaries {
            codex: None,
            opencode: Some(PathBuf::from("opencode-inexistente.exe")),
        };
        // O reload falha sem o executável, mas a edição fica.
        remove_from(&servers[0], &bins, &dir.0, Language::PtBr).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("a.invalid") && text.contains("// do projeto"));

        // Editar no mesmo escopo regrava no lugar.
        let job = SaveJob {
            entries: vec![("b".into(), http())],
            targets: vec![Provider::Opencode],
            scope: McpScope::Project,
            original: Some(servers[1].clone()),
            bins,
            cwd: dir.0.clone(),
            lang: Language::PtBr,
        };
        assert!(job.is_in_place(Provider::Opencode, "b"));
        job.run().unwrap();
        let after = discover(None, Some(&dir.0));
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].transport, http());

        // Trocar para Global não é no lugar: sairia do projeto depois de entrar no global.
        let moved = SaveJob {
            scope: McpScope::User,
            ..job
        };
        assert!(!moved.is_in_place(Provider::Opencode, "b"));
    }
}
