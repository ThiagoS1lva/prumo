//! Backend de chat Codex: um app-server exclusivo por conversa.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context as _;
use eframe::egui;
use serde_json::{Value, json};

use super::attachment::Attachment;
use super::backend::{Answer, BackendEvent, ChatBackend, CodexAction, SelectOption, SessionConfig};
use super::codex_protocol::{ModelInfo, SkillInvocation};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

struct ConnectionResult {
    rpc: Option<crate::sources::codex_rpc::CodexRpc>,
    id: String,
    report_id: bool,
    models: Vec<ModelInfo>,
    temp_image_dirs: TempImageDirs,
    result: anyhow::Result<Option<String>>,
}

struct PendingConnection {
    receiver: crossbeam_channel::Receiver<ConnectionResult>,
    sending_message: bool,
}

#[derive(Default)]
struct TempImageDirs(Vec<PathBuf>);

impl Drop for TempImageDirs {
    fn drop(&mut self) {
        for dir in self.0.drain(..) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub struct CodexBackend {
    id: String,
    cwd: PathBuf,
    binary: Option<PathBuf>,
    rpc: Option<crate::sources::codex_rpc::CodexRpc>,
    items: Vec<Item>,
    is_new: bool,
    pending_connection: Option<PendingConnection>,
    interrupt_pending: bool,
    turn_id: Option<String>,
    report_id: bool,
    pending_approvals: HashMap<String, Value>,
    models: Vec<ModelInfo>,
    selected_model: Option<String>,
    selected_effort: Option<String>,
    temp_image_dirs: TempImageDirs,
    needs_images: bool,
}

impl CodexBackend {
    #[cfg(all(test, windows))]
    pub(crate) fn with_test_connection(
        id: String,
        cwd: PathBuf,
        rpc: crate::sources::codex_rpc::CodexRpc,
    ) -> Self {
        let mut backend = Self::new(id, cwd, false, Vec::new(), None);
        backend.rpc = Some(rpc);
        backend
    }

    pub fn new(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        history: Vec<Item>,
        binary: Option<PathBuf>,
    ) -> Self {
        Self {
            id,
            cwd,
            binary,
            rpc: None,
            items: history,
            is_new,
            pending_connection: None,
            interrupt_pending: false,
            turn_id: None,
            report_id: false,
            pending_approvals: HashMap::new(),
            models: Vec::new(),
            selected_model: None,
            selected_effort: None,
            temp_image_dirs: TempImageDirs::default(),
            needs_images: false,
        }
    }

    fn open(&mut self, cfg: &SessionConfig, ctx: &egui::Context) -> anyhow::Result<()> {
        if self.rpc.is_some() {
            return Ok(());
        }
        let mut rpc =
            crate::sources::codex_rpc::CodexRpc::spawn(self.binary.as_deref(), &cfg.cwd, ctx)?;
        rpc.initialize(
            "prumo",
            "Prumo",
            env!("CARGO_PKG_VERSION"),
            Duration::from_secs(10),
        )?;
        if let Ok(models) = rpc.list_models() {
            self.models = models;
        }
        if self.needs_images
            && self
                .models
                .iter()
                .find(|model| Some(model.id.as_str()) == self.selected_model.as_deref())
                .or_else(|| self.models.iter().find(|model| model.is_default))
                .is_some_and(|model| {
                    !model
                        .input_modalities
                        .iter()
                        .any(|modality| modality == "image")
                })
        {
            anyhow::bail!("O modelo selecionado não aceita imagens");
        }
        let (approval_policy, sandbox) = permission_policy(&cfg.mode);
        if sandbox == SandboxPolicy::WorkspaceWrite {
            let readiness = rpc.request(
                "windowsSandbox/readiness",
                json!({}),
                Duration::from_secs(5),
            )?;
            let ready = readiness.get("ready").and_then(Value::as_bool) == Some(true)
                || readiness
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| status.eq_ignore_ascii_case("ready"));
            if !ready {
                anyhow::bail!(
                    "O sandbox do Windows não está pronto para escrita. Configure-o para usar este modo."
                );
            }
        }
        let sandbox = sandbox.thread_mode();
        if cfg.is_new || self.is_new {
            let mut params =
                json!({ "cwd": cfg.cwd, "approvalPolicy": approval_policy, "sandbox": sandbox });
            if let Some(model) = &cfg.model {
                params["model"] = json!(model);
            }
            let started = rpc.request("thread/start", params, Duration::from_secs(20))?;
            let thread = started.get("thread").unwrap_or(&started);
            self.id = thread
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("thread/start do Codex não retornou id"))?
                .to_owned();
            self.is_new = false;
            self.report_id = true;
        } else {
            rpc.request("thread/resume", json!({ "threadId": self.id, "cwd": cfg.cwd, "approvalPolicy": approval_policy, "sandbox": sandbox }), Duration::from_secs(20))?;
        }
        self.cwd = cfg.cwd.clone();
        self.rpc = Some(rpc);
        Ok(())
    }
    fn start_message(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<Option<String>> {
        self.needs_images = !images.is_empty();
        self.selected_model = cfg.model.clone();
        let opening = self.rpc.is_none();
        self.open(cfg, ctx)?;
        if !images.is_empty() && !self.supports_images() {
            anyhow::bail!("O modelo selecionado não aceita imagens");
        }
        let (approval_policy, sandbox) = permission_policy(&cfg.mode);
        if !opening && sandbox == SandboxPolicy::WorkspaceWrite {
            let readiness = self.rpc.as_mut().expect("app-server iniciado").request(
                "windowsSandbox/readiness",
                json!({}),
                Duration::from_secs(5),
            )?;
            let ready = readiness.get("ready").and_then(Value::as_bool) == Some(true)
                || readiness
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| status.eq_ignore_ascii_case("ready"));
            if !ready {
                anyhow::bail!(
                    "O sandbox do Windows não está pronto para escrita. Configure-o para usar este modo."
                );
            }
        }
        let rpc = self.rpc.as_mut().expect("app-server iniciado");
        let input = user_inputs(
            text,
            images,
            &cfg.cwd,
            &mut self.temp_image_dirs.0,
            cfg.skill.as_ref(),
        )?;
        let mut params = json!({ "threadId": self.id, "input": input, "approvalPolicy": approval_policy, "sandboxPolicy": sandbox });
        if let Some(model) = &cfg.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &cfg.effort {
            params["effort"] = json!(effort);
        }
        let turn = rpc
            .request("turn/start", params, Duration::from_secs(20))
            .context("Falha ao confirmar o envio. Confira a conversa antes de reenviar")?;
        Ok(turn["turn"]["id"].as_str().map(str::to_owned))
    }

    fn connect_in_background(
        &mut self,
        sending_message: bool,
        cfg: &SessionConfig,
        ctx: &egui::Context,
        request: impl FnOnce(
            &mut Self,
            &SessionConfig,
            &egui::Context,
        ) -> anyhow::Result<Option<String>>
        + Send
        + 'static,
    ) -> anyhow::Result<()> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let mut connection = CodexBackend::new(
            self.id.clone(),
            cfg.cwd.clone(),
            self.is_new,
            Vec::new(),
            self.binary.clone(),
        );
        connection.rpc = self.rpc.take();
        connection.models.clone_from(&self.models);
        let cfg = cfg.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("codex-chat".into())
            .spawn(move || {
                let result = request(&mut connection, &cfg, &ctx);
                if result.is_err() {
                    // A resposta pode ter se perdido depois que o servidor iniciou o turno.
                    connection.shutdown();
                }
                let _ = tx.send(ConnectionResult {
                    rpc: connection.rpc.take(),
                    id: connection.id,
                    report_id: connection.report_id,
                    models: connection.models,
                    temp_image_dirs: connection.temp_image_dirs,
                    result,
                });
                ctx.request_repaint();
            })?;
        self.pending_connection = Some(PendingConnection {
            receiver: rx,
            sending_message,
        });
        Ok(())
    }
}

impl ChatBackend for CodexBackend {
    fn provider(&self) -> Provider {
        Provider::Codex
    }
    fn is_alive(&self) -> bool {
        self.rpc.is_some() || self.pending_connection.is_some()
    }
    fn items(&self) -> &[Item] {
        &self.items
    }
    fn push_user_message(&mut self, text: String, images: Vec<Attachment>) {
        self.items.push(Item::User { text, images });
    }

    fn send_turn(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        self.selected_model = cfg.model.clone();
        self.selected_effort = cfg.effort.clone();
        let text = text.to_owned();
        let images = images.to_vec();
        self.connect_in_background(true, cfg, ctx, move |connection, cfg, ctx| {
            connection.start_message(&text, &images, cfg, ctx)
        })
    }

    fn run_codex_action(
        &mut self,
        action: CodexAction,
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        self.connect_in_background(false, cfg, ctx, move |connection, cfg, ctx| {
            connection.open(cfg, ctx)?;
            let (method, params) = action_request(action, &connection.id);
            connection
                .rpc
                .as_mut()
                .expect("app-server iniciado")
                .request(method, params, Duration::from_secs(20))
                .map(|response| response["turn"]["id"].as_str().map(str::to_owned))
        })
    }

    fn interrupt(&mut self) {
        if self.pending_connection.is_some() || self.turn_id.is_none() {
            self.interrupt_pending = true;
        }
        if let (Some(rpc), Some(turn_id)) = (&mut self.rpc, &self.turn_id) {
            let _ = rpc.send_request(
                "turn/interrupt",
                json!({"threadId": self.id, "turnId": turn_id}),
            );
        }
    }
    fn answer_approval(&mut self, approval_id: &str, answer: Answer, _reason: &str) {
        let Some(id) = self.pending_approvals.remove(approval_id) else {
            return;
        };
        let decision = approval_decision(answer);
        if let Some(rpc) = &self.rpc {
            let _ = rpc.respond(id, json!({"decision": decision}));
        }
    }
    fn setup_sandbox(&mut self) -> anyhow::Result<()> {
        if self.rpc.is_none() {
            let ctx = egui::Context::default();
            let mut rpc = crate::sources::codex_rpc::CodexRpc::spawn(
                self.binary.as_deref(),
                &self.cwd,
                &ctx,
            )?;
            rpc.initialize(
                "prumo",
                "Prumo",
                env!("CARGO_PKG_VERSION"),
                Duration::from_secs(10),
            )?;
            self.rpc = Some(rpc);
        }
        let rpc = self.rpc.as_mut().expect("app-server Codex iniciado");
        rpc.request(
            "windowsSandbox/setupStart",
            json!({}),
            Duration::from_secs(10),
        )?;
        Ok(())
    }
    fn set_mode(&mut self, _mode: &str, _running: bool) {}
    fn set_model_effort(&mut self, model: Option<&str>, effort: Option<&str>, _running: bool) {
        self.selected_model = model.map(str::to_owned);
        self.selected_effort = effort.map(str::to_owned);
    }
    fn shutdown(&mut self) {
        if let Some(mut rpc) = self.rpc.take() {
            rpc.shutdown();
        }
        self.pending_connection = None;
        self.interrupt_pending = false;
        self.turn_id = None;
        self.temp_image_dirs = TempImageDirs::default();
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        if let Some(pending) = &self.pending_connection {
            let result = pending.receiver.try_recv();
            let sending_message = pending.sending_message;
            if matches!(result, Err(crossbeam_channel::TryRecvError::Empty)) {
                return out;
            }
            self.pending_connection = None;
            let result = match result {
                Ok(mut connection) => {
                    self.rpc = connection.rpc;
                    self.id = connection.id;
                    self.temp_image_dirs
                        .0
                        .append(&mut connection.temp_image_dirs.0);
                    if connection.report_id {
                        self.is_new = false;
                        self.report_id = true;
                    }
                    if !connection.models.is_empty() {
                        self.models = connection.models;
                    }
                    connection.result
                }
                Err(_) => Err(anyhow::anyhow!(
                    "O app-server do Codex encerrou antes de responder."
                )),
            };
            match result {
                Ok(turn_id) => {
                    self.turn_id = turn_id;
                    if self.interrupt_pending && self.turn_id.is_some() {
                        self.interrupt_pending = false;
                        self.interrupt();
                    }
                    if sending_message {
                        out.push(BackendEvent::SendFinished(Ok(())));
                    }
                }
                Err(error) => {
                    self.interrupt_pending = false;
                    if sending_message {
                        out.push(BackendEvent::SendFinished(Err(error)));
                    } else {
                        out.push(BackendEvent::TurnDone {
                            failed: true,
                            error: Some(format!("{error:#}")),
                        });
                    }
                }
            }
        }
        if self.report_id {
            out.insert(0, BackendEvent::SessionId(self.id.clone()));
            self.report_id = false;
        }
        // A sessão registra a mensagem do usuário antes de drenarmos a resposta do agente.
        if out
            .iter()
            .any(|event| matches!(event, BackendEvent::SendFinished(Ok(()))))
        {
            return out;
        }
        let Some(rpc) = &mut self.rpc else {
            return out;
        };
        for notification in rpc.take_notifications() {
            let method = notification
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let params = &notification["params"];
            if params["threadId"].as_str().is_some_and(|id| id != self.id) {
                continue;
            }
            match method {
                "turn/started" => {
                    self.turn_id = params["turn"]["id"].as_str().map(str::to_owned);
                    if self.interrupt_pending
                        && let Some(turn_id) = &self.turn_id
                    {
                        self.interrupt_pending = false;
                        let _ = rpc.send_request(
                            "turn/interrupt",
                            json!({"threadId": self.id, "turnId": turn_id}),
                        );
                    }
                    out.push(BackendEvent::StreamingReset);
                }
                "item/agentMessage/delta" => {
                    let delta = params
                        .get("delta")
                        .or_else(|| params.get("textDelta"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !delta.is_empty() {
                        out.push(BackendEvent::StreamingDelta(delta.to_owned()));
                    }
                }
                "item/started" => {
                    if let Some(item) =
                        crate::sources::codex_transcript::parse_item(&params["item"])
                        && let Item::Tool(tool) = &item
                        && !tool.id.is_empty()
                        && !self.items.iter().any(
                            |existing| matches!(existing, Item::Tool(old) if old.id == tool.id),
                        )
                    {
                        self.items.push(item);
                    }
                }
                "item/completed" => {
                    if let Some(item) =
                        crate::sources::codex_transcript::parse_item(&params["item"])
                        && !matches!(item, Item::User { .. })
                    {
                        if let Item::Tool(tool) = &item
                            && !tool.id.is_empty()
                            && let Some(index) = self.items.iter().position(
                                |existing| matches!(existing, Item::Tool(old) if old.id == tool.id),
                            )
                        {
                            self.items[index] = item;
                        } else {
                            self.items.push(item);
                        }
                    }
                    out.push(BackendEvent::StreamingClear);
                }
                "thread/name/updated" => {
                    if let Some(name) = params.get("name").and_then(Value::as_str) {
                        out.push(BackendEvent::Title(name.into()));
                    }
                }
                "turn/completed" => {
                    let turn = &params["turn"];
                    if self.turn_id.is_none() || self.turn_id.as_deref() != turn["id"].as_str() {
                        continue;
                    }
                    let status = turn
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let error = turn
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.interrupt_pending = false;
                    self.turn_id = None;
                    self.temp_image_dirs = TempImageDirs::default();
                    out.push(BackendEvent::StreamingClear);
                    out.push(BackendEvent::TurnDone {
                        failed: status == "failed",
                        error,
                    });
                }
                "error" => {
                    let message = params
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("Erro no app-server do Codex")
                        .to_owned();
                    self.items.push(Item::Notice {
                        text: "Erro no Codex".into(),
                        detail: Some(message),
                    });
                }
                "thread/tokenUsage/updated" => {
                    if let Some((used, window)) = super::codex_protocol::parse_context_usage(params)
                    {
                        out.push(BackendEvent::Context(used, window));
                    }
                }
                "account/rateLimits/updated" => {
                    let raw = serde_json::to_string(params).unwrap_or_default();
                    if let Ok(usage) = crate::sources::codex_usage::parse(&raw) {
                        out.push(BackendEvent::Usage(usage));
                    }
                }
                _ => {}
            }
        }
        for request in rpc.take_server_requests() {
            if let Some(id) = request.get("id").cloned() {
                let method = request
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let params = &request["params"];
                match method {
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                        let item_id = params
                            .get("itemId")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let is_command = method.contains("commandExecution");
                        let tool = self.items.iter().find_map(|item| match item {
                            Item::Tool(tool) if tool.id == item_id => Some(tool.as_ref()),
                            _ => None,
                        });
                        let (summary, detail, diff) = if let Some(tool) = tool {
                            (tool.summary.clone(), tool.input.clone(), tool.diff.clone())
                        } else if is_command {
                            let command = params
                                .get("command")
                                .and_then(Value::as_str)
                                .unwrap_or("comando");
                            (
                                format!("Rodar `{}`", command.trim()),
                                command.to_owned(),
                                None,
                            )
                        } else {
                            (
                                "Editar arquivos".into(),
                                params
                                    .get("reason")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                None,
                            )
                        };
                        let key = approval_key(&id);
                        self.pending_approvals.insert(key.clone(), id);
                        out.push(BackendEvent::Approval(crate::chat::backend::Approval {
                            id: key,
                            summary,
                            detail,
                            diff,
                            reason: String::new(),
                            can_allow_always: true,
                            supports_reason: false,
                        }));
                    }
                    _ => {
                        self.items.push(Item::Notice {
                            text: "Pedido do Codex não suportado".into(),
                            detail: Some(format!("{method}: o Prumo recusou este pedido.")),
                        });
                        let _ = rpc.respond(id, json!({"decision":"decline", "message":"Este tipo de pedido ainda não é suportado pelo Prumo."}));
                    }
                }
            }
        }
        if !rpc.is_alive() {
            out.push(BackendEvent::Exited(rpc.take_errors().join("\n")));
        }
        out
    }
    fn check_outside(&mut self, _busy: bool) -> bool {
        false
    }
    fn available_models(&self) -> Vec<SelectOption> {
        model_options(&self.models)
    }
    fn available_efforts(&self) -> Vec<SelectOption> {
        effort_options(&self.models, self.selected_model.as_deref())
    }
    fn supports_images(&self) -> bool {
        self.models
            .iter()
            .find(|model| Some(model.id.as_str()) == self.selected_model.as_deref())
            .or_else(|| self.models.iter().find(|model| model.is_default))
            .is_none_or(|model| {
                model
                    .input_modalities
                    .iter()
                    .any(|modality| modality == "image")
            })
    }
}

pub fn model_options(models: &[ModelInfo]) -> Vec<SelectOption> {
    let mut options = vec![SelectOption {
        value: None,
        label: "Padrão do Codex".into(),
    }];
    options.extend(models.iter().map(|model| SelectOption {
        value: Some(model.id.clone()),
        label: if model.display_name.is_empty() {
            model.id.clone()
        } else {
            model.display_name.clone()
        },
    }));
    options
}

pub fn effort_options(models: &[ModelInfo], selected_model: Option<&str>) -> Vec<SelectOption> {
    let Some(model) = models
        .iter()
        .find(|model| Some(model.id.as_str()) == selected_model)
        .or_else(|| models.iter().find(|model| model.is_default))
    else {
        return Vec::new();
    };
    model
        .supported_reasoning_efforts
        .iter()
        .map(|effort| SelectOption {
            value: Some(effort.reasoning_effort.clone()),
            label: effort.reasoning_effort.clone(),
        })
        .collect()
}

fn action_request(action: CodexAction, thread_id: &str) -> (&'static str, Value) {
    match action {
        CodexAction::Compact => ("thread/compact/start", json!({"threadId": thread_id})),
        CodexAction::Review => (
            "review/start",
            json!({
                "threadId": thread_id,
                "target": {"type": "uncommittedChanges"},
                "delivery": "inline",
            }),
        ),
    }
}

fn user_inputs(
    text: &str,
    images: &[Attachment],
    cwd: &Path,
    temp_dirs: &mut Vec<PathBuf>,
    skill: Option<&SkillInvocation>,
) -> anyhow::Result<Vec<Value>> {
    let mut inputs = Vec::new();
    let mut text_start = 0;
    let mut cursor = 0;
    while cursor < text.len() {
        if text[cursor..].starts_with('@')
            && (cursor == 0
                || text[..cursor]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            let start = cursor;
            let (path_text, end) = if text[cursor..].starts_with("@\"") {
                let from = cursor + 2;
                if let Some(offset) = text[from..].find('"') {
                    (&text[from..from + offset], from + offset + 1)
                } else {
                    cursor += 1;
                    continue;
                }
            } else {
                let from = cursor + 1;
                let end = text[from..]
                    .find(char::is_whitespace)
                    .map_or(text.len(), |offset| from + offset);
                (&text[from..end], end)
            };
            let path = PathBuf::from(path_text);
            let path = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if path.exists() {
                if start > text_start {
                    inputs.push(json!({"type":"text", "text": &text[text_start..start]}));
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path_text.to_owned());
                inputs.push(json!({"type":"mention", "name": name, "path": path}));
                cursor = end;
                text_start = end;
                continue;
            }
        }
        cursor += text[cursor..]
            .chars()
            .next()
            .expect("índice válido")
            .len_utf8();
    }
    if text_start < text.len() || inputs.is_empty() {
        inputs.push(json!({"type":"text", "text": &text[text_start..]}));
    }
    if let Some(skill) = skill {
        inputs.push(json!({"type":"skill", "name": skill.name, "path": skill.path}));
    }
    if !images.is_empty() {
        let dir = std::env::temp_dir()
            .join("prumo-codex-images")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir)?;
        temp_dirs.push(dir.clone());
        for (index, image) in images.iter().enumerate() {
            let extension = if image.mime == "image/jpeg" {
                "jpg"
            } else {
                "png"
            };
            let path = dir.join(format!("image-{index}.{extension}"));
            std::fs::write(&path, &image.data)?;
            inputs.push(json!({"type":"localImage", "path": path}));
        }
    }
    Ok(inputs)
}

// thread/start e thread/resume usam o nome do modo; turn/start usa a política com tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum SandboxPolicy {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl SandboxPolicy {
    fn thread_mode(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

fn permission_policy(mode: &str) -> (&'static str, SandboxPolicy) {
    match mode {
        "default" => ("untrusted", SandboxPolicy::WorkspaceWrite),
        "acceptEdits" => ("on-request", SandboxPolicy::WorkspaceWrite),
        "bypassPermissions" => ("never", SandboxPolicy::DangerFullAccess),
        _ => ("on-request", SandboxPolicy::ReadOnly),
    }
}

fn approval_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

fn approval_decision(answer: Answer) -> &'static str {
    match answer {
        Answer::Allow => "accept",
        Answer::AllowAlways => "acceptForSession",
        Answer::Deny => "decline",
    }
}

#[cfg(test)]
mod tests {
    use super::{permission_policy, user_inputs};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn modos_do_prumo_mapeiam_para_politica_e_sandbox_codex() {
        for (mode, approval, thread_mode, turn_type) in [
            ("plan", "on-request", "read-only", "readOnly"),
            ("default", "untrusted", "workspace-write", "workspaceWrite"),
            (
                "acceptEdits",
                "on-request",
                "workspace-write",
                "workspaceWrite",
            ),
            (
                "bypassPermissions",
                "never",
                "danger-full-access",
                "dangerFullAccess",
            ),
        ] {
            let (approval_policy, sandbox) = permission_policy(mode);
            assert_eq!(approval_policy, approval);
            assert_eq!(sandbox.thread_mode(), thread_mode);
            assert_eq!(
                serde_json::json!(sandbox),
                serde_json::json!({ "type": turn_type })
            );
        }
    }

    #[test]
    fn respostas_de_aprovacao_preservam_id_jsonrpc_e_decisao() {
        let original = serde_json::json!(42);
        let key = super::approval_key(&original);
        let mut pending = std::collections::HashMap::new();
        pending.insert(key.clone(), original.clone());
        assert_eq!(pending.remove(&key), Some(original));
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::Allow),
            "accept"
        );
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::AllowAlways),
            "acceptForSession"
        );
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::Deny),
            "decline"
        );
    }

    #[test]
    fn menção_existente_vira_user_input_mention_e_mantem_texto() {
        let dir = std::env::temp_dir().join(format!(
            "prumo-codex-mention-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("arquivo.rs"), "fn main() {}").unwrap();
        let inputs = user_inputs(
            "Veja @arquivo.rs por favor",
            &[],
            &dir,
            &mut Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(inputs[0]["text"], "Veja ");
        assert_eq!(inputs[1]["type"], "mention");
        assert_eq!(inputs[1]["name"], "arquivo.rs");
        assert_eq!(inputs[2]["text"], " por favor");
        let _ = std::fs::remove_dir_all(dir);
    }
}
