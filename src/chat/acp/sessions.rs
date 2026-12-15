//! Negociação de capacidades e abertura de sessões ACP.
use super::{
    Attachment, acp_protocol,
    process::{AcpIncoming, AcpProcess},
};
use eframe::egui;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{AcpBackend, BackendEvent, Item, Phase, Profile};
use anyhow::Context;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Capabilities {
    pub image: bool,
    pub embedded: bool,
    pub list: bool,
    pub resume: bool,
    pub load: bool,
    /// Aceita servidores MCP `http` no `mcpServers` (`mcpCapabilities.http`).
    pub mcp_http: bool,
}

impl Capabilities {
    pub(super) fn parse(result: &Value) -> Self {
        let caps = &result["agentCapabilities"];
        let prompt = &caps["promptCapabilities"];
        let sessions = &caps["sessionCapabilities"];
        Self {
            image: prompt["image"] == true,
            embedded: prompt["embeddedContext"] == true,
            list: sessions["list"].is_object(),
            resume: sessions["resume"].is_object(),
            load: caps["loadSession"] == true,
            mcp_http: caps["mcpCapabilities"]["http"] == true,
        }
    }
}

/// Servidores privados da sessão (ponte da orquestração) no formato `http` do ACP. Os
/// cabeçalhos com a credencial vão pela mensagem no stdin, nunca na linha de comando.
pub(super) fn private_servers(
    list: &[crate::chat::backend::PrivateMcp],
    http: bool,
) -> anyhow::Result<Vec<Value>> {
    if list.is_empty() {
        return Ok(Vec::new());
    }
    anyhow::ensure!(
        http,
        "este agente não aceita servidores MCP por HTTP, e a ponte da orquestração precisa disso"
    );
    Ok(list
        .iter()
        .map(|p| {
            let headers: Vec<Value> = p
                .headers
                .iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            json!({ "type": "http", "name": p.name, "url": p.url, "headers": headers })
        })
        .collect())
}

impl AcpBackend {
    pub(super) fn open_method(&self) -> &'static str {
        if self.is_new {
            "session/new"
        } else if self.resume {
            "session/resume"
        } else {
            "session/load"
        }
    }

    pub(super) fn open_session(&mut self, result: Option<&Value>) -> anyhow::Result<()> {
        let result = result.context("initialize sem resultado")?;
        let caps = Capabilities::parse(result);
        if matches!(self.profile, Profile::Opencode { .. }) {
            anyhow::ensure!(result["protocolVersion"] == 1, "Versão ACP incompatível");
            anyhow::ensure!(
                self.is_new || caps.load || (self.resume && caps.resume),
                "Servidor sem suporte à abertura de sessões"
            );
        }
        self.resume &= !self.is_new && caps.resume;
        self.image_support = Some(caps.image);
        self.capabilities = caps;
        self.send_open()
    }

    /// Manda o `session/new`, `session/load` ou `session/resume` conforme o estado.
    pub(super) fn send_open(&mut self) -> anyhow::Result<()> {
        let is_load = !self.is_new;
        let mut servers = if matches!(self.profile, Profile::Antigravity { .. })
            && !self.mcp_enabled.is_empty()
        {
            let agy = crate::sources::mcp::discover_agy_local();
            crate::sources::mcp::build_acp_mcp_servers(&agy, &self.mcp_enabled)
        } else {
            Vec::new()
        };
        servers.extend(private_servers(
            &self.private_mcp,
            self.capabilities.mcp_http,
        )?);
        let mut params = json!({"cwd":self.cwd.to_string_lossy(),"mcpServers":servers});
        if is_load {
            params["sessionId"] = json!(self.session_id);
            if !self.resume {
                if !self.items.is_empty() {
                    self.fallback_items = std::mem::take(&mut self.items);
                }
                self.tools.clear();
            }
        }
        let method = self.open_method();
        if let Some(p) = &mut self.process {
            let req_id = p
                .request(method, params)
                .with_context(|| format!("{method} falhou"))?;
            self.phase = Phase::Opening { req_id, is_load };
        }
        Ok(())
    }
}

impl AcpBackend {
    /// Retoma sem replay (`session/resume`) mantendo o histórico local, que precisa estar
    /// completo. Sem a capacidade, ou se o servidor recusar, volta ao `session/load` com replay.
    pub(crate) fn resume_with_history(mut self, items: Vec<super::Item>) -> Self {
        self.resume = matches!(self.profile, Profile::Opencode { .. }) && !items.is_empty();
        self.with_history(items)
    }

    #[allow(dead_code)] // Consumido pelo compositor na etapa de chat.
    pub(crate) fn set_resources(
        &mut self,
        resources: Vec<acp_protocol::TextResource>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.pending_prompt.is_none() && self.prompt_id.is_none(),
            "Turno em andamento"
        );
        self.resources = resources;
        Ok(())
    }

    pub(super) fn send_prompt_now(
        &mut self,
        text: &str,
        images: &[Attachment],
    ) -> std::io::Result<()> {
        if matches!(self.profile, Profile::Opencode { .. }) {
            self.last_prompt = Some((text.to_owned(), images.to_vec()));
        }
        let resources = std::mem::take(&mut self.resources);
        if (!resources.is_empty() && !self.capabilities.embedded)
            || (!images.is_empty() && !self.capabilities.image)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "O servidor ACP não aceita este anexo",
            ));
        }
        let Some(p) = &mut self.process else {
            return Ok(());
        };
        let id = if images.is_empty() && resources.is_empty() {
            p.request(
                "session/prompt",
                acp_protocol::prompt_params(&self.session_id, text, &[]),
            )?
        } else {
            // Serializar anexos grandes na thread de escrita.
            let session = self.session_id.clone();
            let text = text.to_owned();
            let images = images.to_vec();
            p.request_with("session/prompt", move || {
                acp_protocol::prompt_with_resources(&session, &text, &images, resources)
            })?
        };
        self.prompt_id = Some(id);
        Ok(())
    }
}

/// Consulta de histórico sem session/new. Chamar fora da thread de interface.
impl AcpProcess {
    pub(super) fn read_result(&mut self, id: u64, deadline: Instant) -> anyhow::Result<Value> {
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("Tempo esgotado na consulta ACP")?;
            match self.rx.recv_timeout(remaining)? {
                AcpIncoming::Exited(_) => {
                    anyhow::bail!("Processo ACP encerrado durante a consulta")
                }
                AcpIncoming::Message(msg) => match *msg {
                    acp_protocol::Message::Response {
                        id: reply,
                        result,
                        error,
                    } if reply == id => {
                        if let Some(e) = error {
                            anyhow::bail!("Consulta ACP falhou: {}", e.message);
                        }
                        return result.context("Resposta ACP sem resultado");
                    }
                    acp_protocol::Message::Update(_) | acp_protocol::Message::Response { .. } => {}
                    _ => anyhow::bail!("Pedido inesperado durante a consulta ACP"),
                },
            }
        }
    }

    #[cfg(test)]
    pub(super) fn list_page(
        &mut self,
        profile: &Profile,
        cwd: Option<&Path>,
        cursor: Option<&str>,
    ) -> anyhow::Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(15);
        self.initialize_listing(profile, deadline)?;
        self.next_page(cwd, cursor, deadline)
    }

    fn initialize_listing(&mut self, profile: &Profile, deadline: Instant) -> anyhow::Result<()> {
        let id = self.request("initialize", profile.initialize())?;
        let result = self.read_result(id, deadline)?;
        anyhow::ensure!(
            result["protocolVersion"] == 1 && Capabilities::parse(&result).list,
            "Servidor sem session/list"
        );
        Ok(())
    }

    fn next_page(
        &mut self,
        cwd: Option<&Path>,
        cursor: Option<&str>,
        deadline: Instant,
    ) -> anyhow::Result<Value> {
        let mut params = json!({});
        if let Some(cwd) = cwd {
            params["cwd"] = json!(cwd.to_string_lossy());
        }
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let id = self.request("session/list", params)?;
        let page = self.read_result(id, deadline)?;
        anyhow::ensure!(page["sessions"].is_array(), "Lista de sessões inválida");
        Ok(page)
    }
}

impl Profile {
    #[cfg(test)]
    pub(in crate::chat) fn list_sessions(
        &self,
        cwd: &Path,
        cursor: Option<&str>,
    ) -> anyhow::Result<Value> {
        anyhow::ensure!(cwd.is_absolute(), "Diretório ACP inválido");
        let mut proc = AcpProcess::spawn(
            cwd,
            self.command(""),
            self.provider().label(),
            &egui::Context::default(),
        )?;
        proc.list_page(self, Some(cwd), cursor)
    }

    /// Reserva para bancos desconhecidos. Todas as páginas dividem o mesmo prazo e processo.
    pub(in crate::chat) fn list_all(&self) -> anyhow::Result<Vec<Value>> {
        let mut proc = AcpProcess::spawn(
            &std::env::temp_dir(),
            self.command(""),
            self.provider().label(),
            &egui::Context::default(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        proc.initialize_listing(self, deadline)?;
        let mut result = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        loop {
            let mut page = proc.next_page(None, cursor.as_deref(), deadline)?;
            result.append(
                page["sessions"]
                    .as_array_mut()
                    .context("Lista de sessões inválida")?,
            );
            let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                break;
            };
            anyhow::ensure!(seen.insert(next.to_owned()), "Cursor ACP repetido");
            cursor = Some(next.to_owned());
        }
        Ok(result)
    }
}

impl AcpBackend {
    fn queue_option(&mut self, id: &str, value: String) {
        self.settings.push_back((
            "session/set_config_option",
            json!({
                "sessionId":self.session_id,"configId":id,"value":value
            }),
        ));
    }

    pub(super) fn queue_settings(&mut self) {
        self.settings.clear();
        if let Some(model) = self.model.clone() {
            self.queue_option("model", model);
        }
        if let Some(effort) = self.effort.clone() {
            self.queue_option(self.profile.effort_id(), effort);
        }
        if !self.skip_permissions
            && let Some(mode) = self.profile.wire_mode(&self.mode)
        {
            self.settings.push_back((
                "session/set_mode",
                json!({"sessionId":self.session_id,"modeId":mode}),
            ));
        }
    }

    /// O OpenCode recalcula as variantes ao mudar o modelo. Esperar cada confirmação
    /// antes da próxima opção impede enviar ao agente errado se o servidor recusar a troca.
    pub(super) fn advance_open(&mut self, is_load: bool, out: &mut Vec<BackendEvent>) {
        while let Some((method, params)) = self.settings.pop_front() {
            let Some(process) = &mut self.process else {
                break;
            };
            match process.request(method, params) {
                Ok(req_id) if matches!(self.profile, Profile::Opencode { .. }) => {
                    self.phase = Phase::Configuring { req_id, is_load };
                    return;
                }
                Ok(_) => {}
                Err(err) => {
                    self.fail_handshake(format!("{method} falhou: {err}"), out);
                    return;
                }
            }
        }
        self.phase = Phase::Ready;
        if matches!(self.profile, Profile::Opencode { .. })
            && !self.settings_dirty
            && !self.mode.is_empty()
        {
            out.push(BackendEvent::ModeChanged(self.mode.clone()));
        }
        if is_load {
            if self.items.is_empty()
                && !self.fallback_items.is_empty()
                && matches!(self.profile, Profile::Opencode { .. })
            {
                self.items = std::mem::take(&mut self.fallback_items);
                // O envio otimista já foi acrescentado ao histórico local.
                if self.pending_prompt.is_some() {
                    self.items.pop();
                }
            }
            self.fallback_items.clear();
            self.load_history_images();
            out.push(BackendEvent::HistoryLoaded { error: None });
        }
        if let Some((text, images)) = self.pending_prompt.take() {
            if is_load && !self.resume {
                self.items.push(Item::User {
                    text: text.clone(),
                    images: images.clone(),
                });
            }
            if let Err(e) = self.send_prompt_now(&text, &images) {
                out.push(BackendEvent::TurnDone {
                    failed: true,
                    error: Some(format!("Não foi possível enviar a mensagem: {e}")),
                });
            }
        }
    }
}

#[cfg(test)]
mod private_tests {
    use super::*;
    use crate::chat::backend::PrivateMcp;

    fn bridge() -> PrivateMcp {
        PrivateMcp {
            name: "ponte_teste".into(),
            url: "http://127.0.0.1:4321/mcp".into(),
            headers: [("Authorization".to_string(), "Bearer segredo".to_string())].into(),
            tools: vec!["delegate_task".into()],
        }
    }

    #[test]
    fn ponte_privada_vira_servidor_http_com_cabecalhos() {
        let list = private_servers(&[bridge()], true).unwrap();
        assert_eq!(
            list,
            [
                json!({ "type": "http", "name": "ponte_teste", "url": "http://127.0.0.1:4321/mcp",
                     "headers": [{ "name": "Authorization", "value": "Bearer segredo" }] })
            ]
        );
        assert!(private_servers(&[], false).unwrap().is_empty());
    }

    #[test]
    fn agente_sem_mcp_http_recusa_a_ponte() {
        let err = private_servers(&[bridge()], false).unwrap_err();
        assert!(err.to_string().contains("HTTP"));
        let caps = json!({ "agentCapabilities": { "mcpCapabilities": { "http": true } } });
        assert!(Capabilities::parse(&caps).mcp_http);
        assert!(!Capabilities::parse(&json!({})).mcp_http);
    }
}
