//! Registro ordenado das ações pedidas ao adaptador e dos fatos que as justificam, com um
//! verificador que acusa envio duplicado, retorno trocado, entrega tardia e turno sobre sessão
//! ocupada. Os testes da simulação passam o registro inteiro por `check`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::clock::Tick;
use super::core::Limits;
use super::domain::{AgentInfo, AttemptId, DeliveryId, Outcome, SessionKey, TaskId};
use crate::model::Provider;

/// Efeito externo que o núcleo pede ao adaptador de chat.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Action {
    OpenSession {
        session: SessionKey,
        provider: Provider,
        cwd: PathBuf,
    },
    /// Envia o pedido de uma tentativa ao executor (turno novo na sessão dele).
    SendTask {
        session: SessionKey,
        attempt: AttemptId,
        text: String,
    },
    /// Entrega resultados ao coordenador (turno novo na sessão dele).
    Deliver {
        session: SessionKey,
        delivery: DeliveryId,
        items: Vec<(TaskId, AttemptId)>,
        text: String,
        /// Quantas mensagens laterais pendentes da sessão saem nesta entrega.
        #[serde(default)]
        messages: usize,
    },
    Interrupt {
        session: SessionKey,
    },
    CloseSession {
        session: SessionKey,
    },
}

impl Action {
    /// Sessão em que a ação começa um turno.
    fn starts_turn(&self) -> Option<SessionKey> {
        match self {
            Self::SendTask { session, .. } | Self::Deliver { session, .. } => Some(*session),
            _ => None,
        }
    }
}

/// Fato registrado no diário: uma ação ou um evento que muda o estado.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Primeiro registro: o que a execução precisa para ser reconstruída.
    RunStarted {
        agents: Vec<AgentInfo>,
        limits: Limits,
        cwd: PathBuf,
    },
    Scope(super::reconcile::Scope),
    Bound {
        session: SessionKey,
        id: String,
        provider: Provider,
        account: Option<String>,
    },
    ReviewRequested {
        session: SessionKey,
        provider: Provider,
        candidate_hash: String,
    },
    UserMessage(String),
    Action(Action),
    /// Turno iniciado pelo usuário na sessão.
    TurnStarted {
        session: SessionKey,
    },
    TaskCreated {
        task: TaskId,
        parent: SessionKey,
        child: SessionKey,
        attempt: AttemptId,
        target: Provider,
        request_id: String,
        /// Conteúdo do pedido, comparado quando o mesmo `request_id` volta.
        fingerprint: String,
        timeout_ms: u64,
        deadline: Tick,
        prompt: String,
        /// Papel resolvido pela equipe e objetivo, guardados à parte do prompt: o contexto do
        /// prompt pode trazer texto não confiável (Issue/PR) e nunca é relido para decidir
        /// privilégios. Vazios em diários gravados antes deste campo.
        #[serde(default)]
        role: String,
        #[serde(default)]
        objective: String,
        /// Escopo de escrita e pré-requisitos. Vazios em diários antigos.
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default)]
        depends_on: Vec<TaskId>,
        /// O papel pode delegar (resolvido pela política, nunca pelo texto do pedido).
        #[serde(default)]
        can_delegate: bool,
        #[serde(default)]
        account: String,
        /// A tarefa entra na fila (`Waiting`) e só começa com `TaskDispatched`. Diários antigos
        /// despachavam na criação.
        #[serde(default)]
        queued: bool,
    },
    /// A tarefa saiu da fila: pré-requisitos concluídos e vaga livre.
    TaskDispatched {
        task: TaskId,
        deadline: Tick,
    },
    /// O executor registrou o resultado estruturado da tentativa (vale no fim do turno).
    ResultSubmitted {
        task: TaskId,
        attempt: AttemptId,
        submission: super::domain::Submission,
    },
    /// Mensagem lateral aguardando o próximo turno livre do destinatário.
    MessageQueued {
        from: SessionKey,
        to: SessionKey,
        text: String,
    },
    AttemptEnded {
        attempt: AttemptId,
        outcome: Outcome,
    },
    /// O turno da sessão acabou (sucesso, falha, envio recusado ou saída do processo).
    TurnEnded {
        session: SessionKey,
    },
    /// Cancelamento pedido: nada da tarefa pode ser entregue depois disto.
    TaskCanceled {
        task: TaskId,
        #[serde(default)]
        reason: String,
    },
    /// A execução foi cancelada: nenhuma delegação nova é aceita.
    RunCanceled,
    /// O adaptador executou a ação do registro `seq`. Sem isto, a ação fica incerta num
    /// reinício.
    Confirmed {
        seq: u64,
    },
    /// O Prumo reabriu a execução: as conversas abertas antes morreram com o processo.
    Restarted,
    /// O usuário salvou e encerrou as conversas sem cancelar as tarefas.
    Paused,
    /// O usuário mandou repetir uma tarefa incerta numa sessão nova.
    AttemptRetried {
        task: TaskId,
        child: SessionKey,
        attempt: AttemptId,
        deadline: Tick,
    },
    /// O usuário mandou entregar de novo os resultados de uma entrega incerta.
    DeliveryReturned {
        session: SessionKey,
        tasks: Vec<TaskId>,
    },
    /// O usuário dispensou uma entrega incerta (o coordenador já a tinha recebido).
    DeliveryDismissed {
        session: SessionKey,
    },
    /// O usuário retomou a execução depois do reinício.
    Resumed,
    /// Sinal descartado (sessão encerrada, turno já terminado, tentativa substituída).
    Ignored {
        session: SessionKey,
        reason: String,
    },
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub seq: u64,
    pub at: Tick,
    pub entry: Entry,
}

#[derive(Default)]
pub struct Journal {
    pub(super) records: Vec<Record>,
}

impl Journal {
    pub fn push(&mut self, at: Tick, entry: Entry) {
        let seq = self.records.len() as u64 + 1;
        self.records.push(Record { seq, at, entry });
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }
}

/// Quebra de invariante encontrada no registro, com a sequência do registro que a revelou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// O mesmo pedido de tentativa foi enviado duas vezes.
    DuplicateSend { seq: u64, attempt: AttemptId },
    /// O resultado de uma tarefa chegou duas vezes ao coordenador.
    DuplicateDelivery { seq: u64, task: TaskId },
    /// Resultado entregue a uma sessão que não pediu a tarefa.
    MisroutedDelivery { seq: u64, task: TaskId },
    /// Resultado atribuído a uma tentativa que não é a da tarefa.
    SwappedReturn { seq: u64, task: TaskId },
    /// Resultado entregue antes do fim da tentativa.
    UnfinishedAttempt { seq: u64, task: TaskId },
    /// Resultado entregue depois do pedido de cancelamento.
    LateDelivery { seq: u64, task: TaskId },
    /// Turno começado numa sessão que ainda estava em turno.
    BusySession { seq: u64, session: SessionKey },
    /// Sessão aberta pelo núcleo que não foi encerrada.
    SessionLeftOpen { session: SessionKey },
}

struct TaskFacts {
    parent: SessionKey,
    attempt: AttemptId,
}

#[derive(Default)]
struct Checker {
    out: Vec<Violation>,
    tasks: HashMap<TaskId, TaskFacts>,
    ended: HashSet<AttemptId>,
    sent: HashSet<AttemptId>,
    delivered: HashSet<TaskId>,
    canceled: HashSet<TaskId>,
    busy: HashSet<SessionKey>,
    open: Vec<SessionKey>,
}

impl Checker {
    fn record(&mut self, seq: u64, entry: &Entry) {
        match entry {
            Entry::TaskCreated {
                task,
                parent,
                attempt,
                ..
            } => {
                let facts = TaskFacts {
                    parent: *parent,
                    attempt: *attempt,
                };
                self.tasks.insert(*task, facts);
            }
            Entry::AttemptEnded { attempt, .. } => {
                self.ended.insert(*attempt);
            }
            Entry::TaskCanceled { task, .. } => {
                self.canceled.insert(*task);
            }
            Entry::TurnStarted { session } => self.start_turn(seq, *session),
            Entry::TurnEnded { session } => {
                self.busy.remove(session);
            }
            Entry::Action(action) => self.action(seq, action),
            Entry::Restarted | Entry::Paused => {
                // Os processos morreram: nenhuma sessão segue em turno nem aberta.
                self.busy.clear();
                self.open.clear();
            }
            Entry::AttemptRetried { task, attempt, .. } => {
                if let Some(facts) = self.tasks.get_mut(task) {
                    facts.attempt = *attempt;
                }
            }
            Entry::DeliveryReturned { tasks, .. } => {
                for task in tasks {
                    self.delivered.remove(task);
                }
            }
            Entry::RunStarted { .. }
            | Entry::ReviewRequested { .. }
            | Entry::Bound { .. }
            | Entry::Scope(_)
            | Entry::UserMessage(_)
            | Entry::RunCanceled
            | Entry::Confirmed { .. }
            | Entry::DeliveryDismissed { .. }
            | Entry::Resumed
            | Entry::TaskDispatched { .. }
            | Entry::ResultSubmitted { .. }
            | Entry::MessageQueued { .. }
            | Entry::Ignored { .. } => {}
        }
    }

    fn start_turn(&mut self, seq: u64, session: SessionKey) {
        if !self.busy.insert(session) {
            self.out.push(Violation::BusySession { seq, session });
        }
    }

    fn action(&mut self, seq: u64, action: &Action) {
        if let Some(session) = action.starts_turn() {
            self.start_turn(seq, session);
        }
        match action {
            Action::OpenSession { session, .. } => self.open.push(*session),
            Action::CloseSession { session } => self.open.retain(|s| s != session),
            Action::SendTask { attempt, .. } => {
                if !self.sent.insert(*attempt) {
                    let attempt = *attempt;
                    self.out.push(Violation::DuplicateSend { seq, attempt });
                }
            }
            Action::Deliver { session, items, .. } => {
                for &(task, attempt) in items {
                    self.delivery(seq, *session, task, attempt);
                }
            }
            Action::Interrupt { .. } => {}
        }
    }

    fn delivery(&mut self, seq: u64, to: SessionKey, task: TaskId, attempt: AttemptId) {
        let violation = match self.tasks.get(&task) {
            None => Some(Violation::MisroutedDelivery { seq, task }),
            Some(facts) if facts.parent != to => Some(Violation::MisroutedDelivery { seq, task }),
            Some(facts) if facts.attempt != attempt => Some(Violation::SwappedReturn { seq, task }),
            Some(_) if !self.ended.contains(&attempt) => {
                Some(Violation::UnfinishedAttempt { seq, task })
            }
            Some(_) if self.canceled.contains(&task) => Some(Violation::LateDelivery { seq, task }),
            Some(_) if !self.delivered.insert(task) => {
                Some(Violation::DuplicateDelivery { seq, task })
            }
            Some(_) => None,
        };
        self.out.extend(violation);
    }
}

/// Confere o registro inteiro. Vazio quando nenhuma invariante foi quebrada.
pub fn check(records: &[Record]) -> Vec<Violation> {
    let mut c = Checker::default();
    for r in records {
        c.record(r.seq, &r.entry);
    }
    c.out
}

/// Como `check`, e também exige que toda sessão aberta pelo núcleo tenha sido encerrada.
pub fn check_quiescent(records: &[Record]) -> Vec<Violation> {
    let mut c = Checker::default();
    for r in records {
        c.record(r.seq, &r.entry);
    }
    let open = std::mem::take(&mut c.open);
    c.out.extend(
        open.into_iter()
            .map(|session| Violation::SessionLeftOpen { session }),
    );
    c.out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: SessionKey = SessionKey(1);
    const CHILD: SessionKey = SessionKey(2);
    const OTHER: SessionKey = SessionKey(3);
    const TASK: TaskId = TaskId(1);
    const ATTEMPT: AttemptId = AttemptId(1);

    fn journal(entries: Vec<Entry>) -> Vec<Record> {
        let mut j = Journal::default();
        for e in entries {
            j.push(Tick(0), e);
        }
        j.records().to_vec()
    }

    fn open_and_send() -> Vec<Entry> {
        vec![
            Entry::TurnStarted { session: ROOT },
            Entry::TaskCreated {
                task: TASK,
                parent: ROOT,
                child: CHILD,
                attempt: ATTEMPT,
                target: Provider::Codex,
                request_id: "r1".into(),
                fingerprint: String::new(),
                timeout_ms: 1000,
                deadline: Tick(1000),
                prompt: "tarefa".into(),
                role: "Implementação".into(),
                objective: "tarefa".into(),
                paths: vec![],
                depends_on: Vec::new(),
                can_delegate: false,
                account: String::new(),
                queued: false,
            },
            Entry::Action(Action::OpenSession {
                session: CHILD,
                provider: Provider::Codex,
                cwd: PathBuf::from("."),
            }),
            Entry::Action(Action::SendTask {
                session: CHILD,
                attempt: ATTEMPT,
                text: "tarefa".into(),
            }),
        ]
    }

    fn finish_child() -> Vec<Entry> {
        vec![
            Entry::AttemptEnded {
                attempt: ATTEMPT,
                outcome: Outcome::Done("valor".into()),
            },
            Entry::TurnEnded { session: CHILD },
            Entry::Action(Action::CloseSession { session: CHILD }),
            Entry::TurnEnded { session: ROOT },
        ]
    }

    fn deliver(to: SessionKey, attempt: AttemptId, delivery: u64) -> Entry {
        Entry::Action(Action::Deliver {
            session: to,
            delivery: DeliveryId(delivery),
            items: vec![(TASK, attempt)],
            text: "resultado".into(),
            messages: 0,
        })
    }

    fn happy_path() -> Vec<Entry> {
        let mut e = open_and_send();
        e.extend(finish_child());
        e.push(deliver(ROOT, ATTEMPT, 1));
        e.push(Entry::TurnEnded { session: ROOT });
        e
    }

    #[test]
    fn ciclo_correto_nao_tem_violacoes() {
        assert_eq!(check_quiescent(&journal(happy_path())), vec![]);
    }

    #[test]
    fn acusa_envio_duplicado_da_mesma_tentativa() {
        let mut e = open_and_send();
        e.push(Entry::TurnEnded { session: CHILD });
        e.push(Entry::Action(Action::SendTask {
            session: CHILD,
            attempt: ATTEMPT,
            text: "tarefa".into(),
        }));
        let v = check(&journal(e));
        assert!(
            matches!(
                v[..],
                [Violation::DuplicateSend {
                    attempt: ATTEMPT,
                    ..
                }]
            ),
            "{v:?}"
        );
    }

    #[test]
    fn acusa_retorno_entregue_a_outra_sessao_ou_tentativa() {
        let mut e = open_and_send();
        e.extend(finish_child());
        e.push(deliver(OTHER, ATTEMPT, 1));
        e.push(deliver(ROOT, AttemptId(9), 2));
        let v = check(&journal(e));
        assert!(
            matches!(
                v[..],
                [
                    Violation::MisroutedDelivery { task: TASK, .. },
                    Violation::SwappedReturn { task: TASK, .. }
                ]
            ),
            "{v:?}"
        );
    }

    #[test]
    fn acusa_resultado_entregue_duas_vezes_ou_antes_do_fim() {
        let mut early = open_and_send();
        early.push(Entry::TurnEnded { session: ROOT });
        early.push(deliver(ROOT, ATTEMPT, 1));
        let v = check(&journal(early));
        assert!(
            matches!(v[..], [Violation::UnfinishedAttempt { .. }]),
            "{v:?}"
        );

        let mut twice = happy_path();
        twice.push(deliver(ROOT, ATTEMPT, 2));
        let v = check(&journal(twice));
        assert!(
            matches!(v[..], [Violation::DuplicateDelivery { .. }]),
            "{v:?}"
        );
    }

    #[test]
    fn acusa_entrega_depois_do_cancelamento() {
        let mut e = open_and_send();
        e.push(Entry::TaskCanceled {
            task: TASK,
            reason: String::new(),
        });
        e.extend(finish_child());
        e.push(deliver(ROOT, ATTEMPT, 1));
        let v = check(&journal(e));
        assert!(matches!(v[..], [Violation::LateDelivery { .. }]), "{v:?}");
    }

    #[test]
    fn acusa_turno_em_sessao_ocupada_e_sessao_esquecida() {
        let mut e = open_and_send();
        e.extend(finish_child());
        // Raiz ainda em turno quando a entrega sai.
        e.retain(|x| *x != Entry::TurnEnded { session: ROOT });
        e.retain(|x| *x != Entry::Action(Action::CloseSession { session: CHILD }));
        e.push(deliver(ROOT, ATTEMPT, 1));
        let v = check_quiescent(&journal(e));
        assert!(
            matches!(
                v[..],
                [
                    Violation::BusySession { session: ROOT, .. },
                    Violation::SessionLeftOpen { session: CHILD }
                ]
            ),
            "{v:?}"
        );
    }
}
