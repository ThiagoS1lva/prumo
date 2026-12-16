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

pub(crate) struct FakeBackend {
    pub(crate) refuse: bool,
    pub(crate) reply: Option<String>,
    provider: Provider,
    items: Vec<Item>,
    sent: Vec<String>,
    answered: Vec<(String, String)>,
    pub(crate) events: VecDeque<BackendEvent>,
}

impl FakeBackend {
    pub(crate) fn new() -> Self {
        Self {
            refuse: false,
            reply: None,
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
        anyhow::ensure!(!self.refuse, "envio recusado");
        self.sent.push(text.to_string());
        if let Some(text) = self.reply.take() {
            self.items.push(Item::Assistant { text });
            self.events.push_back(BackendEvent::TurnDone {
                failed: false,
                error: None,
            });
        }
        Ok(())
    }
    fn interrupt(&mut self) {}
    fn answer_approval(&mut self, approval: Approval, _answer: Answer) {
        self.answered.push((approval.id, approval.reason));
    }
    fn set_mode(&mut self, _mode: &str, _running: bool) {}
    fn set_model_effort(&mut self, _model: Option<&str>, _effort: Option<&str>, _running: bool) {}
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

#[test]
fn servidor_pedindo_login_entra_e_sai_da_conversa() {
    let mut chat = ChatSession::new(
        "s1".into(),
        PathBuf::from("."),
        true,
        Box::new(FakeBackend::new()),
        None,
        None,
        "default".into(),
    );
    let ctx = egui::Context::default();
    let mut notices = Vec::new();
    let status = vec![LiveMcpStatus {
        name: "supabase-app".into(),
        status: mcp::McpStatus::NeedsAuth,
        transport: None,
        scope: None,
        url_host: None,
    }];
    chat.handle(BackendEvent::McpStatus(status), &ctx, &mut notices);
    assert_eq!(chat.mcp_needs_auth, ["supabase-app"]);

    chat.mcp_logged_in("outro");
    assert_eq!(chat.mcp_needs_auth, ["supabase-app"]);
    chat.mcp_logged_in("supabase-app");
    assert!(chat.mcp_needs_auth.is_empty());
}
