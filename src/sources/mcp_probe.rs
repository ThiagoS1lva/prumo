//! Testa um servidor MCP pelo comando da configuração (`docs/mcp-conectar.md`): inicia o
//! processo, faz `initialize` e `tools/list` e encerra a árvore. Não grava em nada.
//!
//! Tudo aqui bloqueia: rodar fora da thread da UI.

// Usado pela página de MCPs a partir da etapa 4.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, unbounded};
use serde_json::{Value, json};

use super::probe;

/// Cabe o primeiro download de um `npx`.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// Depois do `initialize`, quanto esperar pela lista de ferramentas.
const TOOLS_TIMEOUT: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(100);
const PROTOCOL: &str = "2025-06-18";
/// Linhas da saída de erro guardadas para explicar a falha.
const TAIL_LINES: usize = 40;
const MAX_TOOL_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeResult {
    /// `None` quando conectou, mas a lista de ferramentas não veio.
    Connected {
        tools: Option<usize>,
    },
    Failed(Failure),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    /// Últimas linhas da saída de erro.
    pub output: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    NotFound(String),
    Spawn(String),
    Exited(Option<i32>),
    Timeout(Duration),
    /// Respondeu ao `initialize` com um erro.
    Refused(String),
}

fn failed(reason: Reason, output: Vec<String>) -> ProbeResult {
    ProbeResult::Failed(Failure { reason, output })
}

/// Acha o executável como o Windows acharia: pelo `PATH` e pelas extensões. O
/// `Command::new("npx")` sozinho não encontra o `npx.cmd`.
pub fn resolve_command(command: &str, path: Option<&OsStr>, cwd: &Path) -> Option<PathBuf> {
    let candidates = |base: PathBuf| -> Option<PathBuf> {
        let executable = base.extension().is_some_and(|e| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|known| e.eq_ignore_ascii_case(known))
        });
        if (executable || !cfg!(windows)) && base.is_file() {
            return Some(base);
        }
        if !cfg!(windows) {
            return None;
        }
        // O `nodejs` tem um `npx` sem extensão, que é um script de shell: não serve aqui.
        ["com", "exe", "bat", "cmd"].iter().find_map(|extension| {
            let mut name = base.clone().into_os_string();
            name.push(".");
            name.push(extension);
            let candidate = PathBuf::from(name);
            candidate.is_file().then_some(candidate)
        })
    };
    if command.contains(['/', '\\']) {
        let given = Path::new(command);
        let full = if given.is_absolute() {
            given.to_path_buf()
        } else {
            cwd.join(given)
        };
        return candidates(full);
    }
    std::env::split_paths(path?).find_map(|dir| candidates(dir.join(command)))
}

/// Processo do servidor, encerrado com tudo o que abriu quando sai de escopo.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        probe::kill_tree(&mut self.0);
    }
}

enum Wait {
    Reply(Value),
    Exited,
    Timeout,
    Cancelled,
}

/// Espera a resposta com o `id`, pulando o que não for JSON-RPC.
fn wait_reply(lines: &Receiver<String>, id: u64, deadline: Instant, cancel: &AtomicBool) -> Wait {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Wait::Cancelled;
        }
        let now = Instant::now();
        if now >= deadline {
            return Wait::Timeout;
        }
        match lines.recv_timeout(TICK.min(deadline - now)) {
            Ok(line) => {
                if let Ok(value) = serde_json::from_str::<Value>(line.trim())
                    && value["id"] == id
                    && value.get("method").is_none()
                {
                    return Wait::Reply(value);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Wait::Exited,
        }
    }
}

pub fn initialize_message(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "prumo", "version": env!("CARGO_PKG_VERSION")},
        },
    })
}

fn send(stdin: &mut impl Write, message: &Value) -> std::io::Result<()> {
    writeln!(stdin, "{message}")?;
    stdin.flush()
}

/// Testa um servidor local (`stdio`).
pub fn probe_stdio(
    command: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> ProbeResult {
    let deadline = Instant::now() + timeout;
    let path = env
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value.into())
        .or_else(|| std::env::var_os("PATH"));
    let Some(binary) = resolve_command(command, path.as_deref(), cwd) else {
        return failed(Reason::NotFound(command.to_string()), Vec::new());
    };
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .envs(env)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(probe::CREATE_NO_WINDOW);
    }
    let mut server = match cmd.spawn() {
        Ok(child) => Server(child),
        Err(e) => return failed(Reason::Spawn(e.to_string()), Vec::new()),
    };

    // As threads de leitura terminam quando o pipe fecha; ninguém espera por elas, porque um
    // neto vivo seguraria o pipe.
    let (line_tx, lines) = unbounded();
    let stdout = server.0.stdout.take().expect("stdout piped");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            if line_tx
                .send(String::from_utf8_lossy(&line).into_owned())
                .is_err()
            {
                break;
            }
        }
    });
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let (done_tx, stderr_done) = unbounded::<()>();
    let stderr = server.0.stderr.take().expect("stderr piped");
    let sink = tail.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            if line.is_empty() {
                continue;
            }
            let mut tail = sink.lock().unwrap();
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        drop(done_tx);
    });
    let output = || -> Vec<String> { tail.lock().unwrap().iter().cloned().collect() };

    let mut stdin = server.0.stdin.take().expect("stdin piped");
    // Se o processo já saiu, a escrita falha e a espera abaixo vê o pipe fechado.
    let _ = send(&mut stdin, &initialize_message(1));
    let reply = match wait_reply(&lines, 1, deadline, cancel) {
        Wait::Reply(reply) => reply,
        Wait::Cancelled => return ProbeResult::Cancelled,
        Wait::Timeout => return failed(Reason::Timeout(timeout), output()),
        Wait::Exited => {
            // Dá um instante para o resto do erro e o código de saída chegarem.
            let _ = stderr_done.recv_timeout(Duration::from_secs(1));
            let code = (0..20).find_map(|_| match server.0.try_wait() {
                Ok(Some(status)) => Some(status.code()),
                _ => {
                    std::thread::sleep(TICK);
                    None
                }
            });
            return failed(Reason::Exited(code.flatten()), output());
        }
    };
    if let Some(error) = reply.get("error") {
        let message = error["message"].as_str().unwrap_or("erro sem mensagem");
        return failed(Reason::Refused(message.to_string()), output());
    }

    let _ = send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    let deadline = deadline.min(Instant::now() + TOOLS_TIMEOUT);
    let mut tools = 0;
    let mut cursor = None;
    for page in 0..MAX_TOOL_PAGES {
        let id = 2 + page as u64;
        let _ = send(&mut stdin, &tools_message(id, cursor.as_deref()));
        let reply = match wait_reply(&lines, id, deadline, cancel) {
            Wait::Reply(reply) => reply,
            Wait::Cancelled => return ProbeResult::Cancelled,
            Wait::Timeout | Wait::Exited => return ProbeResult::Connected { tools: None },
        };
        let Some(list) = reply["result"]["tools"].as_array() else {
            return ProbeResult::Connected { tools: None };
        };
        tools += list.len();
        cursor = reply["result"]["nextCursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    ProbeResult::Connected { tools: Some(tools) }
}

pub fn tools_message(id: u64, cursor: Option<&str>) -> Value {
    let params = cursor.map_or(json!({}), |c| json!({ "cursor": c }));
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params})
}

#[cfg(test)]
mod tests {
    use super::*;

    mod fake_mcp_server;

    fn run(mode: &str, timeout: Duration, cancel: &AtomicBool) -> ProbeResult {
        let (command, args, env) = fake_mcp_server::command(mode);
        probe_stdio(
            &command,
            &args,
            &env,
            &std::env::temp_dir(),
            timeout,
            cancel,
        )
    }

    fn go(mode: &str) -> ProbeResult {
        run(mode, Duration::from_secs(20), &AtomicBool::new(false))
    }

    fn failure(result: ProbeResult) -> Failure {
        match result {
            ProbeResult::Failed(f) => f,
            other => panic!("devia falhar: {other:?}"),
        }
    }

    #[test]
    fn conecta_e_conta_as_ferramentas_de_todas_as_paginas() {
        assert_eq!(go("ok"), ProbeResult::Connected { tools: Some(3) });
    }

    #[test]
    fn conecta_sem_contagem_quando_nao_ha_lista() {
        assert_eq!(go("sem-lista"), ProbeResult::Connected { tools: None });
    }

    #[test]
    fn diz_que_encerrou_com_o_codigo_e_o_erro() {
        let f = failure(go("sai"));
        assert_eq!(f.reason, Reason::Exited(Some(3)));
        assert!(f.output.iter().any(|l| l.contains("faltou a chave")));
    }

    #[test]
    fn repassa_o_erro_do_initialize() {
        let f = failure(go("recusa"));
        assert_eq!(f.reason, Reason::Refused("versão não aceita".into()));
    }

    #[test]
    fn comando_inexistente() {
        let result = probe_stdio(
            "comando-que-nao-existe",
            &[],
            &BTreeMap::new(),
            &std::env::temp_dir(),
            Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert_eq!(
            failure(result).reason,
            Reason::NotFound("comando-que-nao-existe".into())
        );
    }

    #[test]
    fn prazo_estourado_encerra_a_arvore() {
        let pid_file =
            std::env::temp_dir().join(format!("prumo-mcp-neto-{}.pid", uuid::Uuid::new_v4()));
        let (command, args, mut env) = fake_mcp_server::command("mudo");
        env.insert(
            fake_mcp_server::PID_FILE.into(),
            pid_file.display().to_string(),
        );
        let timeout = Duration::from_secs(4);
        let result = probe_stdio(
            &command,
            &args,
            &env,
            &std::env::temp_dir(),
            timeout,
            &AtomicBool::new(false),
        );
        assert_eq!(failure(result).reason, Reason::Timeout(timeout));
        let pid = std::fs::read_to_string(&pid_file).expect("o falso gravou o PID do neto");
        let _ = std::fs::remove_file(&pid_file);
        #[cfg(windows)]
        {
            let out = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {}", pid.trim()), "/NH"])
                .output()
                .unwrap();
            let listed = String::from_utf8_lossy(&out.stdout);
            assert!(!listed.contains(pid.trim()), "o neto ficou vivo: {listed}");
        }
    }

    #[test]
    fn cancelar_para_a_espera() {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            flag.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(
            run("mudo", Duration::from_secs(60), &cancel),
            ProbeResult::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[cfg(windows)]
    #[test]
    fn acha_o_cmd_e_ignora_o_script_sem_extensao() {
        let dir = std::env::temp_dir().join(format!("prumo-resolve-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("npx"), "#!/bin/sh").unwrap();
        std::fs::write(dir.join("npx.cmd"), "@echo off").unwrap();
        let path = Some(dir.as_os_str());
        let found = resolve_command("npx", path, &dir).unwrap();
        assert!(found.to_string_lossy().ends_with("npx.cmd"));
        assert!(resolve_command("npx.cmd", path, &dir).is_some());
        assert!(resolve_command("outro", path, &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `cargo test npx_real -- --ignored --nocapture`: usa a rede e o `npm` desta máquina.
    #[test]
    #[ignore = "baixa um pacote pelo npx"]
    fn npx_real() {
        let args = ["-y".to_string(), "@upstash/context7-mcp".to_string()];
        let result = probe_stdio(
            "npx",
            &args,
            &BTreeMap::new(),
            &std::env::temp_dir(),
            TIMEOUT,
            &AtomicBool::new(false),
        );
        println!("{result:#?}");
    }
}
