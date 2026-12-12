//! Adaptador de chat do Antigravity (`agy acp`, JSON-RPC 2.0 por stdio).

mod backend;
mod process;
#[cfg(test)]
mod tests;
mod tools;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use anyhow::Context;
use eframe::egui;
use serde_json::{Value, json};

use super::acp_protocol::{
    self, ConfigOption, Message, PermissionRequest, ToolCall, Update, from_acp_mode,
    parse_config_options, to_acp_mode,
};
use super::attachment::Attachment;
use super::backend::{Approval, BackendEvent, ChatBackend, SlashCommand};
use super::request::{ChoiceOption, RequestKind};
use super::tasks::{BackgroundTask, TaskKind, TaskStatus};
use crate::sources::agy_sessions;
use crate::sources::claude_transcript::{Item, Tool};
use process::AcpProcess;
use tools::{find_option, format_tool_args, summarize_tool, tool_diff, tool_result};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Idle,
    Initializing { init_id: u64 },
    Opening { req_id: u64, is_load: bool },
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
    /// Lista dinâmica de modelos-base e níveis de raciocínio vinda de `configOptions`.
    models: Vec<(String, String)>,
    efforts: Vec<(String, String)>,
    /// Comandos `/` e skills enviados ao vivo em `available_commands_update`.
    commands: Vec<SlashCommand>,
    /// Servidores MCP do Antigravity (desabilitados globalmente) a injetar via ACP `mcpServers`.
    mcp_enabled: Vec<String>,
    /// Conta isolada do Antigravity (`None` = conta padrão).
    account_id: Option<String>,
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
        account_id: Option<String>,
    ) -> Self {
        let db_paths = agy_sessions::db_paths_for_account(account_id.as_deref());
        let mut backend = Self::with_db_paths(id, cwd, is_new, model, effort, mode, db_paths);
        backend.account_id = account_id;
        backend
    }

    /// Preenche o histórico inicial (lido do `transcript.jsonl`) antes de subir o `agy acp`.
    pub fn with_history(mut self, history: Vec<Item>) -> Self {
        self.items = history;
        self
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
            fallback_items: Vec::new(),
            tools: HashMap::new(),
            tool_started: HashMap::new(),
            chunk_kind: None,
            chunk_buf: String::new(),
            chunk_images: Vec::new(),
            history_images: None,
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
            account_id: None,
            db_paths,
            known_modified: None,
            last_check: Instant::now(),
        }
    }

    pub(super) fn spawn_and_init(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        let skip = self.mode == "bypassPermissions";
        let mut proc = AcpProcess::spawn(&self.cwd, skip, self.account_id.as_deref(), ctx)?;
        let init_id = proc
            .request("initialize", acp_protocol::initialize_params())
            .context("enviar initialize ao agy acp")?;
        self.skip_permissions = skip;
        self.process = Some(proc);
        self.phase = Phase::Initializing { init_id };
        Ok(())
    }

    /// Lê em outra thread as imagens das mensagens antigas (só leitura do banco da conversa).
    fn load_history_images(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (paths, id) = (self.db_paths.clone(), self.session_id.clone());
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

    pub(super) fn send_prompt_now(
        &mut self,
        text: &str,
        images: &[Attachment],
    ) -> std::io::Result<()> {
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

    pub(super) fn handle_message(&mut self, msg: Message, out: &mut Vec<BackendEvent>) {
        match msg {
            Message::UnsupportedRequest { id, method } => {
                self.items.push(Item::Notice {
                    text: "Pedido do Antigravity não suportado".into(),
                    detail: Some(format!("{method}: o Prumo recusou este pedido.")),
                });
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
                    if !self.items.is_empty() {
                        self.fallback_items = std::mem::take(&mut self.items);
                    }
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
                    self.fallback_items.clear();
                    self.load_history_images();
                    out.push(BackendEvent::HistoryLoaded { error: None });
                }
                if let Some((text, images)) = self.pending_prompt.take() {
                    if is_load {
                        self.items.push(Item::User {
                            text: text.clone(),
                            images: images.clone(),
                        });
                    }
                    if let Err(e) = self.send_prompt_now(&text, &images) {
                        out.push(BackendEvent::TurnDone {
                            failed: true,
                            error: Some(format!("Não foi possível enviar a mensagem: {e}")),
                        });
                    }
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
