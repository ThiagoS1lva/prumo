//! Cliente ACP compartilhado por Antigravity e OpenCode.

mod backend;
mod elicitation;
mod events;
#[cfg(test)]
mod integration;
pub(crate) mod manage;
mod process;
mod profile;
#[cfg(test)]
mod real;
mod sessions;
use crate::model::Provider;
pub(super) use profile::Profile;
#[cfg(test)]
mod tests;
mod tools;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Context;
use eframe::egui;
use serde_json::Value;

use super::acp_protocol::{
    self, ConfigOption, Message, PermissionRequest, ToolCall, Update, parse_config_options,
};
use super::attachment::Attachment;
use super::backend::{Approval, BackendEvent, ChatBackend, SlashCommand};
use super::request::{ChoiceOption, RequestKind};
use super::tasks::{BackgroundTask, TaskKind, TaskStatus};

use crate::sources::claude_transcript::{Item, Tool};
use process::AcpProcess;
use tools::{find_option, format_tool_args, summarize_tool, tool_diff, tool_result};

/// Modelos-base do `agy` usados só como reserva: valem os do `agy models` (`cli_models`) e, numa
/// conversa aberta, a lista viva do `session/new` ou `session/load`.
pub const DEFAULT_AGY_MODELS: [(&str, &str); 8] = [
    ("gemini-4-neon", "Gemini Neon"),
    ("gemini-4-carbon", "Gemini Carbon"),
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini Hydrogen"),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
    ("gemini-pro-orchestrator", "Orchestrator (Carbon)"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
];

/// Modelos do `agy` para o seletor: os do `agy models` ou, antes de chegarem, a reserva fixa.
pub fn agy_models() -> Vec<(String, String)> {
    let live = crate::sources::cli_models::get(crate::model::Provider::Antigravity);
    if !live.is_empty() {
        return live;
    }
    DEFAULT_AGY_MODELS
        .iter()
        .map(|(v, l)| ((*v).into(), (*l).into()))
        .collect()
}

/// Níveis de raciocínio (`thought_level`) padrão do `agy`.
pub const DEFAULT_AGY_EFFORTS: [(&str, &str); 4] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Idle,
    Initializing { init_id: u64 },
    Opening { req_id: u64, is_load: bool },
    Configuring { req_id: u64, is_load: bool },
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChunkKind {
    User,
    Thought,
    Agent,
}

/// Tipos de opção do ACP que viram Permitir, Permitir sempre e Negar.
const STANDARD_KINDS: [&str; 4] = ["allow_once", "allow_always", "reject_once", "reject_always"];

pub(super) struct PendingApproval {
    pub(super) rpc_id: Value,
    /// `optionId` de cada opção, na ordem do pedido (para `RequestKind::Choice`).
    pub(super) option_ids: Vec<String>,
    pub(super) allow_once: Option<String>,
    pub(super) allow_always: Option<String>,
    pub(super) reject_once: Option<String>,
}

pub struct AcpBackend {
    pub(super) language: crate::i18n::Language,
    stats: super::opencode::LiveStats,
    compactions: HashMap<String, usize>,
    child_text: Option<(String, usize)>,
    cwd: PathBuf,
    session_id: String,
    is_new: bool,
    model: Option<String>,
    effort: Option<String>,
    mode: String,
    skip_permissions: bool,
    /// Entrar ou sair do Acesso total (`bypassPermissions`) exige reabrir o processo.
    restart_pending: bool,
    settings_dirty: bool,
    process: Option<AcpProcess>,
    phase: Phase,
    /// Prompt aguardando o fim do handshake (`initialize` + `session/new` ou `session/load`).
    pending_prompt: Option<(String, Vec<Attachment>)>,
    /// Último prompt enviado ao OpenCode, para reenviar se ele for recusado por falta de login.
    last_prompt: Option<(String, Vec<Attachment>)>,
    /// Prompt recusado por `auth_required`; o chat reenvia depois do login.
    auth_retry: Option<(String, Vec<Attachment>)>,
    /// `promptCapabilities.image` do `initialize`; `None` antes do handshake.
    image_support: Option<bool>,
    /// ID da requisição `session/prompt` em andamento.
    prompt_id: Option<u64>,
    items: Vec<Item>,
    /// Histórico já visível (ex.: lido do `transcript.jsonl`) preservado enquanto o `session/load`
    /// remonta `items` em segundo plano, evitando piscar a tela vazia.
    fallback_items: Vec<Item>,
    tools: HashMap<String, usize>,
    /// Quando cada ferramenta apareceu, para medir a duração até o resultado.
    tool_started: HashMap<String, std::time::Instant>,
    /// Acumulador do bloco de chunks atual (usuário, pensamento ou texto do agente).
    chunk_kind: Option<ChunkKind>,
    chunk_buf: String,
    /// Imagens do bloco de usuário em aberto (histórico do `session/load`).
    chunk_images: Vec<Attachment>,
    /// Imagens do histórico lidas do banco da conversa em outra thread (o `session/load` só
    /// devolve o texto); chegam depois do `HistoryLoaded`.
    history_images: Option<std::sync::mpsc::Receiver<Vec<Vec<Attachment>>>>,
    pending_approvals: HashMap<String, PendingApproval>,
    /// Perguntas em formulário (`elicitation/create`) esperando resposta: id do cartão → id RPC.
    pending_elicitations: HashMap<String, Value>,
    /// Lista dinâmica de modelos-base e níveis de raciocínio vinda de `configOptions`.
    models: Vec<(String, String)>,
    efforts: Vec<(String, String)>,
    /// Comandos `/` e skills enviados ao vivo em `available_commands_update`.
    commands: Vec<SlashCommand>,
    /// Servidores MCP do Antigravity (desabilitados globalmente) a injetar via ACP `mcpServers`.
    mcp_enabled: Vec<String>,
    /// Servidores só desta sessão (ponte da orquestração), por HTTP.
    private_mcp: Vec<crate::chat::backend::PrivateMcp>,
    profile: Profile,
    capabilities: sessions::Capabilities,
    resume: bool,
    agents: Vec<(String, String)>,
    settings: std::collections::VecDeque<(&'static str, Value)>,
    cancelled: bool,
    resources: Vec<acp_protocol::TextResource>,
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
        account_id: Option<String>,
    ) -> Self {
        Self::with_profile(
            id,
            cwd,
            is_new,
            model,
            effort,
            mode,
            Profile::agy(account_id),
        )
    }

    /// Preenche o histórico inicial (lido do `transcript.jsonl`) antes de subir o `agy acp`.
    pub fn with_history(mut self, history: Vec<Item>) -> Self {
        self.items = history;
        self
    }

    pub(super) fn with_profile(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
        profile: Profile,
    ) -> Self {
        Self {
            language: crate::i18n::Language::PtBr,
            stats: Default::default(),
            compactions: Default::default(),
            child_text: None,
            cwd,
            session_id: id,
            is_new,
            model,
            effort,
            skip_permissions: profile.skip(&mode),
            mode,
            restart_pending: false,
            settings_dirty: false,
            process: None,
            phase: Phase::Idle,
            pending_prompt: None,
            last_prompt: None,
            auth_retry: None,
            image_support: None,
            prompt_id: None,
            items: Vec::new(),
            fallback_items: Vec::new(),
            tools: HashMap::new(),
            tool_started: HashMap::new(),
            chunk_kind: None,
            chunk_buf: String::new(),
            chunk_images: Vec::new(),
            history_images: None,
            pending_approvals: HashMap::new(),
            pending_elicitations: HashMap::new(),
            models: profile.models(),
            efforts: profile
                .efforts()
                .iter()
                .map(|(v, l)| ((*v).into(), (*l).into()))
                .collect(),
            commands: Vec::new(),
            mcp_enabled: Vec::new(),
            private_mcp: Vec::new(),
            profile,
            capabilities: Default::default(),
            resume: false,
            agents: Vec::new(),
            settings: Default::default(),
            cancelled: false,
            resources: Vec::new(),
            known_modified: None,
            last_check: Instant::now(),
        }
    }

    pub(super) fn spawn_and_init(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        self.start_process(self.profile.command(&self.mode), ctx)
    }

    fn start_process(
        &mut self,
        cmd: std::process::Command,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if self.provider() == Provider::Opencode {
            anyhow::ensure!(
                self.cwd.is_absolute(),
                "O OpenCode exige um diretório absoluto"
            );
        }
        let mut proc = AcpProcess::spawn(&self.cwd, cmd, self.provider().label(), ctx)?;
        let init_id = proc
            .request("initialize", self.profile.initialize())
            .context("enviar initialize ao ACP")?;
        self.skip_permissions = self.profile.skip(&self.mode);
        self.process = Some(proc);
        self.phase = Phase::Initializing { init_id };
        Ok(())
    }

    /// Lê em outra thread as imagens das mensagens antigas (só leitura do banco da conversa).
    fn load_history_images(&mut self) {
        let Some(paths) = self.profile.databases() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (paths, id) = (paths.to_vec(), self.session_id.clone());
        std::thread::spawn(move || {
            let Some(steps) = crate::sources::agy_images::user_message_images(&paths, &id) else {
                return;
            };
            let steps = steps
                .into_iter()
                .map(|imgs| {
                    imgs.into_iter()
                        .filter_map(Attachment::from_bytes)
                        .collect()
                })
                .collect();
            let _ = tx.send(steps);
        });
        self.history_images = Some(rx);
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
                ChunkKind::User => {
                    let is_skill = trimmed.starts_with("Base directory for this skill:")
                        || trimmed.starts_with("<skill>")
                        || trimmed.starts_with("<skill_content>");
                    if !is_skill || !images.is_empty() {
                        self.items.push(Item::User {
                            text: if is_skill {
                                String::new()
                            } else {
                                trimmed.to_string()
                            },
                            images,
                        });
                    }
                }
                ChunkKind::Thought => self.items.push(Item::Thinking {
                    text: trimmed.to_string(),
                }),
                ChunkKind::Agent => self.items.push(Item::Assistant { text }),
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
        if matches!(self.profile, Profile::Opencode { .. })
            && !options.iter().any(|o| o.id == "effort")
        {
            self.efforts.clear();
            self.stats.active_effort = None;
        }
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
                id if id == self.profile.effort_id() => {
                    self.stats.active_effort =
                        Some(opt.current_value).filter(|v| !v.is_empty() && v != "default");
                    if !opt.options.is_empty() || self.provider() == Provider::Opencode {
                        self.efforts = opt.options;
                    }
                }
                "mode" if !self.skip_permissions && !opt.current_value.is_empty() => {
                    self.agents = opt.options;
                    if self.provider() == Provider::Opencode
                        && (self.settings_dirty
                            || (self.phase != Phase::Ready && !self.mode.is_empty()))
                    {
                        continue;
                    }
                    let mapped = self.profile.local_mode(&opt.current_value);
                    self.mode = mapped.clone();
                    out.push(BackendEvent::ModeChanged(mapped));
                }
                _ => {}
            }
        }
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

    pub(super) fn handle_message(&mut self, msg: Message, out: &mut Vec<BackendEvent>) {
        match msg {
            Message::UnsupportedRequest { id, method } => {
                self.items.push(Item::Notice {
                    text: format!("Pedido do {} não suportado", self.provider().label()),
                    detail: Some(format!("{method}: o Prumo recusou este pedido.")),
                });
                if let Some(p) = &mut self.process {
                    let _ = p.send_raw(&acp_protocol::method_not_found(&id, &method));
                }
            }
            Message::Elicitation { id, params } => self.handle_elicitation(id, &params, out),
            Message::PermissionRequest(req) => self.handle_permission(req, out),
            Message::Update(upd) => self.handle_update(upd, out),
            Message::Response { id, result, error } => self.handle_response(id, result, error, out),
        }
    }

    fn handle_permission(&mut self, req: PermissionRequest, out: &mut Vec<BackendEvent>) {
        let allow_once = find_option(
            &req,
            "allow_once",
            if self.provider() == Provider::Opencode {
                ""
            } else {
                "allow"
            },
        );
        let allow_always = find_option(&req, "allow_always", "");
        let reject_once = find_option(&req, "reject_once", "reject");
        let can_allow_always = allow_always.is_some();

        let id = req.tool_call.id.clone();
        let summary = summarize_tool(&req.tool_call, &self.cwd);
        let detail = format_tool_args(&req.tool_call.args);
        let diff = tool_diff(&req.tool_call);

        let mut approval =
            Approval::permission(id.clone(), summary, detail, diff, can_allow_always, false);
        // Opções fora dos quatro tipos padrão não cabem em Permitir/Negar: um botão por opção.
        if req
            .options
            .iter()
            .any(|o| !STANDARD_KINDS.contains(&o.kind.as_str()))
        {
            approval.kind = RequestKind::Choice {
                options: req
                    .options
                    .iter()
                    .map(|o| ChoiceOption {
                        label: if o.name.is_empty() {
                            o.option_id.clone()
                        } else {
                            o.name.clone()
                        },
                        kind: o.kind.clone(),
                    })
                    .collect(),
                chosen: None,
            };
        }
        self.pending_approvals.insert(
            id,
            PendingApproval {
                rpc_id: req.rpc_id,
                option_ids: req.options.iter().map(|o| o.option_id.clone()).collect(),
                allow_once,
                allow_always,
                reject_once,
            },
        );
        out.push(BackendEvent::Approval(approval));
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
                if let Some(task) = acp_subagent_task(&tc) {
                    out.push(BackendEvent::TaskUpsert(Box::new(task)));
                }
                self.upsert_tool(tc, false);
            }
            Update::ToolUpdated(tc) => {
                self.flush_chunk(out);
                if let Some(task) = acp_subagent_task(&tc) {
                    out.push(BackendEvent::TaskUpsert(Box::new(task)));
                }
                self.upsert_tool(tc, true);
            }
            Update::Usage {
                used,
                size,
                cost_usd,
            } => {
                if cost_usd.is_some() {
                    self.stats.cost_usd = cost_usd;
                }
                out.push(BackendEvent::Context(used, size));
            }
            Update::OpenCode(value) => self.opencode_update(&value, out),
            Update::Title(title) => out.push(BackendEvent::Title(title)),
            Update::Mode(mode)
                if !self.skip_permissions
                    && !(self.provider() == Provider::Opencode
                        && (self.settings_dirty
                            || (self.phase != Phase::Ready && !self.mode.is_empty()))) =>
            {
                let mapped = self.profile.local_mode(&mode);
                self.mode = mapped.clone();
                out.push(BackendEvent::ModeChanged(mapped));
            }
            Update::Mode(_) => {}
            Update::ConfigOptions(opts) => self.apply_config_options(opts, out),
            Update::AvailableCommands(mut cmds) => {
                if self.provider() == Provider::Antigravity
                    && !cmds.iter().any(|c| c.name == "artifact")
                {
                    use crate::sources::commands::CommandKind;
                    // `/artifact` é comando local da interface do Antigravity (não vem no ACP), mas o Prumo
                    // abre os artefatos `.md` da conversa direto no leitor lateral.
                    cmds.push(SlashCommand {
                        name: "artifact".into(),
                        description: "Abrir artefatos .md desta conversa no leitor lateral".into(),
                        argument_hint: Some("[nome]".into()),
                        aliases: Vec::new(),
                        kind: CommandKind::Builtin,
                    });
                }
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
                if let Err(err) = self.open_session(result.as_ref()) {
                    self.fail_handshake(err.to_string(), out);
                }
            }
            Phase::Opening { req_id, is_load } if req_num == Some(req_id) => {
                self.flush_chunk(out);
                if error.is_some() && is_load && self.resume && self.capabilities.load {
                    // Retomada recusada: abre com replay, que reconstrói o histórico.
                    self.resume = false;
                    if let Err(err) = self.send_open() {
                        self.fail_handshake(err.to_string(), out);
                    }
                    return;
                }
                if let Some(err) = error {
                    let msg = format!("{} falhou: {}", self.open_method(), err.message);
                    if is_load {
                        out.push(BackendEvent::HistoryLoaded {
                            error: Some(msg.clone()),
                        });
                    }
                    self.fail_handshake(msg, out);
                    return;
                }
                if !is_load
                    && result
                        .as_ref()
                        .and_then(|v| v["sessionId"].as_str())
                        .is_none_or(str::is_empty)
                {
                    self.fail_handshake("session/new sem sessionId".into(), out);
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
                self.queue_settings();
                self.advance_open(is_load, out);
            }
            Phase::Configuring { req_id, is_load } if req_num == Some(req_id) => {
                if let Some(err) = error {
                    self.fail_handshake(
                        format!("Configuração de sessão recusada: {}", err.message),
                        out,
                    );
                    return;
                }
                if let Some(opts) = result.as_ref().and_then(|r| r.get("configOptions")) {
                    self.apply_config_options(parse_config_options(opts), out);
                }
                self.advance_open(is_load, out);
            }
            _ if req_num.is_some() && req_num == self.prompt_id => {
                self.prompt_id = None;
                self.stats.retry = None;
                self.stats.tokens = result.as_ref().and_then(|r| {
                    let usage = &r["usage"];
                    Some((
                        usage["inputTokens"].as_u64()?,
                        usage["outputTokens"].as_u64()?,
                        usage["totalTokens"].as_u64()?,
                    ))
                });
                self.pending_approvals.clear();
                self.pending_elicitations.clear();
                self.flush_chunk(out);
                let prompt = self.last_prompt.take();
                if let Some(err) = error {
                    if self.needs_login(&err.message) {
                        self.auth_retry = prompt;
                    }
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

    /// Erro de `auth_required` (ou equivalente) no OpenCode: o login resolve.
    fn needs_login(&self, message: &str) -> bool {
        self.provider() == Provider::Opencode
            && crate::sources::account::looks_like_auth_error(message)
    }

    fn fail_handshake(&mut self, message: String, out: &mut Vec<BackendEvent>) {
        let prompt = self.pending_prompt.take();
        let had_prompt = prompt.is_some();
        if (!self.is_new && matches!(self.phase, Phase::Initializing { .. }))
            || matches!(self.phase, Phase::Configuring { is_load: true, .. })
        {
            out.push(BackendEvent::HistoryLoaded {
                error: Some(message.clone()),
            });
        }
        self.shutdown();
        if self.needs_login(&message) {
            self.auth_retry = prompt;
        }
        if had_prompt {
            out.push(BackendEvent::TurnDone {
                failed: true,
                error: Some(message),
            });
        }
    }
}

/// Anexa as imagens de cada mensagem do usuário, na ordem. Só aplica quando o número de
/// mensagens bate com o de passos do banco: sem isso a ordem não prova a correspondência.
pub(super) fn apply_history_images(items: &mut [Item], steps: Vec<Vec<Attachment>>) -> bool {
    let users = items
        .iter()
        .filter(|i| matches!(i, Item::User { .. }))
        .count();
    if users != steps.len() || steps.iter().all(Vec::is_empty) {
        return false;
    }
    let mut steps = steps.into_iter();
    for item in items.iter_mut() {
        if let Item::User { images, .. } = item {
            let found = steps.next().unwrap_or_default();
            if images.is_empty() {
                *images = found;
            }
        }
    }
    true
}

fn acp_subagent_task(tc: &ToolCall) -> Option<BackgroundTask> {
    let is_subagent = matches!(
        tc.name.as_str(),
        "invoke_subagent" | "start_subagent" | "swarm"
    ) || tc.title.starts_with("Subagent");
    if !is_subagent || tc.id.is_empty() {
        return None;
    }
    let agent_type = tc
        .args
        .get("TypeName")
        .or_else(|| tc.args.get("type"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let description = tc
        .args
        .get("Role")
        .or_else(|| tc.args.get("title"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tc.title)
        .to_string();
    let mut task = BackgroundTask::new(
        tc.id.clone(),
        TaskKind::Subagent { agent_type },
        description,
    );
    task.status = match tc.status.as_str() {
        "completed" | "done" | "success" => TaskStatus::Done,
        "failed" | "error" => TaskStatus::Failed,
        "cancelled" | "stopped" => TaskStatus::Stopped,
        _ => TaskStatus::Running,
    };
    Some(task)
}
