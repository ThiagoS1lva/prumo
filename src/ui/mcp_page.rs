//! Gerenciador completo de servidores MCP (modal) e estado assíncrono compartilhado com a seção
//! compacta no painel de cotas (`usage_panel.rs`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, RichText, Sense, Stroke, Vec2};

use crate::app::PrumoApp;
use crate::model::Provider;
use crate::sources::SourceError;
use crate::sources::mcp::{self, McpScope, McpServer, McpStatus, McpTransport};
use crate::sources::mcp_apply;
use crate::sources::mcp_probe::{self, ProbeResult};
use crate::sources::mcp_sync::fingerprint;
use crate::ui::mcp_sync_card::{self, SyncOp, SyncUi, SyncView};
use crate::ui::{style, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTab {
    Form,
    PasteJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    One(Provider),
    All,
}

/// O que o formulário do editor manda salvar: servidores, destinos, escopo e o original (ao editar).
type EditorSubmit = (
    Vec<(String, McpTransport)>,
    Vec<Provider>,
    McpScope,
    Option<(Provider, McpScope, String)>,
);

impl EditorTarget {
    fn label(self) -> &'static str {
        match self {
            Self::One(provider) => provider.label(),
            Self::All => "Todos",
        }
    }

    fn providers(self) -> Vec<Provider> {
        match self {
            Self::One(provider) => vec![provider],
            Self::All => Provider::ALL.to_vec(),
        }
    }

    fn includes(self, provider: Provider) -> bool {
        self.providers().contains(&provider)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Stdio,
    Http,
    Sse,
}

impl TransportKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "stdio (comando local)",
            Self::Http => "http (remoto)",
            Self::Sse => "sse (remoto, só Claude)",
        }
    }
}

pub struct McpEditorState {
    /// Quando está editando um servidor existente, guarda `(provider, scope, nome_original)`.
    pub editing: Option<(Provider, McpScope, String)>,
    pub tab: EditorTab,
    pub name: String,
    pub target: EditorTarget,
    pub scope: McpScope,
    pub transport_kind: TransportKind,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub pairs: Vec<(String, String)>,
    pub json_input: String,
    pub error: Option<String>,
}

impl McpEditorState {
    pub fn new_empty(default_provider: Option<Provider>) -> Self {
        let target = default_provider.map_or(EditorTarget::All, EditorTarget::One);
        Self {
            editing: None,
            tab: EditorTab::Form,
            name: String::new(),
            target,
            scope: McpScope::User,
            transport_kind: TransportKind::Stdio,
            command: String::new(),
            args_text: String::new(),
            url: String::new(),
            pairs: Vec::new(),
            json_input: String::new(),
            error: None,
        }
    }

    pub fn from_server(s: &McpServer) -> Self {
        let (transport_kind, command, args_text, url, pairs) = match &s.transport {
            McpTransport::Stdio { command, args, env } => (
                TransportKind::Stdio,
                command.clone(),
                args.join(" "),
                String::new(),
                env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ),
            McpTransport::Http { url, headers } => (
                TransportKind::Http,
                String::new(),
                String::new(),
                url.clone(),
                headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
            McpTransport::Sse { url, headers } => (
                TransportKind::Sse,
                String::new(),
                String::new(),
                url.clone(),
                headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        };
        let target = EditorTarget::One(s.provider);
        Self {
            editing: Some((s.provider, s.scope, s.name.clone())),
            tab: EditorTab::Form,
            name: s.name.clone(),
            target,
            scope: s.scope,
            transport_kind,
            command,
            args_text,
            url,
            pairs,
            json_input: String::new(),
            error: None,
        }
    }

    fn build_transport(&self) -> Result<McpTransport, String> {
        let map: BTreeMap<String, String> = self
            .pairs
            .iter()
            .filter_map(|(k, v)| {
                let k = k.trim();
                if k.is_empty() {
                    None
                } else {
                    Some((k.to_string(), v.clone()))
                }
            })
            .collect();
        match self.transport_kind {
            TransportKind::Stdio => {
                let cmd = self.command.trim();
                if cmd.is_empty() {
                    return Err("Informe o comando do servidor (ex.: npx.cmd).".into());
                }
                let args = split_args(&self.args_text);
                Ok(McpTransport::Stdio {
                    command: cmd.to_string(),
                    args,
                    env: map,
                })
            }
            TransportKind::Http => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err("Informe a URL do servidor HTTP.".into());
                }
                Ok(McpTransport::Http {
                    url: url.to_string(),
                    headers: map,
                })
            }
            TransportKind::Sse => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err("Informe a URL do servidor SSE.".into());
                }
                Ok(McpTransport::Sse {
                    url: url.to_string(),
                    headers: map,
                })
            }
        }
    }
}

/// Resultado de uma operação MCP executada em background (`std::thread`).
pub enum McpTaskResult {
    Discovered {
        cwd: Option<PathBuf>,
        servers: Vec<McpServer>,
    },
    HealthChecked(Result<Vec<(String, McpStatus)>, SourceError>),
    Synced(Box<SyncView>),
    Tested {
        key: TestKey,
        result: ProbeResult,
    },
    Mutated {
        ok_message: String,
        result: Result<(), SourceError>,
        refresh_cwd: Option<PathBuf>,
    },
}

/// Linhas com a mesma configuração dividem o resultado, de qualquer provider. O segundo campo
/// separa o que só o Codex ou só o Claude interpretam.
pub type TestKey = (u64, String);

fn test_key(server: &McpServer) -> TestKey {
    let mut variant = server.non_portable.join(",");
    if server.provider == Provider::Claude && format!("{:?}", server.transport).contains("${") {
        variant.push_str("claude");
    }
    (fingerprint(&server.transport), variant)
}

pub enum TestState {
    Running {
        since: Instant,
        cancel: Arc<AtomicBool>,
    },
    Done(ProbeResult),
}

/// Sem botão: SSE e o `.mcp.json` que o Claude ainda não aprovou (testar executaria um comando
/// vindo do repositório).
fn can_test(server: &McpServer) -> bool {
    !matches!(server.transport, McpTransport::Sse { .. })
        && !(server.scope == McpScope::Project && !server.enabled)
}

pub struct McpUiState {
    pub servers: Vec<McpServer>,
    pub loaded: bool,
    pub loaded_for_cwd: Option<PathBuf>,
    pub loading: bool,
    pub filter_provider: Option<Provider>,
    pub search: String,
    /// `codex_binary` do config do Prumo, atualizado ao abrir a página.
    pub codex_binary: Option<PathBuf>,
    pub busy: Option<String>,
    pub feedback: Option<(String, bool)>,
    pub confirm_remove: Option<(Provider, McpScope, String)>,
    pub editor: Option<McpEditorState>,
    /// Status obtidos pelo último "Verificar conexões" (`claude mcp list`), indexados por nome.
    pub health_overrides: HashMap<String, McpStatus>,
    pub sync: SyncUi,
    /// Testes do botão "Conectar", só na memória. Não bloqueiam a página.
    pub tests: HashMap<TestKey, TestState>,
    /// Mudança vista pelo observador, ainda não aplicada à página.
    external: Option<Option<Box<SyncView>>>,
    tx: Sender<McpTaskResult>,
    rx: Receiver<McpTaskResult>,
}

impl Default for McpUiState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            servers: Vec::new(),
            loaded: false,
            loaded_for_cwd: None,
            loading: false,
            filter_provider: None,
            search: String::new(),
            codex_binary: None,
            busy: None,
            feedback: None,
            confirm_remove: None,
            editor: None,
            health_overrides: HashMap::new(),
            sync: SyncUi {
                stale: true,
                ..Default::default()
            },
            tests: HashMap::new(),
            external: None,
            tx,
            rx,
        }
    }
}

impl McpUiState {
    /// Garante que a lista local está carregada para `cwd` (dispara em thread só se mudou).
    pub fn ensure_loaded(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        if self.loading {
            return;
        }
        if !self.loaded || self.loaded_for_cwd != cwd {
            self.request_refresh(cwd, ctx);
        }
    }

    /// Roda a sincronização em segundo plano. Só a releitura não bloqueia os botões.
    pub fn spawn_sync(&mut self, op: SyncOp, ctx: &egui::Context) {
        if self.sync.running {
            return;
        }
        self.sync.running = true;
        self.sync.stale = false;
        if op != SyncOp::Refresh {
            self.sync.writing = true;
            self.busy = Some("Sincronizando os MCPs...".into());
            self.feedback = None;
        }
        // Nos testes, nunca tocar nas configurações e no histórico da máquina.
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let codex_binary = self.codex_binary.clone();
        std::thread::Builder::new()
            .name("mcp-sync".into())
            .spawn(move || {
                let view = mcp_sync_card::run_sync(&op, codex_binary);
                let _ = tx.send(McpTaskResult::Synced(Box::new(view)));
                ctx.request_repaint();
            })
            .ok();
    }

    /// Os MCPs mudaram fora da página; com a sincronização aprovada, vem o resultado dela.
    pub fn on_watched(&mut self, view: Option<Box<SyncView>>) {
        // Um aviso sem resultado não apaga um resultado ainda não aplicado.
        if view.is_some() || self.external.is_none() {
            self.external = Some(view);
        }
    }

    /// Começa o teste de um servidor, se não houver um igual rodando.
    pub fn spawn_test(&mut self, server: McpServer, cwd: PathBuf, ctx: &egui::Context) {
        let key = test_key(&server);
        if !can_test(&server) || matches!(self.tests.get(&key), Some(TestState::Running { .. })) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tests.insert(
            key.clone(),
            TestState::Running {
                since: Instant::now(),
                cancel: cancel.clone(),
            },
        );
        // Nos testes, nunca executar os servidores configurados.
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let failed = key.clone();
        let spawned = std::thread::Builder::new()
            .name("mcp-connect".into())
            .spawn(move || {
                let result = mcp_probe::test_server(&server, &cwd, &cancel);
                let _ = tx.send(McpTaskResult::Tested { key, result });
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.tests.remove(&failed);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_result(&mut self, server: &McpServer, result: ProbeResult) {
        self.tests.insert(test_key(server), TestState::Done(result));
    }

    /// Pede para o teste parar; a linha sai quando a thread confirmar.
    pub fn cancel_test(&mut self, key: &TestKey) {
        if let Some(TestState::Running { cancel, .. }) = self.tests.get(key) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn request_refresh(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        self.loading = true;
        self.sync.stale = true;
        self.loaded_for_cwd = cwd.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("mcp-discover".into())
            .spawn(move || {
                let servers = mcp::discover_all_local(cwd.as_deref());
                let _ = tx.send(McpTaskResult::Discovered { cwd, servers });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(view) = self.external.take() {
            if self.loaded {
                self.request_refresh(self.loaded_for_cwd.clone(), ctx);
            }
            match view {
                Some(view) => {
                    if self.busy.is_none()
                        && let Some(message) = mcp_sync_card::feedback(&view)
                    {
                        self.feedback = Some(message);
                    }
                    self.sync.view = Some(*view);
                    self.sync.stale = false;
                }
                None => self.sync.stale = true,
            }
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                McpTaskResult::Discovered { cwd, servers } => {
                    self.loading = false;
                    self.loaded = true;
                    self.loaded_for_cwd = cwd;
                    self.servers = servers;
                }
                McpTaskResult::Synced(view) => {
                    // Uma releitura não pode liberar os botões de outra operação.
                    if std::mem::take(&mut self.sync.writing) {
                        self.busy = None;
                    }
                    self.sync.running = false;
                    if let Some(message) = mcp_sync_card::feedback(&view) {
                        self.feedback = Some(message);
                    }
                    // Houve escrita: a lista de servidores também mudou.
                    if !view.report.done.is_empty() {
                        self.request_refresh(self.loaded_for_cwd.clone(), ctx);
                        self.sync.stale = false;
                    }
                    self.sync.view = Some(*view);
                }
                McpTaskResult::Tested { key, result } => {
                    if result == ProbeResult::Cancelled {
                        self.tests.remove(&key);
                    } else {
                        self.tests.insert(key, TestState::Done(result));
                    }
                }
                McpTaskResult::HealthChecked(res) => {
                    self.busy = None;
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            self.health_overrides.clear();
                            for (name, status) in list {
                                self.health_overrides.insert(name, status);
                            }
                            self.feedback = Some((
                                format!("Conexões verificadas ({count} servidor(es) no Claude)."),
                                false,
                            ));
                        }
                        Err(e) => {
                            self.feedback = Some((e.message, true));
                        }
                    }
                }
                McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                } => {
                    self.busy = None;
                    match result {
                        Ok(()) => {
                            // Um "pede login" de antes já não vale.
                            self.tests.retain(|_, state| {
                                !matches!(state, TestState::Done(ProbeResult::NeedsLogin))
                            });
                            self.feedback = Some((ok_message, false));
                            self.editor = None;
                            self.confirm_remove = None;
                            self.request_refresh(refresh_cwd, ctx);
                        }
                        Err(e) => {
                            let detail = match e.raw {
                                Some(raw) if !raw.trim().is_empty() => {
                                    format!("{}: {}", e.message, raw.trim())
                                }
                                _ => e.message,
                            };
                            self.feedback = Some((detail, true));
                            // Com vários destinos, parte pode ter sido salva.
                            self.request_refresh(refresh_cwd, ctx);
                        }
                    }
                }
            }
        }
    }

    pub fn effective_status<'a>(&'a self, server: &'a McpServer) -> &'a McpStatus {
        if server.provider == Provider::Claude
            && let Some(st) = self.health_overrides.get(&server.name)
        {
            return st;
        }
        &server.status
    }

    /// Aplica status ao vivo vindo do `mcp_status` de uma sessão ativa do Claude.
    pub fn apply_live_claude_status(&mut self, list: Vec<mcp::LiveMcpStatus>) {
        for item in list {
            self.health_overrides.insert(item.name, item.status);
        }
    }

    pub fn spawn_save(
        &mut self,
        entries: Vec<(String, McpTransport)>,
        targets: Vec<Provider>,
        scope: McpScope,
        replace_original: Option<(Provider, McpScope, String)>,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        let opens_browser = targets.contains(&Provider::Codex)
            && entries
                .iter()
                .any(|(_, t)| matches!(t, McpTransport::Http { .. }));
        self.busy = Some(if opens_browser {
            "Salvando... o Codex pode abrir o navegador para o login.".into()
        } else {
            "Salvando servidor MCP...".into()
        });
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        let codex_binary = self.codex_binary.clone();
        // O servidor como está hoje, para saber o que a edição troca.
        let original = replace_original.and_then(|(prov, sc, name)| {
            self.servers
                .iter()
                .find(|s| s.provider == prov && s.scope == sc && s.name == name)
                .cloned()
        });
        std::thread::Builder::new()
            .name("mcp-save".into())
            .spawn(move || {
                let _guard = mcp_apply::write_lock();
                let job = SaveJob {
                    entries,
                    targets,
                    scope,
                    original,
                    codex_binary,
                    cwd,
                };
                let (ok_message, result) = match job.run() {
                    Ok(msg) => (msg, Ok(())),
                    Err(e) => (String::new(), Err(e)),
                };
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_remove(
        &mut self,
        provider: Provider,
        scope: McpScope,
        name: String,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        let codex_binary = self.codex_binary.clone();
        self.busy = Some(format!("Removendo `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-remove".into())
            .spawn(move || {
                let _guard = mcp_apply::write_lock();
                let res = remove_from(provider, &name, scope, codex_binary.as_deref(), &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Servidor `{name}` removido."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_agy_toggle(
        &mut self,
        name: String,
        enabled: bool,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        self.busy = Some(format!(
            "{} `{name}` no Antigravity...",
            if enabled { "Ativando" } else { "Desativando" }
        ));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-agy-toggle".into())
            .spawn(move || {
                let _guard = mcp_apply::write_lock();
                let res = mcp::set_agy_enabled(&name, enabled, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!(
                        "`{name}` {} globalmente no Antigravity.",
                        if enabled { "ativado" } else { "desativado" }
                    ),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_check_health(&mut self, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some("Verificando conexões no Claude...".into());
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("mcp-health".into())
            .spawn(move || {
                let res = mcp::check_claude_health(&cwd);
                let _ = tx.send(McpTaskResult::HealthChecked(res));
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_claude_login(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(format!("Aguardando autenticação de `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-login".into())
            .spawn(move || {
                let res = mcp::claude_login(&name, &cwd).map(|_| ());
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Autenticação concluída para `{name}`."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    /// Abre o navegador do Codex e espera o login terminar.
    pub fn spawn_codex_login(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(format!("Aguardando o login de `{name}` no Codex..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        let codex_binary = self.codex_binary.clone();
        std::thread::Builder::new()
            .name("mcp-codex-login".into())
            .spawn(move || {
                let res = mcp::CodexCli::discover(codex_binary.as_deref())
                    .and_then(|cli| cli.login(&name, &cwd));
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Login de `{name}` concluído no Codex."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_claude_logout(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(format!("Desconectando `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-logout".into())
            .spawn(move || {
                let res = mcp::claude_logout(&name, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Credenciais de `{name}` removidas."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }
}

fn remove_from(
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
struct SaveJob {
    entries: Vec<(String, McpTransport)>,
    targets: Vec<Provider>,
    scope: McpScope,
    /// O servidor sendo editado.
    original: Option<McpServer>,
    codex_binary: Option<PathBuf>,
    cwd: PathBuf,
}

impl SaveJob {
    /// Tenta todos os destinos e diz o que entrou e o que falhou.
    fn run(&self) -> Result<String, SourceError> {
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
        let mut message = format!("Salvo em: {}.", names.join(", "));
        if login_pending {
            message.push_str(" No Codex, o login ficou pendente (`codex mcp login`).");
        }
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
        if let Some(reason) = mcp::unsupported_reason(transport, provider) {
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
                    return Err(SourceError::new("já existe um servidor com este nome"));
                }
                mcp::add_server(provider, name, McpScope::User, transport, &self.cwd)?;
                // O `add` reativa: um servidor desligado continua desligado depois de editado.
                if in_place.is_some_and(|old| !old.enabled) {
                    mcp::set_agy_enabled(name, false, &self.cwd)?;
                }
            }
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

/// Cor semântica do pontinho de status de um servidor MCP.
pub fn status_color(status: &McpStatus) -> Color32 {
    match status {
        McpStatus::Connected | McpStatus::Enabled => style::GREEN,
        McpStatus::Pending | McpStatus::PendingApproval | McpStatus::NeedsAuth => style::AMBER,
        McpStatus::Error(_) => style::RED,
        McpStatus::Disabled | McpStatus::Unknown => style::TEXT_MUTED,
    }
}

/// Desenha um pontinho de status de 7px centralizado verticalmente.
pub fn paint_status_dot(ui: &mut egui::Ui, color: Color32, tooltip: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
}

/// Divide uma linha de argumentos respeitando aspas simples e duplas.
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl PrumoApp {
    /// Pasta de trabalho efetiva para operações de MCP (projeto da conversa ativa ou fallback).
    pub(crate) fn active_mcp_cwd(&self) -> PathBuf {
        self.selected_cwd().unwrap_or_else(crate::config::probe_dir)
    }

    pub(crate) fn selected_cwd(&self) -> Option<PathBuf> {
        let (_, id) = self.selected.as_ref()?;
        self.chats
            .get(id)
            .map(|c| c.cwd.clone())
            .or_else(|| self.selected_thread().map(|t| t.cwd.clone()))
    }

    /// Página "Servidores MCP" do modal de configurações.
    pub(crate) fn mcp_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let cwd = self.active_mcp_cwd();
        self.mcp.codex_binary = self.config.codex_binary.clone();
        self.mcp.ensure_loaded(self.selected_cwd(), ctx);
        if self.mcp.sync.stale && self.mcp.busy.is_none() {
            self.mcp.spawn_sync(SyncOp::Refresh, ctx);
        }
        let busy = self.mcp.busy.is_some();

        ui.horizontal(|ui| {
            crate::ui::settings::page_title(
                ui,
                "Servidores MCP",
                "Os servidores do Claude, do Antigravity e do Codex, com o projeto da conversa aberta.",
            );
            if self.mcp.loading || busy {
                ui.add(egui::Spinner::new().size(13.0));
            }
        });
        if let Some(msg) = &self.mcp.busy {
            ui.label(RichText::new(msg).size(12.0).color(style::TEXT_MUTED));
        }

        if let Some((msg, is_err)) = &self.mcp.feedback {
            ui.add_space(6.0);
            let color = if *is_err { style::RED } else { style::GREEN };
            egui::Frame::new()
                .fill(style::status_bg(color))
                .stroke(Stroke::new(1.0, style::status_line(color)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(msg).size(12.0).color(color));
                });
        }
        ui.add_space(10.0);
        self.mcp_list_ui(ui, &cwd, ctx);
    }

    fn mcp_list_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        // Barra: busca, filtro por provider, reler, Verificar conexões e Novo.
        let busy = self.mcp.busy.is_some();
        let editing = self.mcp.editor.is_some();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.mcp.search)
                    .hint_text("Buscar por nome, comando ou URL")
                    .desired_width((ui.available_width() - 480.0).max(120.0)),
            );
            ui.add_space(4.0);
            for (opt, label) in [
                (None, "Todos"),
                (Some(Provider::Claude), "Claude"),
                (Some(Provider::Antigravity), "Antigravity"),
                (Some(Provider::Codex), "Codex"),
            ] {
                let active = self.mcp.filter_provider == opt;
                if style::segment(ui, label, active).clicked() {
                    self.mcp.filter_provider = opt;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::primary_button(ui, "Novo", !busy && !editing).clicked() {
                    self.mcp.editor = Some(McpEditorState::new_empty(self.mcp.filter_provider));
                    self.mcp.feedback = None;
                }
                if style::secondary_button(ui, "Verificar conexões")
                    .on_hover_text("Roda `claude mcp list` em segundo plano para checar a saúde")
                    .clicked()
                    && !busy
                {
                    self.mcp.spawn_check_health(cwd.to_path_buf(), ctx);
                }
                if style::icon_button_small(ui, widgets::SolarIcon::Refresh, "Reler a lista")
                    .clicked()
                    && !busy
                {
                    self.mcp.request_refresh(self.selected_cwd(), ctx);
                }
            });
        });
        ui.add_space(8.0);

        let query = self.mcp.search.trim().to_ascii_lowercase();
        let filtered: Vec<McpServer> = self
            .mcp
            .servers
            .iter()
            .filter(|s| {
                if let Some(p) = self.mcp.filter_provider
                    && s.provider != p
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                s.name.to_ascii_lowercase().contains(&query)
                    || s.transport.summary().to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let mut action: Option<RowAction> = None;

        // Altura fixa (o resto da página, que tem tamanho fixo): evita o bug clássico de
        // `ScrollArea` com `auto_shrink` dentro de `egui::Modal` encolher ao filtrar 1 item e
        // ficar travado ao voltar para Todos. O formulário entra no topo da mesma rolagem.
        let list_height = mcp_list_height(ui.available_height());
        egui::ScrollArea::vertical()
            .id_salt(("mcp_modal_lista", self.mcp.filter_provider))
            .min_scrolled_height(list_height)
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(list_height);
                if self.mcp.editor.is_some() {
                    egui::Frame::new()
                        .fill(style::BG_SURFACE)
                        .stroke(Stroke::new(1.0, style::accent_line(ui)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.mcp_editor_ui(ui, cwd, ctx);
                        });
                    ui.add_space(10.0);
                }
                if self.mcp.sync.view.is_some() {
                    self.mcp_sync_card(ui, ctx);
                    ui.add_space(10.0);
                }
                if filtered.is_empty() {
                    ui.label(
                        RichText::new(if self.mcp.servers.is_empty() {
                            "Nenhum servidor MCP encontrado. Clique em \"Novo\" para adicionar."
                        } else {
                            "Nenhum servidor MCP corresponde ao filtro."
                        })
                        .color(style::TEXT_MUTED),
                    );
                    return;
                }
                style::card_frame()
                    .inner_margin(Margin::symmetric(0, 2))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (i, s) in filtered.iter().enumerate() {
                            if i > 0 {
                                let r = ui.available_rect_before_wrap();
                                ui.painter().hline(
                                    r.x_range(),
                                    r.top(),
                                    Stroke::new(1.0, style::BORDER),
                                );
                            }
                            ui.push_id(
                                ("mcp_linha", s.provider, s.scope.claude_flag(), &s.name),
                                |ui| {
                                    if let Some(a) = self.mcp_row(ui, s) {
                                        action = Some(a);
                                    }
                                },
                            );
                        }
                    });
            });

        // O teste não escreve em nada: vale mesmo com outra operação em andamento.
        match &action {
            Some(RowAction::Test(s)) => {
                self.mcp.spawn_test(s.clone(), cwd.to_path_buf(), ctx);
                return;
            }
            Some(RowAction::CancelTest(key)) => {
                self.mcp.cancel_test(key);
                return;
            }
            _ => {}
        }
        let busy = self.mcp.busy.is_some();
        match action {
            _ if busy => {}
            Some(RowAction::Test(_) | RowAction::CancelTest(_)) => {}
            None => {}
            Some(RowAction::Edit(s)) => {
                self.mcp.editor = Some(McpEditorState::from_server(&s));
                self.mcp.feedback = None;
            }
            Some(RowAction::Copy(s, targets)) => {
                self.mcp.spawn_save(
                    vec![(s.name, s.transport)],
                    targets,
                    McpScope::User,
                    None,
                    cwd.to_path_buf(),
                    ctx,
                );
            }
            Some(RowAction::ToggleAgy(name, enabled)) => {
                self.mcp
                    .spawn_agy_toggle(name, enabled, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Remove(prov, scope, name)) => {
                self.mcp
                    .spawn_remove(prov, scope, name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Login(name)) => {
                self.mcp.spawn_claude_login(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::LoginCodex(name)) => {
                self.mcp.spawn_codex_login(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Logout(name)) => {
                self.mcp.spawn_claude_logout(name, cwd.to_path_buf(), ctx);
            }
        }
    }

    /// Linha de um servidor: ponto de status, nome em mono, pílulas, logos dos três providers
    /// (apagado em quem não tem um servidor com o mesmo nome) e, à direita,
    /// Autenticar quando falta, o toggle (Antigravity) e o menu ⋯. Embaixo, o comando cortado:
    /// os argumentos podem ter chaves de API, então ele inteiro só aparece no hover e o `env`
    /// nunca aparece.
    fn mcp_row(&mut self, ui: &mut egui::Ui, s: &McpServer) -> Option<RowAction> {
        let status = self.mcp.effective_status(s).clone();
        let status_tip = match &status {
            McpStatus::Error(err) => format!("Erro: {err}"),
            other => other.label().to_string(),
        };
        // Quem tem um servidor com este nome, e para quem falta copiar.
        let (has, missing): (Vec<Provider>, Vec<Provider>) =
            Provider::ALL.into_iter().partition(|p| {
                *p == s.provider
                    || self
                        .mcp
                        .servers
                        .iter()
                        .any(|o| o.provider == *p && o.name == s.name)
            });
        let mut action = None;

        egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    paint_status_dot(ui, status_color(&status), &status_tip);
                    // O nome é cortado: comprido, ele empurraria a linha para fora do modal.
                    let name_width = (ui.available_width() - NAME_RESERVED).max(80.0);
                    ui.scope(|ui| {
                        ui.set_max_width(name_width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&s.name)
                                    .font(FontId::new(13.0, egui::FontFamily::Monospace))
                                    .color(style::TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                    });
                    style::pill(ui, s.transport.kind_label(), style::TEXT_SECONDARY);
                    if s.scope != McpScope::User {
                        style::pill(ui, s.scope.label(), style::TEXT_MUTED);
                    }
                    match &status {
                        McpStatus::Error(_) => {
                            style::pill(ui, "Erro", style::RED).on_hover_text(&status_tip);
                        }
                        McpStatus::NeedsAuth => {
                            style::pill(ui, "Precisa autenticar", style::AMBER);
                        }
                        _ => {}
                    }
                    if !s.tools.is_empty() {
                        ui.label(
                            RichText::new(format!("{} tools", s.tools.len()))
                                .size(11.5)
                                .color(style::TEXT_MUTED),
                        )
                        .on_hover_text(s.tools.join("\n"));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirming = self.mcp.confirm_remove.as_ref()
                            == Some(&(s.provider, s.scope, s.name.clone()));
                        if confirming {
                            if style::ghost_button_small(ui, "Cancelar").clicked() {
                                self.mcp.confirm_remove = None;
                            }
                            if style::danger_button(ui, "Remover").clicked() {
                                action =
                                    Some(RowAction::Remove(s.provider, s.scope, s.name.clone()));
                            }
                            return;
                        }

                        let more =
                            style::icon_button_small(ui, widgets::SolarIcon::More, "Mais ações");
                        egui::Popup::menu(&more).show(|ui| {
                            ui.set_min_width(180.0);
                            let blocked = mcp::edit_block_reason(s);
                            let edit =
                                ui.add_enabled(blocked.is_none(), egui::Button::new("Editar"));
                            if let Some(reason) = blocked {
                                edit.on_disabled_hover_text(reason);
                            } else if edit.clicked() {
                                action = Some(RowAction::Edit(s.clone()));
                            }
                            let mut copyable = Vec::new();
                            for &target in &missing {
                                let blocked = mcp::copy_block_reason(s, target);
                                let label = format!("Copiar para o {}", target.label());
                                let button =
                                    ui.add_enabled(blocked.is_none(), egui::Button::new(label));
                                if let Some(reason) = blocked {
                                    button.on_disabled_hover_text(reason);
                                    continue;
                                }
                                copyable.push(target);
                                if button.on_hover_text(copy_hint(s, target)).clicked() {
                                    action = Some(RowAction::Copy(s.clone(), vec![target]));
                                }
                            }
                            if copyable.len() > 1 && ui.button("Copiar para todos").clicked() {
                                action = Some(RowAction::Copy(s.clone(), copyable));
                            }
                            if is_claude_remote(s)
                                && ui
                                    .button("Sair da conta")
                                    .on_hover_text("Limpa as credenciais OAuth deste MCP")
                                    .clicked()
                            {
                                action = Some(RowAction::Logout(s.name.clone()));
                            }
                            ui.separator();
                            if ui
                                .button(RichText::new("Remover").color(style::RED))
                                .clicked()
                            {
                                self.mcp.confirm_remove =
                                    Some((s.provider, s.scope, s.name.clone()));
                            }
                        });

                        if s.provider == Provider::Antigravity {
                            let mut on = s.enabled;
                            if style::toggle(ui, &mut on)
                                .on_hover_text(if s.enabled { "Desligar" } else { "Ligar" })
                                .changed()
                            {
                                action = Some(RowAction::ToggleAgy(s.name.clone(), on));
                            }
                        }
                        if is_claude_remote(s)
                            && matches!(status, McpStatus::NeedsAuth)
                            && style::secondary_button(ui, RichText::new("Autenticar").size(12.0))
                                .on_hover_text("Roda `claude mcp login`")
                                .clicked()
                        {
                            action = Some(RowAction::Login(s.name.clone()));
                        }

                        // De trás para a frente: o layout aqui é da direita para a esquerda.
                        for p in Provider::ALL.into_iter().rev() {
                            let lit = has.contains(&p);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            if lit {
                                widgets::paint_logo(ui, p, rect);
                            } else {
                                ui.scope(|ui| {
                                    ui.set_opacity(0.25);
                                    widgets::paint_logo(ui, p, rect);
                                });
                            }
                            resp.on_hover_text(if lit {
                                format!("Cadastrado no {}", p.label())
                            } else {
                                format!("Não está no {}", p.label())
                            });
                        }
                    });
                });
                // Segredos mascarados também no hover.
                let summary = mcp::mask_command(&s.transport.summary());
                let key = test_key(s);
                let running = matches!(self.mcp.tests.get(&key), Some(TestState::Running { .. }));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if running {
                            if style::ghost_button_small(ui, "Cancelar").clicked() {
                                action = Some(RowAction::CancelTest(key.clone()));
                            }
                        } else if can_test(s)
                            && style::ghost_button_small(ui, "Conectar")
                                .on_hover_text(
                                    "Inicia o servidor com esta configuração e mostra se responde",
                                )
                                .clicked()
                        {
                            action = Some(RowAction::Test(s.clone()));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(command_preview(&summary, COMMAND_PREVIEW_CHARS))
                                        .monospace()
                                        .size(11.5)
                                        .color(style::TEXT_MUTED),
                                )
                                .truncate(),
                            )
                            .on_hover_text(summary);
                        });
                    });
                });
                if let Some(state) = self.mcp.tests.get(&key) {
                    test_result_ui(ui, state);
                    // No Claude com o status "precisa autenticar", o botão já está na linha de cima.
                    let claude = is_claude_remote(s) && !matches!(status, McpStatus::NeedsAuth);
                    let codex = s.provider == Provider::Codex
                        && matches!(s.transport, McpTransport::Http { .. });
                    if matches!(state, TestState::Done(ProbeResult::NeedsLogin))
                        && (claude || codex)
                    {
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            let (hint, next) = if codex {
                                (
                                    "Roda `codex mcp login` e abre o navegador",
                                    RowAction::LoginCodex(s.name.clone()),
                                )
                            } else {
                                ("Roda `claude mcp login`", RowAction::Login(s.name.clone()))
                            };
                            if style::secondary_button(ui, RichText::new("Autenticar").size(12.0))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                action = Some(next);
                            }
                        });
                    }
                }
            });
        action
    }
}

/// O que um clique numa linha de servidor pede.
enum RowAction {
    Edit(McpServer),
    Copy(McpServer, Vec<Provider>),
    ToggleAgy(String, bool),
    Remove(Provider, McpScope, String),
    Login(String),
    LoginCodex(String),
    Logout(String),
    Test(McpServer),
    CancelTest(TestKey),
}

fn test_result_ui(ui: &mut egui::Ui, state: &TestState) {
    let line = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap());
        });
    };
    match state {
        TestState::Running { since, .. } => {
            line(
                ui,
                format!("Conectando… {} s", since.elapsed().as_secs()),
                style::TEXT_MUTED,
            );
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        TestState::Done(ProbeResult::Connected { tools }) => {
            let text = match tools {
                Some(1) => "Conectado · 1 ferramenta".into(),
                Some(n) => format!("Conectado · {n} ferramentas"),
                None => "Conectado".into(),
            };
            line(ui, text, style::GREEN);
        }
        TestState::Done(ProbeResult::NeedsLogin) => {
            line(
                ui,
                "Pede login ou a chave não foi aceita. O Prumo não usa o login do provider: se \
                 você já entrou por lá, ele continua valendo."
                    .into(),
                style::AMBER,
            );
        }
        TestState::Done(ProbeResult::NotTested(reason)) => {
            line(ui, format!("Não testado: {reason}."), style::AMBER);
        }
        TestState::Done(ProbeResult::Failed(failure)) => {
            line(ui, mcp_probe::describe(failure), style::RED);
            if !failure.output.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(failure.output.join("\n"))
                                .monospace()
                                .size(11.0)
                                .color(style::TEXT_MUTED),
                        )
                        .wrap(),
                    );
                });
            }
        }
        TestState::Done(ProbeResult::Cancelled) => {}
    }
}

/// Servidor remoto (HTTP/SSE) do Claude: os que têm login OAuth pelo `claude mcp login`.
fn is_claude_remote(s: &McpServer) -> bool {
    s.provider == Provider::Claude
        && matches!(
            s.transport,
            McpTransport::Http { .. } | McpTransport::Sse { .. }
        )
}

fn copy_hint(s: &McpServer, target: Provider) -> String {
    let mut hint = format!("Cadastra uma cópia deste servidor no {}", target.label());
    if target == Provider::Codex && matches!(s.transport, McpTransport::Http { .. }) {
        hint.push_str(". Pode abrir o navegador para o login");
    }
    hint
}

/// Espaço da linha guardado para etiquetas, botões e logos, à direita do nome.
const NAME_RESERVED: f32 = 440.0;

/// Tamanho máximo do comando mostrado na linha.
const COMMAND_PREVIEW_CHARS: usize = 72;

/// Comando ou URL cortado em `max` caracteres, com reticências.
pub fn command_preview(summary: &str, max: usize) -> String {
    let line = summary.lines().next().unwrap_or_default();
    if line.chars().count() <= max && line.len() == summary.trim_end().len() {
        return line.to_string();
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

impl PrumoApp {
    fn mcp_editor_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        let busy = self.mcp.busy.is_some();
        let mut cancel = false;
        let mut submit: Option<EditorSubmit> = None;

        if let Some(ed) = &mut self.mcp.editor {
            let title = if ed.editing.is_some() {
                "Editar servidor MCP"
            } else {
                "Novo servidor MCP"
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(13.5)
                        .strong()
                        .color(style::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                for (tab, label) in [
                    (EditorTab::Form, "Formulário"),
                    (EditorTab::PasteJson, "Colar JSON"),
                ] {
                    let active = ed.tab == tab;
                    if ui
                        .selectable_label(active, RichText::new(label).size(12.0))
                        .clicked()
                    {
                        ed.tab = tab;
                        ed.error = None;
                    }
                }
            });

            ui.add_space(8.0);

            if let Some(err) = &ed.error {
                ui.label(RichText::new(err).size(12.0).color(style::RED));
                ui.add_space(4.0);
            }

            // Seleção de provider e escopo (comum às duas abas).
            egui::Grid::new("mcp_editor_target")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Provider");
                    ui.horizontal(|ui| {
                        for t in Provider::ALL
                            .into_iter()
                            .map(EditorTarget::One)
                            .chain([EditorTarget::All])
                        {
                            let enabled_opt = ed.editing.is_none() || ed.target == t;
                            ui.add_enabled_ui(enabled_opt, |ui| {
                                if ui.selectable_label(ed.target == t, t.label()).clicked() {
                                    ed.target = t;
                                }
                            });
                        }
                    });
                    ui.end_row();

                    if ed.target.includes(Provider::Claude) {
                        ui.label("Escopo (Claude)");
                        egui::ComboBox::from_id_salt("mcp_scope_combo")
                            .selected_text(ed.scope.label())
                            .show_ui(ui, |ui| {
                                for sc in [McpScope::User, McpScope::Local, McpScope::Project] {
                                    if ui.selectable_label(ed.scope == sc, sc.label()).clicked() {
                                        ed.scope = sc;
                                    }
                                }
                            });
                        ui.end_row();
                    }
                });

            ui.add_space(8.0);

            match ed.tab {
                EditorTab::Form => {
                    egui::Grid::new("mcp_editor_form")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Nome");
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.name)
                                    .hint_text("ex.: supabase")
                                    .desired_width(420.0),
                            );
                            ui.end_row();

                            ui.label("Transporte");
                            egui::ComboBox::from_id_salt("mcp_transport_combo")
                                .selected_text(ed.transport_kind.label())
                                .show_ui(ui, |ui| {
                                    for tk in [
                                        TransportKind::Stdio,
                                        TransportKind::Http,
                                        TransportKind::Sse,
                                    ] {
                                        if ui
                                            .selectable_label(ed.transport_kind == tk, tk.label())
                                            .clicked()
                                        {
                                            ed.transport_kind = tk;
                                        }
                                    }
                                });
                            ui.end_row();

                            match ed.transport_kind {
                                TransportKind::Stdio => {
                                    ui.label("Comando");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.command)
                                            .hint_text("ex.: npx.cmd")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();

                                    ui.label("Argumentos");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.args_text)
                                            .hint_text("ex.: -y @supabase/mcp-server-supabase")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                                TransportKind::Http | TransportKind::Sse => {
                                    ui.label("URL");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.url)
                                            .hint_text("https://mcp.exemplo.com/mcp")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                            }
                        });

                    for warning in editor_warnings(ed) {
                        ui.add_space(4.0);
                        ui.label(RichText::new(warning).size(11.5).color(style::AMBER));
                    }

                    ui.add_space(8.0);
                    let pairs_label = if ed.transport_kind == TransportKind::Stdio {
                        "Variáveis de ambiente (env)"
                    } else {
                        "Cabeçalhos HTTP (headers)"
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(pairs_label)
                                .size(12.0)
                                .color(style::TEXT_SECONDARY),
                        );
                        if style::ghost_button(
                            ui,
                            RichText::new("+ Adicionar")
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        {
                            ed.pairs.push((String::new(), String::new()));
                        }
                    });

                    let mut remove_idx: Option<usize> = None;
                    for (idx, (k, v)) in ed.pairs.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(k)
                                    .hint_text("CHAVE")
                                    .desired_width(180.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(v)
                                    .hint_text("valor")
                                    .password(mcp::is_sensitive_key(k))
                                    .desired_width(340.0),
                            );
                            if style::ghost_button(
                                ui,
                                RichText::new("x").size(12.0).color(style::TEXT_MUTED),
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    }
                    if let Some(i) = remove_idx {
                        ed.pairs.remove(i);
                    }
                }
                EditorTab::PasteJson => {
                    ui.label(
                        RichText::new(
                            "Cole um JSON no formato `{\"mcpServers\": { \"nome\": { ... } }}` ou um objeto de servidor.",
                        )
                        .size(12.0)
                        .color(style::TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut ed.json_input)
                            .code_editor()
                            .desired_rows(9)
                            .desired_width(ui.available_width())
                            .hint_text("{\n  \"mcpServers\": {\n    \"meu-mcp\": {\n      \"command\": \"npx.cmd\",\n      \"args\": [\"-y\", \"...\"]\n    }\n  }\n}"),
                    );
                }
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_label = if ed.tab == EditorTab::PasteJson {
                        "Importar e salvar"
                    } else {
                        "Salvar"
                    };
                    if style::primary_button(ui, save_label, !busy).clicked() {
                        match ed.tab {
                            EditorTab::Form => {
                                let name = ed.name.trim().to_string();
                                if name.is_empty() || name.chars().any(char::is_whitespace) {
                                    ed.error = Some(
                                        "Informe um nome válido (sem espaços) para o servidor."
                                            .into(),
                                    );
                                } else {
                                    match ed.build_transport() {
                                        Ok(transport) => {
                                            submit = Some((
                                                vec![(name, transport)],
                                                ed.target.providers(),
                                                ed.scope,
                                                ed.editing.clone(),
                                            ));
                                        }
                                        Err(e) => ed.error = Some(e),
                                    }
                                }
                            }
                            EditorTab::PasteJson => match mcp::parse_import_json(&ed.json_input) {
                                Ok(parsed) => {
                                    let mut resolved = Vec::new();
                                    let mut missing_name = false;
                                    for (opt_name, transport) in parsed {
                                        let name = opt_name.unwrap_or_else(|| ed.name.trim().into());
                                        if name.is_empty() {
                                            missing_name = true;
                                            break;
                                        }
                                        resolved.push((name, transport));
                                    }
                                    if missing_name {
                                        ed.error = Some(
                                            "O JSON não traz o nome do servidor — preencha na aba Formulário ou use `{\"mcpServers\": {\"nome\": {...}}}`."
                                                .into(),
                                        );
                                    } else {
                                        submit = Some((
                                            resolved,
                                            ed.target.providers(),
                                            ed.scope,
                                            ed.editing.clone(),
                                        ));
                                    }
                                }
                                Err(e) => ed.error = Some(e.to_string()),
                            },
                        }
                    }
                    if style::ghost_button(
                        ui,
                        RichText::new("Cancelar").color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        }

        if cancel {
            self.mcp.editor = None;
        } else if let Some((entries, targets, scope, orig)) = submit {
            self.mcp
                .spawn_save(entries, targets, scope, orig, cwd.to_path_buf(), ctx);
        }
    }
}

/// O que o destino escolhido não vai aceitar ou vai perder.
fn editor_warnings(ed: &McpEditorState) -> Vec<&'static str> {
    let mut out = Vec::new();
    let codex = ed.target.includes(Provider::Codex);
    if ed.transport_kind == TransportKind::Sse {
        if ed.target.includes(Provider::Antigravity) {
            out.push("Aviso: o Antigravity aceita apenas `stdio` e `http` (não `sse`).");
        }
        if codex {
            out.push("Aviso: o Codex não aceita `sse`.");
        }
    }
    if codex && ed.transport_kind == TransportKind::Http {
        out.push("Aviso: o Codex não aceita headers e pode abrir o navegador para o login.");
    }
    if matches!(ed.editing, Some((Provider::Codex, _, _))) {
        out.push(
            "Salvar regrava o servidor no Codex: prazos, filtros definidos à mão e comentários dos MCPs no config.toml se perdem.",
        );
    }
    out
}

/// Altura da lista de servidores: o espaço que sobra na página, nunca menos que 200.
pub fn mcp_list_height(available: f32) -> f32 {
    available.max(200.0)
}

#[cfg(test)]
mod tests {
    use super::{command_preview, mcp_list_height, split_args};

    #[test]
    fn comando_mostrado_nunca_passa_do_limite() {
        let longo = format!("npx -y servidor --api-key {}", "x".repeat(200));
        let curto = command_preview(&longo, 72);
        assert_eq!(curto.chars().count(), 72);
        assert!(curto.ends_with('…'));
        assert_eq!(command_preview("npx -y srv", 72), "npx -y srv");
        // Várias linhas: só a primeira, com reticências.
        assert_eq!(command_preview("a\nb", 72), "a…");
    }

    #[test]
    fn altura_da_lista_nao_depende_do_filtro() {
        // A página tem tamanho fixo; a altura vem só do espaço dela, nunca do número de itens.
        assert_eq!(mcp_list_height(420.0), 420.0);
        assert_eq!(mcp_list_height(50.0), 200.0);
    }

    #[test]
    fn divide_argumentos_com_aspas() {
        assert_eq!(
            split_args(r#"-y @pkg/mcp --path "C:\Meus Projetos\app""#),
            vec!["-y", "@pkg/mcp", "--path", r"C:\Meus Projetos\app"]
        );
    }

    #[test]
    fn botao_conectar_so_onde_o_teste_faz_sentido_e_nao_executa_nos_testes() {
        use super::{McpTaskResult, McpUiState, TestState, can_test, test_key};
        use crate::model::Provider;
        use crate::sources::mcp::{McpScope, McpServer, McpStatus, McpTransport};
        use crate::sources::mcp_probe::ProbeResult;
        use eframe::egui;
        let server = |provider, scope, enabled, transport| McpServer {
            name: "s".into(),
            provider,
            scope,
            transport,
            enabled,
            status: McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        };
        let stdio = McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["pacote".into()],
            env: Default::default(),
        };
        let sse = McpTransport::Sse {
            url: "https://example.com/sse".into(),
            headers: Default::default(),
        };
        let claude = server(Provider::Claude, McpScope::User, true, stdio.clone());
        let codex = server(Provider::Codex, McpScope::User, false, stdio.clone());
        assert!(can_test(&claude) && can_test(&codex));
        assert!(!can_test(&server(
            Provider::Claude,
            McpScope::User,
            true,
            sse
        )));
        assert!(!can_test(&server(
            Provider::Claude,
            McpScope::Project,
            false,
            stdio
        )));
        assert_eq!(test_key(&claude), test_key(&codex));

        let mut state = McpUiState::default();
        let ctx = egui::Context::default();
        state.spawn_test(claude.clone(), std::env::temp_dir(), &ctx);
        let key = test_key(&claude);
        assert!(matches!(
            state.tests.get(&key),
            Some(TestState::Running { .. })
        ));
        assert!(state.busy.is_none());
        state.cancel_test(&key);
        let _ = state.tx.send(McpTaskResult::Tested {
            key: key.clone(),
            result: ProbeResult::Cancelled,
        });
        state.poll(&ctx);
        assert!(state.tests.is_empty());
    }
}
