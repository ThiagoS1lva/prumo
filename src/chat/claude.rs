//! Adaptador de chat do Claude Code (`claude -p` em modo `stream-json`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use serde_json::json;

use super::backend::{
    Answer, Approval, BackendEvent, ChatBackend, SelectOption, SessionConfig, SlashCommand,
};
use super::process::{ClaudeProcess, Incoming, Options};
use super::protocol::{self, Event, PermissionRequest};
use super::{EFFORTS, MODELS};
use crate::model::Provider;
use crate::sources::claude_transcript::{self, Item, Live};
use crate::sources::commands;

pub struct ClaudeBackend {
    id: String,
    cwd: PathBuf,
    process: Option<ClaudeProcess>,
    live: Live,
    pending_approvals: HashMap<String, PermissionRequest>,
    context_request: Option<String>,
    /// Comandos `/` e skills devolvidos no `control_response` do `initialize`.
    commands: Vec<SlashCommand>,
    /// Modelo ou esforço mudaram durante um turno: reabre o processo antes da próxima mensagem.
    restart_pending: bool,
    projects_dir: Option<PathBuf>,
    file: Option<PathBuf>,
    /// Última versão conhecida do JSONL: (mtime, tamanho, mensagens).
    known: Option<(SystemTime, u64, usize)>,
    last_check: Instant,
}

impl ClaudeBackend {
    pub fn new(id: String, cwd: PathBuf, history: Vec<Item>) -> Self {
        let projects_dir =
            crate::sources::claude_sessions::claude_dir().map(|d| d.join("projects"));
        Self::with_projects_dir(id, cwd, history, projects_dir)
    }

    pub(crate) fn with_projects_dir(
        id: String,
        cwd: PathBuf,
        history: Vec<Item>,
        projects_dir: Option<PathBuf>,
    ) -> Self {
        let live = Live::new(history, &cwd);
        Self {
            id,
            cwd,
            process: None,
            live,
            pending_approvals: HashMap::new(),
            context_request: None,
            commands: Vec::new(),
            restart_pending: false,
            projects_dir,
            file: None,
            known: None,
            last_check: Instant::now(),
        }
    }

    #[cfg(test)]
    pub(crate) fn reset_check_timer(&mut self) {
        self.last_check = Instant::now() - Duration::from_secs(60);
    }

    fn handle_event(&mut self, event: Event, out: &mut Vec<BackendEvent>) {
        match event {
            Event::Init {
                model,
                permission_mode,
                ..
            } => {
                out.push(BackendEvent::ActiveModel(model));
                out.push(BackendEvent::ModeChanged(permission_mode));
            }
            Event::PermissionMode(mode) => out.push(BackendEvent::ModeChanged(mode)),
            Event::TextStart => out.push(BackendEvent::StreamingReset),
            Event::TextDelta(t) => out.push(BackendEvent::StreamingDelta(t)),
            Event::Assistant(v) => {
                self.live.push(&v);
                out.push(BackendEvent::StreamingClear);
            }
            Event::User(v) => self.live.push(&v),
            Event::Permission(req) => {
                let summary = claude_transcript::summarize(&req.tool_name, &req.input, &self.cwd);
                let detail = claude_transcript::format_input(&req.tool_name, &req.input);
                let diff = claude_transcript::diff_for(&req.tool_name, &req.input);
                let id = req.request_id.clone();
                self.pending_approvals.insert(id.clone(), req);
                out.push(BackendEvent::Approval(Approval {
                    id,
                    summary,
                    detail,
                    diff,
                    reason: String::new(),
                    can_allow_always: true,
                    supports_reason: true,
                }));
            }
            Event::ControlResponse {
                request_id,
                response,
            } => {
                let is_init = self
                    .process
                    .as_ref()
                    .is_some_and(|p| p.init_request_id == request_id);
                if is_init {
                    let cmds = commands::parse_claude_commands(&response);
                    if !cmds.is_empty() {
                        self.commands = cmds.clone();
                        out.push(BackendEvent::Commands(cmds));
                    }
                }
                if self.context_request.as_deref() == Some(request_id.as_str()) {
                    self.context_request = None;
                    if let (Some(total), Some(max)) = (
                        response.get("totalTokens").and_then(|v| v.as_u64()),
                        response.get("maxTokens").and_then(|v| v.as_u64()),
                    ) {
                        out.push(BackendEvent::Context(total, max));
                    }
                }
            }
            Event::RateLimit(rl) => out.push(BackendEvent::RateLimit(rl)),
            Event::Result {
                is_error,
                subtype,
                errors,
            } => {
                self.pending_approvals.clear();
                // Interrupção já aparece como aviso na transcrição; outros erros vão para o topo.
                let error = if is_error && subtype != "error_during_execution" {
                    Some(if errors.is_empty() {
                        format!("O turno terminou com erro ({subtype})")
                    } else {
                        errors.join("\n")
                    })
                } else {
                    None
                };
                if let Some(p) = &mut self.process {
                    self.context_request =
                        p.control(json!({ "subtype": "get_context_usage" })).ok();
                }
                out.push(BackendEvent::TurnDone {
                    failed: is_error,
                    error,
                });
            }
        }
    }
}

impl ChatBackend for ClaudeBackend {
    fn provider(&self) -> Provider {
        Provider::Claude
    }

    fn is_alive(&self) -> bool {
        self.process.is_some()
    }

    fn items(&self) -> &[Item] {
        &self.live.items
    }

    fn push_user_message(&mut self, text: String) {
        self.live.items.push(Item::User { text, images: 0 });
    }

    fn send_turn(
        &mut self,
        text: &str,
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if self.restart_pending {
            self.process = None;
            self.restart_pending = false;
        }
        if self.process.is_none() {
            let opts = Options {
                cwd: cfg.cwd.clone(),
                session_id: cfg.session_id.clone(),
                resume: !cfg.is_new,
                model: cfg.model.clone(),
                effort: cfg.effort.clone(),
                permission_mode: cfg.mode.clone(),
            };
            self.process = Some(ClaudeProcess::spawn(&opts, ctx)?);
        }
        let line = protocol::user_message(text);
        if let Some(p) = &mut self.process {
            p.send(&line)
                .map_err(|e| anyhow::anyhow!("Não foi possível enviar a mensagem: {e}"))?;
        }
        Ok(())
    }

    fn interrupt(&mut self) {
        if let Some(p) = &mut self.process {
            let _ = p.control(json!({ "subtype": "interrupt" }));
        }
    }

    fn answer_approval(&mut self, approval_id: &str, answer: Answer, reason: &str) {
        let Some(req) = self.pending_approvals.remove(approval_id) else {
            return;
        };
        let line = match answer {
            Answer::Allow => protocol::allow(&req, false),
            Answer::AllowAlways => protocol::allow(&req, true),
            Answer::Deny => protocol::deny(&req, reason),
        };
        if let Some(p) = &mut self.process {
            let _ = p.send(&line);
        }
    }

    fn set_mode(&mut self, mode: &str, _running: bool) {
        if let Some(p) = &mut self.process {
            let _ = p.control(json!({ "subtype": "set_permission_mode", "mode": mode }));
        }
    }

    fn set_model_effort(&mut self, _model: Option<&str>, _effort: Option<&str>, running: bool) {
        if self.process.is_some() {
            if running {
                self.restart_pending = true;
            } else {
                self.process = None;
            }
        }
    }

    fn shutdown(&mut self) {
        self.process = None;
        self.pending_approvals.clear();
        self.context_request = None;
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut events = Vec::new();
        while let Some(p) = &self.process {
            let Ok(incoming) = p.rx.try_recv() else {
                break;
            };
            match incoming {
                Incoming::Event(event) => self.handle_event(event, &mut events),
                Incoming::Exited(stderr) => {
                    self.shutdown();
                    events.push(BackendEvent::Exited(stderr));
                }
            }
        }
        events
    }

    fn check_outside(&mut self, busy: bool) -> bool {
        if self.last_check.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.last_check = Instant::now();
        let Some(projects_dir) = &self.projects_dir else {
            return false;
        };
        if self.file.is_none() {
            self.file = claude_transcript::find_session_file(projects_dir, &self.id);
        }
        let Some(path) = &self.file else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let stamp = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if self.known.is_some_and(|(m, l, _)| (m, l) == stamp) {
            return false;
        }
        let count = count_messages(path);
        let changed = self
            .known
            .is_some_and(|(_, _, before)| !busy && count > before);
        self.known = Some((stamp.0, stamp.1, count));
        changed
    }

    fn available_models(&self) -> Vec<SelectOption> {
        MODELS
            .iter()
            .map(|(value, label)| SelectOption {
                value: value.map(str::to_string),
                label: (*label).to_string(),
            })
            .collect()
    }

    fn available_efforts(&self) -> Vec<SelectOption> {
        EFFORTS
            .iter()
            .map(|(value, label)| SelectOption {
                value: value.map(str::to_string),
                label: (*label).to_string(),
            })
            .collect()
    }

    fn available_commands(&self) -> &[SlashCommand] {
        &self.commands
    }
}

/// Mensagens (linhas `user`/`assistant`) gravadas no arquivo da sessão.
fn count_messages(path: &Path) -> usize {
    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|l| {
            l.contains("\"uuid\":")
                && (l.contains("\"type\":\"user\"") || l.contains("\"type\":\"assistant\""))
        })
        .count()
}
