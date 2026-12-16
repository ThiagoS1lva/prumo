//! Adaptador de chat do Claude Code (`claude -p` em modo `stream-json`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::Receiver;
use eframe::egui;
use serde_json::json;

use super::attachment::Attachment;
use super::backend::{
    Answer, Approval, BackendEvent, ChatBackend, ContextBreakdown, SelectOption, SessionConfig,
    SlashCommand,
};
use super::claude_request;
use super::process::{ClaudeProcess, Incoming, Options};
use super::protocol::{self, ElicitationRequest, Event, PermissionRequest};
use super::{EFFORTS, MODELS};
use crate::model::Provider;
use crate::sources::claude_transcript::{self, Item, Live};
use crate::sources::{account, commands, mcp};

/// Data de modificação e tamanho do JSONL.
type Stamp = (SystemTime, u64);

pub struct ClaudeBackend {
    id: String,
    cwd: PathBuf,
    process: Option<ClaudeProcess>,
    live: Live,
    pending_approvals: HashMap<String, PermissionRequest>,
    pending_elicitations: HashMap<String, ElicitationRequest>,
    context_request: Option<String>,
    /// Pedido `mcp_status` em andamento no `stream-json`.
    mcp_status_request: Option<String>,
    /// Pedidos `mcp_reconnect` em andamento; a resposta de cada um refaz o `mcp_status`.
    mcp_reconnect_requests: Vec<String>,
    /// Arquivo temporário `--mcp-config` criado para esta sessão (removido ao encerrar).
    temp_mcp_config: Option<PathBuf>,
    /// Instâncias do hub de MCPs que este processo usa (largadas ao encerrar).
    mcp_leases: Vec<crate::mcp_hub::Lease>,
    /// Comandos `/` e skills devolvidos no `control_response` do `initialize`.
    commands: Vec<SlashCommand>,
    projects_dir: Option<PathBuf>,
    file: Option<PathBuf>,
    /// Última versão conhecida do JSONL: (mtime, tamanho, mensagens).
    known: Option<Stamp>,
    /// Contagem incremental: bytes já lidos (até a última linha completa) e mensagens neles.
    counted: Option<(u64, usize)>,
    /// Contagem rodando numa thread: (mtime e tamanho que a disparou, resultado).
    counting: Option<(Stamp, Receiver<(u64, usize)>)>,
    /// Estado do cache de prompt da sessão (atualizado a cada resposta `assistant`).
    cache_state: Option<super::cache_ttl::CacheState>,
    last_check: Instant,
}

impl ClaudeBackend {
    pub fn new(id: String, cwd: PathBuf, history: Vec<Item>) -> Self {
        let projects_dir =
            crate::sources::claude_sessions::claude_dir().map(|d| d.join("projects"));
        Self::with_projects_dir(id, cwd, history, projects_dir)
    }

    pub(crate) fn with_projects_dir(
        id: String,
        cwd: PathBuf,
        history: Vec<Item>,
        projects_dir: Option<PathBuf>,
    ) -> Self {
        let live = Live::new(history, &cwd);
        Self {
            id,
            cwd,
            process: None,
            live,
            pending_approvals: HashMap::new(),
            pending_elicitations: HashMap::new(),
            context_request: None,
            mcp_status_request: None,
            mcp_reconnect_requests: Vec::new(),
            temp_mcp_config: None,
            mcp_leases: Vec::new(),
            commands: Vec::new(),
            projects_dir,
            file: None,
            known: None,
            counted: None,
            counting: None,
            cache_state: None,
            last_check: Instant::now(),
        }
    }

    #[cfg(test)]
    pub(crate) fn reset_check_timer(&mut self) {
        self.last_check = Instant::now() - Duration::from_secs(60);
    }

    /// `check_outside` esperando a contagem terminar (nos testes, sem depender do relógio).
    #[cfg(test)]
    pub(crate) fn check_outside_now(&mut self, busy: bool) -> bool {
        self.reset_check_timer();
        let changed = self.check_outside(busy);
        self.take_count(busy, true).unwrap_or(changed)
    }

    /// Aplica a contagem da thread, se terminou. `Some(true)`: surgiram mensagens novas com o
    /// chat parado, ou seja, escritas por fora do Prumo.
    fn take_count(&mut self, busy: bool, block: bool) -> Option<bool> {
        let (stamp, rx) = self.counting.as_ref()?;
        let result = if block {
            rx.recv().ok()
        } else {
            match rx.try_recv() {
                Ok(r) => Some(r),
                Err(crossbeam_channel::TryRecvError::Empty) => return None,
                Err(_) => None,
            }
        };
        let stamp = *stamp;
        self.counting = None;
        let (offset, count) = result?;
        let before = self.counted.map(|(_, c)| c);
        self.counted = Some((offset, count));
        self.known = Some(stamp);
        Some(before.is_some_and(|b| !busy && count > b))
    }

    fn handle_event(&mut self, event: Event, out: &mut Vec<BackendEvent>) {
        match event {
            Event::Init {
                model,
                permission_mode,
                ..
            } => {
                out.push(BackendEvent::ActiveModel(model));
                out.push(BackendEvent::ModeChanged(permission_mode));
            }
            Event::PermissionMode(mode) => out.push(BackendEvent::ModeChanged(mode)),
            Event::SessionState(_) => {}
            Event::ConversationReset(new_id) => {
                self.id = new_id.clone();
                out.push(BackendEvent::SessionId(new_id));
            }
            Event::SessionWritesLost => {
                self.live.items.push(Item::Notice {
                    text: "O Claude Code não conseguiu gravar o histórico em disco (verifique o espaço disponível)."
                        .into(),
                    detail: None,
                });
            }
            Event::TaskUpsert(task) => out.push(BackendEvent::TaskUpsert(task)),
            Event::TasksSnapshot(tasks) => out.push(BackendEvent::TasksSnapshot(tasks)),
            Event::TextStart => out.push(BackendEvent::StreamingReset),
            Event::TextDelta(t) => out.push(BackendEvent::StreamingDelta(t)),
            Event::Assistant(v) => {
                if let Some(usage) = v.pointer("/message/usage") {
                    let now = chrono::Utc::now();
                    if let Some(st) = super::cache_ttl::CacheState::update_from_usage(
                        self.cache_state,
                        usage,
                        now,
                    ) {
                        self.cache_state = Some(st);
                        out.push(BackendEvent::CacheState(st));
                    }
                    if let Some(used) = super::cache_ttl::context_tokens_from_usage(usage) {
                        let model = v.pointer("/message/model").and_then(|m| m.as_str());
                        let window = super::cache_ttl::estimated_claude_window(model, used);
                        out.push(BackendEvent::Context(used, window));
                    }
                }
                self.live.push(&v);
                out.push(BackendEvent::StreamingClear);
            }
            Event::User(v) => self.live.push(&v),
            Event::Permission(req) => {
                let approval = claude_request::to_approval(&req, &self.cwd);
                self.pending_approvals.insert(approval.id.clone(), req);
                out.push(BackendEvent::Approval(approval));
            }
            Event::Elicitation(req) => {
                let approval = claude_request::elicitation_to_approval(&req);
                self.pending_elicitations.insert(approval.id.clone(), req);
                out.push(BackendEvent::Approval(approval));
            }
            Event::ControlResponse {
                request_id,
                response,
            } => {
                let is_init = self
                    .process
                    .as_ref()
                    .is_some_and(|p| p.init_request_id == request_id);
                if is_init {
                    let cmds = commands::parse_claude_commands(&response);
                    if !cmds.is_empty() {
                        self.commands = cmds.clone();
                        out.push(BackendEvent::Commands(cmds));
                    }
                    if let Some(p) = &mut self.process {
                        let _ = p.control(json!({
                            "subtype": "apply_flag_settings",
                            "settings": { "askWhenAutoModeCannotCheck": true },
                        }));
                        self.mcp_status_request =
                            p.control(json!({ "subtype": "mcp_status" })).ok();
                    }
                }
                if self.mcp_status_request.as_deref() == Some(request_id.as_str()) {
                    self.mcp_status_request = None;
                    let list = mcp::parse_claude_mcp_status_response(&response);
                    out.push(BackendEvent::McpStatus(list));
                }
                if let Some(i) = self
                    .mcp_reconnect_requests
                    .iter()
                    .position(|id| *id == request_id)
                {
                    self.mcp_reconnect_requests.remove(i);
                    self.request_mcp_status();
                }
                if self.context_request.as_deref() == Some(request_id.as_str()) {
                    self.context_request = None;
                    if let (Some(total), Some(max)) = (
                        response.get("totalTokens").and_then(|v| v.as_u64()),
                        response.get("maxTokens").and_then(|v| v.as_u64()),
                    ) {
                        out.push(BackendEvent::Context(total, max));
                    }
                    if let Some(breakdown) = parse_context_breakdown(&response) {
                        out.push(BackendEvent::ContextBreakdown(breakdown));
                    }
                }
            }
            Event::RateLimit(rl) => out.push(BackendEvent::RateLimit(rl)),
            Event::Result {
                is_error,
                subtype,
                errors,
                result,
            } => {
                self.pending_approvals.clear();
                self.pending_elicitations.clear();
                // Interrupção já aparece como aviso na transcrição; outros erros vão para o topo.
                let error = (is_error && subtype != "error_during_execution")
                    .then(|| turn_error(&subtype, &errors, &result));
                if let Some(p) = &mut self.process {
                    self.context_request =
                        p.control(json!({ "subtype": "get_context_usage" })).ok();
                }
                // No `initialize` o servidor ainda pode estar `pending`.
                self.request_mcp_status();
                out.push(BackendEvent::TurnDone {
                    failed: is_error,
                    error,
                });
            }
        }
    }
}

impl ClaudeBackend {
    fn request_mcp_status(&mut self) {
        if let Some(p) = &mut self.process {
            self.mcp_status_request = p.control(json!({ "subtype": "mcp_status" })).ok();
        }
    }
}

/// Extrai o detalhamento por categoria/MCP/memória da resposta de `get_context_usage`.
fn parse_context_breakdown(response: &serde_json::Value) -> Option<ContextBreakdown> {
    let parse_list = |key: &str, name_key: &str| -> Vec<(String, u64)> {
        response
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let name = item.get(name_key).and_then(|v| v.as_str())?;
                        let tokens = item.get("tokens").and_then(|v| v.as_u64())?;
                        (tokens > 0).then(|| (name.to_string(), tokens))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let categories = parse_list("categories", "name");
    let mcp_tools = parse_list("mcpTools", "name");
    let memory_files = parse_list("memoryFiles", "path");
    if categories.is_empty() && mcp_tools.is_empty() && memory_files.is_empty() {
        return None;
    }
    Some(ContextBreakdown {
        categories,
        mcp_tools,
        memory_files,
    })
}

/// Mensagem de um turno que terminou com erro: `errors`, senão o `result`, senão o `subtype`.
/// Falta de login ganha uma frase clara; o texto original vem na linha de baixo.
fn turn_error(subtype: &str, errors: &[String], result: &str) -> String {
    let detail = if !errors.is_empty() {
        errors.join("\n")
    } else if !result.trim().is_empty() {
        result.trim().to_string()
    } else {
        return format!("O turno terminou com erro ({subtype})");
    };
    if account::looks_like_auth_error(&detail) {
        format!("Sem login no Claude: a sessão expirou ou a conta foi desconectada.\n{detail}")
    } else {
        detail
    }
}

impl ChatBackend for ClaudeBackend {
    fn provider(&self) -> Provider {
        Provider::Claude
    }

    fn is_alive(&self) -> bool {
        self.process.is_some()
    }

    fn items(&self) -> &[Item] {
        &self.live.items
    }

    fn push_user_message(&mut self, text: String, images: Vec<Attachment>) {
        self.live.items.push(Item::User { text, images });
    }

    fn send_turn(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if self.process.is_none() {
            if let Some(old) = self.temp_mcp_config.take() {
                mcp::cleanup_claude_session_mcp_config(&old);
            }
            // Pasta global do npm: só com a opção ligada e já descoberta (sem bloquear a UI).
            let npm_root = mcp::node_direct_enabled()
                .then(mcp::node_global_root)
                .flatten();
            let hub = crate::mcp_hub::is_enabled();
            self.mcp_leases.clear();
            let plan = if cfg.mcp_disabled.is_empty() && npm_root.is_none() && !hub {
                None
            } else {
                let servers = mcp::discover_claude_local(Some(&cfg.cwd));
                let leases = &mut self.mcp_leases;
                mcp::session_mcp_servers(&servers, &cfg.mcp_disabled, |s| {
                    let direct = npm_root
                        .as_deref()
                        .and_then(|root| mcp::resolve_node_direct(&s.transport, root));
                    // Hub ligado: a instância compartilhada do projeto (já com `node` direto).
                    let effective = direct.as_ref().unwrap_or(&s.transport);
                    if let Some(lease) = crate::mcp_hub::lease(&s.name, effective, &cfg.cwd) {
                        let url = lease.url().to_string();
                        leases.push(lease);
                        return Some(mcp::McpTransport::Http {
                            url,
                            headers: Default::default(),
                        });
                    }
                    direct
                })
            };
            let private: Vec<(String, mcp::McpTransport)> = cfg
                .private_mcp
                .iter()
                .map(|p| {
                    let transport = mcp::McpTransport::Http {
                        url: p.url.clone(),
                        headers: p.headers.clone(),
                    };
                    (p.name.clone(), transport)
                })
                .collect();
            let plan = match plan {
                None if !private.is_empty() => Some((Vec::new(), false)),
                plan => plan,
            };
            let (mcp_config, strict_mcp_config) = match plan {
                Some((list, strict)) => match mcp::write_claude_session_mcp_config(
                    &cfg.session_id,
                    &list,
                    &cfg.mcp_disabled,
                    &private,
                ) {
                    Ok(path) => {
                        self.temp_mcp_config = Some(path.clone());
                        (Some(path), strict)
                    }
                    // Sem a ponte privada a sessão não cumpriria o papel: falha o envio.
                    Err(e) if !private.is_empty() => {
                        return Err(e.context("gravar a configuração MCP da sessão"));
                    }
                    Err(_) => (None, false),
                },
                None => (None, false),
            };
            let opts = Options {
                cwd: cfg.cwd.clone(),
                session_id: cfg.session_id.clone(),
                resume: !cfg.is_new,
                model: cfg.model.clone(),
                effort: cfg.effort.clone(),
                permission_mode: cfg.mode.clone(),
                mcp_config,
                strict_mcp_config,
                allowed_tools: cfg
                    .private_mcp
                    .iter()
                    .flat_map(|p| p.allowed_tools())
                    .collect(),
            };
            self.process = Some(ClaudeProcess::spawn(&opts, ctx)?);
        }
        if let Some(p) = &mut self.process {
            let sent = if images.is_empty() {
                p.send(&protocol::user_message(text, &[]))
            } else {
                // Base64 e JSON de megabytes: montados na thread de escrita, não na da UI.
                let text = text.to_string();
                let images = images.to_vec();
                p.send_with(move || protocol::user_message(&text, &images))
            };
            sent.map_err(|e| anyhow::anyhow!("Não foi possível enviar a mensagem: {e}"))?;
        }
        Ok(())
    }

    fn interrupt(&mut self) {
        if let Some(p) = &mut self.process {
            let _ = p.control(protocol::interrupt_request(true));
        }
    }

    fn stop_task(&mut self, task_id: &str) {
        if let Some(p) = &mut self.process {
            let _ = p.control(protocol::stop_task_request(task_id));
        }
    }

    fn answer_approval(&mut self, approval: Approval, answer: Answer) {
        let line = if let Some(req) = self.pending_approvals.remove(&approval.id) {
            claude_request::answer_line(&req, &approval, answer)
        } else if let Some(req) = self.pending_elicitations.remove(&approval.id) {
            claude_request::elicitation_answer_line(&req, &approval, answer)
        } else {
            return;
        };
        if let Some(p) = &mut self.process {
            let _ = p.send(&line);
        }
    }

    fn set_mode(&mut self, mode: &str, _running: bool) {
        if let Some(p) = &mut self.process {
            let _ = p.control(json!({ "subtype": "set_permission_mode", "mode": mode }));
        }
    }

    fn set_model_effort(&mut self, model: Option<&str>, effort: Option<&str>, _running: bool) {
        if let Some(p) = &mut self.process {
            let _ = p.control(protocol::set_model_request(model));
            let _ = p.control(protocol::set_effort_request(effort));
        }
    }

    fn toggle_mcp(&mut self, name: &str, enabled: bool, _running: bool) {
        if let Some(p) = &mut self.process {
            let _ = p.control(json!({
                "subtype": "mcp_toggle",
                "serverName": name,
                "enabled": enabled,
            }));
            self.mcp_status_request = p.control(json!({ "subtype": "mcp_status" })).ok();
        }
    }

    fn reconnect_mcp(&mut self, name: &str) {
        if let Some(p) = &mut self.process
            && let Ok(id) = p.control(json!({ "subtype": "mcp_reconnect", "serverName": name }))
        {
            self.mcp_reconnect_requests.push(id);
        }
    }

    fn shutdown(&mut self) {
        self.process = None;
        self.pending_approvals.clear();
        self.context_request = None;
        self.mcp_status_request = None;
        self.mcp_reconnect_requests.clear();
        if let Some(old) = self.temp_mcp_config.take() {
            mcp::cleanup_claude_session_mcp_config(&old);
        }
        self.mcp_leases.clear();
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut events = Vec::new();
        while let Some(p) = &self.process {
            let Ok(incoming) = p.rx.try_recv() else {
                break;
            };
            match incoming {
                Incoming::Event(event) => self.handle_event(event, &mut events),
                Incoming::Exited(stderr) => {
                    self.shutdown();
                    events.push(BackendEvent::Exited(stderr));
                }
            }
        }
        events
    }

    fn check_outside(&mut self, busy: bool) -> bool {
        if let Some(changed) = self.take_count(busy, false) {
            return changed;
        }
        if self.counting.is_some() || self.last_check.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.last_check = Instant::now();
        let Some(projects_dir) = &self.projects_dir else {
            return false;
        };
        if self.file.is_none() {
            self.file = claude_transcript::find_session_file(projects_dir, &self.id);
        }
        let Some(path) = &self.file else {
            return false;
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let stamp = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if self.known == Some(stamp) {
            return false;
        }
        // Conta só o que foi acrescentado, fora da thread da UI: com imagens, uma mensagem
        // sozinha põe megabytes de base64 no JSONL.
        let (offset, count) = match self.counted {
            Some((offset, count)) if offset <= stamp.1 => (offset, count),
            _ => (0, 0),
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let path = path.clone();
        let spawned = std::thread::Builder::new()
            .name("claude-contagem".into())
            .spawn(move || {
                let _ = tx.send(count_messages_from(&path, offset, count));
            });
        if spawned.is_ok() {
            self.counting = Some((stamp, rx));
        }
        false
    }

    fn available_models(&self) -> Vec<SelectOption> {
        MODELS
            .iter()
            .map(|(value, label)| SelectOption {
                value: value.map(str::to_string),
                label: (*label).to_string(),
            })
            .collect()
    }

    fn available_efforts(&self) -> Vec<SelectOption> {
        EFFORTS
            .iter()
            .map(|(value, label)| SelectOption {
                value: value.map(str::to_string),
                label: (*label).to_string(),
            })
            .collect()
    }

    fn available_commands(&self) -> &[SlashCommand] {
        &self.commands
    }
}

impl Drop for ClaudeBackend {
    fn drop(&mut self) {
        if let Some(old) = self.temp_mcp_config.take() {
            mcp::cleanup_claude_session_mcp_config(&old);
        }
    }
}

/// Continua a contagem de mensagens (linhas `user`/`assistant`) a partir de `offset`. Para na
/// última linha completa: a seguinte pode estar no meio da escrita.
fn count_messages_from(path: &Path, mut offset: u64, mut count: usize) -> (u64, usize) {
    use memchr::memmem::find;
    let Ok(mut file) = std::fs::File::open(path) else {
        return (offset, count);
    };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return (offset, count);
    }
    let mut reader = BufReader::with_capacity(1 << 16, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(n) if n > 0 && line.ends_with(b"\n") => {
                offset += n as u64;
                if find(&line, b"\"uuid\":").is_some()
                    && (find(&line, b"\"type\":\"user\"").is_some()
                        || find(&line, b"\"type\":\"assistant\"").is_some())
                {
                    count += 1;
                }
            }
            _ => break,
        }
    }
    (offset, count)
}

#[cfg(test)]
mod tests {
    use super::turn_error;

    #[test]
    fn erro_de_login_no_result_vira_mensagem_clara() {
        // Linha real: `is_error` true, `subtype` "success", `errors` vazio e o motivo no `result`.
        let msg = turn_error(
            "success",
            &[],
            "Failed to authenticate: OAuth session expired and could not be refreshed",
        );
        assert!(msg.starts_with("Sem login no Claude"), "{msg}");
        assert!(msg.contains("OAuth session expired"));

        assert_eq!(
            turn_error("success", &[], "Prompt is too long"),
            "Prompt is too long"
        );
        assert_eq!(
            turn_error("error_max_turns", &[], ""),
            "O turno terminou com erro (error_max_turns)"
        );
        assert_eq!(turn_error("x", &["a".into(), "b".into()], "r"), "a\nb");
    }
}
