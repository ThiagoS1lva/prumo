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
use crate::model::Provider;
use crate::sources::claude_transcript::Item;
use crate::sources::mcp::LiveMcpStatus;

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
    pub images: Vec<Attachment>,
    pub skill: Option<SkillInvocation>,
}

/// O que a sessão avisa ao app depois de ler os eventos.
pub enum Notice {
    TurnDone {
        failed: bool,
    },
    /// Chegou um pedido; o texto diz o que o agente espera (`RequestKind::waiting_text`).
    NeedsApproval(&'static str),
    RateLimit(RateLimit),
    Usage(Provider, crate::model::ProviderUsage),
    Commands(Vec<SlashCommand>),
    McpStatus(Vec<LiveMcpStatus>),
}

pub struct ChatSession {
    pub provider: Provider,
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
    /// Modelo em uso, informado pelo provider no início do turno.
    pub active_model: Option<String>,
    /// Título atualizado ao vivo pelo provider, quando houver.
    pub title: Option<String>,
    /// Tokens usados e janela de contexto.
    pub context: Option<(u64, u64)>,
    pub context_breakdown: Option<ContextBreakdown>,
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
            mode,
            active_model: None,
            title: None,
            context: None,
            context_breakdown: None,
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

    pub fn new_antigravity(
        id: String,
        cwd: PathBuf,
        is_new: bool,
        model: Option<String>,
        effort: Option<String>,
        mode: String,
    ) -> Self {
        let backend = Box::new(AcpBackend::new(
            id.clone(),
            cwd.clone(),
            is_new,
            model.clone(),
            effort.clone(),
            mode.clone(),
        ));
        Self::new(id, cwd, is_new, backend, model, effort, mode)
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

    pub fn items(&self) -> &[Item] {
        self.backend.items()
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
            skill: None,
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
        self.backend.push_user_message(msg.text, msg.images);
        self.running = true;
        self.last_activity = Instant::now();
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

    pub fn cancel_queued(&mut self, index: usize) {
        if index < self.queue.len() {
            self.queue.remove(index);
        }
    }

    /// Encerra o processo se está parado há mais que `idle`. Nunca com turno rodando.
    pub fn reap_idle(&mut self, idle: Duration) {
        if self.backend.is_alive()
            && !self.running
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
                notices.push(Notice::NeedsApproval(approval.kind.waiting_text()));
                self.approvals.push(approval);
            }
            BackendEvent::Context(used, max) => self.context = Some((used, max)),
            BackendEvent::ContextBreakdown(b) => self.context_breakdown = Some(b),
            BackendEvent::Title(title) => self.title = Some(title),
            BackendEvent::RateLimit(rl) => notices.push(Notice::RateLimit(rl)),
            BackendEvent::Usage(usage) => notices.push(Notice::Usage(self.provider, usage)),
            BackendEvent::Commands(cmds) => notices.push(Notice::Commands(cmds)),
            BackendEvent::McpStatus(list) => notices.push(Notice::McpStatus(list)),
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
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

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

        let mut backend = ClaudeBackend::with_projects_dir(
            "s1".into(),
            PathBuf::from("."),
            Vec::new(),
            Some(dir.clone()),
        );
        assert!(
            !backend.check_outside_now(false),
            "primeira leitura só registra"
        );

        // O título gerado depois do turno não é mensagem.
        append(&file, r#"{"type":"custom-title","customTitle":"x"}"#);
        assert!(!backend.check_outside_now(false));

        // Escrita do próprio chat (`busy = true`) também não conta.
        append(
            &file,
            r#"{"uuid":"b","type":"assistant","message":{"content":[]}}"#,
        );
        assert!(!backend.check_outside_now(true));

        // Mensagem nova com o chat parado: veio de fora.
        append(
            &file,
            r#"{"uuid":"c","type":"user","message":{"content":"do terminal"}}"#,
        );
        assert!(backend.check_outside_now(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FakeBackend {
        provider: Provider,
        items: Vec<Item>,
        sent: Vec<String>,
        answered: Vec<(String, String)>,
        events: VecDeque<BackendEvent>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                provider: Provider::Antigravity,
                items: Vec::new(),
                sent: Vec::new(),
                answered: Vec::new(),
                events: VecDeque::new(),
            }
        }
    }

    impl ChatBackend for FakeBackend {
        fn provider(&self) -> Provider {
            self.provider
        }
        fn is_alive(&self) -> bool {
            !self.sent.is_empty()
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
            _images: &[Attachment],
            _cfg: &SessionConfig,
            _ctx: &egui::Context,
        ) -> anyhow::Result<()> {
            self.sent.push(text.to_string());
            Ok(())
        }
        fn interrupt(&mut self) {}
        fn answer_approval(&mut self, approval: Approval, _answer: Answer) {
            self.answered.push((approval.id, approval.reason));
        }
        fn set_mode(&mut self, _mode: &str, _running: bool) {}
        fn set_model_effort(
            &mut self,
            _model: Option<&str>,
            _effort: Option<&str>,
            _running: bool,
        ) {
        }
        fn shutdown(&mut self) {}
        fn poll(&mut self) -> Vec<BackendEvent> {
            self.events.drain(..).collect()
        }
        fn check_outside(&mut self, _busy: bool) -> bool {
            false
        }
        fn available_models(&self) -> Vec<SelectOption> {
            Vec::new()
        }
        fn available_efforts(&self) -> Vec<SelectOption> {
            Vec::new()
        }
    }

    #[test]
    fn cartao_restaurado_responde_como_mensagem_e_nao_ao_backend() {
        let ctx = egui::Context::default();
        let mut fake = FakeBackend::new();
        fake.provider = Provider::Claude;
        let mut session = ChatSession::new(
            "sessao-restaurada".into(),
            PathBuf::from("."),
            false,
            Box::new(fake),
            None,
            None,
            "default".into(),
        );
        let mut card = Approval::request(
            "restaurado".into(),
            crate::chat::request::RequestKind::Plan("1. Fazer".into()),
            "Plano".into(),
        );
        card.restored = true;
        session.approvals.push(card);
        session.answer(0, Answer::Allow, &ctx);
        assert!(session.approvals.is_empty());
        assert!(session.running, "a resposta iniciou um turno novo");
        assert!(matches!(
            session.items().last(),
            Some(Item::User { text, .. }) if text == "Aprovo o plano. Pode seguir."
        ));
    }

    #[test]
    fn falha_no_envio_do_codex_permite_repetir_sem_duplicar_a_mensagem() {
        let ctx = egui::Context::default();
        let mut fake = FakeBackend::new();
        fake.provider = Provider::Codex;
        let mut session = ChatSession::new(
            "t1".into(),
            PathBuf::from("."),
            true,
            Box::new(fake),
            None,
            None,
            "default".into(),
        );
        session.send(
            Outgoing {
                text: "oi".into(),
                ..Default::default()
            },
            &ctx,
        );
        let mut notices = Vec::new();
        session.handle(
            BackendEvent::SendFinished(Err(anyhow::anyhow!("Sem conexão"))),
            &ctx,
            &mut notices,
        );
        assert!(!session.running);
        assert!(session.is_new);
        assert!(session.items().is_empty());
        assert_eq!(session.pending_send.as_ref().unwrap().text, "oi");

        session.retry_send(&ctx);
        assert!(session.running);
        assert!(session.error.is_none());
        session.handle(BackendEvent::SendFinished(Ok(())), &ctx, &mut notices);
        assert!(session.pending_send.is_none());
        assert!(matches!(session.items(), [Item::User { text, .. }] if text == "oi"));
    }

    #[test]
    fn fila_avanca_no_fim_do_turno_e_streaming_limpa() {
        let ctx = egui::Context::default();
        let mut fake = FakeBackend::new();
        fake.events.push_back(BackendEvent::StreamingReset);
        fake.events
            .push_back(BackendEvent::StreamingDelta("olá".into()));
        fake.events.push_back(BackendEvent::TurnDone {
            failed: false,
            error: None,
        });

        let mut session = ChatSession::new(
            "t1".into(),
            PathBuf::from("."),
            true,
            Box::new(fake),
            None,
            None,
            "default".into(),
        );
        let msg = |text: &str| Outgoing {
            text: text.into(),
            ..Default::default()
        };
        session.send(msg("primeira"), &ctx);
        session.send(msg("segunda"), &ctx);
        assert!(session.running);
        assert_eq!(session.queue.len(), 1);
        assert_eq!(session.items().len(), 1);

        let notices = session.poll(&ctx);
        assert_eq!(notices.len(), 1);
        assert!(matches!(notices[0], Notice::TurnDone { failed: false }));
        // A segunda mensagem saiu da fila e já começou outro turno.
        assert!(session.running);
        assert!(session.queue.is_empty());
        assert_eq!(session.items().len(), 2);
        assert!(session.streaming.is_none());
    }

    #[test]
    fn quote_compoe_bloco_citado_com_comentario_e_rascunho() {
        let quotes = vec![
            Quote {
                text: "linha 1\nlinha 2".into(),
                comment: "explica isso".into(),
            },
            Quote {
                text: "outro trecho".into(),
                comment: String::new(),
            },
        ];
        assert_eq!(
            Quote::compose(&quotes, "minha pergunta"),
            "> linha 1\n> linha 2\n\nexplica isso\n\n> outro trecho\n\nminha pergunta"
        );
    }
}
