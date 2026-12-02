//! Uma conversa aberta no chat: o processo do `claude`, a transcrição ao vivo, a fila e as
//! aprovações pendentes.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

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
    /// Apareceram mensagens no arquivo da sessão que não vieram deste chat (terminal).
    pub changed_outside: bool,
    file: Option<PathBuf>,
    /// Última versão conhecida do arquivo: (mtime, tamanho, mensagens).
    known: Option<(SystemTime, u64, usize)>,
    last_check: Instant,
}

/// Depois do último evento, escritas no arquivo ainda são do próprio chat por este tempo.
const OWN_WRITES: Duration = Duration::from_secs(5);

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
            changed_outside: false,
            file: None,
            known: None,
            last_check: Instant::now(),
        }
    }

    /// Confere (no máximo uma vez por segundo) se o arquivo da sessão ganhou mensagens que não
    /// vieram deste chat. Escritas que não são mensagens (título, estado) não contam.
    pub fn check_outside(&mut self, projects_dir: &Path) {
        if self.last_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_check = Instant::now();
        if self.file.is_none() {
            self.file =
                crate::sources::claude_transcript::find_session_file(projects_dir, &self.id);
        }
        let Some(path) = &self.file else {
            return;
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let stamp = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if self.known.is_some_and(|(m, l, _)| (m, l) == stamp) {
            return;
        }
        let count = count_messages(path);
        let busy =
            self.running || !self.approvals.is_empty() || self.last_activity.elapsed() < OWN_WRITES;
        if let Some((_, _, before)) = self.known
            && !busy
            && count > before
        {
            self.changed_outside = true;
        }
        self.known = Some((stamp.0, stamp.1, count));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn session(id: &str) -> ChatSession {
        ChatSession::new(
            id.into(),
            PathBuf::from("."),
            false,
            Vec::new(),
            None,
            None,
            "default".into(),
        )
    }

    fn append(path: &Path, line: &str) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "{line}").unwrap();
    }

    #[test]
    fn mensagem_de_fora_acende_o_aviso_mas_titulo_nao() {
        let dir = std::env::temp_dir().join(format!("prumo-fora-{}", std::process::id()));
        let projeto = dir.join("proj");
        std::fs::create_dir_all(&projeto).unwrap();
        let file = projeto.join("s1.jsonl");
        append(
            &file,
            r#"{"uuid":"a","type":"user","message":{"content":"oi"}}"#,
        );

        let mut chat = session("s1");
        let old = Instant::now() - Duration::from_secs(60);
        chat.last_activity = old;
        chat.last_check = old;
        chat.check_outside(&dir);
        assert!(!chat.changed_outside, "primeira leitura só registra");

        // O título gerado depois do turno não é mensagem.
        append(&file, r#"{"type":"custom-title","customTitle":"x"}"#);
        chat.last_check = old;
        chat.check_outside(&dir);
        assert!(!chat.changed_outside);

        // Escrita do próprio chat (atividade recente) também não conta.
        append(
            &file,
            r#"{"uuid":"b","type":"assistant","message":{"content":[]}}"#,
        );
        chat.last_activity = Instant::now();
        chat.last_check = old;
        chat.check_outside(&dir);
        assert!(!chat.changed_outside);

        // Mensagem nova com o chat parado: veio de fora.
        append(
            &file,
            r#"{"uuid":"c","type":"user","message":{"content":"do terminal"}}"#,
        );
        chat.last_activity = old;
        chat.last_check = old;
        chat.check_outside(&dir);
        assert!(chat.changed_outside);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
