//! Sobe o servidor MCP stdio de verdade, como o `claude`/`codex` subiriam.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::upstream::{Pipes, Spawner};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) struct ProcessSpawner {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
}

/// Expande `${VAR}` e `${VAR:-padrão}`, como o Claude Code faz na config dos MCPs.
pub(crate) fn expand_vars(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let (name, default) = match inner.split_once(":-") {
            Some((n, d)) => (n, Some(d)),
            None => (inner, None),
        };
        match lookup(name).or_else(|| default.map(str::to_string)) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[start..start + 3 + end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `npx` → `C:\...\npx.cmd`: o `Command` do Rust só acha `.exe` sozinho.
fn resolve_program(command: &str) -> PathBuf {
    let path = Path::new(command);
    if path.extension().is_some() || command.contains(['/', '\\']) {
        return path.to_path_buf();
    }
    let Some(dirs) = std::env::var_os("PATH") else {
        return path.to_path_buf();
    };
    for dir in std::env::split_paths(&dirs) {
        for ext in ["exe", "cmd", "bat", "com"] {
            let candidate = dir.join(format!("{command}.{ext}"));
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    path.to_path_buf()
}

impl Spawner for ProcessSpawner {
    fn spawn(&self) -> std::io::Result<Pipes> {
        let var = |name: &str| std::env::var(name).ok();
        let command = expand_vars(&self.command, var);
        let mut cmd = Command::new(resolve_program(&command));
        cmd.args(self.args.iter().map(|a| expand_vars(a, var)))
            .envs(self.env.iter().map(|(k, v)| (k, expand_vars(v, var))))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if self.cwd.is_dir() {
            cmd.current_dir(&self.cwd);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        crate::process_job::attach(&child);
        let stdin = child.stdin.take().expect("stdin com pipe");
        let stdout = child.stdout.take().expect("stdout com pipe");
        let kill = move || {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            // `npx.cmd` → `node` → servidor: encerra a árvore, não só o `cmd`.
            let mut taskkill = Command::new("taskkill");
            taskkill
                .args(["/PID", &child.id().to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                taskkill.creation_flags(CREATE_NO_WINDOW);
            }
            if !taskkill.status().is_ok_and(|s| s.success()) {
                let _ = child.kill();
            }
            let _ = child.wait();
        };
        Ok(Pipes {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            kill: Box::new(kill),
        })
    }
}
