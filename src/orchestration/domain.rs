//! Tipos do domínio da orquestração: identificadores, estados, erros das ferramentas e os sinais
//! que o adaptador de chat devolve ao núcleo.

use std::fmt;

use crate::model::Provider;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

id_type!(
    /// Sessão de chat conhecida pelo núcleo (a raiz ou uma criada para uma tarefa). É a chave
    /// estável do Prumo, não o ID que o provider atribui.
    SessionKey,
    "s"
);
id_type!(
    /// Tarefa delegada. Tem um pai imutável: a sessão que a pediu.
    TaskId,
    "t"
);
id_type!(
    /// Tentativa de executar uma tarefa. Resultado só vale para a tentativa corrente.
    AttemptId,
    "a"
);
id_type!(
    /// Entrega de resultados ao coordenador (um turno novo dele).
    DeliveryId,
    "d"
);

/// Estado de uma tarefa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    /// Na fila: espera os pré-requisitos ou uma vaga de execução. Nenhuma sessão aberta ainda.
    Waiting,
    /// Pedido enviado ao executor, aguardando o fim do turno.
    Running,
    /// O processo terminou sem registrar o resultado da tentativa.
    Uncertain(String),
    /// O executor terminou o turno com sucesso; o resultado está guardado.
    Done,
    Failed(String),
    /// Cancelamento pedido; aguardando a interrupção real do executor.
    Canceling,
    Canceled,
}

impl TaskState {
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Failed(_) | Self::Canceled)
    }
}

/// Resultado estruturado enviado pelo executor com `submit_result`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Submission {
    pub accepted: bool,
    pub summary: String,
    #[serde(default)]
    pub tests: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub pending: Vec<String>,
}

impl Submission {
    /// Como a tentativa termina quando o turno acabar.
    pub fn outcome(&self) -> Outcome {
        let mut text = self.summary.trim().to_string();
        for (label, list) in [
            ("Testes", &self.tests),
            ("Arquivos", &self.files),
            ("Pendências", &self.pending),
        ] {
            if !list.is_empty() {
                text.push_str(&format!("\n{label}: {}", list.join(", ")));
            }
        }
        if self.accepted {
            Outcome::Done(text)
        } else {
            Outcome::Failed(text)
        }
    }
}

/// Destino de uma mensagem lateral: a sessão (`s3`) ou a tarefa cuja sessão a recebe (`t3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipient {
    Session(SessionKey),
    Task(TaskId),
}

/// Como terminou uma tentativa.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    Failed(String),
}

/// Erros tipados das ferramentas da ponte (seção 3 do plano).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    InvalidRequest(String),
    Forbidden(String),
    Cycle(String),
    LimitReached(String),
    Unavailable(String),
    StaleAttempt(String),
    Conflict(String),
}

impl ToolError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::Forbidden(_) => "forbidden",
            Self::Cycle(_) => "cycle",
            Self::LimitReached(_) => "limit_reached",
            Self::Unavailable(_) => "unavailable",
            Self::StaleAttempt(_) => "stale_attempt",
            Self::Conflict(_) => "conflict",
        }
    }

    /// Vale a pena tentar de novo mais tarde, sem mudar o pedido.
    pub fn retryable(&self) -> bool {
        matches!(self, Self::LimitReached(_) | Self::Unavailable(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidRequest(m)
            | Self::Forbidden(m)
            | Self::Cycle(m)
            | Self::LimitReached(m)
            | Self::Unavailable(m)
            | Self::StaleAttempt(m)
            | Self::Conflict(m) => m,
        }
    }
}

/// Destino que pode receber tarefas (`list_agents`).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AgentInfo {
    pub provider: Provider,
    pub model: Option<String>,
}

/// Pedido de `delegate_task`. Execução, projeto e remetente vêm da sessão autenticada, nunca
/// deste pedido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegateRequest {
    /// Chave de idempotência escolhida pelo agente.
    pub request_id: String,
    pub target: Provider,
    pub role: String,
    pub objective: String,
    pub context: String,
    /// Prazo da tentativa em milissegundos; `None` usa o padrão da execução.
    pub deadline_ms: Option<u64>,
    /// Instruções do papel resolvidas pela política da equipe (nunca vêm do pedido do agente).
    pub role_instructions: String,
    /// Escopo de escrita relativo à base. Vazio para leitores.
    pub paths: Vec<String>,
    /// Tarefas (delegadas pela mesma sessão) que precisam terminar antes desta começar.
    pub depends_on: Vec<TaskId>,
    /// O papel resolvido pode delegar (vem da política, nunca do pedido do agente).
    pub can_delegate: bool,
    /// Conta do destino escolhido pela política (vagas por conta).
    pub account: String,
}

impl DelegateRequest {
    /// Conteúdo comparado ao repetir a mesma chave (tudo menos a própria chave).
    pub(super) fn fingerprint(&self) -> String {
        format!(
            "{:?}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{:?}\u{1f}{:?}\u{1f}{:?}",
            self.target,
            self.role,
            self.objective,
            self.context,
            self.deadline_ms,
            self.depends_on,
            self.paths
        )
    }
}

/// Recibo devolvido na hora pelo `delegate_task`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub task: TaskId,
    pub target: Provider,
    pub state: TaskState,
}

/// Resposta de `get_status`/`get_result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStatus {
    pub task: TaskId,
    pub target: Provider,
    pub attempt: AttemptId,
    pub state: TaskState,
    pub result: Option<String>,
    /// Resultado estruturado (`submit_result`) da tentativa corrente.
    pub submission: Option<Submission>,
    /// Por que a tarefa espera ou foi cancelada.
    pub reason: Option<String>,
}

/// Quem pede uma operação: uma sessão autenticada pela ponte ou o usuário pela interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    Session(SessionKey),
    User,
}

/// O que o adaptador de chat observou numa sessão (derivado dos `BackendEvent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// Turno iniciado fora do núcleo (mensagem do usuário na raiz).
    TurnStarted,
    /// O provider confirmou o envio (Codex). Opcional nos outros.
    SendAccepted,
    /// O envio foi recusado; nenhum turno começou.
    SendFailed(String),
    /// Fim de turno bem-sucedido, com o texto final da resposta.
    TurnDone {
        final_text: String,
    },
    TurnFailed(String),
    /// O processo encerrou.
    Exited(String),
}
