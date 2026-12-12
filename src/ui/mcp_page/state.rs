//! Estado assíncrono e operações em background da página de MCPs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::SourceError;
use crate::sources::mcp::{self, McpScope, McpServer, McpStatus, McpTransport};
use crate::sources::mcp_apply;
use crate::sources::mcp_probe::{self, ProbeResult};
use crate::sources::mcp_sync::fingerprint;
use crate::ui::mcp_sync_card::{self, SyncOp, SyncUi, SyncView};

use super::editor::McpEditorState;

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

pub(super) fn test_key(server: &McpServer) -> TestKey {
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
pub(super) fn can_test(server: &McpServer) -> bool {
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
    /// Idioma da interface, atualizado ao abrir a página.
    pub language: Language,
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
            language: Language::PtBr,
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
            self.busy = Some(
                self.language
                    .t("Sincronizando os MCPs...", "Syncing MCPs...")
                    .into(),
            );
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
                        && let Some(message) = mcp_sync_card::feedback_for(&view, self.language)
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
                    if let Some(message) = mcp_sync_card::feedback_for(&view, self.language) {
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
                            self.feedback =
                                Some((i18n::health_checked(self.language, count), false));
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
        let lang = self.language;
        self.busy = Some(if opens_browser {
            lang.t(
                "Salvando... o Codex pode abrir o navegador para o login.",
                "Saving... Codex may open the browser to sign in.",
            )
            .into()
        } else {
            lang.t("Salvando servidor MCP...", "Saving MCP server...")
                .into()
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
                    lang,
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
        let lang = self.language;
        self.busy = Some(i18n::removing_server(lang, &name));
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
                    ok_message: i18n::server_removed(lang, &name),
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
        let lang = self.language;
        self.busy = Some(i18n::agy_toggling(lang, &name, enabled));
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
                    ok_message: i18n::agy_toggled(lang, &name, enabled),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_check_health(&mut self, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(
            self.language
                .t(
                    "Verificando conexões no Claude...",
                    "Checking connections in Claude...",
                )
                .into(),
        );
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
        let lang = self.language;
        self.busy = Some(i18n::waiting_claude_auth(lang, &name));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-login".into())
            .spawn(move || {
                let res = mcp::claude_login(&name, &cwd).map(|_| ());
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: i18n::claude_auth_done(lang, &name),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    /// Abre o navegador do Codex e espera o login terminar.
    pub fn spawn_codex_login(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        let lang = self.language;
        self.busy = Some(i18n::waiting_codex_login(lang, &name));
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
                    ok_message: i18n::codex_login_done(lang, &name),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_claude_logout(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        let lang = self.language;
        self.busy = Some(i18n::disconnecting(lang, &name));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-logout".into())
            .spawn(move || {
                let res = mcp::claude_logout(&name, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: i18n::credentials_removed(lang, &name),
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
    lang: Language,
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

#[cfg(test)]
mod tests {
    use super::{McpTaskResult, McpUiState, TestState, can_test, test_key};
    use crate::model::Provider;
    use crate::sources::mcp::{McpScope, McpServer, McpStatus, McpTransport};
    use crate::sources::mcp_probe::ProbeResult;
    use eframe::egui;

    #[test]
    fn botao_conectar_so_onde_o_teste_faz_sentido_e_nao_executa_nos_testes() {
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
