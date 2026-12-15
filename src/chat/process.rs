//! Um processo `claude -p` em modo `stream-json`, vivo enquanto a conversa está aberta.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender, unbounded};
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
    /// Arquivo JSON temporário passado em `--mcp-config` quando há filtro por projeto.
    pub mcp_config: Option<PathBuf>,
    /// Passa `--strict-mcp-config` para usar somente os servidores de `mcp_config`.
    pub strict_mcp_config: bool,
    /// Ferramentas liberadas sem pedido de aprovação (`--allowedTools`), hoje só as da ponte
    /// privada da orquestração.
    pub allowed_tools: Vec<String>,
}

impl Options {
    /// Argumentos do `claude` para estas opções.
    pub fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = [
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
        ]
        .map(String::from)
        .into();
        args.push(self.permission_mode.clone());
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        if let Some(effort) = &self.effort {
            args.extend(["--effort".into(), effort.clone()]);
        }
        if self.strict_mcp_config {
            args.push("--strict-mcp-config".into());
        }
        if let Some(mcp_cfg) = &self.mcp_config {
            args.extend([
                "--mcp-config".into(),
                mcp_cfg.to_string_lossy().into_owned(),
            ]);
        }
        if !self.allowed_tools.is_empty() {
            // Uma lista só, separada por vírgula: a opção aceita vários valores.
            args.push(format!("--allowedTools={}", self.allowed_tools.join(",")));
        }
        let flag = if self.resume {
            "--resume"
        } else {
            "--session-id"
        };
        args.extend([flag.into(), self.session_id.clone()]);
        args
    }
}

pub enum Incoming {
    Event(Event),
    /// O processo terminou; traz o fim do stderr para explicar o motivo.
    Exited(String),
}

/// Linha a escrever no stdin: pronta ou montada na própria thread de escrita (mensagens com
/// imagem viram megabytes de base64, e montar e escrever isso na thread da UI engasga a tela).
type Line = Box<dyn FnOnce() -> String + Send>;

/// Escreve no stdin do processo filho numa thread própria, na ordem de chegada. Escrever direto
/// da UI travava a tela quando o pipe enchia (processo ainda subindo, mensagem grande).
pub struct StdinWriter {
    tx: Sender<Line>,
}

impl StdinWriter {
    pub fn spawn(mut stdin: ChildStdin, name: &str) -> std::io::Result<Self> {
        let (tx, rx) = unbounded::<Line>();
        std::thread::Builder::new()
            .name(format!("{name}-stdin"))
            .spawn(move || {
                for build in rx {
                    let line = build();
                    let ok = stdin
                        .write_all(line.as_bytes())
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush());
                    if ok.is_err() {
                        // Processo morreu: o leitor do stdout avisa com `Exited`.
                        return;
                    }
                }
            })?;
        Ok(Self { tx })
    }

    pub fn send(&self, line: String) -> std::io::Result<()> {
        self.send_with(move || line)
    }

    pub fn send_with(
        &self,
        build: impl FnOnce() -> String + Send + 'static,
    ) -> std::io::Result<()> {
        self.tx
            .send(Box::new(build))
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
}

pub struct ClaudeProcess {
    child: Child,
    stdin: StdinWriter,
    pub rx: Receiver<Incoming>,
    pub init_request_id: String,
    next_id: u64,
}

impl ClaudeProcess {
    pub fn spawn(opts: &Options, ctx: &egui::Context) -> anyhow::Result<Self> {
        let mut cmd = Command::new(crate::sources::probe::resolve_binary("claude"));
        cmd.args(opts.args());
        cmd.env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
            .current_dir(&opts.cwd)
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
        crate::process_job::attach(&child);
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
            stdin: StdinWriter::spawn(stdin, "claude")?,
            rx,
            init_request_id: String::new(),
            next_id: 0,
        };
        process.init_request_id =
            process.control(serde_json::json!({ "subtype": "initialize" }))?;
        Ok(process)
    }

    pub fn send(&mut self, line: &str) -> std::io::Result<()> {
        self.stdin.send(line.to_string())
    }

    /// Envia uma linha montada na thread de escrita (mensagens com imagem).
    pub fn send_with(
        &mut self,
        build: impl FnOnce() -> String + Send + 'static,
    ) -> std::io::Result<()> {
        self.stdin.send_with(build)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            cwd: PathBuf::from("."),
            session_id: "sessao-1".into(),
            resume: false,
            model: None,
            effort: None,
            permission_mode: "default".into(),
            mcp_config: None,
            strict_mcp_config: false,
            allowed_tools: Vec::new(),
        }
    }

    #[test]
    fn sem_ferramentas_liberadas_nao_passa_allowed_tools() {
        let args = options().args();
        assert!(!args.iter().any(|a| a.starts_with("--allowedTools")));
        assert_eq!(args[args.len() - 2..], ["--session-id", "sessao-1"]);
    }

    #[test]
    fn ferramentas_da_ponte_vao_numa_lista_so_antes_da_sessao() {
        let opts = Options {
            allowed_tools: vec!["mcp__a__x".into(), "mcp__a__y".into()],
            mcp_config: Some(PathBuf::from("cfg.json")),
            resume: true,
            ..options()
        };
        let args = opts.args();
        let i = args.iter().position(|a| a == "--mcp-config").unwrap();
        assert_eq!(args[i + 1], "cfg.json");
        assert!(args.contains(&"--allowedTools=mcp__a__x,mcp__a__y".to_string()));
        assert_eq!(args[args.len() - 2..], ["--resume", "sessao-1"]);
    }
}
