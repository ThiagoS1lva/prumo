//! Probe stdio (processo filho) para servidores MCP locais.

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

use super::super::probe;
use super::{
    MAX_TOOL_PAGES, PROTOCOL, ProbeResult, Reason, TAIL_LINES, TICK, TOOLS_TIMEOUT, failed,
};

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
pub(super) struct Server(pub(super) Child);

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
        Ok(child) => {
            crate::process_job::attach(&child);
            Server(child)
        }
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
