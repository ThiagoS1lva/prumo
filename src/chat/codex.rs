//! Backend de chat Codex: um app-server exclusivo por conversa.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use serde_json::{Value, json};

use super::attachment::Attachment;
use super::backend::{Answer, BackendEvent, ChatBackend, SelectOption, SessionConfig};
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

pub struct CodexBackend {
    id: String,
    cwd: PathBuf,
    binary: Option<PathBuf>,
    rpc: Option<crate::sources::codex_rpc::CodexRpc>,
    items: Vec<Item>,
    is_new: bool,
    turn_started: bool,
    turn_id: Option<String>,
    report_id: bool,
}

impl CodexBackend {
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
            turn_started: false,
            turn_id: None,
            report_id: false,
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
        if cfg.is_new || self.is_new {
            let mut params =
                json!({ "cwd": cfg.cwd, "approvalPolicy": "on-request", "sandbox": "read-only" });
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
            rpc.request("thread/resume", json!({ "threadId": self.id, "cwd": cfg.cwd, "approvalPolicy": "on-request", "sandbox": "read-only" }), Duration::from_secs(20))?;
        }
        self.cwd = cfg.cwd.clone();
        self.rpc = Some(rpc);
        Ok(())
    }
}

impl ChatBackend for CodexBackend {
    fn provider(&self) -> Provider {
        Provider::Codex
    }
    fn is_alive(&self) -> bool {
        self.rpc.is_some()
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
        if !images.is_empty() {
            anyhow::bail!("O envio de imagens pelo Codex estará disponível na próxima etapa");
        }
        self.open(cfg, ctx)?;
        let rpc = self.rpc.as_mut().expect("app-server iniciado");
        let mut params = json!({ "threadId": self.id, "input": [{ "type": "text", "text": text }], "approvalPolicy": "on-request", "sandboxPolicy": "read-only" });
        if let Some(model) = &cfg.model {
            params["model"] = json!(model);
        }
        let turn = rpc.request("turn/start", params, Duration::from_secs(20))?;
        self.turn_id = turn
            .get("turn")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.turn_started = self.turn_id.is_some();
        Ok(())
    }

    fn interrupt(&mut self) {
        if let (Some(rpc), Some(turn_id)) = (&mut self.rpc, &self.turn_id) {
            let _ = rpc.request(
                "turn/interrupt",
                json!({"threadId": self.id, "turnId": turn_id}),
                Duration::from_secs(3),
            );
        }
    }
    fn answer_approval(&mut self, _approval_id: &str, _answer: Answer, _reason: &str) {}
    fn set_mode(&mut self, _mode: &str, _running: bool) {}
    fn set_model_effort(&mut self, _model: Option<&str>, _effort: Option<&str>, _running: bool) {}
    fn shutdown(&mut self) {
        if let Some(mut rpc) = self.rpc.take() {
            rpc.shutdown();
        }
        self.turn_started = false;
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let Some(rpc) = &mut self.rpc else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if self.report_id {
            out.push(BackendEvent::SessionId(self.id.clone()));
            self.report_id = false;
        }
        for notification in rpc.take_notifications() {
            let method = notification
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let params = &notification["params"];
            match method {
                "turn/started" => {
                    self.turn_started = true;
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
                "item/completed" => {
                    if let Some(item) =
                        crate::sources::codex_transcript::parse_item(&params["item"])
                        && !matches!(item, Item::User { .. })
                    {
                        self.items.push(item);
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
                    let status = turn
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let error = turn
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.turn_started = false;
                    self.turn_id = None;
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
                        detail: Some(message.clone()),
                    });
                    out.push(BackendEvent::TurnDone {
                        failed: true,
                        error: Some(message),
                    });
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
                let _ = rpc.respond_error(
                    id,
                    -32601,
                    &format!("Pedido {method} ainda não suportado pelo Prumo"),
                );
            }
        }
        out
    }
    fn check_outside(&mut self, _busy: bool) -> bool {
        false
    }
    fn available_models(&self) -> Vec<SelectOption> {
        vec![SelectOption {
            value: None,
            label: "Padrão do Codex".into(),
        }]
    }
    fn available_efforts(&self) -> Vec<SelectOption> {
        vec![]
    }
    fn supports_images(&self) -> bool {
        false
    }
}
