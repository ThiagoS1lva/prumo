//! Núcleo em memória de uma execução: valida as chamadas de ferramenta da sessão raiz, cria uma
//! sessão por tarefa, recolhe o fim do turno do executor e entrega o resultado ao coordenador
//! quando a sessão dele estiver livre. Tudo que sai daqui é uma `Action` no diário.
//!
//! A raiz e os executores cujo papel delega pedem tarefas até `Limits::max_depth`; cada tarefa
//! tem uma tentativa ativa por vez e entra numa fila com pré-requisitos e vagas (`core_sched`).
//! O estado (`RunState`) só muda por `log`, que registra o fato e o aplica; a mesma dobra
//! reconstrói a execução a partir do diário.

use std::path::PathBuf;

use super::clock::Clock;
use super::domain::{
    Actor, AgentInfo, AttemptId, DelegateRequest, Outcome, Receipt, SessionKey, TaskId, TaskState,
    TaskStatus, ToolError,
};
use super::journal::{Action, Entry, Journal};
use super::state::{RunState, Task};

/// Tamanho máximo do objetivo e do contexto de um pedido.
const MAX_REQUEST_CHARS: usize = 16_000;

/// Tetos da execução. Os campos com padrão próprio reproduzem o comportamento dos diários
/// gravados antes deles (só a raiz delegava e nada esperava vaga).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Tarefas além da raiz.
    pub max_tasks: usize,
    /// Prazo padrão de cada tentativa.
    pub default_deadline_ms: u64,
    /// Soma do tempo em turno de todas as sessões. Diários antigos só tinham prazo por tarefa.
    #[serde(default)]
    pub active_budget_ms: Option<u64>,
    /// Níveis de delegação abaixo da raiz (1: só a raiz delega).
    #[serde(default = "legacy_depth")]
    pub max_depth: u8,
    /// Executores em turno ao mesmo tempo.
    #[serde(default = "unlimited")]
    pub max_concurrent: usize,
    /// Executores em turno ao mesmo tempo na mesma conta.
    #[serde(default = "unlimited")]
    pub max_concurrent_per_account: usize,
    /// Turnos da execução inteira (raiz, executores e entregas).
    #[serde(default = "unlimited")]
    pub max_turns: usize,
    /// Tentativas de uma tarefa (a primeira mais as repetições pedidas na recuperação).
    #[serde(default = "unlimited_attempts")]
    pub max_attempts_per_task: u8,
}

fn legacy_depth() -> u8 {
    1
}

fn unlimited() -> usize {
    usize::MAX
}

fn unlimited_attempts() -> u8 {
    u8::MAX
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tasks: 12,
            default_deadline_ms: 60 * 60 * 1000,
            active_budget_ms: None,
            max_depth: 2,
            max_concurrent: 4,
            max_concurrent_per_account: 2,
            max_turns: 64,
            max_attempts_per_task: 2,
        }
    }
}

impl Limits {
    /// Tetos de uma equipe congelada. `app_slots` limita os executores em turno no app inteiro.
    pub fn from_team(team: &super::teams::TeamLimits, app_slots: usize) -> Self {
        Self {
            max_tasks: team.max_tasks,
            default_deadline_ms: Self::default().default_deadline_ms,
            active_budget_ms: Some(team.active_budget_ms),
            max_depth: team.max_depth.max(1),
            max_concurrent: team.max_concurrent_per_run.min(app_slots).max(1),
            max_concurrent_per_account: team.max_concurrent_per_account.max(1),
            max_turns: team.max_turns.max(2),
            max_attempts_per_task: team.max_attempts_per_task.max(1),
        }
    }
}

pub struct Orchestrator<C: Clock> {
    pub(super) clock: C,
    pub(super) state: RunState,
    pub(super) journal: Journal,
    /// Limite físico da execução com base Git. A reserva continua durante esperas por filhos.
    pub(super) writers: Option<usize>,
    pub(super) outbox: Vec<(u64, Action)>,
}

impl<C: Clock> Orchestrator<C> {
    /// Execução nova sobre a conversa raiz já aberta pelo usuário.
    pub fn new(clock: C, limits: Limits, agents: Vec<AgentInfo>, cwd: PathBuf) -> Self {
        let state = RunState::new(agents.clone(), limits.clone(), cwd.clone());
        let mut orch = Self {
            clock,
            state,
            journal: Journal::default(),
            writers: None,
            outbox: Vec::new(),
        };
        orch.log(Entry::RunStarted {
            agents,
            limits,
            cwd,
        });
        orch
    }

    pub fn root(&self) -> SessionKey {
        self.state.root
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// Ações pendentes para o adaptador, na ordem em que foram decididas.
    #[cfg(test)]
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.outbox)
            .into_iter()
            .map(|(_, action)| action)
            .collect()
    }

    /// Reserva um identificador. O `apply` do registro que o usa também avança o contador, para
    /// que a releitura do diário chegue ao mesmo valor.
    pub(super) fn fresh_id(&mut self) -> u64 {
        let id = self.state.next_id;
        self.state.next_id += 1;
        id
    }

    /// Registra o fato e o aplica ao estado. É o único caminho que muda o estado.
    pub(super) fn log(&mut self, entry: Entry) {
        let now = self.clock.now();
        self.state
            .apply(self.journal.records().len() as u64 + 1, now, &entry);
        self.journal.push(now, entry);
    }

    /// O estado reconstruído do diário é igual ao estado vivo (conferido nas simulações).
    #[cfg(test)]
    pub fn replay_matches(&self) -> bool {
        RunState::replay(self.journal.records()).as_ref() == Some(&self.state)
    }

    pub(super) fn act(&mut self, action: Action) {
        self.log(Entry::Action(action.clone()));
        self.outbox
            .push((self.journal.records().len() as u64, action));
    }

    // --- Ferramentas da ponte -------------------------------------------------------------

    pub fn list_agents(&self, _from: SessionKey) -> Vec<AgentInfo> {
        self.state.agents.clone()
    }

    pub fn delegate(
        &mut self,
        from: SessionKey,
        req: DelegateRequest,
    ) -> Result<Receipt, ToolError> {
        let fingerprint = req.fingerprint();
        self.delegate_with_fingerprint(from, req, fingerprint)
    }

    /// Pedido já visto com a mesma chave: o recibo antigo, ou conflito se o conteúdo mudou.
    /// O condutor consulta antes da política, para que repetir um pedido não mude nada.
    pub fn seen_request(
        &self,
        from: SessionKey,
        request_id: &str,
        fingerprint: &str,
    ) -> Option<Result<Receipt, ToolError>> {
        let (seen, task) = self.state.requests.get(&(from, request_id.to_string()))?;
        Some(if seen == fingerprint {
            Ok(self.receipt(*task))
        } else {
            Err(ToolError::Conflict(format!(
                "request_id {request_id} já usado com outro conteúdo"
            )))
        })
    }

    /// Cria a tarefa na fila e despacha o que puder. `fingerprint` é o do pedido original do
    /// agente (antes da política), para a idempotência não depender da rota escolhida.
    pub fn delegate_with_fingerprint(
        &mut self,
        from: SessionKey,
        req: DelegateRequest,
        fingerprint: String,
    ) -> Result<Receipt, ToolError> {
        if self.state.paused {
            return Err(ToolError::Forbidden("execução pausada".into()));
        }
        if let Some(seen) = self.seen_request(from, &req.request_id, &fingerprint) {
            return seen;
        }
        self.validate(from, &req)?;

        let mut reservations = super::workspace::PathReservations::default();
        for (&id, existing) in &self.state.tasks {
            if !matches!(existing.state, TaskState::Failed(_) | TaskState::Canceled) {
                reservations
                    .reserve(id, &existing.paths)
                    .map_err(|e| ToolError::InvalidRequest(e.to_string()))?;
            }
        }
        reservations
            .reserve(TaskId(self.state.next_id), &req.paths)
            .map_err(|e| ToolError::InvalidRequest(e.to_string()))?;
        let task = TaskId(self.fresh_id());
        let child = SessionKey(self.fresh_id());
        let attempt = AttemptId(self.fresh_id());
        let timeout_ms = req
            .deadline_ms
            .unwrap_or(self.state.limits.default_deadline_ms);
        let deadline = self.clock.now().plus_ms(timeout_ms);
        let depth = self.state.sessions[&from].depth + 1;
        let may_delegate = req.can_delegate && depth < self.state.limits.max_depth;
        let prompt = task_prompt(task, &req, may_delegate);
        self.log(Entry::TaskCreated {
            task,
            parent: from,
            child,
            attempt,
            target: req.target,
            request_id: req.request_id.clone(),
            fingerprint,
            timeout_ms,
            deadline,
            prompt,
            role: req.role.trim().to_string(),
            objective: req.objective.trim().to_string(),
            paths: req.paths.clone(),
            depends_on: req.depends_on.clone(),
            can_delegate: req.can_delegate,
            account: req.account.clone(),
            queued: true,
        });
        self.dispatch();
        Ok(self.receipt(task))
    }

    fn validate(&self, from: SessionKey, req: &DelegateRequest) -> Result<(), ToolError> {
        if self.budget_spent() {
            return Err(ToolError::Forbidden("tempo ativo esgotado".into()));
        }
        if self.state.canceled {
            return Err(ToolError::Forbidden("execução cancelada".into()));
        }
        let Some(session) = self.state.sessions.get(&from) else {
            return Err(ToolError::Forbidden("sessão fora da execução".into()));
        };
        if from != self.state.root {
            let task = session.task.and_then(|id| self.state.tasks.get(&id));
            let Some(task) = task.filter(|t| t.state == TaskState::Running && session.open) else {
                return Err(ToolError::Forbidden(
                    "só delega quem executa uma tarefa ativa".into(),
                ));
            };
            if !task.can_delegate {
                return Err(ToolError::Forbidden(format!(
                    "o papel {} não delega",
                    task.display_role()
                )));
            }
        }
        if session.depth + 1 > self.state.limits.max_depth {
            return Err(ToolError::LimitReached(format!(
                "nível máximo de delegação ({}) atingido",
                self.state.limits.max_depth
            )));
        }
        if req.request_id.trim().is_empty()
            || req.role.trim().is_empty()
            || req.objective.trim().is_empty()
        {
            return Err(ToolError::InvalidRequest(
                "request_id, role e objective são obrigatórios".into(),
            ));
        }
        if req.objective.chars().count() + req.context.chars().count() > MAX_REQUEST_CHARS {
            return Err(ToolError::InvalidRequest(format!(
                "objetivo e contexto passam de {MAX_REQUEST_CHARS} caracteres"
            )));
        }
        for dep in &req.depends_on {
            match self.state.tasks.get(dep) {
                None => {
                    return Err(ToolError::InvalidRequest(format!(
                        "dependência desconhecida: {dep}"
                    )));
                }
                // Só tarefas da própria sessão: um ancestral nunca vira pré-requisito (ele
                // espera esta subárvore), e o grafo continua sem ciclos.
                Some(t) if t.parent != from => {
                    return Err(ToolError::Cycle(format!(
                        "{dep} não foi delegada por esta sessão; dependências só entre irmãs"
                    )));
                }
                Some(_) => {}
            }
        }
        // Um turno para a tarefa e outro reservado para a síntese da raiz.
        if self.state.turns_used + 2 > self.state.limits.max_turns {
            return Err(ToolError::LimitReached(format!(
                "limite de {} turnos atingido (um fica reservado para a síntese)",
                self.state.limits.max_turns
            )));
        }
        if !self.state.agents.iter().any(|a| a.provider == req.target) {
            return Err(ToolError::Unavailable(format!(
                "{} não está disponível nesta execução",
                req.target.label()
            )));
        }
        if self.state.tasks.len() >= self.state.limits.max_tasks {
            return Err(ToolError::LimitReached(format!(
                "limite de {} tarefas atingido",
                self.state.limits.max_tasks
            )));
        }
        Ok(())
    }

    fn receipt(&self, task: TaskId) -> Receipt {
        let t = &self.state.tasks[&task];
        Receipt {
            task,
            target: t.target,
            state: t.state.clone(),
        }
    }

    pub fn status(&self, actor: Actor, task: TaskId) -> Result<TaskStatus, ToolError> {
        let t = self.authorized(actor, task)?;
        let reason = match &t.state {
            TaskState::Waiting => Some(self.waiting_reason(task)),
            TaskState::Canceling | TaskState::Canceled if !t.cancel_reason.is_empty() => {
                Some(t.cancel_reason.clone())
            }
            _ => None,
        };
        Ok(TaskStatus {
            task,
            target: t.target,
            attempt: t.attempt,
            state: t.state.clone(),
            result: match (&t.state, &t.outcome) {
                (TaskState::Done, Some(Outcome::Done(text))) => Some(text.clone()),
                _ => None,
            },
            submission: t.submitted.clone(),
            reason,
        })
    }

    fn authorized(&self, actor: Actor, task: TaskId) -> Result<&Task, ToolError> {
        let t = self
            .state
            .tasks
            .get(&task)
            .ok_or_else(|| ToolError::InvalidRequest(format!("tarefa {task} não existe")))?;
        match actor {
            Actor::User => Ok(t),
            Actor::Session(s) if s == t.parent => Ok(t),
            Actor::Session(_) => Err(ToolError::Forbidden(format!(
                "a tarefa {task} pertence a outra sessão"
            ))),
        }
    }

    /// Pede o cancelamento. O estado final só vira `Canceled` quando o executor confirmar o fim
    /// do turno; nada da tarefa é entregue depois deste pedido.
    pub fn cancel_task(&mut self, actor: Actor, task: TaskId) -> Result<TaskState, ToolError> {
        self.cancel_task_because(actor, task, String::new())
    }

    /// Cancela a tarefa e a subárvore dela (as subtarefas delegadas pelo executor).
    pub fn cancel_task_because(
        &mut self,
        actor: Actor,
        task: TaskId,
        reason: String,
    ) -> Result<TaskState, ToolError> {
        let state = self.authorized(actor, task)?.state.clone();
        if state.is_final() || state == TaskState::Canceling {
            return Ok(state);
        }
        // O `apply` tira o resultado da caixa do pai e decide entre `Canceling` (executor em
        // turno, a interromper) e `Canceled`.
        self.log(Entry::TaskCanceled {
            task,
            reason: reason.trim().to_string(),
        });
        let t = &self.state.tasks[&task];
        let (child, new_state) = (t.child, t.state.clone());
        if new_state == TaskState::Canceling {
            self.act(Action::Interrupt { session: child });
        } else {
            self.close(child);
        }
        self.cancel_descendants(child, "tarefa pai cancelada");
        self.pump();
        Ok(new_state)
    }

    /// Cancela a execução: recusa novas delegações e cancela as tarefas em andamento.
    pub fn cancel_run(&mut self) {
        if !self.state.canceled {
            self.log(Entry::RunCanceled);
        }
        let live: Vec<TaskId> = self
            .state
            .tasks
            .iter()
            .filter(|(_, t)| !t.state.is_final())
            .map(|(id, _)| *id)
            .collect();
        for task in live {
            let _ = self.cancel_task(Actor::User, task);
        }
    }

    pub fn is_canceled(&self) -> bool {
        self.state.canceled
    }

    pub(super) fn close(&mut self, session: SessionKey) {
        if self.state.sessions.get(&session).is_some_and(|s| s.open) {
            self.act(Action::CloseSession { session });
        }
    }
}

/// Pedido enviado ao executor: papel, objetivo, instruções do papel, contexto e a forma esperada
/// da resposta. O texto é só para o executor: papel e objetivo ficam guardados à parte na tarefa.
fn task_prompt(task: TaskId, req: &DelegateRequest, may_delegate: bool) -> String {
    let mut text = format!(
        "{} · {}\n[Prumo] Tarefa {task} delegada pelo coordenador.\nObjetivo: {}\nRestrinja a busca por arquivos e ferramentas à worktree. Não procure em pastas pessoais ou AppData. Se uma ferramenta não estiver disponível no PATH, informe a limitação.\nEscrita permitida: {}. Ao delegar, declare paths para cada escritor.\n",
        req.role.trim(),
        req.objective
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(80)
            .collect::<String>(),
        req.objective.trim(),
        if req.paths.is_empty() {
            "nenhuma (somente leitura)".into()
        } else {
            format!("{:?}", req.paths)
        }
    );
    if !req.role_instructions.trim().is_empty() {
        text.push_str(&format!(
            "Instruções do papel:\n{}\n",
            req.role_instructions.trim()
        ));
    }
    if !req.context.trim().is_empty() {
        text.push_str(&format!("Contexto:\n{}\n", req.context));
    }
    text.push_str("Responda ao final com a síntese do resultado em até dez linhas. ");
    text.push_str(if may_delegate {
        "Você pode delegar partes a outros agentes com delegate_task; depois de delegar, \
         encerre o turno: os resultados chegam numa nova mensagem."
    } else {
        "Não delegue esta tarefa a outro agente."
    });
    text
}
