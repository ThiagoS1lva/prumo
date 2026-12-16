//! Uma conversa aberta no chat: estado comum (fila, aprovações, texto parcial, avisos)
//! independente do provider, delegando processo e protocolo ao `ChatBackend`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;

use super::acp::AcpBackend;
use super::attachment::{Attachment, PendingAttachment};
pub use super::backend::{Answer, Approval, SelectOption, SlashCommand};
use super::backend::{BackendEvent, ChatBackend, CodexAction, ContextBreakdown, SessionConfig};
use super::claude::ClaudeBackend;
use super::codex::CodexBackend;
use super::codex_protocol::SkillInvocation;
use super::pending;
use super::protocol::RateLimit;
use super::tasks::TaskTracker;
use crate::model::Provider;
use crate::sources::claude_transcript::Item;
use crate::sources::mcp::{self, LiveMcpStatus};

/// Trecho citado de uma mensagem anterior, anexado ao compositor com comentário opcional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub text: String,
    pub comment: String,
}

impl Quote {
    /// Formata uma lista de citações + texto do compositor no prompt enviado ao agente.
    pub fn compose(quotes: &[Self], draft: &str) -> String {
        let mut parts = Vec::new();
        for q in quotes {
            let quoted: String = q
                .text
                .trim()
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            if q.comment.trim().is_empty() {
                parts.push(quoted);
            } else {
                parts.push(format!("{quoted}\n\n{}", q.comment.trim()));
            }
        }
        let draft = draft.trim();
        if !draft.is_empty() {
            parts.push(draft.to_string());
        }
        parts.join("\n\n")
    }
}

/// Mensagem pronta para enviar (ou esperando na fila).
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub text: String,
    /// Texto alternativo exibido no balão do usuário (quando `text` carrega instruções internas
    /// da orquestração que não devem poluir a transcrição).
    pub display_text: Option<String>,
    pub images: Vec<Attachment>,
    pub skill: Option<SkillInvocation>,
}

/// O que a sessão avisa ao app depois de ler os eventos.
pub enum Notice {
    TurnDone {
        failed: bool,
    },
    /// Chegou um pedido; o app diz o que o agente espera no idioma da interface
    /// (`RequestKind::waiting_text_for`).
    NeedsApproval(crate::chat::request::RequestKind),
    RateLimit(RateLimit),
    Usage(Provider, crate::model::ProviderUsage),
    Commands(Vec<SlashCommand>),
    McpStatus(Vec<LiveMcpStatus>),
}

pub struct ChatSession {
    pub provider: Provider,
    /// Conta isolada do Antigravity (`None` = conta padrão ou outro provider).
    pub agy_account: Option<String>,
    pub id: String,
    pub cwd: PathBuf,
    /// Ainda não existe conversa persistida pelo provider.
    pub is_new: bool,
    backend: Box<dyn ChatBackend>,
    pub running: bool,
    /// Carregando histórico inicial (ex.: `session/load` do ACP).
    pub loading: bool,
    /// Texto da resposta chegando aos pedaços.
    pub streaming: Option<String>,
    pub approvals: Vec<Approval>,
    pub queue: VecDeque<Outgoing>,
    /// Mensagem do Codex aguardando confirmação de envio ou uma nova tentativa.
    pub pending_send: Option<Outgoing>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub previous_agent: Option<String>,
    /// Login do OpenCode em andamento, pedido por esta conversa.
    pub auth_login: bool,
    /// Modelo em uso, informado pelo provider no início do turno.
    pub active_model: Option<String>,
    /// Título atualizado ao vivo pelo provider, quando houver.
    pub title: Option<String>,
    /// Tokens usados e janela de contexto.
    pub context: Option<(u64, u64)>,
    /// Total de tokens da conversa informado pelo provider (só o Codex informa).
    pub thread_tokens: Option<u64>,
    pub context_breakdown: Option<ContextBreakdown>,
    /// Estado do cache de prompt (Claude).
    pub cache: Option<super::cache_ttl::CacheState>,
    /// Usuário dispensou o aviso de cache expirado nesta conversa até o próximo turno.
    pub cache_warn_dismissed: bool,
    /// Tentou enviar com cache expirado e contexto grande: aguardando confirmação.
    pub cache_warn_confirming: bool,
    pub error: Option<String>,
    pub last_activity: Instant,
    /// Terminou um turno que o usuário ainda não viu.
    pub unseen: bool,
    pub draft: String,
    pub draft_skill: Option<SkillInvocation>,
    /// Trechos citados anexados à próxima mensagem.
    pub quotes: Vec<Quote>,
    /// Imagens anexadas à próxima mensagem (em preparo ou prontas).
    pub attachments: Vec<PendingAttachment>,
    /// Apareceram mensagens gravadas fora deste chat (ex.: no terminal).
    pub changed_outside: bool,
    /// Servidores MCP do Claude desabilitados neste projeto.
    pub mcp_disabled: Vec<String>,
    /// Servidores MCP do Antigravity injetados só neste projeto.
    pub mcp_enabled: Vec<String>,
    /// Servidores MCP que pediram login nesta sessão (faixa acima do compositor).
    pub mcp_needs_auth: Vec<String>,
    /// Tarefas e subagentes em background desta sessão.
    pub tasks: TaskTracker,
    /// Servidores MCP só desta sessão (ponte da orquestração); valem ao abrir o processo.
    pub private_mcp: Vec<super::backend::PrivateMcp>,
}

/// Depois do último evento, escritas no disco ainda são do próprio chat por este tempo.
const OWN_WRITES: Duration = Duration::from_secs(5);

impl ChatSession {
    pub fn new(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        backend: Box<dyn ChatBackend>,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
    ) -> Self {
        Self {
            provider: backend.provider(),
            agy_account: None,
            id,
            cwd,
            is_new,
            backend,
            running: false,
            loading: false,
            streaming: None,
            approvals: Vec::new(),
            queue: VecDeque::new(),
            pending_send: None,
            model,
            effort,
            previous_agent: None,
            auth_login: false,
            mode,
            active_model: None,
            title: None,
            context: None,
            thread_tokens: None,
            context_breakdown: None,
            cache: None,
            cache_warn_dismissed: false,
            cache_warn_confirming: false,
            error: None,
            last_activity: Instant::now(),
            unseen: false,
            draft: String::new(),
            draft_skill: None,
            quotes: Vec::new(),
            attachments: Vec::new(),
            changed_outside: false,
            mcp_disabled: Vec::new(),
            mcp_enabled: Vec::new(),
            mcp_needs_auth: Vec::new(),
            tasks: TaskTracker::default(),
            private_mcp: Vec::new(),
        }
    }

    pub fn new_claude(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        history: Vec<Item>,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
    ) -> Self {
        let backend = Box::new(ClaudeBackend::new(id.clone(), cwd.clone(), history));
        Self::new(id, cwd, is_new, backend, model, effort, mode)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_antigravity(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        history: Vec<Item>,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
        account_id: Option<String>,
    ) -> Self {
        let backend = Box::new(
            AcpBackend::new(
                id.clone(),
                cwd.clone(),
                is_new,
                model.clone(),
                effort.clone(),
                mode.clone(),
                account_id.clone(),
            )
            .with_history(history),
        );
        let mut session = Self::new(id, cwd, is_new, backend, model, effort, mode);
        session.agy_account = account_id;
        session
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_codex(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        history: Vec<Item>,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
        binary: Option<PathBuf>,
    ) -> Self {
        let backend = Box::new(CodexBackend::new(
            id.clone(),
            cwd.clone(),
            is_new,
            history,
            binary,
        ));
        Self::new(id, cwd, is_new, backend, model, effort, mode)
    }

    pub fn start_load(&mut self, ctx: &egui::Context) {
        self.error = None;
        self.loading = true;
        let cfg = SessionConfig {
            is_new: false,
            ..self.config()
        };
        if let Err(e) = self.backend.start_load(&cfg, ctx) {
            self.fail(format!("{e:#}"));
        }
    }

    pub fn live_stats(&self) -> Option<&super::opencode::LiveStats> {
        self.backend.live_stats()
    }

    pub fn agents(&self) -> &[(String, String)] {
        self.backend.agents()
    }

    pub fn streaming_thought(&self) -> Option<&str> {
        self.backend.streaming_thought()
    }

    pub fn items(&self) -> &[Item] {
        self.backend.items()
    }

    pub(crate) fn uses_working_directory(&self) -> bool {
        self.backend.is_alive()
            || self.loading
            || self.running
            || self.pending_send.is_some()
            || !self.queue.is_empty()
            || self.tasks.has_active()
    }

    pub fn available_models(&self) -> Vec<SelectOption> {
        self.backend.available_models()
    }

    pub fn available_efforts(&self) -> Vec<SelectOption> {
        self.backend.available_efforts()
    }

    pub fn available_commands(&self) -> &[SlashCommand] {
        self.backend.available_commands()
    }

    pub fn supports_images(&self) -> bool {
        self.backend.supports_images()
    }

    /// Confere (com throttle do adaptador) se a conversa ganhou mensagens fora do Prumo.
    pub fn check_outside(&mut self) {
        let busy =
            self.running || !self.approvals.is_empty() || self.last_activity.elapsed() < OWN_WRITES;
        if self.backend.check_outside(busy) {
            self.changed_outside = true;
        }
    }

    /// Envia a mensagem, ou põe na fila se um turno está rodando.
    pub fn send(&mut self, msg: Outgoing, ctx: &egui::Context) {
        let msg = Outgoing {
            text: msg.text.trim().to_string(),
            display_text: msg
                .display_text
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            images: msg.images,
            skill: msg.skill,
        };
        if msg.text.is_empty() && msg.images.is_empty() {
            return;
        }
        if self.running || self.pending_send.is_some() {
            self.queue.push_back(msg);
            return;
        }
        self.start_turn(msg, ctx);
    }

    fn config(&self) -> SessionConfig {
        SessionConfig {
            cwd: self.cwd.clone(),
            session_id: self.id.clone(),
            is_new: self.is_new,
            model: self.model.clone(),
            effort: self.effort.clone(),
            mode: self.mode.clone(),
            mcp_disabled: self.mcp_disabled.clone(),
            mcp_enabled: self.mcp_enabled.clone(),
            agy_account: self.agy_account.clone(),
            skill: None,
            private_mcp: self.private_mcp.clone(),
        }
    }

    pub fn run_codex_action(&mut self, action: CodexAction, ctx: &egui::Context) -> bool {
        if self.running || self.pending_send.is_some() {
            self.error = Some("Aguarde o fim do turno para executar este comando.".into());
            return false;
        }
        if matches!(action, CodexAction::Compact) && self.is_new {
            self.error = Some("Envie uma mensagem antes de compactar a conversa.".into());
            return false;
        }

        let cfg = self.config();
        if let Err(error) = self.backend.run_codex_action(action, &cfg, ctx) {
            self.error = Some(format!("{error:#}"));
            return false;
        }
        self.error = None;
        self.running = true;
        self.last_activity = Instant::now();
        true
    }

    fn start_turn(&mut self, msg: Outgoing, ctx: &egui::Context) {
        self.error = None;
        let cfg = SessionConfig {
            skill: msg.skill.clone(),
            ..self.config()
        };
        let result = self.backend.send_turn(&msg.text, &msg.images, &cfg, ctx);
        if self.provider == Provider::Codex {
            self.pending_send = Some(msg);
            self.running = result.is_ok();
            self.error = result.err().map(|error| format!("{error:#}"));
            self.last_activity = Instant::now();
            ctx.request_repaint();
        } else {
            if let Err(e) = result {
                self.fail(format!("{e:#}"));
                return;
            }
            self.accept_send(msg);
        }
    }

    fn accept_send(&mut self, msg: Outgoing) {
        // Daqui em diante a sessão já existe: reabrir retoma a conversa.
        self.is_new = false;
        let visible = msg.display_text.unwrap_or(msg.text);
        self.backend.push_user_message(visible, msg.images);
        self.running = true;
        self.last_activity = Instant::now();
    }

    /// Depois do login: reabre o processo e reenvia o prompt recusado por falta de login.
    pub fn retry_after_login(&mut self, ctx: &egui::Context) {
        if self.running {
            return;
        }
        let Some((text, images)) = self.backend.take_auth_retry() else {
            return self.retry_send(ctx);
        };
        self.backend.shutdown();
        let cfg = self.config();
        match self.backend.send_turn(&text, &images, &cfg, ctx) {
            Ok(()) => {
                self.running = true;
                self.last_activity = Instant::now();
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    pub fn retry_send(&mut self, ctx: &egui::Context) {
        if !self.running
            && let Some(msg) = self.pending_send.take()
        {
            self.start_turn(msg, ctx);
        }
    }

    pub fn discard_send(&mut self, ctx: &egui::Context) {
        if !self.running && self.pending_send.take().is_some() {
            self.error = None;
            if let Some(next) = self.queue.pop_front() {
                self.start_turn(next, ctx);
            }
        }
    }

    pub fn interrupt(&mut self) {
        if self.running {
            self.backend.interrupt();
        }
    }

    #[allow(dead_code)]
    pub fn stop_task(&mut self, task_id: &str) {
        self.backend.stop_task(task_id);
    }

    pub fn answer(&mut self, index: usize, answer: Answer, ctx: &egui::Context) {
        if index >= self.approvals.len() {
            return;
        }
        let approval = self.approvals.remove(index);
        self.last_activity = Instant::now();
        if self.provider == Provider::Claude {
            pending::clear(&self.id);
        }
        if approval.restored {
            // O processo do pedido original morreu: a resposta segue como mensagem.
            let text = pending::reply_text(&approval, answer);
            self.send(
                Outgoing {
                    text,
                    display_text: None,
                    images: Vec::new(),
                    skill: None,
                },
                ctx,
            );
            return;
        }
        self.backend.answer_approval(approval, answer);
    }

    pub fn setup_sandbox(&mut self) {
        if let Err(error) = self.backend.setup_sandbox() {
            self.error = Some(format!("{error:#}"));
        }
    }

    pub fn set_mode(&mut self, mode: &str) {
        if self.provider == Provider::Opencode && mode == "plan" && self.mode != "plan" {
            self.previous_agent = Some(self.mode.clone());
        }
        self.mode = mode.to_string();
        self.backend.set_mode(mode, self.running);
    }

    pub fn set_model_effort(&mut self, model: Option<String>, effort: Option<String>) {
        if model == self.model && effort == self.effort {
            return;
        }
        self.model = model;
        self.effort = effort;
        self.backend
            .set_model_effort(self.model.as_deref(), self.effort.as_deref(), self.running);
    }

    pub fn set_mcp_overrides(&mut self, disabled: Vec<String>, enabled: Vec<String>) {
        self.mcp_disabled = disabled;
        self.mcp_enabled = enabled;
        self.backend
            .set_mcp_overrides(&self.mcp_disabled, &self.mcp_enabled, self.running);
    }

    pub fn toggle_mcp(&mut self, name: &str, enabled: bool) {
        self.backend.toggle_mcp(name, enabled, self.running);
    }

    /// O login de `name` terminou: tira o aviso e reconecta o servidor.
    pub fn mcp_logged_in(&mut self, name: &str) {
        if let Some(i) = self.mcp_needs_auth.iter().position(|n| n == name) {
            self.mcp_needs_auth.remove(i);
            self.backend.reconnect_mcp(name);
        }
    }

    pub fn cancel_queued(&mut self, index: usize) {
        if index < self.queue.len() {
            self.queue.remove(index);
        }
    }

    /// Encerra o processo se está parado há mais que `idle`. Nunca com turno rodando.
    pub fn reap_idle(&mut self, idle: Duration) {
        if self.backend.is_alive()
            && !self.running
            && !self.tasks.has_active()
            && self.approvals.is_empty()
            && self.last_activity.elapsed() > idle
        {
            self.backend.shutdown();
        }
    }

    pub fn shutdown(&mut self) {
        self.backend.shutdown();
        self.running = false;
        self.loading = false;
        self.approvals.clear();
        self.streaming = None;
        self.tasks.mark_all_stopped();
    }

    fn fail(&mut self, message: String) {
        self.error = Some(message);
        self.shutdown();
    }

    /// Lê os eventos que chegaram. Chamado a cada quadro.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<Notice> {
        let mut notices = Vec::new();
        for event in self.backend.poll() {
            self.last_activity = Instant::now();
            self.handle(event, ctx, &mut notices);
        }
        notices
    }

    fn handle(&mut self, event: BackendEvent, ctx: &egui::Context, notices: &mut Vec<Notice>) {
        match event {
            BackendEvent::SessionId(id) => {
                self.id = id;
                self.is_new = false;
            }
            BackendEvent::ActiveModel(model) => self.active_model = Some(model),
            BackendEvent::ModeChanged(mode) => self.mode = mode,
            BackendEvent::StreamingReset => self.streaming = Some(String::new()),
            BackendEvent::StreamingDelta(t) => self.streaming.get_or_insert_default().push_str(&t),
            BackendEvent::StreamingClear => self.streaming = None,
            BackendEvent::Approval(approval) => {
                if self.provider == Provider::Claude {
                    pending::save(&self.id, &approval);
                }
                notices.push(Notice::NeedsApproval(approval.kind.clone()));
                self.approvals.push(approval);
            }
            BackendEvent::Context(used, max) => self.context = Some((used, max)),
            BackendEvent::ThreadTokens(total) => self.thread_tokens = Some(total),
            BackendEvent::CacheState(state) => {
                self.cache = Some(state);
                self.cache_warn_dismissed = false;
                self.cache_warn_confirming = false;
            }
            BackendEvent::ContextBreakdown(b) => self.context_breakdown = Some(b),
            BackendEvent::TaskUpsert(task) => self.tasks.upsert(*task),
            BackendEvent::TasksSnapshot(tasks) => self.tasks.apply_snapshot(tasks),
            BackendEvent::Title(title) => self.title = Some(title),
            BackendEvent::RateLimit(rl) => notices.push(Notice::RateLimit(rl)),
            BackendEvent::Usage(usage) => notices.push(Notice::Usage(self.provider, usage)),
            BackendEvent::Commands(cmds) => notices.push(Notice::Commands(cmds)),
            BackendEvent::McpStatus(list) => {
                self.mcp_needs_auth = mcp::needs_login(&list);
                notices.push(Notice::McpStatus(list));
            }
            BackendEvent::HistoryLoaded { error } => {
                self.loading = false;
                if let Some(err) = error {
                    self.error = Some(err);
                }
            }
            BackendEvent::SendFinished(result) => match result {
                Ok(()) => {
                    if let Some(msg) = self.pending_send.take() {
                        self.accept_send(msg);
                        ctx.request_repaint();
                    }
                }
                Err(error) => {
                    self.running = false;
                    self.error = Some(format!("{error:#}"));
                    notices.push(Notice::TurnDone { failed: true });
                }
            },
            BackendEvent::TurnDone { failed, error } => {
                self.running = false;
                self.streaming = None;
                if !self.approvals.is_empty() && self.provider == Provider::Claude {
                    pending::clear(&self.id);
                }
                self.approvals.clear();
                if let Some(err) = error {
                    self.error = Some(err);
                }
                notices.push(Notice::TurnDone { failed });
                if !failed && let Some(next) = self.queue.pop_front() {
                    self.start_turn(next, ctx);
                }
            }
            BackendEvent::Exited(stderr) => {
                let was_running = self.running;
                self.shutdown();
                if was_running {
                    let detail = if stderr.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", stderr.lines().last().unwrap_or_default())
                    };
                    self.error = Some(format!(
                        "O {} terminou no meio do turno{detail}",
                        self.provider.label()
                    ));
                    notices.push(Notice::TurnDone { failed: true });
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::FakeBackend;
