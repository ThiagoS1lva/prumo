use std::collections::BTreeMap;
use std::time::Duration;

use super::super::mcp::{CodexCli, McpStatus};
use super::system::{BACKUPS_KEPT, read_json_provider};
use super::*;
use Provider::{Antigravity as Agy, Claude, Codex, Opencode};

#[test]
fn refresh_so_planeja_sem_escrever() {
    let mut fake = Fake::default();
    fake.servers.push(server(Claude, "a", stdio("npx")));
    let mut state = SyncState {
        approved: true,
        ..Default::default()
    };

    let report = refresh(&mut fake, &mut state);
    assert!(fake.writes.is_empty());
    assert!(fake.backups.is_empty());
    assert!(!report.pending.is_empty());
    assert!(report.done.is_empty());
    assert!(report.failed.is_empty());
}

fn stdio(command: &str) -> McpTransport {
    McpTransport::Stdio {
        command: command.into(),
        args: Vec::new(),
        env: BTreeMap::new(),
    }
}

fn server(provider: Provider, name: &str, transport: McpTransport) -> McpServer {
    McpServer {
        name: name.into(),
        provider,
        scope: McpScope::User,
        transport,
        enabled: true,
        status: McpStatus::Enabled,
        tools: Vec::new(),
        non_portable: Vec::new(),
    }
}

/// Providers em memória, com falhas que dá para ligar.
#[derive(Default)]
struct Fake {
    servers: Vec<McpServer>,
    writes: Vec<String>,
    backups: Vec<Provider>,
    fail_add: Option<Provider>,
    silent_add: Option<Provider>,
    fail_backup: bool,
    /// Aparece depois de N leituras, como se instalado por fora.
    appears: Option<(usize, McpServer)>,
    reads: usize,
    /// O OpenCode instalado (quarto destino).
    opencode: bool,
}

impl Fake {
    fn with(servers: &[(Provider, &str, &str)]) -> Self {
        Self {
            servers: servers
                .iter()
                .map(|(p, n, c)| server(*p, n, stdio(c)))
                .collect(),
            ..Default::default()
        }
    }

    fn get(&self, provider: Provider, name: &str) -> Option<&McpTransport> {
        self.servers
            .iter()
            .find(|s| s.provider == provider && s.name == name)
            .map(|s| &s.transport)
    }

    fn drop_server(&mut self, provider: Provider, name: &str) {
        self.servers
            .retain(|s| !(s.provider == provider && s.name == name));
    }
}

impl Providers for Fake {
    fn read(&mut self, _: &SyncState) -> Vec<ProviderMcps> {
        self.reads += 1;
        if self.appears.as_ref().is_some_and(|(n, _)| self.reads >= *n) {
            let (_, server) = self.appears.take().unwrap();
            self.servers.push(server);
        }
        let opencode = self.opencode.then_some(Opencode);
        Provider::ENABLED
            .into_iter()
            .chain(opencode)
            .map(|provider| ProviderMcps {
                provider,
                servers: self
                    .servers
                    .iter()
                    .filter(|s| s.provider == provider)
                    .cloned()
                    .collect(),
                unreadable: Vec::new(),
            })
            .collect()
    }

    fn backup(&mut self, provider: Provider) -> Result<(), SourceError> {
        if self.fail_backup {
            return Err(SourceError::new("sem cópia"));
        }
        self.backups.push(provider);
        Ok(())
    }

    fn add(&mut self, p: Provider, name: &str, t: &McpTransport) -> Result<bool, SourceError> {
        self.writes.push(format!("add {} {name}", p.slug()));
        if self.fail_add == Some(p) {
            return Err(SourceError::new("o CLI falhou"));
        }
        if self.silent_add != Some(p) {
            self.servers.push(server(p, name, t.clone()));
        }
        Ok(false)
    }

    fn replace(&mut self, old: &McpServer, t: &McpTransport) -> Result<bool, SourceError> {
        self.writes
            .push(format!("replace {} {}", old.provider.slug(), old.name));
        self.drop_server(old.provider, &old.name);
        self.servers
            .push(server(old.provider, &old.name, t.clone()));
        Ok(false)
    }

    fn remove(&mut self, p: Provider, name: &str) -> Result<(), SourceError> {
        self.writes.push(format!("remove {} {name}", p.slug()));
        self.drop_server(p, name);
        Ok(())
    }
}

/// `a` e `b` no Claude, já aprovados e copiados.
fn synced() -> (Fake, SyncState) {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    let mut state = SyncState::default();
    approve(&mut fake, &mut state);
    fake.writes.clear();
    fake.backups.clear();
    (fake, state)
}

#[test]
fn observador_copia_o_novo_so_depois_da_aprovacao() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    let mut state = SyncState::default();
    let mut last = None;
    assert_eq!(watched(&mut fake, &mut state, &mut last), Watched::Changed);
    assert_eq!(
        watched(&mut fake, &mut state, &mut last),
        Watched::Unchanged
    );
    assert!(fake.writes.is_empty());
    assert_eq!(state, SyncState::default());

    approve(&mut fake, &mut state);
    fake.writes.clear();
    fake.servers.push(server(Agy, "b", stdio("v2")));
    let Watched::Synced(report) = watched(&mut fake, &mut state, &mut last) else {
        panic!("devia sincronizar");
    };
    assert_eq!(report.done.len(), 2);
    assert_eq!(fake.writes, ["add claude b", "add codex b"]);

    // A própria escrita é conferida na passada seguinte, sem escrever de novo.
    assert_eq!(
        watched(&mut fake, &mut state, &mut last),
        Watched::Synced(SyncReport::default())
    );
    assert_eq!(
        watched(&mut fake, &mut state, &mut last),
        Watched::Unchanged
    );
    assert_eq!(fake.writes.len(), 2);
}

#[test]
fn observador_nao_repete_falha_nem_propaga_remocao() {
    let (mut fake, mut state) = synced();
    let mut last = None;
    fake.fail_add = Some(Codex);
    fake.servers.push(server(Claude, "b", stdio("v2")));
    watched(&mut fake, &mut state, &mut last);
    let writes = fake.writes.len();
    // O `agy` recebeu a cópia, então há uma passada de conferência; ela tenta o Codex mais
    // uma vez e depois para.
    watched(&mut fake, &mut state, &mut last);
    let retried = fake.writes.len();
    assert!(retried <= writes + 1);
    assert_eq!(
        watched(&mut fake, &mut state, &mut last),
        Watched::Unchanged
    );
    assert_eq!(fake.writes.len(), retried);

    fake.writes.clear();
    fake.drop_server(Claude, "a");
    let Watched::Synced(report) = watched(&mut fake, &mut state, &mut last) else {
        panic!("devia sincronizar");
    };
    assert!(!fake.writes.iter().any(|w| w.ends_with(" a")));
    assert!(
        report
            .pending
            .iter()
            .any(|a| matches!(a, SyncAction::Removed { name, .. } if name == "a"))
    );
}

#[test]
fn desligado_o_observador_nao_escreve_e_ligar_copia_o_pendente() {
    let (mut fake, mut state) = synced();
    let mut last = None;
    let off = Decision::SetAutomatic(false);
    decide(&mut fake, &mut state, &off);
    fake.servers.push(server(Claude, "b", stdio("v2")));
    assert_eq!(watched(&mut fake, &mut state, &mut last), Watched::Changed);
    assert!(fake.writes.is_empty());

    // O clique continua valendo com o interruptor desligado.
    let report = run_automatic(&mut fake, &mut state);
    assert_eq!(report.done.len(), 2);

    fake.servers.push(server(Claude, "c", stdio("v3")));
    fake.writes.clear();
    refresh(&mut fake, &mut state);
    assert!(fake.writes.is_empty());
    let report = decide(&mut fake, &mut state, &Decision::SetAutomatic(true));
    assert!(!state.auto_off);
    assert_eq!(report.done.len(), 2);
    assert_eq!(fake.writes, ["add antigravity c", "add codex c"]);
}

#[test]
fn nada_e_escrito_antes_da_aprovacao() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    let mut state = SyncState::default();
    let report = run_automatic(&mut fake, &mut state);
    assert!(fake.writes.is_empty() && fake.backups.is_empty());
    assert_eq!(report.pending.len(), 2);

    let report = approve(&mut fake, &mut state);
    assert_eq!(fake.writes, ["add antigravity a", "add codex a"]);
    assert_eq!(fake.backups, [Agy, Codex]);
    assert_eq!(report.done.len(), 2);
    assert!(report.pending.is_empty() && report.failed.is_empty());

    let again = run_automatic(&mut fake, &mut state);
    assert_eq!(again, SyncReport::default());
    assert_eq!(fake.writes.len(), 2);
}

#[test]
fn uma_copia_de_seguranca_por_provider_em_cada_rodada() {
    let mut fake = Fake::with(&[(Claude, "a", "v1"), (Claude, "b", "v2")]);
    approve(&mut fake, &mut SyncState::default());
    assert_eq!(fake.writes.len(), 4);
    assert_eq!(fake.backups, [Agy, Codex]);
}

#[test]
fn falha_parcial_aparece_e_e_tentada_de_novo() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    fake.fail_add = Some(Codex);
    let mut state = SyncState::default();
    let report = approve(&mut fake, &mut state);
    assert_eq!(report.done, [("a".to_string(), Agy)]);
    assert_eq!(
        report.failed,
        [("a".to_string(), Codex, "o CLI falhou".to_string())]
    );
    assert!(!state.servers["a"].seen.contains_key(&Codex));

    fake.fail_add = None;
    let report = run_automatic(&mut fake, &mut state);
    assert_eq!(report.done, [("a".to_string(), Codex)]);
    assert!(report.pending.is_empty());
}

#[test]
fn escrita_que_nao_aparece_na_releitura_e_falha() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    fake.silent_add = Some(Agy);
    let report = approve(&mut fake, &mut SyncState::default());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].1, Agy);
}

#[test]
fn nome_que_surgiu_depois_do_plano_nao_e_sobrescrito() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    // A 1ª leitura diz quem entra na aprovação e a 2ª é a do plano; na 3ª, antes de
    // escrever, o `agy` já tem o nome.
    fake.appears = Some((3, server(Agy, "a", stdio("de-fora"))));
    let report = approve(&mut fake, &mut SyncState::default());
    assert_eq!(fake.get(Agy, "a"), Some(&stdio("de-fora")));
    assert!(!fake.writes.contains(&"add antigravity a".to_string()));
    assert!(report.failed.iter().any(|(_, p, _)| *p == Agy));
    assert!(matches!(report.pending[..], [SyncAction::Conflict { .. }]));
}

#[test]
fn sem_copia_de_seguranca_nao_escreve() {
    let mut fake = Fake::with(&[(Claude, "a", "v1")]);
    fake.fail_backup = true;
    let report = approve(&mut fake, &mut SyncState::default());
    assert!(fake.writes.is_empty());
    assert_eq!(report.failed.len(), 2);
}

#[test]
fn http_para_o_codex_so_com_clique() {
    let mut fake = Fake::default();
    let http = McpTransport::Http {
        url: "https://example.com/mcp".into(),
        headers: BTreeMap::new(),
    };
    fake.servers.push(server(Claude, "h", http.clone()));
    let mut state = SyncState::default();
    approve(&mut fake, &mut state);
    assert_eq!(fake.writes, ["add antigravity h"]);
    let report = add_one(&mut fake, &mut state, "h", Codex);
    assert_eq!(fake.get(Codex, "h"), Some(&http));
    assert!(report.pending.is_empty());
}

#[test]
fn usar_uma_versao_resolve_a_edicao() {
    let (mut fake, mut state) = synced();
    fake.drop_server(Agy, "a");
    fake.servers.push(server(Agy, "a", stdio("v2")));
    assert!(run_automatic(&mut fake, &mut state).done.is_empty());
    assert!(fake.writes.is_empty());

    let decision = Decision::UseVersion {
        name: "a".into(),
        source: Agy,
    };
    let report = decide(&mut fake, &mut state, &decision);
    assert_eq!(fake.writes, ["replace claude a", "replace codex a"]);
    assert!(report.pending.is_empty());
}

#[test]
fn remocao_restaura_propaga_ou_mantem() {
    let name = || "a".to_string();

    let (mut fake, mut state) = synced();
    fake.drop_server(Claude, "a");
    assert!(run_automatic(&mut fake, &mut state).done.is_empty());
    let report = decide(&mut fake, &mut state, &Decision::Restore { name: name() });
    assert_eq!(fake.get(Claude, "a"), Some(&stdio("v1")));
    assert!(report.pending.is_empty());

    let (mut fake, mut state) = synced();
    fake.drop_server(Claude, "a");
    let decision = Decision::RemoveEverywhere { name: name() };
    let report = decide(&mut fake, &mut state, &decision);
    assert_eq!(fake.writes, ["remove antigravity a", "remove codex a"]);
    assert!(fake.servers.is_empty() && state.servers.is_empty());
    assert!(report.pending.is_empty());

    let (mut fake, mut state) = synced();
    fake.drop_server(Claude, "a");
    let decision = Decision::KeepRemoval { name: name() };
    let report = decide(&mut fake, &mut state, &decision);
    assert!(fake.writes.is_empty() && report.pending.is_empty());
    assert!(run_automatic(&mut fake, &mut state).done.is_empty());
    assert_eq!(fake.get(Claude, "a"), None);
}

// -----------------------------------------------------------------------
// Ponta a ponta com os CLIs de verdade
// -----------------------------------------------------------------------

const TEST_SERVER: &str = "prumo-teste";

/// Só enxerga o servidor de teste: nenhum outro MCP entra no plano nem é escrito.
struct Only(SystemProviders);

impl Providers for Only {
    fn read(&mut self, state: &SyncState) -> Vec<ProviderMcps> {
        let mut read = self.0.read(state);
        for provider in &mut read {
            provider.servers.retain(|s| s.name == TEST_SERVER);
            provider.unreadable.retain(|n| n == TEST_SERVER);
        }
        read
    }
    fn backup(&mut self, p: Provider) -> Result<(), SourceError> {
        self.0.backup(p)
    }
    fn add(&mut self, p: Provider, name: &str, t: &McpTransport) -> Result<bool, SourceError> {
        assert_eq!(name, TEST_SERVER);
        self.0.add(p, name, t)
    }
    fn replace(&mut self, old: &McpServer, t: &McpTransport) -> Result<bool, SourceError> {
        assert_eq!(old.name, TEST_SERVER);
        self.0.replace(old, t)
    }
    fn remove(&mut self, p: Provider, name: &str) -> Result<(), SourceError> {
        assert_eq!(name, TEST_SERVER);
        self.0.remove(p, name)
    }
}

/// Com espaço, `=`, flag e argumento começando por `-`, que cada CLI trata de um jeito.
fn test_transport(last: &str) -> McpTransport {
    McpTransport::Stdio {
        command: "cmd".into(),
        args: ["/c", "echo", "com espaço", "-y", "--flag=a b", last]
            .map(String::from)
            .to_vec(),
        env: BTreeMap::from([("PRUMO_CHAVE".into(), "a=b c".into())]),
    }
}

fn all_have(providers: &mut Only, state: &SyncState, expected: Option<&McpTransport>) {
    let read = providers.read(state);
    assert_eq!(read.len(), 3, "os três precisam ser lidos");
    for p in Provider::ENABLED {
        assert_eq!(
            server_in(&read, p, TEST_SERVER).map(|s| &s.transport),
            expected,
            "{}",
            p.label()
        );
    }
}

/// Copiar, repetir sem mudança, editar e aplicar, remover e propagar. Começa e termina sem o
/// servidor de teste em nenhum provider.
fn full_cycle(providers: &mut Only) {
    let mut state = SyncState::default();
    all_have(providers, &state, None);

    let first = test_transport("v1");
    providers.add(Claude, TEST_SERVER, &first).unwrap();

    assert!(run_automatic(providers, &mut state).done.is_empty());
    let report = approve(providers, &mut state);
    println!("cópia: {report:?}");
    assert!(report.failed.is_empty() && report.pending.is_empty());
    assert_eq!(report.done.len(), 2);
    all_have(providers, &state, Some(&first));
    assert_eq!(run_automatic(providers, &mut state), SyncReport::default());

    let second = test_transport("v2");
    let read = providers.read(&state);
    let old = server_in(&read, Claude, TEST_SERVER).unwrap().clone();
    providers.replace(&old, &second).unwrap();
    let decision = Decision::UseVersion {
        name: TEST_SERVER.into(),
        source: Claude,
    };
    assert!(matches!(
        run_automatic(providers, &mut state).pending[..],
        [SyncAction::Changed { .. }]
    ));
    let report = decide(providers, &mut state, &decision);
    println!("edição: {report:?}");
    assert!(report.failed.is_empty() && report.pending.is_empty());
    all_have(providers, &state, Some(&second));

    providers.remove(Claude, TEST_SERVER).unwrap();
    assert!(matches!(
        run_automatic(providers, &mut state).pending[..],
        [SyncAction::Removed { .. }]
    ));
    let decision = Decision::RemoveEverywhere {
        name: TEST_SERVER.into(),
    };
    let report = decide(providers, &mut state, &decision);
    println!("remoção: {report:?}");
    assert!(report.failed.is_empty() && report.pending.is_empty());
    all_have(providers, &state, None);
}

/// `cargo test ponta_a_ponta_isolado -- --ignored --nocapture`: os três CLIs numa pasta
/// descartável.
#[test]
#[ignore]
fn ponta_a_ponta_isolado() {
    let temp = Temp::new("e2e");
    let (claude, home, codex) = (
        temp.0.join("claude"),
        temp.0.join("home"),
        temp.0.join("codex"),
    );
    for dir in [&claude, &home, &codex] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let env = |key: &str, value: &Path| (key.to_string(), value.as_os_str().to_owned());
    full_cycle(&mut Only(SystemProviders {
        claude_json: claude.join(".claude.json"),
        agy_config: home.join(".gemini").join("config").join("mcp_config.json"),
        codex: Some(CodexCli {
            binary: crate::sources::codex_bin::find(None).expect("codex instalado"),
            config: codex.join("config.toml"),
        }),
        // O `opencode mcp add` passa pelo serviço de fundo, que usa a pasta global real.
        opencode: None,
        envs: vec![
            env("CLAUDE_CONFIG_DIR", &claude),
            env("USERPROFILE", &home),
            env("HOME", &home),
        ],
        cwd: temp.0.clone(),
        backup_dir: temp.0.join("backup"),
    }));
}

/// Nas configurações de verdade, só com o servidor `prumo-teste`. Exige
/// `PRUMO_MCP_REAL=1`, para um `cargo test -- --ignored` não escrever nelas.
#[test]
#[ignore]
fn ponta_a_ponta_real() {
    if std::env::var("PRUMO_MCP_REAL").as_deref() != Ok("1") {
        println!("pulado: defina PRUMO_MCP_REAL=1");
        return;
    }
    let mut system = SystemProviders::discover(None, None).unwrap();
    std::fs::create_dir_all(&system.cwd).unwrap();
    // Os passos manuais do cenário não passam pelo executor: copiar os três antes de tudo.
    for provider in Provider::ENABLED {
        system.backup(provider).unwrap();
    }
    println!("cópias de segurança em {}", system.backup_dir.display());
    full_cycle(&mut Only(system));
}

/// Pasta descartável.
struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("prumo-mcp-apply-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn opencode_entra_depois_e_espera_a_aprovacao_dele() {
    let mut fake = Fake::with(&[(Claude, "a", "npx")]);
    // Histórico de antes do campo `joined`: aprovado para os três primeiros.
    let mut state = SyncState {
        approved: true,
        ..Default::default()
    };
    run_automatic(&mut fake, &mut state);
    assert!(fake.get(Agy, "a").is_some() && fake.get(Codex, "a").is_some());

    fake.opencode = true;
    fake.servers
        .push(server(Opencode, "so-no-opencode", stdio("uvx")));
    let report = run_automatic(&mut fake, &mut state);
    assert!(fake.get(Opencode, "a").is_none(), "sem aprovação");
    assert!(
        fake.get(Claude, "so-no-opencode").is_none(),
        "nem o que só o OpenCode tem vai para os outros"
    );
    assert!(report.pending.iter().any(|a| matches!(
        a,
        SyncAction::Add {
            to: Opencode,
            automatic: false,
            ..
        }
    )));
    assert_eq!(state.waiting(&fake.read(&state)), [Opencode]);

    // Prévia aprovada: copia e passa a valer para os quatro.
    let report = approve(&mut fake, &mut state);
    assert!(report.done.contains(&("a".to_string(), Opencode)));
    assert!(report.done.contains(&("so-no-opencode".to_string(), Codex)));
    assert!(fake.backups.contains(&Opencode));
    assert!(state.waiting(&fake.read(&state)).is_empty());
    assert_eq!(state.joined, Provider::ALL.into_iter().collect());

    // Novo no OpenCode: vai sozinho para os outros.
    fake.servers.push(server(Opencode, "b", stdio("pipx")));
    run_automatic(&mut fake, &mut state);
    for p in Provider::ENABLED {
        assert!(fake.get(p, "b").is_some(), "{p:?}");
    }

    // Reversão: removido no OpenCode, a pergunta devolve a ele.
    fake.drop_server(Opencode, "a");
    let report = refresh(&mut fake, &mut state);
    assert!(report.pending.iter().any(|a| matches!(
        a,
        SyncAction::Removed { name, gone, .. } if name == "a" && gone == &[Opencode]
    )));
    decide(
        &mut fake,
        &mut state,
        &Decision::Restore { name: "a".into() },
    );
    assert!(fake.get(Opencode, "a").is_some());
    // E remover de todos inclui o quarto destino.
    decide(
        &mut fake,
        &mut state,
        &Decision::RemoveEverywhere { name: "b".into() },
    );
    for p in Provider::ALL {
        assert!(fake.get(p, "b").is_none(), "{p:?}");
    }
}

#[test]
fn opencode_real_numa_pasta_temporaria_le_copia_troca_e_remove() {
    let temp = Temp::new("opencode");
    let global = temp.0.join("opencode-global");
    std::fs::create_dir_all(&global).unwrap();
    let file = global.join("opencode.jsonc");
    let original = "{
  // meus servidores
  \"mcp\": { \"servers\": {
    \"docs\": { \"type\": \"remote\", \"url\": \"https://a.invalid/mcp\" },
    \"estranho\": { \"type\": \"outro\" }
  } }
}
";
    std::fs::write(&file, original).unwrap();
    let mut system = SystemProviders {
        claude_json: temp.0.join("nao-existe.json"),
        agy_config: temp.0.join("nao-existe-agy.json"),
        codex: None,
        opencode: Some(mcp::opencode::OpencodeMcp {
            binary: temp.0.join("opencode-inexistente.exe"),
            global: Some(global.clone()),
            cwd: temp.0.clone(),
            backup_dir: temp.0.join("backup-oc"),
            lang: crate::i18n::Language::PtBr,
        }),
        envs: Vec::new(),
        cwd: temp.0.clone(),
        backup_dir: temp.0.join("backup"),
    };
    let state = SyncState::default();
    let read = system.read(&state);
    let oc = read.iter().find(|p| p.provider == Opencode).unwrap();
    assert_eq!(oc.servers.len(), 1);
    assert_eq!(oc.unreadable, ["estranho"]);

    system.backup(Opencode).unwrap();
    let backups: Vec<_> = std::fs::read_dir(&system.backup_dir)
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read_to_string(backups[0].path()).unwrap(),
        original
    );

    // Trocar e remover editam só o trecho do servidor, mantendo o comentário.
    let docs = oc.servers[0].clone();
    let new = McpTransport::Http {
        url: "https://b.invalid/mcp".into(),
        headers: BTreeMap::new(),
    };
    system.replace(&docs, &new).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("b.invalid") && text.contains("// meus servidores"));
    system.remove(Opencode, "docs").unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("b.invalid") && text.contains("estranho"));
    // Adicionar passa pelo CLI: sem o executável, falha sem gravar nada.
    assert!(system.add(Opencode, "novo", &stdio("npx")).is_err());
    assert!(!std::fs::read_to_string(&file).unwrap().contains("novo"));

    // Sem arquivo global: vazio só para quem o histórico nunca viu no OpenCode.
    std::fs::remove_file(&file).unwrap();
    let read = system.read(&state);
    assert!(
        read.iter()
            .any(|p| p.provider == Opencode && p.servers.is_empty())
    );
}

#[test]
fn historico_vai_para_o_disco_e_o_invalido_e_guardado() {
    let temp = Temp::new("estado");
    let path = temp.0.join("sync.json");
    assert_eq!(load_state(&path), SyncState::default());
    let (_, state) = synced();
    save_state(&path, &state).unwrap();
    assert_eq!(load_state(&path), state);

    std::fs::write(&path, "{ quebrado").unwrap();
    assert_eq!(load_state(&path), SyncState::default());
    assert!(temp.0.join("sync.json.invalido").exists());
}

#[test]
fn leitura_duvidosa_tira_o_provider_do_ciclo() {
    let temp = Temp::new("leitura");
    let path = temp.0.join("mcp_config.json");
    let (_, seen) = synced();
    let fresh = SyncState::default();
    let read = |state: &SyncState, installed| read_json_provider(Agy, &path, state, installed);

    // Sem arquivo: vazio só para quem está instalado e nunca teve nada.
    assert!(read(&fresh, true).is_some_and(|p| p.servers.is_empty()));
    assert!(read(&fresh, false).is_none());
    assert!(read(&seen, true).is_none());
    std::fs::write(&path, "").unwrap();
    assert!(read(&seen, true).is_none());

    for broken in ["{ \"mcpServers\": {", "[]", "{ \"mcpServers\": 1 }"] {
        std::fs::write(&path, broken).unwrap();
        assert!(read(&fresh, true).is_none(), "{broken}");
    }
    std::fs::write(
        &path,
        r#"{ "mcpServers": { "ok": { "command": "cmd" }, "estranho": {} } }"#,
    )
    .unwrap();
    let provider = read(&seen, true).unwrap();
    assert_eq!(provider.servers.len(), 1);
    assert_eq!(provider.unreadable, ["estranho"]);
}

#[test]
fn copia_de_seguranca_do_claude_leva_so_os_mcps_e_guarda_poucas() {
    let temp = Temp::new("backup");
    let claude_json = temp.0.join(".claude.json");
    std::fs::write(
        &claude_json,
        r#"{ "oauthAccount": { "email": "x@y" }, "mcpServers": { "a": { "command": "c" } } }"#,
    )
    .unwrap();
    let mut system = SystemProviders {
        claude_json,
        agy_config: temp.0.join("nao-existe.json"),
        codex: None,
        opencode: None,
        envs: Vec::new(),
        cwd: temp.0.clone(),
        backup_dir: temp.0.join("backup"),
    };
    for _ in 0..BACKUPS_KEPT + 2 {
        system.backup(Claude).unwrap();
        std::thread::sleep(Duration::from_millis(3));
    }
    system.backup(Agy).unwrap();
    let files: Vec<_> = std::fs::read_dir(&system.backup_dir)
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(files.len(), BACKUPS_KEPT);
    let text = std::fs::read_to_string(files[0].path()).unwrap();
    assert!(text.contains("mcpServers") && !text.contains("oauthAccount"));
}
