//! Simulação para testes: um coordenador e executores falsos ligados ao núcleo, com relógio
//! manual, fila de sinais controlável e falhas injetadas. Reproduz o caso único da seção 2 do
//! plano sem gastar cota: só o executor conhece o valor que o coordenador precisa devolver.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use super::clock::ManualClock;
use super::core::{Limits, Orchestrator};
use super::domain::{AgentInfo, DelegateRequest, Receipt, SessionKey, Signal, ToolError};
use super::journal::{self, Action, Entry, Violation};
use crate::model::Provider;

/// Comportamento do executor falso.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fault {
    #[default]
    None,
    /// O provider recusa o envio.
    SendFails,
    /// O turno termina com erro.
    TurnFails,
    /// O turno nunca termina sozinho; só encerra quando interrompido.
    Hangs,
    /// O fim de turno chega duas vezes.
    DoneTwice,
}

pub struct Sim {
    pub clock: ManualClock,
    pub orch: Orchestrator<ManualClock>,
    /// Delegações que o coordenador faz no primeiro turno.
    pub plan: Vec<DelegateRequest>,
    /// Valor que só o n-ésimo executor conhece.
    pub secrets: Vec<String>,
    pub faults: Vec<Fault>,
    pub receipts: Vec<Result<Receipt, ToolError>>,
    /// Texto final de cada turno concluído, por sessão, em ordem.
    pub turns: Vec<(SessionKey, String)>,
    queue: VecDeque<(SessionKey, Signal)>,
    held: HashSet<SessionKey>,
    /// Sessão do executor → índice de abertura.
    children: HashMap<SessionKey, usize>,
    /// Executores com turno em andamento (para responder à interrupção).
    running: HashSet<SessionKey>,
}

impl Sim {
    pub fn new(agents: &[Provider], limits: Limits) -> Self {
        let clock = ManualClock::default();
        let agents = agents
            .iter()
            .map(|p| AgentInfo {
                provider: *p,
                model: None,
            })
            .collect();
        let orch = Orchestrator::new(clock.clone(), limits, agents, PathBuf::from("descartavel"));
        Self {
            clock,
            orch,
            plan: Vec::new(),
            secrets: Vec::new(),
            faults: Vec::new(),
            receipts: Vec::new(),
            turns: Vec::new(),
            queue: VecDeque::new(),
            held: HashSet::new(),
            children: HashMap::new(),
            running: HashSet::new(),
        }
    }

    /// Caso da seção 2: Claude coordena, Codex executa, um valor aleatório.
    pub fn section_2() -> Self {
        let mut sim = Self::new(&[Provider::Codex], Limits::default());
        sim.secrets = vec![uuid::Uuid::new_v4().to_string()];
        sim.plan = vec![request("r1", Provider::Codex)];
        sim
    }

    pub fn root(&self) -> SessionKey {
        self.orch.root()
    }

    /// Mensagem do usuário na raiz: o coordenador delega o plano e encerra o turno.
    pub fn user_turn(&mut self) {
        let root = self.root();
        self.orch.signal(root, Signal::TurnStarted);
        for req in self.plan.clone() {
            let r = self.orch.delegate(root, req);
            self.receipts.push(r);
        }
        let text = "Delegado; aguardando o retorno.".to_string();
        self.queue
            .push_back((root, Signal::TurnDone { final_text: text }));
    }

    /// Segura os sinais da sessão na fila até `release`.
    pub fn hold(&mut self, session: SessionKey) {
        self.held.insert(session);
    }

    pub fn release(&mut self, session: SessionKey) {
        self.held.remove(&session);
    }

    /// Sessão do n-ésimo executor aberto.
    pub fn child(&self, n: usize) -> SessionKey {
        *self
            .children
            .iter()
            .find(|(_, i)| **i == n)
            .map(|(s, _)| s)
            .expect("executor aberto")
    }

    /// Executa as ações pendentes sem processar sinais (abre as sessões dos executores).
    /// Devolve se havia alguma ação.
    pub fn dispatch(&mut self) -> bool {
        let actions = self.orch.take_actions();
        let any = !actions.is_empty();
        for a in actions {
            self.perform(a);
        }
        any
    }

    /// Processa ações e sinais até nada mais andar.
    pub fn run(&mut self) {
        loop {
            let mut moved = self.dispatch();
            if let Some(i) = self.queue.iter().position(|(s, _)| !self.held.contains(s)) {
                let (session, signal) = self.queue.remove(i).expect("índice válido");
                if let Signal::TurnDone { final_text } = &signal {
                    self.turns.push((session, final_text.clone()));
                }
                if !matches!(signal, Signal::SendAccepted) {
                    self.running.remove(&session);
                }
                self.orch.signal(session, signal);
                moved = true;
            }
            if !moved {
                break;
            }
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::OpenSession { session, .. } => {
                let n = self.children.len();
                self.children.insert(session, n);
            }
            Action::SendTask { session, .. } => self.execute(session),
            Action::Deliver { session, text, .. } => {
                let answer = coordinator_answer(&text);
                self.queue
                    .push_back((session, Signal::TurnDone { final_text: answer }));
            }
            Action::Interrupt { session } => {
                let queued = self.queue.iter().any(|(s, _)| *s == session);
                if self.running.contains(&session) && !queued {
                    let signal = Signal::TurnFailed("interrompido".into());
                    self.queue.push_back((session, signal));
                }
            }
            Action::CloseSession { .. } => {}
        }
    }

    fn execute(&mut self, session: SessionKey) {
        let n = self.children[&session];
        let fault = self.faults.get(n).copied().unwrap_or_default();
        let secret = self.secrets.get(n).cloned().unwrap_or_default();
        let done = Signal::TurnDone { final_text: secret };
        let signals = match fault {
            Fault::None => vec![Signal::SendAccepted, done],
            Fault::SendFails => vec![Signal::SendFailed("envio recusado".into())],
            Fault::TurnFails => vec![
                Signal::SendAccepted,
                Signal::TurnFailed("erro do modelo".into()),
            ],
            Fault::Hangs => vec![Signal::SendAccepted],
            Fault::DoneTwice => vec![Signal::SendAccepted, done.clone(), done],
        };
        self.running.insert(session);
        self.queue
            .extend(signals.into_iter().map(|signal| (session, signal)));
    }

    /// Textos finais dos turnos de uma sessão.
    pub fn turns_of(&self, session: SessionKey) -> Vec<&str> {
        self.turns
            .iter()
            .filter(|(s, _)| *s == session)
            .map(|(_, t)| t.as_str())
            .collect()
    }

    pub fn sends(&self) -> usize {
        self.count(|e| matches!(e, Entry::Action(Action::SendTask { .. })))
    }

    pub fn deliveries(&self) -> usize {
        self.count(|e| matches!(e, Entry::Action(Action::Deliver { .. })))
    }

    pub fn ignored(&self, reason: &str) -> usize {
        self.count(|e| matches!(e, Entry::Ignored { reason: r, .. } if *r == reason))
    }

    fn count(&self, f: impl Fn(&Entry) -> bool) -> usize {
        let records = self.orch.journal().records();
        records.iter().filter(|r| f(&r.entry)).count()
    }

    /// Invariantes do registro, exigindo que todas as sessões filhas tenham sido encerradas.
    /// Também confere que reler o diário reconstrói o estado vivo.
    pub fn violations(&self) -> Vec<Violation> {
        assert!(
            self.orch.replay_matches(),
            "o diário não reconstrói o estado"
        );
        journal::check_quiescent(self.orch.journal().records())
    }
}

/// O coordenador falso devolve o corpo de cada resultado, ou a falha, um por linha.
fn coordinator_answer(delivery: &str) -> String {
    let mut out = Vec::new();
    for section in delivery.split("\n--- ").skip(1) {
        let (header, body) = section.split_once('\n').unwrap_or((section, ""));
        match header.split_once(": falhou: ") {
            Some((_, reason)) => out.push(format!("falhou: {reason}")),
            None => out.push(body.to_string()),
        }
    }
    out.join("\n")
}

/// Pedido de leitura do valor, sem o valor (só o executor o conhece).
pub fn request(id: &str, target: Provider) -> DelegateRequest {
    DelegateRequest {
        request_id: id.into(),
        target,
        role: "Implementação".into(),
        objective: "Leia o valor do contexto de teste e devolva-o exatamente.".into(),
        context: String::new(),
        deadline_ms: None,
        role_instructions: String::new(),
        paths: vec![],
        depends_on: Vec::new(),
        can_delegate: false,
        account: String::new(),
    }
}
