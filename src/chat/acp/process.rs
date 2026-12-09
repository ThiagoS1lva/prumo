//! Processo filho `agy acp` e transporte JSON-RPC por stdio.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use serde_json::Value;

use super::super::acp_protocol::{self, Message};
use super::super::process::StdinWriter;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) enum AcpIncoming {
    Message(Box<Message>),
    Exited(String),
}

pub(super) struct AcpProcess {
    child: Child,
    stdin: StdinWriter,
    pub(super) rx: Receiver<AcpIncoming>,
    next_id: u64,
}

impl AcpProcess {
    pub(super) fn spawn(
        cwd: &Path,
        skip_permissions: bool,
        ctx: &egui::Context,
    ) -> anyhow::Result<Self> {
        let mut cmd = Command::new(crate::sources::probe::resolve_binary("agy"));
        cmd.arg("acp");
        if skip_permissions {
            cmd.arg("--dangerously-skip-permissions");
        }
        // Evita que o auto-updater do `agy` rode em paralelo durante a sessão ACP.
        for (k, _) in std::env::vars_os() {
            if k.eq_ignore_ascii_case("AGY_CLI_DISABLE_AUTO_UPDATE") {
                cmd.env_remove(&k);
            }
        }
        cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                anyhow::anyhow!("`agy` não encontrado no PATH")
            } else {
                anyhow::Error::new(e).context("abrir o agy acp")
            }
        })?;
        crate::process_job::attach(&child);
        let stdin = child.stdin.take().context("stdin do agy")?;
        let stdout = child.stdout.take().context("stdout do agy")?;
        let stderr = child.stderr.take().context("stderr do agy")?;

        let tail = Arc::new(Mutex::new(String::new()));
        {
            let tail = tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let mut t = tail.lock().unwrap();
                    t.push_str(&line);
                    t.push('\n');
                    if t.len() > 4000 {
                        let cut = t.len() - 4000;
                        let cut = (cut..t.len()).find(|&i| t.is_char_boundary(i)).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
            });
        }

        let (tx, rx) = unbounded();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("agy-acp".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(msg) = acp_protocol::parse(&line) {
                        if tx.send(AcpIncoming::Message(Box::new(msg))).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
                let tail = tail.lock().unwrap().trim().to_string();
                let _ = tx.send(AcpIncoming::Exited(tail));
                ctx.request_repaint();
            })?;

        Ok(Self {
            child,
            stdin: StdinWriter::spawn(stdin, "agy")?,
            rx,
            next_id: 0,
        })
    }

    pub(super) fn send_raw(&mut self, line: &str) -> std::io::Result<()> {
        self.stdin.send(line.to_string())
    }

    /// Pedido com `params` montado na thread de escrita (prompt com imagens).
    pub(super) fn request_with(
        &mut self,
        method: &'static str,
        params: impl FnOnce() -> Value + Send + 'static,
    ) -> std::io::Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.stdin
            .send_with(move || acp_protocol::request(id, method, params()))?;
        Ok(id)
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> std::io::Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send_raw(&acp_protocol::request(id, method, params))?;
        Ok(id)
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> std::io::Result<()> {
        self.send_raw(&acp_protocol::notify(method, params))
    }

    pub(super) fn kill(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &self.child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if cmd.status().is_err() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        self.kill();
    }
}
