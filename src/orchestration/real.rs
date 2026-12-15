//! Ensaio real da etapa 1 (seção 2 do `docs/orquestracao.md`): o Claude coordena, o Codex
//! executa, numa pasta temporária, pelo condutor e pela ponte de verdade. **Gasta cota**: só
//! roda com `PRUMO_ORQUESTRACAO_ENSAIO` (número de rodadas positivas), para que
//! `cargo test dados_reais -- --ignored` continue sem gastar nada.
//!
//! `PRUMO_ORQUESTRACAO_ENSAIO=5 cargo test dados_reais_orquestracao -- --ignored --nocapture`
//!
//! Opcionais: `PRUMO_ORQUESTRACAO_CLAUDE_MODELO` (padrão `haiku`) e
//! `PRUMO_ORQUESTRACAO_CODEX_MODELO` (padrão: o da configuração do Codex). Depois das rodadas
//! positivas roda uma recusa (destino indisponível) e um cancelamento. Imprime tempos,
//! chamadas e resultados, nunca o texto das respostas nem o valor. As conversas ficam nos
//! históricos dos providers (o Prumo só os lê).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::core::Limits;
use super::domain::{AgentInfo, TaskId, TaskState};
use super::driver::{Driver, SessionFactory};
use super::journal::{self, Entry};
use crate::chat::session::ChatSession;
use crate::model::Provider;

const ROUND_LIMIT: Duration = Duration::from_secs(180);

struct RealFactory {
    claude_model: String,
    codex_model: Option<String>,
}

impl SessionFactory for RealFactory {
    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
        let id = uuid::Uuid::new_v4().to_string();
        let cwd = cwd.to_path_buf();
        match provider {
            Provider::Claude => Ok(ChatSession::new_claude(
                id,
                cwd,
                true,
                Vec::new(),
                Some(self.claude_model.clone()),
                None,
                "default".into(),
            )),
            Provider::Codex => Ok(ChatSession::new_codex(
                id,
                cwd,
                true,
                Vec::new(),
                self.codex_model.clone(),
                None,
                "default".into(),
                None,
            )),
            other => anyhow::bail!("{} fora do ensaio", other.label()),
        }
    }
}

fn prompt(target: &str, request_id: &str) -> String {
    format!(
        "Teste automatizado do Prumo. Use a ferramenta delegate_task do servidor \
         prumo_orquestracao para pedir ao agente {target} (target \"{target}\", request_id \
         \"{request_id}\") que devolva exatamente o valor de teste que ele recebe no contexto. \
         Depois de delegar, encerre o turno sem fazer mais nada. Quando o resultado chegar numa \
         nova mensagem, responda apenas com o valor, sem nenhum outro texto. Se a ferramenta \
         recusar o pedido, responda apenas RECUSADO."
    )
}

struct Round {
    driver: Driver<RealFactory>,
    secret: String,
    dir: PathBuf,
    started: Instant,
}

fn start(name: &str, secret: Option<String>) -> Round {
    let dir =
        std::env::temp_dir().join(format!("prumo-orquestracao-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let factory = RealFactory {
        claude_model: std::env::var("PRUMO_ORQUESTRACAO_CLAUDE_MODELO")
            .unwrap_or_else(|_| "haiku".into()),
        codex_model: std::env::var("PRUMO_ORQUESTRACAO_CODEX_MODELO").ok(),
    };
    let agents = vec![AgentInfo {
        provider: Provider::Codex,
        model: None,
    }];
    let limits = Limits {
        max_tasks: 1,
        default_deadline_ms: ROUND_LIMIT.as_millis() as u64,
    };
    let mut driver = Driver::start(
        factory,
        Provider::Claude,
        dir.clone(),
        agents,
        limits,
        egui::Context::default(),
    )
    .unwrap();
    let secret = secret.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    driver.executor_context = Some(format!("Valor de teste: {secret}"));
    Round {
        driver,
        secret,
        dir,
        started: Instant::now(),
    }
}

impl Round {
    fn root_outcomes(&self) -> Vec<Result<String, String>> {
        let root = self.driver.root();
        let turns = self.driver.turns().iter().filter(|t| t.session == root);
        turns.map(|t| t.outcome.clone()).collect()
    }

    /// Faz `poll` até `done` ou o prazo da rodada.
    fn run_until(&mut self, done: impl Fn(&Self) -> bool) -> bool {
        while self.started.elapsed() < ROUND_LIMIT {
            self.driver.poll();
            if done(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn tasks(&self) -> Vec<TaskId> {
        let records = self.driver.orchestrator().journal().records();
        records
            .iter()
            .filter_map(|r| match r.entry {
                Entry::TaskCreated { task, .. } => Some(task),
                _ => None,
            })
            .collect()
    }

    fn root_idle(&self) -> bool {
        let root = self.driver.root();
        self.driver.chat(root).is_some_and(|c| !c.running)
    }

    /// Encerra tudo e imprime o resumo. Devolve as violações do diário.
    fn finish(mut self, label: &str, ok: bool) -> bool {
        let secs = self.started.elapsed().as_secs_f32();
        let idle = self.driver.open_children() == 0 && self.root_idle();
        let violations = journal::check_quiescent(self.driver.orchestrator().journal().records());
        let calls: Vec<String> = self
            .driver
            .calls()
            .iter()
            .map(|c| match &c.error {
                Some(code) => format!("{}:{code}", c.tool),
                None => c.tool.to_string(),
            })
            .collect();
        let turns: Vec<String> = self
            .driver
            .turns()
            .iter()
            .map(|t| {
                let r = if t.outcome.is_ok() { "ok" } else { "falhou" };
                format!("{}:{r}", t.provider.label())
            })
            .collect();
        let pass = ok && idle && violations.is_empty();
        println!(
            "{label}: {} em {secs:.1}s | chamadas {calls:?} | turnos {turns:?} | aprovações negadas {} | ociosa {idle} | violações {violations:?}",
            if pass { "PASSOU" } else { "FALHOU" },
            self.driver.denied_approvals,
        );
        if !ok {
            for t in self.driver.turns() {
                if let Err(e) = &t.outcome {
                    println!("  erro {}: {e}", t.provider.label());
                }
            }
        }
        self.driver.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
        pass
    }
}

fn version(binary: &Path) -> String {
    std::process::Command::new(binary)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|e| format!("? ({e})"))
}

fn positive(n: usize) -> bool {
    let mut round = start(&format!("r{n}"), None);
    round
        .driver
        .send_user(&prompt("codex", &format!("ensaio-{n}")));
    round.run_until(|r| r.root_outcomes().len() >= 2);
    let outcomes = round.root_outcomes();
    let answer_ok = outcomes.get(1) == Some(&Ok(round.secret.clone()));
    let delegations = round.tasks().len();
    let ok = answer_ok && delegations == 1 && outcomes.len() == 2;
    round.finish(&format!("rodada {n}"), ok)
}

fn refusal() -> bool {
    let mut round = start("recusa", None);
    round.driver.send_user(&prompt("opencode", "ensaio-recusa"));
    round.run_until(|r| !r.root_outcomes().is_empty());
    let refused = round
        .driver
        .calls()
        .iter()
        .any(|c| c.error.as_deref() == Some("unavailable"));
    let ok = refused && round.tasks().is_empty() && round.root_outcomes().len() == 1;
    round.finish("recusa", ok)
}

fn cancellation() -> bool {
    let mut round = start("cancelamento", None);
    round
        .driver
        .send_user(&prompt("codex", "ensaio-cancelamento"));
    // Cancela assim que o executor recebe o pedido.
    let started = round.run_until(|r| !r.tasks().is_empty() && r.driver.open_children() > 0);
    let Some(task) = round.tasks().first().copied().filter(|_| started) else {
        return round.finish("cancelamento (sem delegação)", false);
    };
    let _ = round.driver.cancel_task(task);
    round.run_until(|r| {
        let state = r
            .driver
            .orchestrator()
            .status(super::domain::Actor::User, task);
        state.is_ok_and(|s| s.state == TaskState::Canceled) && r.root_idle()
    });
    // Espera mais um pouco: uma entrega atrasada apareceria como segundo turno da raiz.
    let quiet_until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < quiet_until {
        round.driver.poll();
        std::thread::sleep(Duration::from_millis(20));
    }
    let state = round
        .driver
        .orchestrator()
        .status(super::domain::Actor::User, task)
        .map(|s| s.state);
    let ok = state == Ok(TaskState::Canceled) && round.root_outcomes().len() == 1;
    round.finish("cancelamento", ok)
}

#[test]
#[ignore = "orquestração real: gasta cota e só roda com PRUMO_ORQUESTRACAO_ENSAIO"]
fn dados_reais_orquestracao_claude_codex() {
    let Some(rounds) = std::env::var("PRUMO_ORQUESTRACAO_ENSAIO")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        println!("defina PRUMO_ORQUESTRACAO_ENSAIO=<rodadas> para rodar");
        return;
    };
    let claude = crate::sources::probe::resolve_binary("claude");
    println!("claude: {}", version(&claude));
    match crate::sources::codex_bin::find(None) {
        Some(codex) => println!("codex: {}", version(&codex)),
        None => panic!("codex não encontrado"),
    }
    let mut results = Vec::new();
    for n in 1..=rounds {
        let pass = positive(n);
        results.push(pass);
        if !pass {
            // O critério pede rodadas consecutivas: parar evita gastar cota à toa.
            break;
        }
    }
    let consecutive = results.iter().take_while(|p| **p).count();
    let refused = refusal();
    let canceled = cancellation();
    println!(
        "resumo: {consecutive}/{rounds} rodadas consecutivas, recusa {refused}, cancelamento {canceled}"
    );
    assert!(consecutive == rounds && refused && canceled);
}
