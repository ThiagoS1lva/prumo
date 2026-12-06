//! Integração com o CLI oficial `codex mcp` (add, replace, remove, login).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::bail;
use serde_json::Value;

use super::super::{SourceError, codex_bin, probe};
use super::cli::validate_server_name;
use super::{CodexMcpConfig, McpTransport, codex_config_path, read_codex_mcp_config};

/// Timeout padrão para comandos locais de CRUD.
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
/// Prazo do `add` HTTP no Codex, que com OAuth abre o navegador e espera o login.
pub(super) const CODEX_LOGIN_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexAdd {
    Added,
    /// Gravado, mas o login OAuth não terminou.
    LoginPending,
}

/// O `codex` e o `config.toml` que ele vai alterar.
#[derive(Debug, Clone)]
pub struct CodexCli {
    pub binary: PathBuf,
    pub config: PathBuf,
}

impl CodexCli {
    /// `configured` é o `codex_binary` do `config.toml` do Prumo.
    pub fn discover(configured: Option<&Path>) -> Result<Self, SourceError> {
        let binary = codex_bin::find(configured)
            .ok_or_else(|| SourceError::new("`codex` não encontrado"))?;
        let config =
            codex_config_path().ok_or_else(|| SourceError::new("Pasta do Codex não encontrada"))?;
        Ok(Self { binary, config })
    }

    /// Adiciona um servidor, recusando nome que já existe.
    pub fn add(
        &self,
        name: &str,
        transport: &McpTransport,
        cwd: &Path,
    ) -> Result<CodexAdd, SourceError> {
        let (timeout, on_timeout) = match transport {
            McpTransport::Stdio { .. } => (CLI_TIMEOUT, probe::OnTimeout::KillTree),
            _ => (CODEX_LOGIN_TIMEOUT, probe::OnTimeout::KillProcess),
        };
        codex_add(&self.config, name, transport, false, |args| {
            self.run(args, cwd, timeout, on_timeout)
        })
    }

    /// Regrava um servidor que já existe (o `add` do Codex sobrescreve). Só para edição pedida
    /// pelo usuário; prazos e filtros de ferramentas definidos à mão se perdem.
    pub fn replace(
        &self,
        name: &str,
        transport: &McpTransport,
        cwd: &Path,
    ) -> Result<CodexAdd, SourceError> {
        let (timeout, on_timeout) = match transport {
            McpTransport::Stdio { .. } => (CLI_TIMEOUT, probe::OnTimeout::KillTree),
            _ => (CODEX_LOGIN_TIMEOUT, probe::OnTimeout::KillProcess),
        };
        codex_add(&self.config, name, transport, true, |args| {
            self.run(args, cwd, timeout, on_timeout)
        })
    }

    pub fn remove(&self, name: &str, cwd: &Path) -> Result<(), SourceError> {
        codex_remove(&self.config, name, |args| {
            self.run(args, cwd, CLI_TIMEOUT, probe::OnTimeout::KillTree)
        })
    }

    /// `codex mcp login`, que abre o navegador e espera o login terminar. Só com clique do
    /// usuário. No prazo, encerra o `codex` e deixa o navegador em paz.
    pub fn login(&self, name: &str, cwd: &Path) -> Result<(), SourceError> {
        codex_login(name, |args| {
            if args[1] == "login" {
                self.run(
                    args,
                    cwd,
                    CODEX_LOGIN_TIMEOUT,
                    probe::OnTimeout::KillProcess,
                )
            } else {
                self.run(args, cwd, CLI_TIMEOUT, probe::OnTimeout::KillTree)
            }
        })
    }

    fn run(
        &self,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
        on_timeout: probe::OnTimeout,
    ) -> Result<probe::ProbeOutput, probe::SpawnError> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        // `CODEX_HOME` explícito: o CLI altera o mesmo arquivo que o Prumo relê.
        let envs: Vec<(&str, &std::ffi::OsStr)> = self
            .config
            .parent()
            .map(|dir| ("CODEX_HOME", dir.as_os_str()))
            .into_iter()
            .collect();
        let binary = self.binary.to_string_lossy();
        probe::run_with(&binary, &refs, cwd, &envs, timeout, on_timeout)
    }
}

/// Monta os argumentos de `codex mcp add`.
pub fn codex_add_args(name: &str, transport: &McpTransport) -> anyhow::Result<Vec<String>> {
    validate_codex_name(name)?;
    let mut args = vec!["mcp".to_string(), "add".to_string(), name.to_string()];
    match transport {
        McpTransport::Stdio {
            command,
            args: cmd_args,
            env,
        } => {
            if command.trim().is_empty() {
                bail!("Informe o comando do servidor stdio");
            }
            for (k, v) in env {
                if k.is_empty() || k.contains('=') {
                    bail!("Variável de ambiente com nome inválido");
                }
                args.push("--env".into());
                args.push(format!("{k}={v}"));
            }
            args.push("--".into());
            args.push(command.clone());
            args.extend(cmd_args.iter().cloned());
        }
        McpTransport::Http { url, headers } => {
            if url.trim().is_empty() {
                bail!("Informe a URL do servidor HTTP");
            }
            if !headers.is_empty() {
                bail!("O Codex (`codex mcp add`) não aceita headers HTTP");
            }
            args.push("--url".into());
            args.push(url.clone());
        }
        McpTransport::Sse { .. } => bail!("O Codex não aceita o transporte `sse`"),
    }
    Ok(args)
}

/// Mesma regra de nomes do CLI do Codex.
fn validate_codex_name(name: &str) -> anyhow::Result<()> {
    validate_server_name(name)?;
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_:@/.".contains(c);
    if name.starts_with('-') || !name.chars().all(ok) {
        bail!("No Codex, o nome usa letras sem acento, números e `- _ : @ / .`");
    }
    Ok(())
}

/// Configuração atual, com arquivo ausente valendo como vazia (o `add` o cria). Um arquivo
/// inválido é erro: sem saber o que existe, não dá para escrever.
fn codex_current(config: &Path) -> Result<CodexMcpConfig, SourceError> {
    if !config.exists() {
        return Ok(CodexMcpConfig::default());
    }
    read_codex_mcp_config(config).map_err(|e| SourceError::new(e.to_string()))
}

fn codex_has(config: &CodexMcpConfig, name: &str) -> bool {
    config.servers.iter().any(|s| s.name == name) || config.unreadable.iter().any(|n| n == name)
}

/// Erro de um `codex mcp` que não fez o que devia. A saída vai só para o detalhe.
fn codex_failure(message: &str, run: Result<probe::ProbeOutput, probe::SpawnError>) -> SourceError {
    match run {
        Ok(out) if !out.stderr.trim().is_empty() => SourceError::with_raw(message, out.stderr),
        Ok(out) => SourceError::with_raw(message, out.stdout),
        Err(e) => e.into_source_error("codex"),
    }
}

pub(super) fn codex_add(
    config: &Path,
    name: &str,
    transport: &McpTransport,
    overwrite: bool,
    run: impl FnOnce(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<CodexAdd, SourceError> {
    let args = codex_add_args(name, transport).map_err(|e| SourceError::new(e.to_string()))?;
    if codex_has(&codex_current(config)?, name) && !overwrite {
        return Err(SourceError::new(format!(
            "O Codex já tem um servidor `{name}`"
        )));
    }
    let result = run(&args);
    let written = codex_current(config)?
        .servers
        .iter()
        .any(|s| s.name == name && s.transport == *transport);
    if !written {
        return Err(codex_failure("O Codex não gravou o servidor", result));
    }
    match result {
        Ok(out) if out.success => Ok(CodexAdd::Added),
        _ if matches!(transport, McpTransport::Http { .. }) => Ok(CodexAdd::LoginPending),
        _ => Ok(CodexAdd::Added),
    }
}

/// O `auth_status` de um servidor na saída de `codex mcp list --json`.
pub(super) fn codex_auth_status(list: &str, name: &str) -> Option<String> {
    let value: Value = serde_json::from_str(list).ok()?;
    value
        .as_array()?
        .iter()
        .find(|server| server["name"] == name)?["auth_status"]
        .as_str()
        .map(str::to_string)
}

/// Roda o login e confere pelo `auth_status`: o código de saída não basta.
pub(super) fn codex_login(
    name: &str,
    mut run: impl FnMut(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<(), SourceError> {
    validate_codex_name(name).map_err(|e| SourceError::new(e.to_string()))?;
    let login = run(&["mcp".into(), "login".into(), name.into()]);
    let listed = run(&["mcp".into(), "list".into(), "--json".into()]);
    let status = listed
        .as_ref()
        .ok()
        .and_then(|out| codex_auth_status(&out.stdout, name));
    let succeeded = login.as_ref().is_ok_and(|out| out.success);
    match status.as_deref() {
        // Sem login, mesmo que o comando tenha saído com código 0.
        Some("not_logged_in") => Err(codex_failure("O login no Codex não foi concluído", login)),
        // Já logado: vale mesmo se o `codex` foi encerrado no prazo, depois do login.
        Some(status) if !matches!(status, "unknown" | "unsupported") => Ok(()),
        // Sem como saber pelo status: vale o código de saída.
        _ if succeeded => Ok(()),
        _ => Err(codex_failure("O login no Codex não foi concluído", login)),
    }
}

pub(super) fn codex_remove(
    config: &Path,
    name: &str,
    run: impl FnOnce(&[String]) -> Result<probe::ProbeOutput, probe::SpawnError>,
) -> Result<(), SourceError> {
    validate_codex_name(name).map_err(|e| SourceError::new(e.to_string()))?;
    if !codex_has(&codex_current(config)?, name) {
        return Err(SourceError::new(format!(
            "O Codex não tem um servidor `{name}`"
        )));
    }
    let result = run(&["mcp".into(), "remove".into(), name.into()]);
    if codex_has(&codex_current(config)?, name) {
        return Err(codex_failure("O Codex não removeu o servidor", result));
    }
    Ok(())
}
