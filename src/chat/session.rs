//! Uma conversa aberta no chat: o processo do `claude`, a transcrição ao vivo, a fila e as
//! aprovações pendentes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::json;

use super::process::{ClaudeProcess, Incoming, Options};
use super::protocol::{self, Event, PermissionRequest, RateLimit};
use crate::sources::claude_transcript::{self, DiffLine, Item, Live};

/// Aprovação esperando resposta, já com o resumo e o diff para o cartão.
pub struct Approval {
    pub req: PermissionRequest,
    pub summary: String,
    pub detail: String,
    pub diff: Option<Vec<DiffLine>>,
    /// Motivo digitado ao negar.
    pub reason: String,
}

pub enum Answer {
    Allow,
    AllowAlways,
    Deny,
}

/// O que a sessão avisa ao app depois de ler os eventos.
pub enum Notice {
    TurnDone { failed: bool },
    NeedsApproval,
    RateLimit(RateLimit),
}

pub struct ChatSession {
    pub id: String,
    pub cwd: PathBuf,
    /// Ainda não existe arquivo da sessão: o processo nasce com `--session-id`.
    pub is_new: bool,
    process: Option<ClaudeProcess>,
    pub running: bool,
    pub live: Live,
    /// Texto da resposta chegando aos pedaços.
    pub streaming: Option<String>,
    pub approvals: Vec<Approval>,
    pub queue: VecDeque<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    /// Modelo em uso, informado pelo `claude` no início do turno.
    pub active_model: Option<String>,
    /// Tokens usados e janela de contexto.
    pub context: Option<(u64, u64)>,
    context_request: Option<String>,
    /// Modelo ou esforço mudaram: o processo é reaberto antes da próxima mensagem.
    restart_pending: bool,
    pub error: Option<String>,
    pub last_activity: Instant,
    /// Terminou um turno que o usuário ainda não viu.
    pub unseen: bool,
    pub draft: String,
}

impl ChatSession {
    pub fn new(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        history: Vec<Item>,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
    ) -> Self {
        let live = Live::new(history, &cwd);
        Self {
            id,
            cwd,
            is_new,
            process: None,
            running: false,
            live,
            streaming: None,
            approvals: Vec::new(),
            queue: VecDeque::new(),
            model,
            effort,
            mode,
            active_model: None,
            context: None,
            context_request: None,
            restart_pending: false,
            error: None,
            last_activity: Instant::now(),
            unseen: false,
            draft: String::new(),
        }
    }

    /// Envia a mensagem, ou põe na fila se um turno está rodando.
    pub fn send(&mut self, text: String, ctx: &egui::Context) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.running {
            self.queue.push_back(text);
            return;
        }
        self.start_turn(text, ctx);
    }

    fn start_turn(&mut self, text: String, ctx: &egui::Context) {
        self.error = None;
        if self.restart_pending {
            self.process = None;
            self.restart_pending = false;
        }
        if self.process.is_none() {
            let opts = Options {
                cwd: self.cwd.clone(),
                session_id: self.id.clone(),
                resume: !self.is_new,
                model: self.model.clone(),
                effort: self.effort.clone(),
                permission_mode: self.mode.clone(),
            };
            match ClaudeProcess::spawn(&opts, ctx) {
                Ok(p) => {
                    self.process = Some(p);
                    // Daqui em diante o arquivo existe: reabrir é com --resume.
                    self.is_new = false;
                }
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    return;
                }
            }
        }
        let line = protocol::user_message(&text);
        if let Err(e) = self.process.as_mut().map(|p| p.send(&line)).transpose() {
            self.fail(format!("Não foi possível enviar a mensagem: {e}"));
            return;
        }
        self.live.items.push(Item::User { text, images: 0 });
        self.running = true;
        self.last_activity = Instant::now();
    }

    pub fn interrupt(&mut self) {
        if let Some(p) = &mut self.process
            && self.running
        {
            let _ = p.control(json!({ "subtype": "interrupt" }));
        }
    }

    pub fn answer(&mut self, index: usize, answer: Answer) {
        if index >= self.approvals.len() {
            return;
        }
        let approval = self.approvals.remove(index);
        let line = match answer {
            Answer::Allow => protocol::allow(&approval.req, false),
            Answer::AllowAlways => protocol::allow(&approval.req, true),
            Answer::Deny => protocol::deny(&approval.req, &approval.reason),
        };
        if let Some(p) = &mut self.process {
            let _ = p.send(&line);
        }
        self.last_activity = Instant::now();
    }

    pub fn set_mode(&mut self, mode: &str) {
        self.mode = mode.to_string();
        if let Some(p) = &mut self.process {
            let _ = p.control(json!({ "subtype": "set_permission_mode", "mode": mode }));
        }
    }

    /// Modelo e esforço valem a partir do próximo processo; com um processo vivo, ele é reaberto
    /// (com `--resume`) antes da próxima mensagem.
    pub fn set_model_effort(&mut self, model: Option<String>, effort: Option<String>) {
        if model == self.model && effort == self.effort {
            return;
        }
        self.model = model;
        self.effort = effort;
        if self.process.is_some() {
            if self.running {
                self.restart_pending = true;
            } else {
                self.process = None;
            }
        }
    }

    pub fn cancel_queued(&mut self, index: usize) {
        if index < self.queue.len() {
            self.queue.remove(index);
        }
    }

    /// Encerra o processo se está parado há mais que `idle`. Nunca com turno rodando.
    pub fn reap_idle(&mut self, idle: Duration) {
        if self.process.is_some()
            && !self.running
            && self.approvals.is_empty()
            && self.last_activity.elapsed() > idle
        {
            self.process = None;
        }
    }

    pub fn shutdown(&mut self) {
        self.process = None;
        self.running = false;
        self.approvals.clear();
        self.streaming = None;
    }

    fn fail(&mut self, message: String) {
        self.error = Some(message);
        self.shutdown();
    }

    /// Lê os eventos que chegaram. Chamado a cada quadro.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<Notice> {
        let mut notices = Vec::new();
        while let Some(p) = &self.process {
            let Ok(incoming) = p.rx.try_recv() else {
                break;
            };
            self.last_activity = Instant::now();
            match incoming {
                Incoming::Event(event) => self.handle(event, ctx, &mut notices),
                Incoming::Exited(stderr) => {
                    let was_running = self.running;
                    self.shutdown();
                    if was_running {
                        let detail = if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", stderr.lines().last().unwrap_or_default())
                        };
                        self.error = Some(format!("O claude terminou no meio do turno{detail}"));
                        notices.push(Notice::TurnDone { failed: true });
                    }
                }
            }
        }
        notices
    }

    fn handle(&mut self, event: Event, ctx: &egui::Context, notices: &mut Vec<Notice>) {
        match event {
            Event::Init {
                model,
                permission_mode,
                ..
            } => {
                self.active_model = Some(model);
                self.mode = permission_mode;
            }
            Event::PermissionMode(mode) => self.mode = mode,
            Event::TextStart => self.streaming = Some(String::new()),
            Event::TextDelta(t) => self.streaming.get_or_insert_default().push_str(&t),
            Event::Assistant(v) => {
                // O bloco completo substitui o texto parcial.
                self.streaming = None;
                self.live.push(&v);
            }
            Event::User(v) => self.live.push(&v),
            Event::Permission(req) => {
                let cwd = self.cwd.clone();
                let summary = claude_transcript::summarize(&req.tool_name, &req.input, &cwd);
                self.approvals.push(Approval {
                    summary,
                    detail: claude_transcript::format_input(&req.tool_name, &req.input),
                    diff: claude_transcript::diff_for(&req.tool_name, &req.input),
                    reason: String::new(),
                    req,
                });
                notices.push(Notice::NeedsApproval);
            }
            Event::ControlResponse {
                request_id,
                response,
            } => {
                if self.context_request.as_deref() == Some(request_id.as_str()) {
                    self.context_request = None;
                    if let (Some(total), Some(max)) = (
                        response.get("totalTokens").and_then(|v| v.as_u64()),
                        response.get("maxTokens").and_then(|v| v.as_u64()),
                    ) {
                        self.context = Some((total, max));
                    }
                }
            }
            Event::RateLimit(rl) => notices.push(Notice::RateLimit(rl)),
            Event::Result {
                is_error,
                subtype,
                errors,
            } => {
                self.running = false;
                self.streaming = None;
                self.approvals.clear();
                // Interrupção já aparece como aviso na transcrição; outros erros vão para o topo.
                if is_error && subtype != "error_during_execution" {
                    self.error = Some(if errors.is_empty() {
                        format!("O turno terminou com erro ({subtype})")
                    } else {
                        errors.join("\n")
                    });
                }
                if let Some(p) = &mut self.process {
                    self.context_request =
                        p.control(json!({ "subtype": "get_context_usage" })).ok();
                }
                notices.push(Notice::TurnDone { failed: is_error });
                if let Some(next) = self.queue.pop_front() {
                    self.start_turn(next, ctx);
                }
            }
        }
    }
}
