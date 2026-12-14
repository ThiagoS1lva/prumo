//! Login de servidor MCP pedido pela faixa do chat (`claude mcp login`), fora da thread da UI.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;

use super::cli_login;
use crate::i18n::{Language, login as tr};
use crate::sources::SourceError;
use crate::sources::{mcp, probe};

pub fn claude(
    ctx: &egui::Context,
    name: String,
    cwd: PathBuf,
    lang: Language,
    finish: impl FnOnce(Result<(), SourceError>) + Send + 'static,
) {
    cli_login::request(
        ctx,
        name.clone(),
        false,
        true,
        lang,
        move || {
            if name.is_empty() || name.starts_with('-') {
                return Err(SourceError::new(tr::unavailable(lang)));
            }
            let mut cmd = std::process::Command::new(probe::resolve_binary("claude"));
            cmd.current_dir(&cwd)
                .args(crate::sources::login_args::mcp(&name));
            Ok((
                cmd,
                Box::new(move || {
                    if mcp::check_claude_health(&cwd).is_ok_and(|rows| {
                        rows.iter()
                            .any(|(n, state)| n == &name && *state == mcp::McpStatus::Connected)
                    }) {
                        Ok(())
                    } else {
                        Err(SourceError::new(tr::not_connected(lang)))
                    }
                }),
            ))
        },
        finish,
    )
}

/// Pasta da conversa e nome do servidor: projetos diferentes podem repetir o nome.
type Key = (PathBuf, String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginState {
    Idle,
    Running,
    Failed(String),
}

pub struct McpLogins {
    running: HashSet<Key>,
    failed: HashMap<Key, String>,
    tx: Sender<(Key, Result<(), SourceError>)>,
    rx: Receiver<(Key, Result<(), SourceError>)>,
}

impl Default for McpLogins {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            running: HashSet::new(),
            failed: HashMap::new(),
            tx,
            rx,
        }
    }
}

impl McpLogins {
    pub fn state(&self, cwd: &std::path::Path, name: &str) -> LoginState {
        let key = (cwd.to_path_buf(), name.to_string());
        if self.running.contains(&key) {
            return LoginState::Running;
        }
        self.failed
            .get(&key)
            .map_or(LoginState::Idle, |e| LoginState::Failed(e.clone()))
    }

    pub fn start(&mut self, cwd: PathBuf, name: String, ctx: &egui::Context, lang: Language) {
        let key = (cwd, name);
        if !self.running.insert(key.clone()) {
            return;
        }
        self.failed.remove(&key);
        // Nos testes, nunca abrir o navegador nem chamar o `claude`.
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        claude(ctx, key.1.clone(), key.0.clone(), lang, move |result| {
            let _ = tx.send((key, result));
        });
    }

    /// Nomes dos servidores cujo login deu certo desde a última chamada.
    pub fn poll(&mut self) -> Vec<String> {
        let done: Vec<_> = self.rx.try_iter().collect();
        done.into_iter()
            .filter_map(|(key, result)| self.finish(key, result))
            .collect()
    }

    fn finish(&mut self, key: Key, result: Result<(), SourceError>) -> Option<String> {
        self.running.remove(&key);
        match result {
            Ok(()) => Some(key.1),
            Err(e) => {
                // A última linha da saída do `claude` costuma dizer o motivo.
                let reason = e
                    .raw
                    .as_deref()
                    .and_then(|raw| raw.lines().rev().find(|l| !l.trim().is_empty()))
                    .map_or(e.message.clone(), |l| l.trim().to_string());
                self.failed.insert(key, reason);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_roda_falha_com_motivo_e_pode_repetir() {
        let ctx = egui::Context::default();
        let cwd = PathBuf::from("projeto-exemplo");
        let mut logins = McpLogins::default();

        logins.start(cwd.clone(), "supabase-app".into(), &ctx, Language::PtBr);
        assert_eq!(logins.state(&cwd, "supabase-app"), LoginState::Running);
        let outro = PathBuf::from("outro");
        assert_eq!(logins.state(&outro, "supabase-app"), LoginState::Idle);

        let key = (cwd.clone(), "supabase-app".to_string());
        let erro = SourceError::with_raw("falhou", "linha 1\nprazo do navegador\n\n");
        logins.tx.send((key.clone(), Err(erro))).unwrap();
        assert!(logins.poll().is_empty());
        assert_eq!(
            logins.state(&cwd, "supabase-app"),
            LoginState::Failed("prazo do navegador".into())
        );

        logins.start(cwd.clone(), "supabase-app".into(), &ctx, Language::PtBr);
        logins.tx.send((key, Ok(()))).unwrap();
        assert_eq!(logins.poll(), ["supabase-app"]);
        assert_eq!(logins.state(&cwd, "supabase-app"), LoginState::Idle);
    }
}
