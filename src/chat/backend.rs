//! Camada comum de chat: o trait `ChatBackend` e os tipos que a interface e o `ChatSession`
//! usam sem saber se por trás roda o Claude (`stream-json`) ou o Antigravity (`agy acp`).

use std::path::PathBuf;

use eframe::egui;

use super::attachment::Attachment;
use super::protocol::RateLimit;
pub use super::request::RequestKind;
use super::tasks::BackgroundTask;
use crate::model::Provider;
use crate::sources::claude_transcript::{DiffLine, Item};
pub use crate::sources::commands::SlashCommand;
use crate::sources::mcp::LiveMcpStatus;

/// Pedido esperando resposta do usuário (permissão, pergunta...), já com o resumo e o diff para o
/// cartão. As escolhas feitas no cartão ficam no `kind` e voltam ao adaptador na resposta.
pub struct Approval {
    /// Identificador opaco usado pelo adaptador para casar a resposta com o pedido original.
    pub id: String,
    pub kind: RequestKind,
    pub summary: String,
    pub detail: String,
    pub diff: Option<Vec<DiffLine>>,
    /// Motivo digitado ao negar.
    pub reason: String,
    /// O provider oferece "Permitir sempre nesta conversa".
    pub can_allow_always: bool,
    /// O provider aceita um motivo textual ao negar.
    pub supports_reason: bool,
    /// Cartão recuperado de uma sessão anterior (`chat::pending`): o pedido original não existe
    /// mais, então a resposta vai como mensagem normal.
    pub restored: bool,
}

impl Approval {
    /// Pedido de permissão para usar uma ferramenta.
    pub fn permission(
        id: String,
        summary: String,
        detail: String,
        diff: Option<Vec<DiffLine>>,
        can_allow_always: bool,
        supports_reason: bool,
    ) -> Self {
        Self {
            id,
            kind: RequestKind::Permission,
            summary,
            detail,
            diff,
            reason: String::new(),
            can_allow_always,
            supports_reason,
            restored: false,
        }
    }

    /// Pedido que não é permissão de ferramenta (pergunta, plano...).
    pub fn request(id: String, kind: RequestKind, summary: String) -> Self {
        Self {
            id,
            kind,
            summary,
            detail: String::new(),
            diff: None,
            reason: String::new(),
            can_allow_always: false,
            supports_reason: true,
            restored: false,
        }
    }
}

#[derive(Clone, Copy)]
pub enum CodexAction {
    Compact,
    Review,
}

pub enum Answer {
    Allow,
    AllowAlways,
    /// Nega (ou recusa responder), com o motivo opcional em `Approval::reason`.
    Deny,
    /// Envia as escolhas feitas no cartão (respostas das perguntas).
    Submit,
    /// Fecha o formulário sem responder nem recusar (`cancel` da elicitação). Nos outros
    /// pedidos vale como `Deny`.
    Cancel,
}

/// Opção de seletor (modelo ou esforço) exibida no compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    pub value: Option<String>,
    pub label: String,
}

/// Parâmetros atuais da sessão passados ao adaptador quando ele precisa abrir ou retomar o processo.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub cwd: PathBuf,
    pub session_id: String,
    /// `true`: conversa ainda não persistida pelo provider.
    pub is_new: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Modo canônico do Prumo (`default`, `acceptEdits`, `plan`, `bypassPermissions`).
    pub mode: String,
    /// Servidores MCP do Claude desabilitados neste projeto (`--strict-mcp-config`).
    pub mcp_disabled: Vec<String>,
    /// Servidores MCP do Antigravity (desabilitados globalmente) injetados neste projeto (ACP `mcpServers`).
    pub mcp_enabled: Vec<String>,
    /// Conta isolada do Antigravity (`None` = conta padrão).
    pub agy_account: Option<String>,
    pub skill: Option<super::codex_protocol::SkillInvocation>,
    /// Servidores MCP só desta sessão (ponte da orquestração). Hoje só o Claude os usa.
    pub private_mcp: Vec<PrivateMcp>,
}

/// Servidor MCP HTTP local que entra só na configuração de uma sessão, com as próprias
/// ferramentas liberadas sem pedido de aprovação. Os cabeçalhos levam a credencial da sessão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateMcp {
    pub name: String,
    pub url: String,
    pub headers: std::collections::BTreeMap<String, String>,
    /// Ferramentas liberadas, sem o prefixo `mcp__<nome>__`.
    pub tools: Vec<String>,
}

impl PrivateMcp {
    /// Nomes no formato do `--allowedTools` do Claude.
    pub fn allowed_tools(&self) -> impl Iterator<Item = String> + '_ {
        self.tools
            .iter()
            .map(|tool| format!("mcp__{}__{tool}", self.name))
    }
}

/// Detalhamento do uso de contexto devolvido por `get_context_usage` (Claude Code).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextBreakdown {
    pub categories: Vec<(String, u64)>,
    pub mcp_tools: Vec<(String, u64)>,
    pub memory_files: Vec<(String, u64)>,
}

/// Eventos comuns devolvidos pelo adaptador a cada `poll`.
pub enum BackendEvent {
    /// ID real da sessão, quando gerado pelo provider (ex.: `session/new` do ACP).
    #[allow(dead_code)]
    SessionId(String),
    ActiveModel(String),
    ContextBreakdown(ContextBreakdown),
    /// Atualização de uma tarefa/subagente em background.
    TaskUpsert(Box<BackgroundTask>),
    /// Snapshot autoritativo das tarefas em background vivas.
    TasksSnapshot(Vec<BackgroundTask>),
    /// Modo canônico do Prumo em vigor.
    ModeChanged(String),
    /// Começou um novo bloco de texto parcial (zera o buffer).
    StreamingReset,
    /// Pedaço de texto parcial chegando.
    StreamingDelta(String),
    /// Bloco completo já foi gravado nos `items` do adaptador (limpa o buffer parcial).
    StreamingClear,
    Approval(Approval),
    /// Tokens usados e tamanho da janela de contexto.
    Context(u64, u64),
    /// Total acumulado de tokens da conversa (Codex `thread/tokenUsage/updated`).
    ThreadTokens(u64),
    /// Estado do cache de prompt (Claude: 5 min ou 1 h).
    CacheState(super::cache_ttl::CacheState),
    /// Título atualizado pelo provider (ex.: `session_info_update` do ACP).
    #[allow(dead_code)]
    Title(String),
    /// Janelas de cota informadas ao vivo pelo chat (Claude `rate_limit_event`).
    RateLimit(RateLimit),
    Usage(crate::model::ProviderUsage),
    /// Lista viva de comandos `/` e skills informada pelo harness.
    Commands(Vec<SlashCommand>),
    /// Status ao vivo dos servidores MCP na sessão (Claude `mcp_status`).
    McpStatus(Vec<LiveMcpStatus>),
    /// Terminou o carregamento assíncrono do histórico (ex.: `session/load` do ACP).
    #[allow(dead_code)]
    HistoryLoaded {
        error: Option<String>,
    },
    /// O app-server aceitou (ou recusou) a mensagem que estava sendo enviada.
    SendFinished(anyhow::Result<()>),
    /// Fim de turno.
    TurnDone {
        failed: bool,
        error: Option<String>,
    },
    /// O processo filho terminou; traz o fim do stderr.
    Exited(String),
}

/// Adaptador por provider: encapsula processo, protocolo, transcrição ao vivo e detecção de
/// alteração fora do Prumo.
pub trait ChatBackend {
    fn live_stats(&self) -> Option<&super::opencode::LiveStats> {
        None
    }
    fn agents(&self) -> &[(String, String)] {
        &[]
    }
    /// Prompt recusado por falta de login, para reenviar depois de entrar (OpenCode).
    fn take_auth_retry(&mut self) -> Option<(String, Vec<Attachment>)> {
        None
    }

    fn streaming_thought(&self) -> Option<&str> {
        None
    }

    fn provider(&self) -> Provider;

    /// Está com o processo filho vivo.
    fn is_alive(&self) -> bool;

    /// Itens da transcrição (histórico + turno atual).
    fn items(&self) -> &[Item];

    /// Acrescenta a mensagem enviada pelo usuário na transcrição local.
    fn push_user_message(&mut self, text: String, images: Vec<Attachment>);

    /// Inicia o carregamento assíncrono do histórico (ex.: `session/load` do ACP).
    fn start_load(&mut self, _cfg: &SessionConfig, _ctx: &egui::Context) -> anyhow::Result<()> {
        Ok(())
    }

    /// Abre/retoma o processo se necessário e envia `text` (e as imagens) como próximo turno.
    fn send_turn(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()>;

    fn run_codex_action(
        &mut self,
        _action: CodexAction,
        _cfg: &SessionConfig,
        _ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        anyhow::bail!("Ação disponível apenas no Codex")
    }

    fn interrupt(&mut self);

    /// Responde ao pedido. Recebe o pedido inteiro, com as escolhas feitas no cartão.
    fn answer_approval(&mut self, approval: Approval, answer: Answer);

    /// Inicia configuração do sandbox do Windows quando o provider oferece suporte.
    fn setup_sandbox(&mut self) -> anyhow::Result<()> {
        anyhow::bail!("Este provider não oferece configuração de sandbox")
    }

    /// Aplica um modo canônico do Prumo (`default`, `acceptEdits`, `plan`, `bypassPermissions`).
    fn set_mode(&mut self, mode: &str, running: bool);

    /// Aplica modelo e esforço escolhidos pelo usuário.
    fn set_model_effort(&mut self, model: Option<&str>, effort: Option<&str>, running: bool);

    /// Para uma tarefa/subagente em background pelo ID, quando o provider suporta.
    fn stop_task(&mut self, _task_id: &str) {}

    /// Liga ou desliga um servidor MCP ao vivo na sessão (quando suportado pelo provider).
    fn toggle_mcp(&mut self, _name: &str, _enabled: bool, _running: bool) {}

    /// Reconecta um servidor MCP depois do login e pede o status de novo.
    fn reconnect_mcp(&mut self, _name: &str) {}

    /// Atualiza overrides de MCP do projeto (pode agendar reinício do processo se necessário).
    fn set_mcp_overrides(&mut self, _disabled: &[String], _enabled: &[String], _running: bool) {}

    /// Encerra o processo filho e limpa estado transitório de turno.
    fn shutdown(&mut self);

    /// Drena eventos pendentes do processo.
    fn poll(&mut self) -> Vec<BackendEvent>;

    /// Confere (com throttle interno) se a conversa mudou fora do Prumo.
    /// `busy` indica turno rodando, aprovação pendente ou escrita recente do próprio chat.
    fn check_outside(&mut self, busy: bool) -> bool;

    /// Opções de modelo para o seletor do compositor.
    fn available_models(&self) -> Vec<SelectOption>;

    /// Opções de esforço para o seletor do compositor.
    fn available_efforts(&self) -> Vec<SelectOption>;

    /// O provider aceita imagens na mensagem.
    fn supports_images(&self) -> bool {
        true
    }

    /// Comandos `/` e skills conhecidos ao vivo por esta sessão.
    fn available_commands(&self) -> &[SlashCommand] {
        &[]
    }
}
