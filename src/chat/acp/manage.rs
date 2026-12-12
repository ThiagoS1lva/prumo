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
