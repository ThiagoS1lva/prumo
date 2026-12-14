//! Estado assíncrono e operações em background da página de MCPs.

use std::collections::HashMap;
use std::path::PathBuf;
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
use super::save::{Binaries, SaveJob, remove_from};

/// Resultado de uma operação MCP executada em background (`std::thread`).
pub enum McpTaskResult {
    Discovered {
        cwd: Option<PathBuf>,
        servers: Vec<McpServer>,
    },
    ClaudeConnected(String),
    HealthChecked(Result<Vec<(String, McpStatus)>, SourceError>),
    /// `GET /api/mcp` do OpenCode, por nome.
    OpencodeStatus(Vec<(String, McpStatus)>),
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
    /// Executável do OpenCode achado pelo app; sem ele, os MCPs do OpenCode ficam de fora.
    pub opencode_binary: Option<PathBuf>,
    /// Status do serviço local do OpenCode, por nome.
    pub opencode_status: HashMap<String, McpStatus>,
    /// Idioma da interface, atualizado ao abrir a página.
    pub language: Language,
    pub busy: Option<String>,
    pub feedback: Option<(String, bool)>,
    pub confirm_remove: Option<(Provider, McpScope, String)>,
    pub editor: Option<McpEditorState>,
    /// Status obtidos pelo último "Verificar conexões" (`claude mcp list`), indexados por nome.
    pub connected: Vec<String>,
    pub health_overrides: HashMap<String, McpStatus>,
    pub sync: SyncUi,
    /// Testes do botão "Conectar", só na memória. Não bloqueiam a página.
    pub tests: HashMap<TestKey, TestState>,
    /// Mudança vista pelo observador, ainda não aplicada à página.
    external: Option<Option<Box<SyncView>>>,
    pub(super) tx: Sender<McpTaskResult>,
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
            opencode_binary: None,
            opencode_status: HashMap::new(),
            language: Language::PtBr,
            busy: None,
            feedback: None,
            confirm_remove: None,
            editor: None,
            connected: Vec::new(),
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
        let opencode_binary = self.opencode_binary.clone();
        std::thread::Builder::new()
            .name("mcp-sync".into())
            .spawn(move || {
                let view = mcp_sync_card::run_sync(&op, codex_binary, opencode_binary);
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
        let opencode = self.opencode_binary.is_some();
        std::thread::Builder::new()
            .name("mcp-discover".into())
            .spawn(move || {
                let mut servers = mcp::discover_all_local(cwd.as_deref());
                servers.retain(|s| opencode || s.provider != Provider::Opencode);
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
                    self.spawn_opencode_status(ctx);
                }
                McpTaskResult::OpencodeStatus(list) => {
                    self.opencode_status = list.into_iter().collect();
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
                McpTaskResult::ClaudeConnected(name) => {
                    self.connected.push(name.clone());
                    self.health_overrides.insert(name, McpStatus::Connected);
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
        if server.provider == Provider::Opencode
            && server.enabled
            && let Some(st) = self.opencode_status.get(&server.name)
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
        let bins = self.binaries();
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
                    bins,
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
        let Some(server) = self
            .servers
            .iter()
            .find(|s| s.provider == provider && s.scope == scope && s.name == name)
            .cloned()
        else {
            return;
        };
        let bins = self.binaries();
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
                let res = remove_from(&server, &bins, &cwd, lang);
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

    pub(super) fn binaries(&self) -> Binaries {
        Binaries {
            codex: self.codex_binary.clone(),
            opencode: self.opencode_binary.clone(),
        }
    }

    /// Providers que a página mostra: o OpenCode só com o executável.
    pub fn providers(&self) -> &'static [Provider] {
        Provider::chat_providers(self.opencode_binary.is_some())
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
        crate::app::mcp_login::claude(ctx, name.clone(), cwd.clone(), lang, move |result| {
            if result.is_ok() {
                let _ = tx.send(McpTaskResult::ClaudeConnected(name.clone()));
            }
            let _ = tx.send(McpTaskResult::Mutated {
                ok_message: i18n::claude_auth_done(lang, &name),
                result,
                refresh_cwd: Some(cwd),
            });
        });
    }

    /// Abre o navegador do Codex e espera o login terminar.
    pub fn spawn_codex_login(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        let lang = self.language;
        self.busy = Some(i18n::waiting_codex_login(lang, &name));
        self.feedback = None;
        let tx = self.tx.clone();
        let refresh_cwd = Some(cwd.clone());
        let binary = self.codex_binary.clone();
        let ok_message = i18n::codex_login_done(lang, &name);
        crate::app::cli_login::request(
            ctx,
            name.clone(),
            false,
            false,
            lang,
            move || {
                let failed = || SourceError::new(crate::i18n::login::unavailable(lang));
                let cli = mcp::CodexCli::discover(binary.as_deref()).map_err(|_| failed())?;
                let cmd = cli.login_command(&name, &cwd).map_err(|_| failed())?;
                Ok((
                    cmd,
                    Box::new(move || {
                        cli.connected(&name, &cwd).then_some(()).ok_or_else(|| {
                            SourceError::new(crate::i18n::login::not_connected(lang))
                        })
                    }),
                ))
            },
            move |result| {
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                });
            },
        );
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

    #[test]
    fn opencode_so_com_executavel_e_status_ao_vivo_so_para_os_ativos() {
        let mut state = McpUiState::default();
        assert!(!state.providers().contains(&Provider::Opencode));
        state.opencode_binary = Some("opencode.exe".into());
        assert!(state.providers().contains(&Provider::Opencode));
        let server = |enabled| McpServer {
            name: "srv".into(),
            provider: Provider::Opencode,
            scope: McpScope::User,
            transport: McpTransport::Http {
                url: "https://srv.invalid".into(),
                headers: Default::default(),
            },
            enabled,
            status: if enabled {
                McpStatus::Enabled
            } else {
                McpStatus::Disabled
            },
            tools: Vec::new(),
            non_portable: Vec::new(),
        };
        let ctx = egui::Context::default();
        state
            .tx
            .send(McpTaskResult::OpencodeStatus(vec![(
                "srv".into(),
                McpStatus::NeedsAuth,
            )]))
            .unwrap();
        state.poll(&ctx);
        assert_eq!(state.effective_status(&server(true)), &McpStatus::NeedsAuth);
        assert_eq!(state.effective_status(&server(false)), &McpStatus::Disabled);
    }
}
