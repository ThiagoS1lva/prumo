//! Um processo `claude -p` em modo `stream-json`, vivo enquanto a conversa está aberta.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use serde_json::Value;

use super::protocol::{self, Event};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct Options {
    pub cwd: PathBuf,
    pub session_id: String,
    /// `true`: retoma a sessão (`--resume`); `false`: cria com esse ID (`--session-id`).
    pub resume: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_mode: String,
}

pub enum Incoming {
    Event(Event),
    /// O processo terminou; traz o fim do stderr para explicar o motivo.
    Exited(String),
}

pub struct ClaudeProcess {
    child: Child,
    stdin: ChildStdin,
    pub rx: Receiver<Incoming>,
    pub init_request_id: String,
    next_id: u64,
}

impl ClaudeProcess {
    pub fn spawn(opts: &Options, ctx: &egui::Context) -> anyhow::Result<Self> {
        let mut cmd = Command::new("claude");
        cmd.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            // Permite trocar para "Acesso total" no meio da conversa.
            "--allow-dangerously-skip-permissions",
            "--permission-mode",
            &opts.permission_mode,
        ]);
        if let Some(model) = &opts.model {
            cmd.args(["--model", model]);
        }
        if let Some(effort) = &opts.effort {
            cmd.args(["--effort", effort]);
        }
        let flag = if opts.resume {
            "--resume"
        } else {
            "--session-id"
        };
        cmd.args([flag, &opts.session_id]);
        cmd.current_dir(&opts.cwd)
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
                anyhow::anyhow!("`claude` não encontrado no PATH")
            } else {
                anyhow::Error::new(e).context("abrir o claude")
            }
        })?;
        let stdin = child.stdin.take().context("stdin do claude")?;
        let stdout = child.stdout.take().context("stdout do claude")?;
        let stderr = child.stderr.take().context("stderr do claude")?;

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
            .name("claude-chat".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(event) = protocol::parse(&line) {
                        if tx.send(Incoming::Event(event)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                }
                // Dá tempo do stderr terminar de chegar.
                std::thread::sleep(std::time::Duration::from_millis(200));
                let tail = tail.lock().unwrap().trim().to_string();
                let _ = tx.send(Incoming::Exited(tail));
                ctx.request_repaint();
            })?;

        let mut process = Self {
            child,
            stdin,
            rx,
            init_request_id: String::new(),
            next_id: 0,
        };
        process.init_request_id =
            process.control(serde_json::json!({ "subtype": "initialize" }))?;
        Ok(process)
    }

    pub fn send(&mut self, line: &str) -> std::io::Result<()> {
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()
    }

    /// Envia um pedido de controle e devolve o ID usado.
    pub fn control(&mut self, request: Value) -> std::io::Result<String> {
        self.next_id += 1;
        let id = format!("prumo-{}", self.next_id);
        self.send(&protocol::control_request(&id, request))?;
        Ok(id)
    }

    /// Encerra o `claude` e os processos que ele abriu (shells, servidores).
    pub fn kill(&mut self) {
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

impl Drop for ClaudeProcess {
    fn drop(&mut self) {
        self.kill();
    }
}
