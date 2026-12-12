//! MCPs do OpenCode: leitura de `mcp.servers` (e do formato antigo, com os nomes direto em
//! `mcp`) na configuração global e na do projeto, status
//! pelo `/api/mcp` do serviço local, inclusão pelo `opencode mcp add` e edição do JSONC.
//!
//! Remover e desativar não têm subcomando no CLI, então são edições do arquivo: só o trecho do
//! servidor muda, com cópia de segurança, conferência de que o arquivo não mudou desde a leitura,
//! escrita por arquivo temporário e volta ao conteúdo anterior se o resultado não validar. O
//! `PUT`/`DELETE` de `/api/experimental/mcp` só altera o processo em execução e não é usado.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::super::{SourceError, jsonc, probe};
use super::cli::validate_server_name;
use super::{McpScope, McpServer, McpStatus, McpTransport};
use crate::i18n::Language;
use crate::model::Provider;

const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const API_TIMEOUT: Duration = Duration::from_secs(12);

/// Campos que o Prumo não representa: com algum deles, o servidor não é copiado nem editado.
const EXTRA_FIELDS: [&str; 5] = ["cwd", "oauth", "codemode", "timeout", "protocol"];
const KNOWN_FIELDS: [&str; 7] = [
    "type",
    "command",
    "environment",
    "url",
    "headers",
    "disabled",
    "enabled",
];

/// `~/.config/opencode`. No Windows o carregador da v2.0.28 lê essa pasta mesmo com
/// `XDG_CONFIG_HOME` definido (o `opencode debug config` lista as fontes), e ignora as variáveis
/// `OPENCODE_CONFIG`/`OPENCODE_CONFIG_DIR`.
pub fn global_dir() -> Option<PathBuf> {
    Some(
        directories::BaseDirs::new()?
            .home_dir()
            .join(".config")
            .join("opencode"),
    )
}

const FILE_NAMES: [&str; 2] = ["opencode.json", "opencode.jsonc"];

/// Arquivos de um escopo, do de menor para o de maior precedência. O `config.json` antigo da
/// pasta global não é lido pela v2.
pub fn config_files(scope: McpScope, global: Option<&Path>, cwd: Option<&Path>) -> Vec<PathBuf> {
    match scope {
        McpScope::User => global
            .map(|dir| FILE_NAMES.map(|f| dir.join(f)).to_vec())
            .unwrap_or_default(),
        McpScope::Project => cwd.map(project_files).unwrap_or_default(),
        McpScope::Local => Vec::new(),
    }
}

/// Como o OpenCode: da raiz do disco até a pasta, primeiro os `opencode.json(c)` diretos e
/// depois os de `.opencode/` (qualquer `.opencode` vale mais que um arquivo direto).
fn project_files(cwd: &Path) -> Vec<PathBuf> {
    // Nos testes, só as pastas dentro do temporário: nada da máquina entra no resultado.
    let temp = std::env::temp_dir();
    let mut dirs: Vec<&Path> = cwd
        .ancestors()
        .take_while(|d| !cfg!(test) || (d.starts_with(&temp) && *d != temp))
        .collect();
    dirs.reverse();
    let direct = dirs.iter().flat_map(|d| FILE_NAMES.map(|f| d.join(f)));
    let hidden = dirs
        .iter()
        .flat_map(|d| FILE_NAMES.map(|f| d.join(".opencode").join(f)));
    direct.chain(hidden).collect()
}

/// Um servidor como está no arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub extra: Vec<&'static str>,
    /// Veio do formato antigo (`mcp.<nome>`), não de `mcp.servers`.
    pub legacy: bool,
}

/// Servidores declarados num arquivo: `mcp.servers.<nome>` e o formato antigo `mcp.<nome>`
/// (objeto com `type`), que a v2.0.28 ainda lê. No mesmo arquivo, `mcp.servers` ganha num nome
/// repetido; entre arquivos vale a precedência do arquivo, qualquer que seja o formato
/// (conferido com `opencode mcp list` em 12/12). O bool diz se é do formato antigo.
fn declared(root: &Value) -> Vec<(&String, &Value, bool)> {
    let Some(mcp) = root.get("mcp").and_then(Value::as_object) else {
        return Vec::new();
    };
    let servers = mcp.get("servers").and_then(Value::as_object);
    let mut out: Vec<(&String, &Value, bool)> = servers
        .into_iter()
        .flatten()
        .map(|(name, v)| (name, v, false))
        .collect();
    for (name, v) in mcp {
        let legacy = name != "servers" && v.get("type").is_some();
        if legacy && !servers.is_some_and(|s| s.contains_key(name)) {
            out.push((name, v, true));
        }
    }
    out
}

/// Servidores válidos de uma configuração, nos dois formatos.
pub fn parse_servers(root: &Value) -> Vec<Entry> {
    declared(root)
        .into_iter()
        .filter_map(|(name, v, legacy)| parse_entry(name, v, legacy))
        .collect()
}

fn string_map(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_entry(name: &str, v: &Value, legacy: bool) -> Option<Entry> {
    let obj = v.as_object()?;
    let transport = match obj.get("type").and_then(Value::as_str)? {
        "local" => {
            let mut parts = obj
                .get("command")?
                .as_array()?
                .iter()
                .map(|p| p.as_str().map(str::to_string));
            let command = parts.next()??;
            McpTransport::Stdio {
                command,
                args: parts.collect::<Option<_>>()?,
                env: string_map(obj.get("environment")),
            }
        }
        "remote" => McpTransport::Http {
            url: obj.get("url")?.as_str()?.to_string(),
            headers: string_map(obj.get("headers")),
        },
        _ => return None,
    };
    let mut extra: Vec<&'static str> = EXTRA_FIELDS
        .into_iter()
        .filter(|f| obj.contains_key(*f))
        .collect();
    if obj
        .keys()
        .any(|k| !KNOWN_FIELDS.contains(&k.as_str()) && !EXTRA_FIELDS.contains(&k.as_str()))
    {
        extra.push("…");
    }
    // Cada formato tem a sua chave: a outra é ignorada pelo OpenCode (`enabled: false` em
    // `mcp.servers` não desliga, nem `disabled: true` no formato antigo).
    let enabled = if legacy {
        obj.get("enabled") != Some(&Value::Bool(false))
    } else {
        obj.get("disabled") != Some(&Value::Bool(true))
    };
    Some(Entry {
        name: name.to_string(),
        transport,
        enabled,
        extra,
        legacy,
    })
}

/// O que vale em um escopo: o arquivo de maior precedência ganha em nomes repetidos.
fn scope_entries(files: &[PathBuf]) -> Vec<(Entry, PathBuf)> {
    let mut out: Vec<(Entry, PathBuf)> = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let Ok(root) = jsonc::to_value(&text) else {
            continue;
        };
        for entry in parse_servers(&root) {
            out.retain(|(e, _)| e.name != entry.name);
            out.push((entry, path.clone()));
        }
    }
    out
}

/// Servidores da configuração global e da do projeto, só lendo os arquivos.
pub fn discover(global: Option<&Path>, cwd: Option<&Path>) -> Vec<McpServer> {
    [McpScope::User, McpScope::Project]
        .into_iter()
        .flat_map(|scope| {
            scope_entries(&config_files(scope, global, cwd))
                .into_iter()
                .map(move |(e, _)| McpServer {
                    name: e.name,
                    provider: Provider::Opencode,
                    scope,
                    transport: e.transport,
                    enabled: e.enabled,
                    status: if e.enabled {
                        McpStatus::Enabled
                    } else {
                        McpStatus::Disabled
                    },
                    tools: Vec::new(),
                    non_portable: e.extra,
                })
        })
        .collect()
}

/// Servidores globais para a sincronização entre agentes, com os nomes que estão em
/// `mcp.servers` mas não puderam ser lidos. `Ok(None)`: nenhum arquivo global existe. `Err`:
/// um arquivo existe e não deu para ler ou interpretar (falha de leitura não é remoção).
#[allow(clippy::type_complexity)]
pub fn read_global(global: &Path) -> Result<Option<(Vec<McpServer>, Vec<String>)>, ()> {
    let mut found = false;
    let mut servers: Vec<McpServer> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for path in config_files(McpScope::User, Some(global), None) {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(()),
        };
        found = true;
        if text.trim().is_empty() {
            continue;
        }
        let root = jsonc::to_value(&text).map_err(|_| ())?;
        if root.pointer("/mcp/servers").is_some_and(|s| !s.is_object()) {
            return Err(());
        }
        for (name, value, legacy) in declared(&root) {
            servers.retain(|s| &s.name != name);
            unreadable.retain(|n| n != name);
            match parse_entry(name, value, legacy) {
                Some(e) => servers.push(McpServer {
                    name: e.name,
                    provider: Provider::Opencode,
                    scope: McpScope::User,
                    transport: e.transport,
                    enabled: e.enabled,
                    status: if e.enabled {
                        McpStatus::Enabled
                    } else {
                        McpStatus::Disabled
                    },
                    tools: Vec::new(),
                    non_portable: e.extra,
                }),
                None => unreadable.push(name.clone()),
            }
        }
    }
    Ok(found.then_some((servers, unreadable)))
}

/// Lê `data[]` do `GET /api/mcp`.
pub fn parse_live_status(v: &Value) -> Vec<(String, McpStatus)> {
    let rows = v.get("data").unwrap_or(v).as_array();
    rows.into_iter()
        .flatten()
        .filter_map(|row| {
            let name = row.get("name")?.as_str()?.to_string();
            let status = row.get("status")?;
            let error = status
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let status = match status.get("status")?.as_str()? {
                "connected" => McpStatus::Connected,
                "pending" => McpStatus::Pending,
                "disabled" => McpStatus::Disabled,
                "needs_auth" | "needs_client_registration" => McpStatus::NeedsAuth,
                "failed" => McpStatus::Error(error),
                _ => McpStatus::Unknown,
            };
            Some((name, status))
        })
        .collect()
}

/// Argumentos de `opencode mcp add`.
pub fn add_args(
    name: &str,
    scope: McpScope,
    transport: &McpTransport,
) -> anyhow::Result<Vec<String>> {
    validate_server_name(name)?;
    let mut args: Vec<String> = vec!["mcp".into(), "add".into()];
    if scope == McpScope::User {
        args.push("--global".into());
    }
    match transport {
        McpTransport::Stdio {
            command,
            args: a,
            env,
        } => {
            if command.trim().is_empty() {
                anyhow::bail!("Informe o comando do servidor");
            }
            for (k, v) in env {
                args.extend(["--env".into(), format!("{k}={v}")]);
            }
            args.extend([name.to_string(), "--".into(), command.clone()]);
            args.extend(a.iter().cloned());
        }
        McpTransport::Http { url, headers } => {
            args.extend(["--url".into(), url.clone()]);
            for (k, v) in headers {
                args.extend(["--header".into(), format!("{k}={v}")]);
            }
            args.push(name.to_string());
        }
        McpTransport::Sse { .. } => anyhow::bail!("O OpenCode não aceita o transporte `sse`"),
    }
    Ok(args)
}

/// Objeto gravado em `mcp.servers.<nome>`.
pub fn to_config_json(transport: &McpTransport, enabled: bool) -> Option<Value> {
    let mut obj = Map::new();
    match transport {
        McpTransport::Stdio { command, args, env } => {
            obj.insert("type".into(), json!("local"));
            let mut cmd = vec![command.clone()];
            cmd.extend(args.iter().cloned());
            obj.insert("command".into(), json!(cmd));
            if !env.is_empty() {
                obj.insert("environment".into(), json!(env));
            }
        }
        McpTransport::Http { url, headers } => {
            obj.insert("type".into(), json!("remote"));
            obj.insert("url".into(), json!(url));
            if !headers.is_empty() {
                obj.insert("headers".into(), json!(headers));
            }
        }
        McpTransport::Sse { .. } => return None,
    }
    if !enabled {
        obj.insert("disabled".into(), json!(true));
    }
    Some(Value::Object(obj))
}

/// Edição de um servidor no JSONC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    SetEnabled(bool),
    Remove,
    Replace(McpTransport),
}

/// Aplica a edição ao texto, mexendo só no trecho do servidor. O servidor é procurado onde o
/// OpenCode o lê: primeiro em `mcp.servers`, depois no formato antigo (`mcp.<nome>`).
pub fn apply_edit(text: &str, name: &str, edit: &Edit) -> anyhow::Result<String> {
    let root = jsonc::parse(text)?;
    let mcp = root
        .get("mcp")
        .map(|m| &m.value)
        .filter(|m| m.is_object())
        .ok_or_else(|| anyhow::anyhow!("`mcp` não encontrado"))?;
    let find = |object: &jsonc::Node| object.members().iter().rposition(|m| m.key == name);
    let servers = mcp
        .get("servers")
        .map(|s| &s.value)
        .filter(|s| s.is_object());
    let (object, index, legacy) = match servers.and_then(|s| find(s).map(|i| (s, i))) {
        Some((s, i)) => (s, i, false),
        None if name != "servers" => find(mcp)
            .map(|i| (mcp, i, true))
            .ok_or_else(|| anyhow::anyhow!("servidor `{name}` não encontrado"))?,
        None => anyhow::bail!("servidor `{name}` não encontrado"),
    };
    let member = &object.members()[index];
    match edit {
        Edit::Remove => jsonc::remove_member(text, object, index),
        Edit::Replace(transport) => {
            let enabled =
                parse_entry(name, &member.value.to_value(text)?, legacy).is_none_or(|e| e.enabled);
            let mut value = to_config_json(transport, true)
                .ok_or_else(|| anyhow::anyhow!("O OpenCode não aceita o transporte `sse`"))?;
            match (enabled, legacy) {
                (false, true) => value["enabled"] = json!(false),
                (false, false) => value["disabled"] = json!(true),
                _ => {}
            }
            Ok(jsonc::replace_value(text, member, &value))
        }
        Edit::SetEnabled(on) => {
            let server = &member.value;
            if !server.is_object() {
                anyhow::bail!("servidor `{name}` não é um objeto");
            }
            // Cada formato só respeita a própria chave: `disabled` em `mcp.servers`, `enabled`
            // no formato antigo.
            let (key, value) = if legacy {
                ("enabled", *on)
            } else {
                ("disabled", !on)
            };
            Ok(match server.get(key) {
                Some(m) => jsonc::replace(text, &m.value, if value { "true" } else { "false" }),
                // Sem a chave vale o padrão (ligado), e ligar não precisa escrever nada.
                None if value == legacy => text.to_string(),
                None => jsonc::insert_first(text, server, key, &json!(value)),
            })
        }
    }
}

/// Confere que a edição produziu um arquivo válido com o efeito pedido e nada mais.
pub fn validate(old: &str, new: &str, name: &str, edit: &Edit) -> anyhow::Result<()> {
    let before = jsonc::to_value(old)?;
    let after = jsonc::to_value(new)?;
    if before.get("$schema") != after.get("$schema") {
        anyhow::bail!("`$schema` mudou");
    }
    let servers_object = |v: &Value| v.pointer("/mcp/servers").map(Value::is_object);
    if servers_object(&before) == Some(true) && servers_object(&after) != Some(true) {
        anyhow::bail!("`mcp.servers` deixou de ser um objeto");
    }
    // Um servidor que fica sem `type`, `command` ou `url` válidos não entra na lista.
    let entry = parse_servers(&after).into_iter().find(|e| e.name == name);
    let ok = match (edit, &entry) {
        (Edit::Remove, None) => true,
        (Edit::SetEnabled(on), Some(e)) => e.enabled == *on,
        (Edit::Replace(t), Some(e)) => &e.transport == t,
        _ => false,
    };
    if !ok {
        anyhow::bail!("a edição não teve o efeito esperado");
    }
    // O resto da configuração continua igual.
    let strip = |mut v: Value| {
        if let Some(mcp) = v.get_mut("mcp").and_then(Value::as_object_mut) {
            if let Some(s) = mcp.get_mut("servers").and_then(Value::as_object_mut) {
                s.remove(name);
            }
            if name != "servers" {
                mcp.remove(name);
            }
        }
        v
    };
    if strip(before) != strip(after) {
        anyhow::bail!("a edição alterou outras partes do arquivo");
    }
    Ok(())
}

/// O `opencode` e as pastas que ele usa, para operar sobre um projeto.
#[derive(Debug, Clone)]
pub struct OpencodeMcp {
    pub binary: PathBuf,
    pub global: Option<PathBuf>,
    pub cwd: PathBuf,
    pub backup_dir: PathBuf,
    pub lang: Language,
}

impl OpencodeMcp {
    pub fn new(binary: PathBuf, cwd: &Path, lang: Language) -> Self {
        // Nos testes, nunca a configuração global nem as cópias reais do usuário.
        let (global, backup_dir) = if cfg!(test) {
            (
                None,
                std::env::temp_dir().join("prumo-teste-opencode-backup"),
            )
        } else {
            (
                global_dir(),
                super::super::mcp_apply::sync_dir().join("backup"),
            )
        };
        Self {
            binary,
            global,
            cwd: cwd.to_path_buf(),
            backup_dir,
            lang,
        }
    }

    fn files(&self, scope: McpScope) -> Vec<PathBuf> {
        config_files(scope, self.global.as_deref(), Some(&self.cwd))
    }

    fn header(&self) -> String {
        format!("x-opencode-directory:{}", self.cwd.display())
    }

    fn bin(&self) -> &str {
        self.binary.to_str().unwrap_or("opencode")
    }

    /// Status de cada servidor no serviço local. `None` se o serviço não respondeu.
    pub fn live_status(&self) -> Option<Vec<(String, McpStatus)>> {
        let header = self.header();
        let out = probe::run_raw(
            self.bin(),
            &["api", "get", "/api/mcp", "-H", &header],
            &self.cwd,
            API_TIMEOUT,
        )
        .ok()?;
        if !out.success {
            return None;
        }
        Some(parse_live_status(&serde_json::from_str(&out.stdout).ok()?))
    }

    /// Pede ao serviço que releia a configuração do diretório.
    pub fn reload(&self) -> Result<(), SourceError> {
        let header = self.header();
        let out = probe::run_raw(
            self.bin(),
            &["api", "post", "/api/location/reload", "-H", &header],
            &self.cwd,
            API_TIMEOUT,
        )
        .map_err(|e| e.into_source_error("opencode"))?;
        if out.success {
            Ok(())
        } else {
            Err(SourceError::with_raw(
                self.lang.t(
                    "O OpenCode não recarregou a configuração",
                    "OpenCode did not reload the configuration",
                ),
                format!("{}{}", out.stdout, out.stderr),
            ))
        }
    }

    /// Apaga as credenciais OAuth guardadas do servidor (`opencode mcp logout`, sem console).
    /// Sem credencial o comando também sai com 0. Na primeira consulta de um diretório o
    /// serviço ainda pode não conhecer o servidor ("not found"): tenta de novo uma vez.
    pub fn logout(&self, name: &str) -> Result<(), SourceError> {
        validate_server_name(name).map_err(|e| SourceError::new(e.to_string()))?;
        if name.starts_with('-') {
            // Viraria uma opção do CLI.
            return Err(SourceError::new(format!(
                "nome de servidor inválido: {name}"
            )));
        }
        let mut raw = String::new();
        for attempt in 0..2 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(3));
            }
            let out = probe::run_with(
                self.bin(),
                &["mcp", "logout", name],
                &self.cwd,
                &[],
                CLI_TIMEOUT,
                probe::OnTimeout::KillTree,
            )
            .map_err(|e| e.into_source_error("opencode"))?;
            if out.success {
                return Ok(());
            }
            raw = format!("{}{}", out.stdout, out.stderr);
            if !raw.contains("not found") {
                break;
            }
        }
        Err(SourceError::with_raw(
            self.lang.t(
                "O `opencode mcp logout` não apagou as credenciais",
                "`opencode mcp logout` did not clear the credentials",
            ),
            raw,
        ))
    }

    /// Grava pelo `opencode mcp add`, que sobrescreve um nome existente sem avisar: por isso a
    /// configuração é relida antes e depois.
    pub fn add(
        &self,
        name: &str,
        scope: McpScope,
        transport: &McpTransport,
    ) -> Result<(), SourceError> {
        if scope_entries(&self.files(scope))
            .iter()
            .any(|(e, _)| e.name == name)
        {
            return Err(SourceError::new(self.lang.t(
                "já existe um servidor com este nome",
                "a server with this name already exists",
            )));
        }
        let args = add_args(name, scope, transport).map_err(|e| SourceError::new(e.to_string()))?;
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = probe::run_with(
            self.bin(),
            &refs,
            &self.cwd,
            &[],
            CLI_TIMEOUT,
            probe::OnTimeout::KillTree,
        )
        .map_err(|e| e.into_source_error("opencode"))?;
        let saved = scope_entries(&self.files(scope))
            .into_iter()
            .any(|(e, _)| e.name == name && &e.transport == transport);
        if !out.success || !saved {
            return Err(SourceError::with_raw(
                self.lang.t(
                    "O `opencode mcp add` não gravou o servidor",
                    "`opencode mcp add` did not save the server",
                ),
                format!("{}{}", out.stdout, out.stderr),
            ));
        }
        Ok(())
    }

    /// Edita o servidor no arquivo de maior precedência do escopo. `seen` é o servidor como a
    /// página o mostrou: se o arquivo mudou desde então, nada é gravado.
    pub fn edit(&self, seen: &McpServer, edit: &Edit) -> Result<PathBuf, SourceError> {
        let lang = self.lang;
        let reload_hint = || {
            SourceError::new(lang.t(
                "A configuração do OpenCode mudou fora do Prumo; recarregue a lista",
                "The OpenCode configuration changed outside Prumo; reload the list",
            ))
        };
        let (entry, path) = scope_entries(&self.files(seen.scope))
            .into_iter()
            .find(|(e, _)| e.name == seen.name)
            .ok_or_else(reload_hint)?;
        if entry.transport != seen.transport || entry.enabled != seen.enabled {
            return Err(reload_hint());
        }
        let old = std::fs::read_to_string(&path)
            .map_err(|e| SourceError::new(format!("{}: {e}", path.display())))?;
        let fail = |e: anyhow::Error| {
            SourceError::with_raw(
                lang.t(
                    "Não foi possível editar a configuração do OpenCode",
                    "Could not edit the OpenCode configuration",
                ),
                e.to_string(),
            )
        };
        let new = apply_edit(&old, &seen.name, edit).map_err(fail)?;
        validate(&old, &new, &seen.name, edit).map_err(fail)?;
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("json");
        super::super::mcp_apply::write_backup(
            &self.backup_dir,
            Provider::Opencode.slug(),
            extension,
            old.as_bytes(),
        )
        .map_err(|e| fail(e.into()))?;
        write_checked(&path, &old, &new).map_err(|e| match e {
            WriteError::Changed => reload_hint(),
            WriteError::Other(e) => fail(e),
        })?;
        Ok(path)
    }
}

enum WriteError {
    Changed,
    Other(anyhow::Error),
}

/// Grava `new` no lugar de `old` por um temporário, se o arquivo ainda tiver `old`. Se o
/// resultado não puder ser lido de volta, devolve o conteúdo anterior.
fn write_checked(path: &Path, old: &str, new: &str) -> Result<(), WriteError> {
    let other = |e: std::io::Error| WriteError::Other(e.into());
    if std::fs::read_to_string(path).map_err(other)? != old {
        return Err(WriteError::Changed);
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".prumo.tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, new).map_err(other)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(other(e));
    }
    let written = std::fs::read_to_string(path).unwrap_or_default();
    if written != new || jsonc::to_value(&written).is_err() {
        let _ = std::fs::write(path, old);
        return Err(WriteError::Other(anyhow::anyhow!(
            "o arquivo gravado não confere; o conteúdo anterior foi restaurado"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
