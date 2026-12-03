//! Adaptador de chat do Antigravity (`agy acp`, JSON-RPC 2.0 por stdio).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use serde_json::{Value, json};

use super::acp_protocol::{
    self, ConfigOption, Message, PermissionRequest, ToolCall, Update, from_acp_mode,
    normalize_path, parse_config_options, to_acp_mode,
};
use super::attachment::Attachment;
use super::backend::{
    Answer, Approval, BackendEvent, ChatBackend, SelectOption, SessionConfig, SlashCommand,
};
use super::process::StdinWriter;
use crate::model::Provider;
use crate::sources::agy_sessions;
use crate::sources::claude_transcript::{self, DiffLine, Item, Tool, ToolResult};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Modelos-base padrão conhecidos do `agy`, substituídos pela lista viva após `session/new` ou
/// `session/load`.
pub const DEFAULT_AGY_MODELS: [(&str, &str); 8] = [
    ("gemini-4-neon", "Gemini 4 Neon"),
    ("gemini-4-carbon", "Gemini 4 Carbon"),
    ("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
    ("gemini-pro-orchestrator", "Orchestrator (Carbon)"),
    ("gemini-pro-orchestrator-argon", "Orchestrator (Argon)"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
];

/// Níveis de raciocínio (`thought_level`) padrão do `agy`.
pub const DEFAULT_AGY_EFFORTS: [(&str, &str); 4] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra"),
];

enum AcpIncoming {
    Message(Box<Message>),
    Exited(String),
}

struct AcpProcess {
    child: Child,
    stdin: StdinWriter,
    rx: Receiver<AcpIncoming>,
    next_id: u64,
}

impl AcpProcess {
    fn spawn(cwd: &Path, skip_permissions: bool, ctx: &egui::Context) -> anyhow::Result<Self> {
        let mut cmd = Command::new("agy");
        cmd.arg("acp");
        if skip_permissions {
            cmd.arg("--dangerously-skip-permissions");
        }
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                anyhow::anyhow!("`agy` não encontrado no PATH")
            } else {
                anyhow::Error::new(e).context("abrir o agy acp")
            }
        })?;
        let stdin = child.stdin.take().context("stdin do agy")?;
        let stdout = child.stdout.take().context("stdout do agy")?;
        let stderr = child.stderr.take().context("stderr do agy")?;

        let tail = Arc::new(Mutex::new(String::new()));
        {
            let tail = tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let mut t = tail.lock().unwrap();
                    t.push_str(&line);
                    t.push('\n');
                    if t.len() > 4000 {
                        let cut = t.len() - 4000;
                        let cut = (cut..t.len()).find(|&i| t.is_char_boundary(i)).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
            });
        }

        let (tx, rx) = unbounded();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("agy-acp".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(msg) = acp_protocol::parse(&line) {
                        if tx.send(AcpIncoming::Message(Box::new(msg))).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
                let tail = tail.lock().unwrap().trim().to_string();
                let _ = tx.send(AcpIncoming::Exited(tail));
                ctx.request_repaint();
            })?;

        Ok(Self {
            child,
            stdin: StdinWriter::spawn(stdin, "agy")?,
            rx,
            next_id: 0,
        })
    }

    fn send_raw(&mut self, line: &str) -> std::io::Result<()> {
        self.stdin.send(line.to_string())
    }

    /// Pedido com `params` montado na thread de escrita (prompt com imagens).
    fn request_with(
        &mut self,
        method: &'static str,
        params: impl FnOnce() -> Value + Send + 'static,
    ) -> std::io::Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.stdin
            .send_with(move || acp_protocol::request(id, method, params()))?;
        Ok(id)
    }

    fn request(&mut self, method: &str, params: Value) -> std::io::Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send_raw(&acp_protocol::request(id, method, params))?;
        Ok(id)
    }

    fn notify(&mut self, method: &str, params: Value) -> std::io::Result<()> {
        self.send_raw(&acp_protocol::notify(method, params))
    }

    fn kill(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &self.child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if cmd.status().is_err() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Initializing { init_id: u64 },
    Opening { req_id: u64, is_load: bool },
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkKind {
    User,
    Thought,
    Agent,
}

struct PendingApproval {
    rpc_id: Value,
    allow_once: Option<String>,
    allow_always: Option<String>,
    reject_once: Option<String>,
}

pub struct AcpBackend {
    cwd: PathBuf,
    session_id: String,
    is_new: bool,
    model: Option<String>,
    effort: Option<String>,
    mode: String,
    skip_permissions: bool,
    /// Entrar ou sair do Acesso total (`bypassPermissions`) exige reabrir o processo.
    restart_pending: bool,
    process: Option<AcpProcess>,
    phase: Phase,
    /// Prompt aguardando o fim do handshake (`initialize` + `session/new` ou `session/load`).
    pending_prompt: Option<(String, Vec<Attachment>)>,
    /// `promptCapabilities.image` do `initialize`; `None` antes do handshake.
    image_support: Option<bool>,
    /// ID da requisição `session/prompt` em andamento.
    prompt_id: Option<u64>,
    items: Vec<Item>,
    tools: HashMap<String, usize>,
    /// Quando cada ferramenta apareceu, para medir a duração até o resultado.
    tool_started: HashMap<String, std::time::Instant>,
    /// Acumulador do bloco de chunks atual (usuário, pensamento ou texto do agente).
    chunk_kind: Option<ChunkKind>,
    chunk_buf: String,
    /// Imagens do bloco de usuário em aberto (histórico do `session/load`).
    chunk_images: Vec<Attachment>,
    pending_approvals: HashMap<String, PendingApproval>,
    /// Lista dinâmica de modelos-base e níveis de raciocínio vinda de `configOptions`.
    models: Vec<(String, String)>,
    efforts: Vec<(String, String)>,
    /// Comandos `/` e skills enviados ao vivo em `available_commands_update`.
    commands: Vec<SlashCommand>,
    /// Servidores MCP do Antigravity (desabilitados globalmente) a injetar via ACP `mcpServers`.
    mcp_enabled: Vec<String>,
    /// Bancos `conversation_summaries.db` consultados para detectar alteração fora do Prumo.
    db_paths: Vec<PathBuf>,
    known_modified: Option<String>,
    last_check: Instant,
}

impl AcpBackend {
    pub fn new(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
    ) -> Self {
        Self::with_db_paths(
            id,
            cwd,
            is_new,
            model,
            effort,
            mode,
            agy_sessions::db_paths(),
        )
    }

    pub(crate) fn with_db_paths(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
        db_paths: Vec<PathBuf>,
    ) -> Self {
        Self {
            cwd,
            session_id: id,
            is_new,
            model,
            effort,
            skip_permissions: mode == "bypassPermissions",
            mode,
            restart_pending: false,
            process: None,
            phase: Phase::Idle,
            pending_prompt: None,
            image_support: None,
            prompt_id: None,
            items: Vec::new(),
            tools: HashMap::new(),
            tool_started: HashMap::new(),
            chunk_kind: None,
            chunk_buf: String::new(),
            chunk_images: Vec::new(),
            pending_approvals: HashMap::new(),
            models: DEFAULT_AGY_MODELS
                .iter()
                .map(|(v, l)| ((*v).into(), (*l).into()))
                .collect(),
            efforts: DEFAULT_AGY_EFFORTS
                .iter()
                .map(|(v, l)| ((*v).into(), (*l).into()))
                .collect(),
            commands: Vec::new(),
            mcp_enabled: Vec::new(),
            db_paths,
            known_modified: None,
            last_check: Instant::now(),
        }
    }

    fn spawn_and_init(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        let skip = self.mode == "bypassPermissions";
        let mut proc = AcpProcess::spawn(&self.cwd, skip, ctx)?;
        let init_id = proc
            .request("initialize", acp_protocol::initialize_params())
            .context("enviar initialize ao agy acp")?;
        self.skip_permissions = skip;
        self.process = Some(proc);
        self.phase = Phase::Initializing { init_id };
        Ok(())
    }

    /// Fecha o bloco de chunks em aberto e o grava em `self.items`.
    fn flush_chunk(&mut self, out: &mut Vec<BackendEvent>) {
        let Some(kind) = self.chunk_kind.take() else {
            return;
        };
        let text = std::mem::take(&mut self.chunk_buf);
        let images = std::mem::take(&mut self.chunk_images);
        let trimmed = text.trim();
        if !trimmed.is_empty() || !images.is_empty() {
            match kind {
                ChunkKind::User => self.items.push(Item::User {
                    text: trimmed.to_string(),
                    images,
                }),
                ChunkKind::Thought => self.items.push(Item::Thinking {
                    text: trimmed.to_string(),
                }),
                ChunkKind::Agent => self.items.push(Item::Assistant {
                    text: trimmed.to_string(),
                }),
            }
        }
        if kind == ChunkKind::Agent && self.phase == Phase::Ready {
            out.push(BackendEvent::StreamingClear);
        }
    }

    fn push_chunk(&mut self, kind: ChunkKind, text: &str, out: &mut Vec<BackendEvent>) {
        let is_live_agent = kind == ChunkKind::Agent && self.phase == Phase::Ready;
        if self.chunk_kind != Some(kind) {
            self.flush_chunk(out);
            self.chunk_kind = Some(kind);
            if is_live_agent {
                out.push(BackendEvent::StreamingReset);
            }
        }
        self.chunk_buf.push_str(text);
        if is_live_agent {
            out.push(BackendEvent::StreamingDelta(text.to_string()));
        }
    }

    fn apply_config_options(&mut self, options: Vec<ConfigOption>, out: &mut Vec<BackendEvent>) {
        for opt in options {
            match opt.id.as_str() {
                "model" => {
                    if !opt.options.is_empty() {
                        self.models = opt.options;
                    }
                    if !opt.current_value.is_empty() {
                        out.push(BackendEvent::ActiveModel(opt.current_value));
                    }
                }
                "thought_level" => {
                    if !opt.options.is_empty() {
                        self.efforts = opt.options;
                    }
                }
                "mode" if !self.skip_permissions && !opt.current_value.is_empty() => {
                    let mapped = from_acp_mode(&opt.current_value).to_string();
                    self.mode = mapped.clone();
                    out.push(BackendEvent::ModeChanged(mapped));
                }
                _ => {}
            }
        }
    }

    /// Reaplica modelo, esforço e modo após `session/new` ou `session/load` (que reseta os três).
    fn reapply_settings(&mut self) {
        let Some(p) = &mut self.process else {
            return;
        };
        if let Some(model) = &self.model {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "model",
                    "value": model,
                }),
            );
        }
        if let Some(effort) = &self.effort {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "thought_level",
                    "value": effort,
                }),
            );
        }
        if !self.skip_permissions {
            let acp_mode = to_acp_mode(&self.mode);
            let _ = p.request(
                "session/set_mode",
                json!({
                    "sessionId": self.session_id,
                    "modeId": acp_mode,
                }),
            );
        }
    }

    fn send_prompt_now(&mut self, text: &str, images: &[Attachment]) -> std::io::Result<()> {
        let Some(p) = &mut self.process else {
            return Ok(());
        };
        let id = if images.is_empty() {
            p.request(
                "session/prompt",
                acp_protocol::prompt_params(&self.session_id, text, &[]),
            )?
        } else {
            // Base64 de megabytes: montado na thread de escrita, não na da UI.
            let session = self.session_id.clone();
            let text = text.to_string();
            let images = images.to_vec();
            p.request_with("session/prompt", move || {
                acp_protocol::prompt_params(&session, &text, &images)
            })?
        };
        self.prompt_id = Some(id);
        Ok(())
    }

    fn upsert_tool(&mut self, tc: ToolCall, is_update: bool) {
        let summary = summarize_tool(&tc, &self.cwd);
        let input = format_tool_args(&tc.args);
        let diff = tool_diff(&tc);
        let result = tool_result(&tc);

        if let Some(&idx) = self.tools.get(&tc.id)
            && let Some(Item::Tool(existing)) = self.items.get_mut(idx)
        {
            if !summary.is_empty() {
                existing.summary = summary;
            }
            if diff.is_some() {
                existing.diff = diff;
            }
            if !input.is_empty() && existing.input.is_empty() {
                existing.input = input;
            }
            if result.is_some() {
                if existing.result.is_none() {
                    existing.duration = self.tool_started.remove(&tc.id).map(|s| s.elapsed());
                }
                existing.result = result;
            }
            return;
        }

        if is_update && tc.name.is_empty() && tc.title.is_empty() {
            return;
        }

        let idx = self.items.len();
        self.tools.insert(tc.id.clone(), idx);
        if result.is_none() {
            self.tool_started
                .insert(tc.id.clone(), std::time::Instant::now());
        }
        self.items.push(Item::Tool(Box::new(Tool {
            id: tc.id,
            name: tc.name,
            summary,
            input,
            diff,
            result,
            duration: None,
        })));
    }

    fn handle_message(&mut self, msg: Message, out: &mut Vec<BackendEvent>) {
        match msg {
            Message::UnsupportedRequest { id, method } => {
                if let Some(p) = &mut self.process {
                    let _ = p.send_raw(&acp_protocol::method_not_found(&id, &method));
                }
            }
            Message::PermissionRequest(req) => self.handle_permission(req, out),
            Message::Update(upd) => self.handle_update(upd, out),
            Message::Response { id, result, error } => self.handle_response(id, result, error, out),
        }
    }

    fn handle_permission(&mut self, req: PermissionRequest, out: &mut Vec<BackendEvent>) {
        let allow_once = find_option(&req, "allow_once", "allow");
        let allow_always = find_option(&req, "allow_always", "");
        let reject_once = find_option(&req, "reject_once", "reject");
        let can_allow_always = allow_always.is_some();

        let id = req.tool_call.id.clone();
        let summary = summarize_tool(&req.tool_call, &self.cwd);
        let detail = format_tool_args(&req.tool_call.args);
        let diff = tool_diff(&req.tool_call);

        self.pending_approvals.insert(
            id.clone(),
            PendingApproval {
                rpc_id: req.rpc_id,
                allow_once,
                allow_always,
                reject_once,
            },
        );
        out.push(BackendEvent::Approval(Approval {
            id,
            summary,
            detail,
            diff,
            reason: String::new(),
            can_allow_always,
            supports_reason: false,
        }));
    }

    fn handle_update(&mut self, upd: Update, out: &mut Vec<BackendEvent>) {
        match upd {
            Update::UserChunk(t) => self.push_chunk(ChunkKind::User, &t, out),
            Update::UserImage(img) => {
                self.push_chunk(ChunkKind::User, "", out);
                self.chunk_images.push(img);
            }
            Update::ThoughtChunk(t) => self.push_chunk(ChunkKind::Thought, &t, out),
            Update::AgentChunk(t) => self.push_chunk(ChunkKind::Agent, &t, out),
            Update::ToolCall(tc) => {
                self.flush_chunk(out);
                self.upsert_tool(tc, false);
            }
            Update::ToolUpdated(tc) => {
                self.flush_chunk(out);
                self.upsert_tool(tc, true);
            }
            Update::Usage { used, size } => out.push(BackendEvent::Context(used, size)),
            Update::Title(title) => out.push(BackendEvent::Title(title)),
            Update::Mode(mode) if !self.skip_permissions => {
                let mapped = from_acp_mode(&mode).to_string();
                self.mode = mapped.clone();
                out.push(BackendEvent::ModeChanged(mapped));
            }
            Update::Mode(_) => {}
            Update::ConfigOptions(opts) => self.apply_config_options(opts, out),
            Update::AvailableCommands(cmds) => {
                self.commands = cmds.clone();
                out.push(BackendEvent::Commands(cmds));
            }
        }
    }

    fn handle_response(
        &mut self,
        id: Value,
        result: Option<Value>,
        error: Option<acp_protocol::RpcError>,
        out: &mut Vec<BackendEvent>,
    ) {
        let req_num = id.as_u64();

        match self.phase {
            Phase::Initializing { init_id } if req_num == Some(init_id) => {
                if let Some(err) = error {
                    self.fail_handshake(format!("initialize falhou: {}", err.message), out);
                    return;
                }
                self.image_support = Some(
                    result
                        .as_ref()
                        .and_then(|r| r.pointer("/agentCapabilities/promptCapabilities/image"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                );
                let is_load = !self.is_new;
                let mcp_servers = if self.mcp_enabled.is_empty() {
                    Vec::new()
                } else {
                    let agy = crate::sources::mcp::discover_agy_local();
                    crate::sources::mcp::build_acp_mcp_servers(&agy, &self.mcp_enabled)
                };
                let (method, params) = if is_load {
                    self.items.clear();
                    self.tools.clear();
                    (
                        "session/load",
                        json!({
                            "sessionId": self.session_id,
                            "cwd": self.cwd.to_string_lossy(),
                            "mcpServers": mcp_servers,
                        }),
                    )
                } else {
                    (
                        "session/new",
                        json!({
                            "cwd": self.cwd.to_string_lossy(),
                            "mcpServers": mcp_servers,
                        }),
                    )
                };
                if let Some(p) = &mut self.process {
                    match p.request(method, params) {
                        Ok(req_id) => self.phase = Phase::Opening { req_id, is_load },
                        Err(e) => self.fail_handshake(format!("{method} falhou: {e}"), out),
                    }
                }
            }
            Phase::Opening { req_id, is_load } if req_num == Some(req_id) => {
                self.flush_chunk(out);
                if let Some(err) = error {
                    let msg = format!(
                        "{} falhou: {}",
                        if is_load {
                            "session/load"
                        } else {
                            "session/new"
                        },
                        err.message
                    );
                    if is_load {
                        out.push(BackendEvent::HistoryLoaded {
                            error: Some(msg.clone()),
                        });
                    }
                    self.fail_handshake(msg, out);
                    return;
                }
                if let Some(res) = &result {
                    if !is_load
                        && let Some(sid) = res.get("sessionId").and_then(Value::as_str)
                        && !sid.is_empty()
                    {
                        self.session_id = sid.to_string();
                        self.is_new = false;
                        out.push(BackendEvent::SessionId(sid.to_string()));
                    }
                    if let Some(opts) = res.get("configOptions") {
                        self.apply_config_options(parse_config_options(opts), out);
                    }
                }
                self.phase = Phase::Ready;
                self.reapply_settings();
                if is_load {
                    out.push(BackendEvent::HistoryLoaded { error: None });
                }
                if let Some((text, images)) = self.pending_prompt.take()
                    && let Err(e) = self.send_prompt_now(&text, &images)
                {
                    out.push(BackendEvent::TurnDone {
                        failed: true,
                        error: Some(format!("Não foi possível enviar a mensagem: {e}")),
                    });
                }
            }
            _ if req_num.is_some() && req_num == self.prompt_id => {
                self.prompt_id = None;
                self.pending_approvals.clear();
                self.flush_chunk(out);
                if let Some(err) = error {
                    out.push(BackendEvent::TurnDone {
                        failed: true,
                        error: Some(err.message),
                    });
                    return;
                }
                let stop = result
                    .as_ref()
                    .and_then(|r| r.get("stopReason"))
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn");
                if stop == "cancelled" {
                    self.items.push(Item::Notice {
                        text: "Interrompido pelo usuário".into(),
                        detail: None,
                    });
                }
                out.push(BackendEvent::TurnDone {
                    failed: false,
                    error: None,
                });
            }
            _ => {
                // Resposta de set_config_option traz configOptions atualizadas.
                if let Some(opts) = result.as_ref().and_then(|r| r.get("configOptions")) {
                    self.apply_config_options(parse_config_options(opts), out);
                }
            }
        }
    }

    fn fail_handshake(&mut self, message: String, out: &mut Vec<BackendEvent>) {
        let had_prompt = self.pending_prompt.take().is_some();
        self.shutdown();
        if had_prompt {
            out.push(BackendEvent::TurnDone {
                failed: true,
                error: Some(message),
            });
        }
    }
}

impl ChatBackend for AcpBackend {
    fn provider(&self) -> Provider {
        Provider::Antigravity
    }

    fn is_alive(&self) -> bool {
        self.process.is_some()
    }

    fn items(&self) -> &[Item] {
        &self.items
    }

    fn push_user_message(&mut self, text: String, images: Vec<Attachment>) {
        self.items.push(Item::User { text, images });
    }

    fn start_load(&mut self, cfg: &SessionConfig, ctx: &egui::Context) -> anyhow::Result<()> {
        self.session_id = cfg.session_id.clone();
        self.cwd = cfg.cwd.clone();
        self.is_new = false;
        self.model = cfg.model.clone();
        self.effort = cfg.effort.clone();
        self.mode = cfg.mode.clone();
        self.mcp_enabled = cfg.mcp_enabled.clone();
        if self.process.is_none() {
            self.spawn_and_init(ctx)?;
        }
        Ok(())
    }

    fn send_turn(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        self.cwd = cfg.cwd.clone();
        self.model = cfg.model.clone();
        self.effort = cfg.effort.clone();
        self.mode = cfg.mode.clone();
        self.mcp_enabled = cfg.mcp_enabled.clone();
        if self.restart_pending {
            self.shutdown();
            self.restart_pending = false;
        }
        if self.process.is_none() {
            self.pending_prompt = Some((text.to_string(), images.to_vec()));
            self.spawn_and_init(ctx)?;
            return Ok(());
        }
        match self.phase {
            Phase::Ready => self
                .send_prompt_now(text, images)
                .map_err(|e| anyhow::anyhow!("Não foi possível enviar a mensagem: {e}")),
            _ => {
                self.pending_prompt = Some((text.to_string(), images.to_vec()));
                Ok(())
            }
        }
    }

    fn interrupt(&mut self) {
        if let Some(p) = &mut self.process
            && self.phase == Phase::Ready
        {
            let _ = p.notify("session/cancel", json!({ "sessionId": self.session_id }));
        }
    }

    fn answer_approval(&mut self, approval_id: &str, answer: Answer, _reason: &str) {
        let Some(pending) = self.pending_approvals.remove(approval_id) else {
            return;
        };
        let option = match answer {
            Answer::Allow => pending.allow_once.or(pending.allow_always),
            Answer::AllowAlways => pending.allow_always.or(pending.allow_once),
            Answer::Deny => pending.reject_once,
        };
        let line = match option {
            Some(opt_id) => acp_protocol::permission_selected(&pending.rpc_id, &opt_id),
            None => acp_protocol::permission_cancelled(&pending.rpc_id),
        };
        if let Some(p) = &mut self.process {
            let _ = p.send_raw(&line);
        }
    }

    fn set_mode(&mut self, mode: &str, running: bool) {
        let want_skip = mode == "bypassPermissions";
        self.mode = mode.to_string();
        if want_skip != self.skip_permissions {
            // Entrar ou sair de Acesso total exige reabrir o processo com/sem flag.
            if self.process.is_some() {
                if running {
                    self.restart_pending = true;
                } else {
                    self.shutdown();
                }
            }
            return;
        }
        if !want_skip
            && self.phase == Phase::Ready
            && let Some(p) = &mut self.process
        {
            let _ = p.request(
                "session/set_mode",
                json!({
                    "sessionId": self.session_id,
                    "modeId": to_acp_mode(mode),
                }),
            );
        }
    }

    fn set_model_effort(&mut self, model: Option<&str>, effort: Option<&str>, _running: bool) {
        self.model = model.map(str::to_string);
        self.effort = effort.map(str::to_string);
        if self.phase != Phase::Ready {
            return;
        }
        let Some(p) = &mut self.process else {
            return;
        };
        if let Some(m) = &self.model {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "model",
                    "value": m,
                }),
            );
        }
        if let Some(e) = &self.effort {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "thought_level",
                    "value": e,
                }),
            );
        }
    }

    fn set_mcp_overrides(&mut self, _disabled: &[String], enabled: &[String], running: bool) {
        if self.mcp_enabled == enabled {
            return;
        }
        self.mcp_enabled = enabled.to_vec();
        if self.process.is_some() {
            if running {
                self.restart_pending = true;
            } else {
                self.shutdown();
            }
        }
    }

    fn shutdown(&mut self) {
        self.process = None;
        self.phase = Phase::Idle;
        self.prompt_id = None;
        self.pending_prompt = None;
        self.pending_approvals.clear();
        self.chunk_kind = None;
        self.chunk_buf.clear();
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        while let Some(p) = &self.process {
            let Ok(incoming) = p.rx.try_recv() else {
                break;
            };
            match incoming {
                AcpIncoming::Message(msg) => self.handle_message(*msg, &mut out),
                AcpIncoming::Exited(stderr) => {
                    self.shutdown();
                    out.push(BackendEvent::Exited(stderr));
                }
            }
        }
        out
    }

    fn check_outside(&mut self, busy: bool) -> bool {
        if self.is_new || self.last_check.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.last_check = Instant::now();
        let Some(modified) = agy_sessions::last_modified_time(&self.db_paths, &self.session_id)
        else {
            return false;
        };
        let changed = self
            .known_modified
            .as_deref()
            .is_some_and(|prev| !busy && prev != modified);
        self.known_modified = Some(modified);
        changed
    }

    fn available_models(&self) -> Vec<SelectOption> {
        let mut out = vec![SelectOption {
            value: None,
            label: "Padrão do Antigravity".into(),
        }];
        out.extend(self.models.iter().map(|(v, l)| SelectOption {
            value: Some(v.clone()),
            label: l.clone(),
        }));
        out
    }

    fn available_efforts(&self) -> Vec<SelectOption> {
        let mut out = vec![SelectOption {
            value: None,
            label: "Padrão".into(),
        }];
        out.extend(self.efforts.iter().map(|(v, l)| SelectOption {
            value: Some(v.clone()),
            label: l.clone(),
        }));
        out
    }

    fn supports_images(&self) -> bool {
        // Antes do handshake não se sabe; as versões atuais do `agy` aceitam.
        self.image_support != Some(false)
    }

    fn available_commands(&self) -> &[SlashCommand] {
        &self.commands
    }
}

fn find_option(req: &PermissionRequest, exact_kind: &str, prefix: &str) -> Option<String> {
    req.options
        .iter()
        .find(|o| o.kind == exact_kind)
        .or_else(|| {
            if prefix.is_empty() {
                None
            } else {
                req.options.iter().find(|o| o.kind.starts_with(prefix))
            }
        })
        .map(|o| o.option_id.clone())
}

fn rel_path(path: &str, cwd: &Path) -> String {
    let norm = normalize_path(path);
    let p = Path::new(&norm);
    p.strip_prefix(cwd)
        .map(|r| r.display().to_string())
        .unwrap_or(norm)
}

fn summarize_tool(tc: &ToolCall, cwd: &Path) -> String {
    if let Some((server, tool)) =
        crate::sources::mcp::format_mcp_tool_name(&tc.name, Some(&tc.args))
    {
        return format!("{server} · {tool}");
    }
    let str_arg = |k: &str| tc.args.get(k).and_then(Value::as_str);
    match tc.name.as_str() {
        "run_command" => {
            let cmd = str_arg("CommandLine").unwrap_or(&tc.title);
            format!("Rodar `{cmd}`")
        }
        "write_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Escrever `{path}`")
        }
        "edit_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Editar `{path}`")
        }
        "read_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Ler `{path}`")
        }
        _ if !tc.title.is_empty() => tc
            .title
            .strip_prefix("File ")
            .map(|p| format!("Arquivo {}", rel_path(p, cwd)))
            .unwrap_or_else(|| tc.title.clone()),
        _ => tc.name.clone(),
    }
}

fn format_tool_args(args: &Value) -> String {
    if args.is_null() {
        return String::new();
    }
    if let Some(cmd) = args.get("CommandLine").and_then(Value::as_str) {
        return cmd.to_string();
    }
    // Em `call_mcp_tool`, o resumo já exibe `servidor · ferramenta`; foca nos argumentos reais.
    if args.get("ServerName").is_some()
        && args.get("ToolName").is_some()
        && let Some(inner) = args.get("Arguments")
    {
        return serde_json::to_string_pretty(inner).unwrap_or_default();
    }
    serde_json::to_string_pretty(args).unwrap_or_default()
}

fn tool_diff(tc: &ToolCall) -> Option<Vec<DiffLine>> {
    if let Some(d) = &tc.diff {
        return Some(claude_transcript::line_diff(&d.old_text, &d.new_text));
    }
    if tc.name == "write_file"
        && let Some(content) = tc.args.get("Content").and_then(Value::as_str)
    {
        return Some(claude_transcript::line_diff("", content));
    }
    None
}

fn tool_result(tc: &ToolCall) -> Option<ToolResult> {
    match tc.status.as_str() {
        "completed" => {
            let text = tc
                .text_output
                .clone()
                .or_else(|| {
                    tc.raw_output
                        .as_ref()
                        .and_then(|o| o.get("output").and_then(Value::as_str))
                        .map(str::to_string)
                })
                .unwrap_or_default();
            Some(ToolResult {
                text,
                is_error: false,
            })
        }
        "failed" => {
            let text = tc
                .text_output
                .clone()
                .or_else(|| {
                    tc.raw_output
                        .as_ref()
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Ferramenta falhou.".into());
            Some(ToolResult {
                text,
                is_error: true,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processa_captura_real_do_acp_em_itens_e_eventos() {
        let mut backend = AcpBackend::new(
            "00000000-0000-4000-8000-000000000001".into(),
            PathBuf::from(r"C:\Users\usuario\AppData\Local\prumo\acp-teste"),
            false,
            None,
            None,
            "default".into(),
        );
        backend.phase = Phase::Ready;

        let mut events = Vec::new();
        for line in include_str!("../../tests/fixtures/acp/captura.ndjson").lines() {
            if let Some(msg) = acp_protocol::parse(line) {
                backend.handle_message(msg, &mut events);
            }
        }
        backend.flush_chunk(&mut events);

        // Modelos dinâmicos + "Padrão do Antigravity".
        assert_eq!(backend.available_models().len(), 9);
        assert_eq!(backend.available_efforts().len(), 5);

        // Aprovações emitidas (comando permitir, comando negar, edição).
        let approvals: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                BackendEvent::Approval(a) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(approvals.len(), 3);
        assert!(!approvals[0].supports_reason);
        assert!(approvals[2].diff.is_some());

        // Ferramentas na transcrição incluem diff e falha na negação.
        let tools: Vec<_> = backend
            .items()
            .iter()
            .filter_map(|i| match i {
                Item::Tool(t) => Some(t),
                _ => None,
            })
            .collect();
        assert!(tools.iter().any(|t| t.diff.is_some()));
        assert!(
            tools
                .iter()
                .any(|t| t.result.as_ref().is_some_and(|r| r.is_error))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackendEvent::Context(u, s) if *u > 0 && *s == 1_048_576))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackendEvent::Title(t) if t == "Criar Arquivo Ola.txt"))
        );
    }

    #[test]
    fn entrar_e_sair_de_acesso_total_marca_reinicio() {
        let mut backend = AcpBackend::new(
            "s1".into(),
            PathBuf::from("."),
            true,
            None,
            None,
            "bypassPermissions".into(),
        );
        assert!(backend.skip_permissions);
        // Com processo desligado, mudar o modo apenas atualiza o modo.
        backend.set_mode("default", false);
        assert_eq!(backend.mode, "default");
        assert!(!backend.restart_pending);
    }

    #[test]
    fn alteracao_por_fora_usa_last_modified_time_do_banco() {
        let dir = std::env::temp_dir().join(format!("prumo-agy-fora-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("conversation_summaries.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE conversation_summaries (
                conversation_id text PRIMARY KEY,
                last_modified_time datetime NOT NULL
            );
            INSERT INTO conversation_summaries VALUES ('c1', '2026-12-02 01:00:00+00:00');"#,
        )
        .unwrap();

        let mut backend = AcpBackend::with_db_paths(
            "c1".into(),
            PathBuf::from("."),
            false,
            None,
            None,
            "default".into(),
            vec![db.clone()],
        );
        backend.last_check = Instant::now() - Duration::from_secs(10);
        assert!(
            !backend.check_outside(false),
            "primeira leitura só registra"
        );

        // Mudança com o chat ocupado não acende o aviso.
        conn.execute(
            "UPDATE conversation_summaries SET last_modified_time = '2026-12-02 01:01:00+00:00' WHERE conversation_id = 'c1'",
            [],
        )
        .unwrap();
        backend.last_check = Instant::now() - Duration::from_secs(10);
        assert!(!backend.check_outside(true));

        // Mudança com o chat parado acende o aviso.
        conn.execute(
            "UPDATE conversation_summaries SET last_modified_time = '2026-12-02 01:02:00+00:00' WHERE conversation_id = 'c1'",
            [],
        )
        .unwrap();
        backend.last_check = Instant::now() - Duration::from_secs(10);
        assert!(backend.check_outside(false));

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_chamadas_mcp_como_servidor_e_ferramenta() {
        let direct = ToolCall {
            id: "1".into(),
            name: "mcp_prumo-teste_ping".into(),
            title: "Run mcp_prumo-teste_ping".into(),
            kind: "other".into(),
            status: "completed".into(),
            args: json!({}),
            raw_output: Some(json!("pong")),
            diff: None,
            text_output: Some("pong".into()),
        };
        assert_eq!(
            summarize_tool(&direct, Path::new(".")),
            "prumo-teste · ping"
        );

        let lazy = ToolCall {
            id: "2".into(),
            name: "call_mcp_tool".into(),
            title: "call_mcp_tool".into(),
            kind: "other".into(),
            status: "completed".into(),
            args: json!({ "ServerName": "supabase", "ToolName": "list_tables" }),
            raw_output: None,
            diff: None,
            text_output: None,
        };
        assert_eq!(
            summarize_tool(&lazy, Path::new(".")),
            "supabase · list_tables"
        );
    }
}
