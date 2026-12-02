//! Executa um binário oficial (`claude`, `agy`) e devolve a saída padrão.
//!
//! Sempre via `std::process::Command` com argumentos literais, nunca por um shell: o Git Bash, por
//! exemplo, converte `/usage` num caminho e o `agy` acaba rodando um turno de verdade.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::SourceError;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn run(
    binary: &str,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
) -> Result<String, SourceError> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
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
            SourceError::new(format!("`{binary}` não encontrado no PATH"))
        } else {
            SourceError::new(format!("Falha ao executar `{binary}`: {e}"))
        }
    })?;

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

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SourceError::new(format!(
                    "`{binary}` não respondeu em {}s",
                    timeout.as_secs()
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                return Err(SourceError::new(format!(
                    "Falha ao aguardar `{binary}`: {e}"
                )));
            }
        }
    };

    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if !status.success() && out.trim().is_empty() {
        return Err(SourceError::with_raw(
            format!("`{binary}` terminou com erro ({status})"),
            err,
        ));
    }
    Ok(out)
}
