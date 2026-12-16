//! Teste ponta a ponta sem gastar cota: o condutor com `ChatSession`s sobre adaptadores falsos.
//! O coordenador falso chama a ponte por HTTP com a credencial da própria configuração, como o
//! `claude` faria; o executor falso responde com o valor que só ele recebeu.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use serde_json::{Value, json};

use super::core::Limits;
use super::domain::AgentInfo;
use super::driver::{Driver, SessionFactory};
use super::journal;
use crate::chat::attachment::Attachment;
use crate::chat::backend::{
    Answer, Approval, BackendEvent, ChatBackend, SelectOption, SessionConfig,
};
use crate::chat::session::ChatSession;
use crate::mcp_hub::http;
use crate::model::Provider;
use crate::sources::claude_transcript::Item;

const SECRET_PREFIX: &str = "Valor de teste: ";

enum Ev {
    Accepted,
    Text(String),
    Done { failed: bool },
}

enum Role {
    /// `confirm: false` imita um envio do Codex que nunca recebe confirmação.
    Coordinator {
        target: Provider,
        confirm: bool,
    },
    Executor {
        refuse: bool,
    },
}

struct FakeChat {
    provider: Provider,
    role: Role,
    items: Vec<Item>,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
}

impl FakeChat {
    fn new(provider: Provider, role: Role) -> Self {
        let (tx, rx) = unbounded();
        Self {
            provider,
            role,
            items: Vec::new(),
            tx,
            rx,
        }
    }
}

/// `tools/call` de `delegate_task` pela ponte; devolve o texto que o coordenador escreve.
fn delegate_over_http(cfg: &SessionConfig, target: Provider) -> String {
    let Some(bridge) = cfg.private_mcp.first() else {
        return "sem ponte".into();
    };
    let target = serde_json::to_value(target).unwrap();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "delegate_task",
        "arguments": { "request_id": "r1", "target": target, "role": "Implementação",
                       "objective": "Leia o valor de teste e devolva-o exatamente." } } });
    let headers: Vec<(&str, &str)> = bridge
        .headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let r = http::post(&bridge.url, call.to_string().as_bytes(), &headers).unwrap();
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("{}");
    let payload: Value = serde_json::from_str(text).unwrap();
    if v["result"]["isError"] == true {
        format!("erro: {}", payload["error"].as_str().unwrap_or(""))
    } else {
        format!("Delegado: {}", payload["task_id"].as_str().unwrap_or(""))
    }
}

/// O coordenador falso devolve o corpo do resultado (ou a falha) da entrega.
fn read_delivery(text: &str) -> String {
    let section = text.split("\n--- ").nth(1).unwrap_or("");
    match section.split_once('\n') {
        Some((_, body)) => body.trim().to_string(),
        None => section
            .split_once(": ")
            .map(|(_, r)| r)
            .unwrap_or("")
            .into(),
    }
}

impl ChatBackend for FakeChat {
    fn provider(&self) -> Provider {
        self.provider
    }
    fn is_alive(&self) -> bool {
        false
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
        cfg: &SessionConfig,
        _ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        let tx = self.tx.clone();
        match &self.role {
            // Como os adaptadores reais, confirma o envio antes do fim do turno (o Codex espera).
            Role::Coordinator { confirm, .. } if text.starts_with("[Prumo] Resultados") => {
                if *confirm {
                    let _ = tx.send(Ev::Accepted);
                }
                let _ = tx.send(Ev::Text(read_delivery(text)));
                let _ = tx.send(Ev::Done { failed: false });
            }
            Role::Coordinator { target, confirm } => {
                if *confirm {
                    let _ = tx.send(Ev::Accepted);
                }
                // Como o processo real: a chamada roda fora da thread de quem faz `poll`.
                let (cfg, target) = (cfg.clone(), *target);
                std::thread::spawn(move || {
                    let _ = tx.send(Ev::Text(delegate_over_http(&cfg, target)));
                    let _ = tx.send(Ev::Done { failed: false });
                });
            }
            Role::Executor { refuse: true } => anyhow::bail!("conta sem login"),
            Role::Executor { refuse: false } => {
                let value = text
                    .lines()
                    .find_map(|l| l.strip_prefix(SECRET_PREFIX))
                    .unwrap_or("sem valor")
                    .to_string();
                let _ = tx.send(Ev::Accepted);
                let _ = tx.send(Ev::Text(value));
                let _ = tx.send(Ev::Done { failed: false });
            }
        }
        Ok(())
    }
    fn interrupt(&mut self) {}
    fn answer_approval(&mut self, _approval: Approval, _answer: Answer) {}
    fn set_mode(&mut self, _mode: &str, _running: bool) {}
    fn set_model_effort(&mut self, _m: Option<&str>, _e: Option<&str>, _running: bool) {}
    fn shutdown(&mut self) {}
    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Ev::Accepted => {
                    if matches!(self.role, Role::Executor { .. }) {
                        out.push(BackendEvent::SessionId("acp-real".into()));
                    }
                    out.push(BackendEvent::SendFinished(Ok(())));
                }
                Ev::Text(text) => self.items.push(Item::Assistant { text }),
                Ev::Done { failed } => out.push(BackendEvent::TurnDone {
                    failed,
                    error: failed.then(|| "falhou".to_string()),
                }),
            }
        }
        out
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

/// A primeira sessão aberta é a raiz (coordenador); as seguintes, executores.
struct FakeFactory {
    coordinator: Provider,
    target: Provider,
    executor_refuses: bool,
    confirm: bool,
    opened: usize,
}

impl FakeFactory {
    fn new(coordinator: Provider, target: Provider) -> Self {
        Self {
            coordinator,
            target,
            executor_refuses: false,
            confirm: true,
            opened: 0,
        }
    }
}

impl SessionFactory for FakeFactory {
    fn account(&self, provider: Provider, _: &Path) -> anyhow::Result<String> {
        Ok(provider.slug().into())
    }
    fn open(&mut self, provider: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
        self.opened += 1;
        let role = if self.opened == 1 {
            assert_eq!(provider, self.coordinator);
            Role::Coordinator {
                target: self.target,
                confirm: self.confirm,
            }
        } else {
            Role::Executor {
                refuse: self.executor_refuses,
            }
        };
        let backend = Box::new(FakeChat::new(provider, role));
        let id = uuid::Uuid::new_v4().to_string();
        Ok(ChatSession::new(
            id,
            cwd.to_path_buf(),
            true,
            backend,
            None,
            None,
            "default".into(),
        ))
    }
}

/// Roda até a raiz completar `root_turns` turnos (ou 10 s) e dá mais algumas voltas para pegar
/// qualquer efeito atrasado.
/// Os agentes disponíveis são todos menos o OpenCode, para testar a recusa de destino.
fn run(factory: FakeFactory, secret: &str, root_turns: usize) -> Driver<FakeFactory> {
    let available = [Provider::Claude, Provider::Codex, Provider::Antigravity];
    run_with(factory, &available, secret, root_turns)
}

fn run_with(
    factory: FakeFactory,
    available: &[Provider],
    secret: &str,
    root_turns: usize,
) -> Driver<FakeFactory> {
    let agents = available
        .iter()
        .map(|p| AgentInfo {
            provider: *p,
            model: None,
        })
        .collect();
    let coordinator = factory.coordinator;
    let mut driver = Driver::start(
        factory,
        coordinator,
        PathBuf::from("descartavel"),
        agents,
        Limits::default(),
        egui::Context::default(),
    )
    .unwrap();
    driver.executor_context = Some(format!("{SECRET_PREFIX}{secret}"));
    driver.send_user("Peça ao Codex o valor de teste e responda só com ele.");
    let root = driver.root();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        driver.poll();
        let done = driver.turns().iter().filter(|t| t.session == root).count();
        if done >= root_turns {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..20 {
        driver.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    driver
}

fn root_outcomes(driver: &Driver<FakeFactory>) -> Vec<Result<String, String>> {
    let root = driver.root();
    driver
        .turns()
        .iter()
        .filter(|t| t.session == root)
        .map(|t| t.outcome.clone())
        .collect()
}

#[test]
fn ida_e_volta_pela_ponte_http_com_sessoes_de_chat() {
    let secret = uuid::Uuid::new_v4().to_string();
    let factory = FakeFactory::new(Provider::Claude, Provider::Codex);
    let driver = run(factory, &secret, 2);

    let root = root_outcomes(&driver);
    assert_eq!(root.len(), 2, "{:?}", driver.turns());
    assert!(root[0].as_ref().unwrap().starts_with("Delegado: t"));
    assert_eq!(root[1], Ok(secret.clone()));
    let child: Vec<_> = driver
        .turns()
        .iter()
        .filter(|t| t.provider == Provider::Codex)
        .collect();
    assert_eq!(child.len(), 1);
    assert_eq!(child[0].outcome, Ok(secret));
    assert_eq!(driver.open_children(), 0);
    assert_eq!(driver.denied_approvals, 0);
    let records = driver.orchestrator().journal().records();
    assert_eq!(journal::check_quiescent(records), vec![]);
}

#[test]
fn recusa_de_envio_do_executor_volta_ao_coordenador_como_falha() {
    let factory = FakeFactory {
        executor_refuses: true,
        ..FakeFactory::new(Provider::Claude, Provider::Codex)
    };
    let driver = run(factory, "nao-usado", 2);

    let root = root_outcomes(&driver);
    assert_eq!(root.len(), 2, "{:?}", driver.turns());
    let last = root[1].as_ref().unwrap();
    assert!(last.contains("conta sem login"), "{last}");
    assert_eq!(driver.open_children(), 0);
    let records = driver.orchestrator().journal().records();
    assert_eq!(journal::check_quiescent(records), vec![]);
}

#[test]
fn destino_indisponivel_e_recusado_sem_abrir_sessao() {
    let factory = FakeFactory::new(Provider::Claude, Provider::Opencode);
    let driver = run(factory, "nao-usado", 1);

    assert_eq!(
        root_outcomes(&driver),
        vec![Ok("erro: unavailable".to_string())]
    );
    assert_eq!(driver.turns().len(), 1);
    assert_eq!(driver.open_children(), 0);
}

/// Matriz simulada da etapa 2: os 16 pares, inclusive duas sessões do mesmo provider. Prova o
/// caminho do condutor e da ponte para qualquer par; a injeção da ponte em cada adaptador real
/// é coberta pelos testes de cada adaptador e por `dados_reais_orquestracao_descoberta`.
#[test]
fn matriz_simulada_dos_16_pares() {
    let mut failures = Vec::new();
    for coordinator in Provider::ALL {
        for target in Provider::ALL {
            let secret = uuid::Uuid::new_v4().to_string();
            let factory = FakeFactory::new(coordinator, target);
            let driver = run_with(factory, &Provider::ALL, &secret, 2);
            let root = root_outcomes(&driver);
            let children: Vec<_> = driver
                .turns()
                .iter()
                .filter(|t| t.session != driver.root())
                .collect();
            let records = driver.orchestrator().journal().records();
            let ok = root.get(1) == Some(&Ok(secret.clone()))
                && children.len() == 1
                && children[0].provider == target
                && driver.open_children() == 0
                && journal::check_quiescent(records).is_empty()
                && driver.orchestrator().replay_matches();
            if !ok {
                failures.push(format!(
                    "{} -> {}: {:?}",
                    coordinator.label(),
                    target.label(),
                    driver.turns()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn entrega_a_conversa_que_se_ve_ocupada_falha_em_vez_de_ficar_presa_na_fila() {
    let factory = FakeFactory {
        confirm: false,
        ..FakeFactory::new(Provider::Codex, Provider::Claude)
    };
    let driver = run(factory, "nao-usado", 1);

    let root = driver.root();
    assert_eq!(driver.send_failures.len(), 1, "{:?}", driver.send_failures);
    assert_eq!(driver.send_failures[0].0, root);
    assert!(driver.send_failures[0].1.contains("ocupada"));
    assert!(driver.chat(root).unwrap().queue.is_empty());
    assert_eq!(driver.open_children(), 0);
    let records = driver.orchestrator().journal().records();
    assert_eq!(journal::check_quiescent(records), vec![]);
}

#[test]
fn recuperacao_do_condutor_nao_repete_entrega_concluida() {
    let file = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
    let factory = || FakeFactory::new(Provider::Claude, Provider::Codex);
    let ctx = egui::Context::default();
    let mut driver = Driver::start(
        factory(),
        Provider::Claude,
        std::env::current_dir().unwrap(),
        vec![AgentInfo {
            provider: Provider::Codex,
            model: None,
        }],
        Limits::default(),
        ctx.clone(),
    )
    .unwrap();
    driver.persist(&file).unwrap();
    driver.send_user("delegue");
    let until = Instant::now() + Duration::from_secs(5);
    while driver.turns().len() < 3 && Instant::now() < until {
        driver.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(driver.turns().len(), 3);
    assert!(Driver::reopen(factory(), &file, ctx.clone()).is_err());
    driver.pause_and_save().unwrap();
    assert!(driver.resume(&[], None).is_err());
    let mut driver = Driver::reopen(factory(), &file, ctx).unwrap();
    assert!(Driver::reopen(factory(), &file, egui::Context::default()).is_err());
    assert!(driver.orchestrator().paused());
    assert!(driver.recovery_summary.contains("delegue"));
    assert!(
        driver
            .previous
            .iter()
            .any(|link| link.id == "acp-real" && !link.found)
    );
    driver.send_user("bloqueado");
    driver.poll();
    assert!(driver.chat(driver.root()).unwrap().items().is_empty());
    driver.resume(&[], None).unwrap();
    driver.poll();
    assert!(driver.turns().is_empty());
    assert!(driver.send_recovery_summary().is_ok());
    assert!(driver.send_recovery_summary().is_err());
    assert!(driver.orchestrator().replay_matches());
    assert!(journal::check_quiescent(driver.orchestrator().journal().records()).is_empty());
    drop(driver);
    let mut driver = Driver::reopen(factory(), &file, egui::Context::default()).unwrap();
    driver.resume(&[], None).unwrap();
    driver.fail_writes();
    let saved = driver.orchestrator().journal().records().len();
    driver.send_user("não enviar");
    assert!(driver.storage_error().is_some());
    assert!(driver.chat(driver.root()).unwrap().items().is_empty());
    assert_eq!(driver.orchestrator().journal().records().len(), saved);
    assert!(driver.orchestrator().replay_matches());
    drop(driver);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn condutor_so_repete_envio_persistido_com_autorizacao() {
    use super::clock::ManualClock;
    use super::core::Orchestrator;
    use super::sim::request;
    use super::store::Store;

    let file = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
    let mut orch = Orchestrator::new(
        ManualClock::default(),
        Limits::default(),
        vec![AgentInfo {
            provider: Provider::Codex,
            model: None,
        }],
        std::env::current_dir().unwrap(),
    );
    let factory = FakeFactory::new(Provider::Claude, Provider::Codex);
    let scope = super::reconcile::Scope::capture(
        &factory,
        &orch.state.cwd,
        [Provider::Claude, Provider::Codex],
    )
    .unwrap();
    orch.log(journal::Entry::Scope(scope));
    let task = orch
        .delegate(orch.root(), request("r1", Provider::Codex))
        .unwrap()
        .task;
    drop(Store::create(&file, Provider::Claude, orch.journal()).unwrap());
    let mut driver = Driver::reopen(factory, &file, egui::Context::default()).unwrap();
    assert!(driver.resume(&[], None).is_err());
    driver.poll();
    assert_eq!(driver.open_children(), 0);
    driver.executor_context = Some(format!("{SECRET_PREFIX}ok"));
    driver.resume(&[task], None).unwrap();
    for _ in 0..4 {
        driver.poll();
    }
    assert_eq!(root_outcomes(&driver), vec![Ok("ok".into())]);
    assert_eq!(driver.open_children(), 0);
    assert!(driver.orchestrator().replay_matches());
    drop(driver);
    let (store, _, journal) = Store::open(&file).unwrap();
    assert!(journal::check_quiescent(journal.records()).is_empty());
    drop(store);
    std::fs::remove_file(file).unwrap();
}
