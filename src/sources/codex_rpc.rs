//! Cliente JSON-RPC síncrono do `codex app-server` (um objeto JSON por linha).

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use serde_json::{Value, json};

use crate::chat::codex_protocol::{self, InitializeParams, InitializeResponse};
use crate::chat::process::StdinWriter;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

enum Incoming {
    Message(Value),
    ParseError(String),
    Exited(String),
}

/// Processo e filas do protocolo. Cada conexão é exclusiva a um app-server.
pub struct CodexRpc {
    child: Child,
    stdin: StdinWriter,
    rx: Receiver<Incoming>,
    next_id: u64,
    responses: HashMap<String, Value>,
    discard_responses: std::collections::HashSet<String>,
    notifications: VecDeque<Value>,
    server_requests: VecDeque<Value>,
    errors: VecDeque<String>,
    exited: Option<String>,
}

impl CodexRpc {
    pub fn list_skills(&mut self, cwd: &Path) -> anyhow::Result<Vec<codex_protocol::SkillInfo>> {
        let response = self.request(
            "skills/list",
            json!({"cwds": [cwd], "forceReload": true}),
            Duration::from_secs(10),
        )?;
        let list: codex_protocol::SkillsList = serde_json::from_value(response)?;
        // Pedimos uma pasta. O servidor pode devolver o caminho com outra grafia no Windows.
        let [project]: [_; 1] = list.data.try_into().map_err(|_| {
            anyhow::anyhow!("O Codex não retornou um catálogo para o projeto solicitado")
        })?;
        if project.skills.is_empty()
            && let Some(error) = project.errors.first()
        {
            bail!("{}", error.message);
        }
        Ok(project
            .skills
            .into_iter()
            .filter(|skill| skill.enabled)
            .collect())
    }

    pub fn list_models(&mut self) -> anyhow::Result<Vec<codex_protocol::ModelInfo>> {
        let response = self.request("model/list", json!({}), Duration::from_secs(10))?;
        let mut models = codex_protocol::parse_model_list(response)?;
        models.retain(|model| !model.hidden);
        Ok(models)
    }

    /// Abre o app-server usando o caminho configurado, o PATH ou a instalação do app desktop.
    pub fn spawn(
        configured_binary: Option<&Path>,
        cwd: &Path,
        ctx: &egui::Context,
    ) -> anyhow::Result<Self> {
        let binary = crate::sources::codex_bin::find(configured_binary)
            .context("`codex` não encontrado; configure codex_binary no config.toml")?;
        Self::spawn_command(&binary, &["app-server"], cwd, ctx)
    }

    fn spawn_command(
        binary: &Path,
        args: &[&str],
        cwd: &Path,
        ctx: &egui::Context,
    ) -> anyhow::Result<Self> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("abrir o app-server do Codex ({})", binary.display()))?;
        let stdin = child.stdin.take().context("stdin do app-server do Codex")?;
        let stdout = child
            .stdout
            .take()
            .context("stdout do app-server do Codex")?;
        let stderr = child
            .stderr
            .take()
            .context("stderr do app-server do Codex")?;

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        {
            let stderr_tail = stderr_tail.clone();
            std::thread::Builder::new()
                .name("codex-app-server-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        let mut tail = stderr_tail.lock().unwrap();
                        tail.push_str(&line);
                        tail.push('\n');
                        if tail.len() > 4000 {
                            let cut = tail.len() - 4000;
                            let cut = (cut..tail.len())
                                .find(|&index| tail.is_char_boundary(index))
                                .unwrap_or(0);
                            tail.drain(..cut);
                        }
                    }
                })?;
        }

        let (tx, rx) = unbounded();
        let repaint_ctx = ctx.clone();
        std::thread::Builder::new()
            .name("codex-app-server-stdout".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let incoming = match serde_json::from_str(&line) {
                        Ok(message) => Incoming::Message(message),
                        Err(error) => Incoming::ParseError(format!(
                            "linha JSON inválida do app-server: {error}"
                        )),
                    };
                    if tx.send(incoming).is_err() {
                        return;
                    }
                    repaint_ctx.request_repaint();
                }
                // O pipe de stderr pode terminar alguns milissegundos depois do stdout.
                std::thread::sleep(Duration::from_millis(100));
                let tail = stderr_tail.lock().unwrap().trim().to_string();
                let _ = tx.send(Incoming::Exited(tail));
                repaint_ctx.request_repaint();
            })?;

        Ok(Self {
            child,
            stdin: StdinWriter::spawn(stdin, "codex-app-server")?,
            rx,
            next_id: 0,
            responses: HashMap::new(),
            discard_responses: std::collections::HashSet::new(),
            notifications: VecDeque::new(),
            server_requests: VecDeque::new(),
            errors: VecDeque::new(),
            exited: None,
        })
    }

    /// Negocia a versão do protocolo e confirma a inicialização da sessão.
    pub fn initialize(
        &mut self,
        name: &str,
        title: &str,
        version: &str,
        timeout: Duration,
    ) -> anyhow::Result<InitializeResponse> {
        let params = serde_json::to_value(InitializeParams {
            client_info: codex_protocol::ClientInfo {
                name,
                title,
                version,
            },
        })?;
        let response = self.request("initialize", params, timeout)?;
        let initialized =
            serde_json::from_value(response).context("resposta inválida de initialize do Codex")?;
        self.notify("initialized", json!({}))?;
        Ok(initialized)
    }

    /// Envia um pedido e aguarda a resposta correspondente até o timeout.
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = Value::from(self.next_id);
        let key = id_key(&id);
        self.send_value(codex_protocol::request(id.clone(), method, params))?;

        if let Some(message) = self.responses.remove(&key) {
            return response_result(message);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(stderr) = &self.exited {
                let detail = if stderr.is_empty() {
                    String::new()
                } else {
                    format!(": {}", stderr.lines().last().unwrap_or_default())
                };
                bail!("o app-server do Codex encerrou antes de responder{detail}");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timeout esperando resposta de {method} do Codex");
            }
            match self.rx.recv_timeout(remaining) {
                Ok(incoming) => match incoming {
                    Incoming::Message(message) => {
                        if message.get("method").is_none()
                            && message
                                .get("id")
                                .is_some_and(|message_id| message_id == &id)
                        {
                            return response_result(message);
                        }
                        self.route(message);
                    }
                    Incoming::ParseError(error) => self.errors.push_back(error),
                    Incoming::Exited(stderr) => self.exited = Some(stderr),
                },
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    bail!("timeout esperando resposta de {method} do Codex")
                }
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    bail!("canal do app-server do Codex foi encerrado")
                }
            }
        }
    }

    /// Envia uma notificação JSON-RPC, sem aguardar resposta.
    pub fn notify(&self, method: &str, params: Value) -> anyhow::Result<()> {
        self.send_value(codex_protocol::notification(method, params))
    }

    /// Responde a uma solicitação enviada pelo servidor.
    pub fn respond(&self, id: Value, result: Value) -> anyhow::Result<()> {
        self.send_value(codex_protocol::response(id, result))
    }

    /// Rejeita uma solicitação do servidor usando o formato de erro JSON-RPC.
    pub fn respond_error(&self, id: Value, code: i64, message: &str) -> anyhow::Result<()> {
        self.send_value(codex_protocol::error_response(id, code, message))
    }

    /// Emite um pedido sem bloquear a interface; a resposta correspondente é descartada.
    pub fn send_request(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        self.next_id += 1;
        let id = Value::from(self.next_id);
        self.discard_responses.insert(id_key(&id));
        self.send_value(codex_protocol::request(id, method, params))
    }

    /// Move mensagens recebidas para as filas públicas sem bloquear.
    pub fn poll(&mut self) {
        while let Ok(incoming) = self.rx.try_recv() {
            match incoming {
                Incoming::Message(message) => self.route(message),
                Incoming::ParseError(error) => self.errors.push_back(error),
                Incoming::Exited(stderr) => self.exited = Some(stderr),
            }
        }
    }

    pub fn take_notifications(&mut self) -> Vec<Value> {
        self.poll();
        self.notifications.drain(..).collect()
    }

    pub fn take_server_requests(&mut self) -> Vec<Value> {
        self.poll();
        self.server_requests.drain(..).collect()
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        self.poll();
        self.errors.drain(..).collect()
    }

    pub fn is_alive(&mut self) -> bool {
        self.poll();
        self.exited.is_none() && matches!(self.child.try_wait(), Ok(None))
    }

    pub fn shutdown(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new("taskkill");
            command
                .args(["/PID", &self.child.id().to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            if !command.status().is_ok_and(|status| status.success()) {
                let _ = self.child.kill();
            }
        }
        #[cfg(not(windows))]
        {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }

    fn send_value(&self, value: Value) -> anyhow::Result<()> {
        self.stdin.send(serde_json::to_string(&value)?)?;
        Ok(())
    }

    fn route(&mut self, message: Value) {
        if message.get("method").and_then(Value::as_str).is_some() {
            if message.get("id").is_some() {
                self.server_requests.push_back(message);
            } else {
                self.notifications.push_back(message);
            }
        } else if let Some(id) = message.get("id") {
            let key = id_key(id);
            if !self.discard_responses.remove(&key) {
                self.responses.insert(key, message);
            }
        }
    }
}

impl Drop for CodexRpc {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

fn response_result(message: Value) -> anyhow::Result<Value> {
    if let Some(error) = message.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("erro sem descrição");
        bail!("erro JSON-RPC {code}: {text}");
    }
    message
        .get("result")
        .cloned()
        .context("resposta JSON-RPC sem result")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("prumo-codex-rpc-{id}"));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn app_server_falso_faz_handshake_e_encaminha_notificacoes_e_pedidos() {
        let temp = TempDir::new();
        let script = temp.0.join("fake-app-server.ps1");
        std::fs::write(
            &script,
            r#"
param([Parameter(Mandatory = $true)][string]$ExpectedCwd)

while ($null -ne ($line = [Console]::In.ReadLine())) {
  $request = ConvertFrom-Json $line
  if ($null -eq $request.id) { continue }
  if ($request.method -eq 'roundtrip') {
    [Console]::Out.WriteLine('{"jsonrpc":"2.0","method":"server/notice","params":{"ok":true}}')
    [Console]::Out.WriteLine('{"jsonrpc":"2.0","id":"server-1","method":"item/permissions/requestApproval","params":{"itemId":"item-1"}}')
  }
  if ($request.method -eq 'initialize') {
    $result = @{ userAgent = 'fake-codex'; codexHome = 'C:/fake/.codex'; platformFamily = 'windows'; platformOs = 'windows' }
  } elseif ($request.method -eq 'model/list') {
    $result = @{ data = @(@{ id = 'visible'; hidden = $false }, @{ id = 'hidden'; hidden = $true }) }
  } elseif ($request.method -eq 'skills/list') {
    $cwds = @($request.params.cwds)
    if ($cwds.Count -ne 1 -or $cwds[0] -cne $ExpectedCwd) {
      @{ jsonrpc = '2.0'; id = $request.id; error = @{ code = -32602; message = 'skills/list recebeu outra pasta' } } | ConvertTo-Json -Compress -Depth 10
      continue
    }
    $result = @{ data = @(@{ cwd = (Get-Location).Path; skills = @(
      @{ name = 'revisar'; description = 'Revisar'; path = (Join-Path $ExpectedCwd 'projeto/SKILL.md'); enabled = $true },
      @{ name = 'revisar'; description = 'Revisar'; path = (Join-Path $ExpectedCwd 'usuario/SKILL.md'); enabled = $true },
      @{ name = 'desabilitada'; description = 'Oculta'; path = (Join-Path $ExpectedCwd 'oculta/SKILL.md'); enabled = $false }
    ) }) }
  } elseif ($request.method -eq 'turn/start') {
    $skill = $request.params.input | Where-Object type -eq 'skill'
    if ($skill.name -ne 'revisar' -or $skill.path -ne (Join-Path $ExpectedCwd 'usuario/SKILL.md')) { exit 14 }
    if ($request.params.input[0].text -ne '$revisar confira os testes') { exit 15 }
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while (-not (Test-Path (Join-Path $ExpectedCwd 'confirmar-envio'))) {
      if ([DateTime]::UtcNow -gt $deadline) { exit 18 }
      Start-Sleep -Milliseconds 10
    }
    $result = @{ turn = @{ id = 'turn-skill' } }
    @{ jsonrpc = '2.0'; method = 'item/completed'; params = @{ threadId = 't1'; item = @{ type = 'agentMessage'; text = 'Resposta da skill' } } } | ConvertTo-Json -Compress -Depth 10
    @{ jsonrpc = '2.0'; method = 'turn/completed'; params = @{ threadId = 't1'; turn = @{ id = 'turn-skill'; status = 'completed' } } } | ConvertTo-Json -Compress -Depth 10
  } elseif ($request.method -in @('thread/compact/start', 'review/start')) {
    if ($request.params.threadId -ne 't1') { exit 16 }
    if ($request.method -eq 'review/start') {
      if ($request.params.target.type -ne 'uncommittedChanges' -or $request.params.delivery -ne 'inline') { exit 17 }
      if ($reviewed) {
        @{ jsonrpc = '2.0'; id = $request.id; error = @{ code = -32602; message = 'Revisao indisponivel' } } | ConvertTo-Json -Compress -Depth 10
        continue
      }
      $reviewed = $true
      @{ jsonrpc = '2.0'; method = 'item/completed'; params = @{ threadId = 't1'; item = @{ type = 'exitedReviewMode'; review = 'Resultado da revisao' } } } | ConvertTo-Json -Compress -Depth 10
    }
    $turn = @{ id = $request.method; status = 'inProgress' }
    @{ jsonrpc = '2.0'; method = 'turn/started'; params = @{ threadId = 't1'; turn = $turn } } | ConvertTo-Json -Compress -Depth 10
    $turn.status = 'completed'
    @{ jsonrpc = '2.0'; method = 'turn/completed'; params = @{ threadId = 't1'; turn = $turn } } | ConvertTo-Json -Compress -Depth 10
    $result = @{}
  } else {
    $result = @{ method = $request.method }
  }
  @{ jsonrpc = '2.0'; id = $request.id; result = $result } | ConvertTo-Json -Compress -Depth 10
}
"#,
        )
        .unwrap();

        let mut rpc = CodexRpc::spawn_command(
            Path::new("powershell.exe"),
            &[
                "-NoProfile",
                "-NonInteractive",
                "-File",
                script.to_str().unwrap(),
                "-ExpectedCwd",
                temp.0.to_str().unwrap(),
            ],
            &temp.0,
            &egui::Context::default(),
        )
        .unwrap();
        let initialized = rpc
            .initialize("prumo-test", "Prumo Test", "0.7.0", Duration::from_secs(5))
            .unwrap();
        assert_eq!(initialized.user_agent, "fake-codex");
        let models = rpc.list_models().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "visible");
        assert_eq!(
            rpc.request("roundtrip", json!({}), Duration::from_secs(5))
                .unwrap()["method"],
            "roundtrip"
        );

        let notifications = rpc.take_notifications();
        assert_eq!(notifications[0]["method"], "server/notice");
        let requests = rpc.take_server_requests();
        assert_eq!(requests[0]["method"], "item/permissions/requestApproval");
        rpc.respond(requests[0]["id"].clone(), json!({ "decision": "decline" }))
            .unwrap();

        use crate::chat::backend::CodexAction;
        use crate::chat::codex::CodexBackend;
        use crate::chat::codex_protocol::SkillInvocation;
        use crate::chat::session::{ChatSession, Notice, Outgoing};

        let skills = rpc.list_skills(&temp.0).unwrap();
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].name, skills[1].name);
        assert_ne!(skills[0].path, skills[1].path);

        let ctx = egui::Context::default();
        let backend = CodexBackend::with_test_connection("t1".into(), temp.0.clone(), rpc);
        let mut session = ChatSession::new(
            "t1".into(),
            temp.0.clone(),
            false,
            Box::new(backend),
            None,
            None,
            "plan".into(),
        );
        let wait_for_turn = |session: &mut ChatSession| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                for notice in session.poll(&ctx) {
                    if let Notice::TurnDone { failed } = notice {
                        return failed;
                    }
                }
                assert!(Instant::now() < deadline, "o turno não concluiu");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        assert!(session.run_codex_action(CodexAction::Compact, &ctx));
        assert!(!session.run_codex_action(CodexAction::Review, &ctx));
        session.send(
            Outgoing {
                text: "$revisar confira os testes".into(),
                skill: Some(SkillInvocation {
                    name: skills[1].name.clone(),
                    path: skills[1].path.clone(),
                }),
                ..Default::default()
            },
            &ctx,
        );
        assert_eq!(session.queue.len(), 1);
        assert!(!wait_for_turn(&mut session));
        assert!(session.queue.is_empty());
        assert!(session.items().is_empty());
        assert_eq!(
            session.pending_send.as_ref().unwrap().text,
            "$revisar confira os testes"
        );
        assert!(session.running);
        std::fs::write(temp.0.join("confirmar-envio"), "").unwrap();
        assert!(!wait_for_turn(&mut session));
        assert!(!session.running);
        assert!(session.pending_send.is_none());
        assert!(matches!(session.items(), [
            crate::sources::claude_transcript::Item::User { text: user, .. },
            crate::sources::claude_transcript::Item::Assistant { text: assistant },
        ] if user == "$revisar confira os testes" && assistant == "Resposta da skill"));

        assert!(session.run_codex_action(CodexAction::Review, &ctx));
        assert!(!wait_for_turn(&mut session));
        assert!(!session.running);
        assert!(session.items().iter().any(|item| matches!(item, crate::sources::claude_transcript::Item::Assistant { text } if text == "Resultado da revisao")));
        assert!(session.run_codex_action(CodexAction::Review, &ctx));
        assert!(wait_for_turn(&mut session));
        assert!(!session.running);
        assert!(
            session
                .error
                .as_deref()
                .unwrap()
                .contains("Revisao indisponivel")
        );
    }

    #[test]
    fn respostas_rpc_com_erro_sao_expostas_com_o_codigo() {
        let error = response_result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32601, "message": "método desconhecido" }
        }))
        .unwrap_err();
        assert!(error.to_string().contains("-32601"));
        assert!(error.to_string().contains("método desconhecido"));
    }

    #[test]
    #[ignore = "sonda somente de leitura do codex app-server instalado"]
    fn dados_reais_codex() {
        let config = crate::config::Config::load();
        let cwd = std::env::current_dir().unwrap();
        let mut rpc = CodexRpc::spawn(
            config.codex_binary.as_deref(),
            &cwd,
            &egui::Context::default(),
        )
        .unwrap();
        let init = rpc
            .initialize(
                "prumo-readonly-check",
                "Prumo",
                env!("CARGO_PKG_VERSION"),
                Duration::from_secs(10),
            )
            .unwrap();
        let models = rpc.list_models().unwrap();
        let skills = rpc.list_skills(&cwd).unwrap();
        let account = rpc
            .request("account/read", json!({}), Duration::from_secs(10))
            .unwrap();
        let account = crate::sources::account::parse_codex_status(account).unwrap();
        let threads = match crate::sources::codex_sessions::list(&mut rpc) {
            Ok(threads) => Some(threads),
            Err(error) if error.needs_login => {
                println!("conversas não lidas: conta Codex sem autenticação neste ambiente");
                None
            }
            Err(error) => panic!("falha listando conversas: {error}"),
        };
        let usage = match crate::sources::codex_usage::read(&mut rpc) {
            Ok(usage) => Some(usage),
            Err(error) if error.needs_login => {
                println!("cota não lida: conta Codex sem autenticação neste ambiente");
                None
            }
            Err(error) => panic!("falha lendo cota: {error}"),
        };
        println!(
            "codex app-server: {} · {}",
            init.user_agent, init.platform_os
        );
        println!(
            "modelos: {:?}",
            models.iter().map(|m| &m.id).collect::<Vec<_>>()
        );
        println!("conta conectada: {}", account.logged_in);
        println!("skills habilitadas no projeto: {}", skills.len());
        if let Some(threads) = threads {
            println!("conversas listadas: {}", threads.len());
        }
        if let Some(usage) = usage {
            println!("cota: {usage:#?}");
        }
        assert!(!models.is_empty());
    }
}
