//! Executa um binário oficial (`claude`, `agy`) e devolve a saída padrão.
//!
//! Sempre via `std::process::Command` com argumentos literais, nunca por um shell: o Git Bash, por
//! exemplo, converte `/usage` num caminho e o `agy` acaba rodando um turno de verdade.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::SourceError;

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Resolve um binário oficial (`claude`, `agy`) no `PATH` atual e, como fallback no Windows, nos
/// diretórios padrão dos instaladores oficiais. Não faz cache negativo: instalar o CLI com o Prumo
/// já aberto passa a funcionar na próxima chamada sem reiniciar o app.
pub fn resolve_binary(binary: &str) -> PathBuf {
    resolve_binary_with(
        binary,
        std::env::var_os("PATH"),
        directories::BaseDirs::new()
            .map(|b| (b.home_dir().to_path_buf(), b.data_local_dir().to_path_buf())),
    )
}

fn resolve_binary_with(
    binary: &str,
    path: Option<OsString>,
    dirs: Option<(PathBuf, PathBuf)>,
) -> PathBuf {
    let as_path = Path::new(binary);
    if as_path.is_absolute() || binary.contains(['\\', '/']) {
        return as_path.to_path_buf();
    }
    if let Some(found) = find_in_path(binary, path.as_deref()) {
        return found;
    }
    if let Some((home, local_app_data)) = dirs {
        for candidate in fallback_candidates(binary, &home, &local_app_data) {
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(binary)
}

fn find_in_path(binary: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = path?;
    let has_ext = Path::new(binary).extension().is_some();
    for dir in std::env::split_paths(path) {
        if has_ext {
            let direct = dir.join(binary);
            if direct.is_file() {
                return Some(direct);
            }
            continue;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let candidate = dir.join(format!("{binary}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let candidate = dir.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn fallback_candidates(binary: &str, home: &Path, local_app_data: &Path) -> Vec<PathBuf> {
    match binary {
        "claude" => vec![
            home.join(".local").join("bin").join("claude.exe"),
            local_app_data
                .join("Programs")
                .join("claude")
                .join("claude.exe"),
        ],
        "agy" => vec![
            local_app_data.join("agy").join("bin").join("agy.exe"),
            home.join(".local").join("bin").join("agy.exe"),
        ],
        _ => Vec::new(),
    }
}

/// Saída completa de um processo executado via `run_raw`.
#[derive(Debug, Clone)]
pub struct ProbeOutput {
    pub code: Option<i32>,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Erro ao tentar iniciar ou aguardar o processo (antes de obter um exit code).
#[derive(Debug, Clone, PartialEq)]
pub enum SpawnError {
    NotFound(String),
    Timeout(Duration),
    Other(String),
}

impl SpawnError {
    pub fn into_source_error(self, binary: &str) -> SourceError {
        match self {
            Self::NotFound(_) => SourceError::new(format!("`{binary}` não encontrado no PATH")),
            Self::Timeout(t) => {
                SourceError::new(format!("`{binary}` não respondeu em {}s", t.as_secs()))
            }
            Self::Other(msg) => SourceError::new(msg),
        }
    }
}

pub fn run(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
) -> Result<String, SourceError> {
    let out = run_raw(binary, args, cwd, timeout).map_err(|e| e.into_source_error(binary))?;
    finish(binary, out)
}

/// Como `run`, com variáveis de ambiente extras para o processo.
pub fn run_env(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
) -> Result<String, SourceError> {
    let out = run_with(binary, args, cwd, envs, timeout, OnTimeout::KillTree)
        .map_err(|e| e.into_source_error(binary))?;
    finish(binary, out)
}

fn finish(binary: &str, out: ProbeOutput) -> Result<String, SourceError> {
    if !out.success && out.stdout.trim().is_empty() {
        let code = out
            .code
            .map_or_else(|| "sinal".to_string(), |c| format!("exit code: {c}"));
        return Err(SourceError::with_raw(
            format!("`{binary}` terminou com erro ({code})"),
            out.stderr,
        ));
    }
    Ok(out.stdout)
}

/// Executa o binário e devolve stdout, stderr e exit code sem classificar erro por conta própria.
pub fn run_raw(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
) -> Result<ProbeOutput, SpawnError> {
    run_with(binary, args, cwd, &[], timeout, OnTimeout::KillTree)
}

/// O que encerrar quando o prazo estoura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTimeout {
    /// O processo e tudo o que ele abriu.
    KillTree,
    /// Só o processo: para quem abre o navegador do usuário (login OAuth).
    KillProcess,
}

/// Como `run`, mandando `input` pelo stdin e fechando-o em seguida (o `claude` com
/// `--input-format stream-json` responde aos pedidos já enviados e sai).
pub fn run_input(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    input: &str,
    timeout: Duration,
) -> Result<String, SourceError> {
    let out = spawn_and_wait(
        binary,
        args,
        cwd,
        &[],
        Some(input.as_bytes().to_vec()),
        timeout,
        OnTimeout::KillTree,
    )
    .map_err(|e| e.into_source_error(binary))?;
    finish(binary, out)
}

/// `run_raw` com variáveis de ambiente extras e escolha do que encerrar no prazo.
pub fn run_with(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
    on_timeout: OnTimeout,
) -> Result<ProbeOutput, SpawnError> {
    spawn_and_wait(binary, args, cwd, envs, None, timeout, on_timeout)
}

fn spawn_and_wait(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    input: Option<Vec<u8>>,
    timeout: Duration,
    on_timeout: OnTimeout,
) -> Result<ProbeOutput, SpawnError> {
    let resolved = resolve_binary(binary);
    let mut cmd = Command::new(&resolved);
    cmd.args(args)
        .envs(envs.iter().copied())
        .current_dir(cwd)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // O Prumo é um app de janela: sem isso, cada sondagem pisca um console.
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SpawnError::NotFound(binary.to_string())
        } else {
            SpawnError::Other(format!("Falha ao executar `{binary}`: {e}"))
        }
    })?;
    if on_timeout == OnTimeout::KillTree {
        crate::process_job::attach(&child);
    }

    // Lê as saídas em threads para o processo não travar com o pipe cheio.
    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut stderr = child.stderr.take().expect("stderr piped");
    // Bytes convertidos com perdas: um diff de arquivo em CP1252 (comum no Protheus) não pode
    // apagar a saída inteira por não ser UTF-8 válido.
    let out_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    let err_reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    // A escrita também vai para uma thread: com o pipe cheio ela bloquearia o prazo. Soltar o
    // `stdin` no fim fecha o pipe, e o processo sabe que não vem mais nada.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(&input);
        });
    }

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                match on_timeout {
                    OnTimeout::KillTree => kill_tree(&mut child),
                    OnTimeout::KillProcess => {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
                return Err(SpawnError::Timeout(timeout));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                return Err(SpawnError::Other(format!(
                    "Falha ao aguardar `{binary}`: {e}"
                )));
            }
        }
    };

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(ProbeOutput {
        code: status.code(),
        success: status.success(),
        stdout,
        stderr,
    })
}

/// Encerra o processo e o que ele abriu: `claude`/`agy` sobem servidores MCP (`cmd /c npx`), e
/// `child.kill()` sozinho deixaria esses `node` órfãos a cada sondagem que estoura o tempo.
pub(crate) fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    if kill_tree_pid(child.id()) {
        let _ = child.wait();
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// `taskkill /T /F` pelo PID; `true` se encerrou.
#[cfg(windows)]
pub(crate) fn kill_tree_pid(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

/// Como `run`, mas numa desktop invisível do Windows: as janelas que os descendentes abrirem
/// (os consoles dos MCPs que o `agy` sobe) nascem onde ninguém vê. Se não der para criar a
/// desktop ou o processo, cai no `run` normal.
pub fn run_hidden(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
) -> Result<String, SourceError> {
    #[cfg(windows)]
    {
        let resolved = resolve_binary(binary);
        let resolved_str = resolved.to_string_lossy();
        if let Some(result) = super::hidden_desktop::run(&resolved_str, args, cwd, envs, timeout) {
            let out = result.map_err(|e| e.into_source_error(binary))?;
            return finish(binary, out);
        }
    }
    run_env(binary, args, cwd, envs, timeout)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn timeout_encerra_a_arvore_de_processos() {
        let started = Instant::now();
        // `cmd` abre um `ping` neto que, sem /T, seguiria vivo segurando o pipe.
        let result = run_raw(
            "cmd",
            &["/c", "ping -n 30 127.0.0.1"],
            &std::env::temp_dir(),
            Duration::from_millis(500),
        );
        assert_eq!(
            result.unwrap_err(),
            SpawnError::Timeout(Duration::from_millis(500))
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn resolve_binarios_nos_caminhos_padrao_quando_fora_do_path() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("prumo-resolve-bin-{nonce}"));
        let home = root.join("home");
        let local = root.join("local");
        let claude = home.join(".local").join("bin").join("claude.exe");
        let agy = local.join("agy").join("bin").join("agy.exe");
        std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
        std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
        std::fs::write(&claude, b"").unwrap();
        std::fs::write(&agy, b"").unwrap();

        assert_eq!(
            resolve_binary_with("claude", None, Some((home.clone(), local.clone()))),
            claude
        );
        assert_eq!(
            resolve_binary_with("agy", None, Some((home.clone(), local.clone()))),
            agy
        );

        let path_dir = root.join("path");
        let path_agy = path_dir.join("agy.exe");
        std::fs::create_dir_all(&path_dir).unwrap();
        std::fs::write(&path_agy, b"").unwrap();
        let path_env = std::env::join_paths([&path_dir]).unwrap();
        assert_eq!(
            resolve_binary_with("agy", Some(path_env), Some((home, local))),
            path_agy
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
