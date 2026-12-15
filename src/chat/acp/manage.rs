//! Ações sobre conversas do OpenCode fora de um chat aberto: bifurcar (`session/fork`) e apagar
//! de vez (`session/delete`). Cada chamada sobe um `opencode acp` curto, que só faz o handshake e
//! o pedido; chamar fora da thread da interface.
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use eframe::egui;
use serde_json::{Value, json};

use super::Profile;
use super::process::AcpProcess;

const DEADLINE: Duration = Duration::from_secs(30);

/// Resultado de `probe_private_mcp`.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct PrivateProbe {
    /// O agente anuncia `mcpCapabilities.http`.
    pub http: bool,
    pub session: bool,
    /// A ponte recebeu a listagem de ferramentas desta sessão.
    pub connected: bool,
    /// A sessão de teste foi apagada (`session/delete`).
    pub deleted: bool,
}

/// Sonda a ponte privada num agente ACP instalado (OpenCode ou Antigravity, conta padrão).
#[cfg(test)]
pub(crate) fn probe_private_mcp(
    provider: crate::model::Provider,
    cwd: &Path,
    private: &[crate::chat::backend::PrivateMcp],
    connected: &mut dyn FnMut() -> bool,
    wait: Duration,
) -> anyhow::Result<PrivateProbe> {
    let profile = match provider {
        crate::model::Provider::Opencode => Profile::Opencode {
            binary: crate::sources::opencode_bin::find(None).context("opencode não encontrado")?,
        },
        crate::model::Provider::Antigravity => Profile::agy(None),
        other => anyhow::bail!("{} não fala ACP", other.label()),
    };
    profile.probe_private_mcp(cwd, private, connected, wait)
}

impl Profile {
    /// Processo com o `initialize` feito; devolve as capacidades de sessão anunciadas.
    fn short_process(&self, cwd: &Path, deadline: Instant) -> anyhow::Result<(AcpProcess, Value)> {
        anyhow::ensure!(cwd.is_absolute(), "Diretório ACP inválido");
        let mut proc = AcpProcess::spawn(
            cwd,
            self.command(""),
            self.provider().label(),
            &egui::Context::default(),
        )?;
        let id = proc.request("initialize", self.initialize())?;
        let result = proc.read_result(id, deadline)?;
        anyhow::ensure!(result["protocolVersion"] == 1, "Versão ACP incompatível");
        let caps = result["agentCapabilities"]["sessionCapabilities"].clone();
        Ok((proc, caps))
    }

    /// Cópia da conversa com o histórico até aqui; devolve o id novo. O OpenCode recusa
    /// conversa vazia e exige a pasta da sessão.
    pub(in crate::chat) fn fork(&self, cwd: &Path, session_id: &str) -> anyhow::Result<String> {
        let deadline = Instant::now() + DEADLINE;
        let (mut proc, caps) = self.short_process(cwd, deadline)?;
        anyhow::ensure!(caps["fork"].is_object(), "Servidor sem session/fork");
        let id = proc.request(
            "session/fork",
            json!({"sessionId": session_id, "cwd": cwd.to_string_lossy(), "mcpServers": []}),
        )?;
        let result = proc.read_result(id, deadline)?;
        result["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != session_id)
            .map(str::to_owned)
            .context("session/fork sem sessionId")
    }

    /// Diagnóstico da orquestração: abre uma sessão sem prompt com os servidores privados,
    /// espera `connected` e apaga a sessão quando o agente permite. Não gasta cota.
    #[cfg(test)]
    fn probe_private_mcp(
        &self,
        cwd: &Path,
        private: &[crate::chat::backend::PrivateMcp],
        connected: &mut dyn FnMut() -> bool,
        wait: Duration,
    ) -> anyhow::Result<PrivateProbe> {
        let deadline = Instant::now() + DEADLINE;
        anyhow::ensure!(cwd.is_absolute(), "Diretório ACP inválido");
        let mut proc = AcpProcess::spawn(
            cwd,
            self.command(""),
            self.provider().label(),
            &egui::Context::default(),
        )?;
        let id = proc.request("initialize", self.initialize())?;
        let init = proc.read_result(id, deadline)?;
        let caps = super::sessions::Capabilities::parse(&init);
        let mut report = PrivateProbe {
            http: caps.mcp_http,
            ..Default::default()
        };
        let servers = super::sessions::private_servers(private, caps.mcp_http)?;
        let params = json!({"cwd": cwd.to_string_lossy(), "mcpServers": servers});
        let id = proc.request("session/new", params)?;
        let session = proc.read_result(id, deadline)?;
        let session_id = session["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        report.session = !session_id.is_empty();
        let until = Instant::now() + wait;
        while Instant::now() < until && !report.connected {
            report.connected = connected();
            std::thread::sleep(Duration::from_millis(100));
        }
        if report.session && init["agentCapabilities"]["sessionCapabilities"]["delete"].is_object()
        {
            let id = proc.request("session/delete", json!({"sessionId": session_id}))?;
            report.deleted = proc.read_result(id, deadline).is_ok();
        }
        proc.kill();
        Ok(report)
    }

    /// Apaga as conversas no OpenCode, sem volta. Um id que não existe também responde `{}`.
    pub(in crate::chat) fn delete(&self, cwd: &Path, ids: &[String]) -> anyhow::Result<()> {
        let deadline = Instant::now() + DEADLINE;
        let (mut proc, caps) = self.short_process(cwd, deadline)?;
        anyhow::ensure!(caps["delete"].is_object(), "Servidor sem session/delete");
        for session_id in ids {
            let id = proc.request("session/delete", json!({"sessionId": session_id}))?;
            proc.read_result(id, deadline)?;
        }
        Ok(())
    }
}
