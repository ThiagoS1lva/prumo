//! Leitura dos modelos de cada provider, no início e a cada "Atualizar" das Configurações. Uma
//! thread só, um pedido por vez: pedidos repetidos na fila viram uma leitura.
//!
//! - Claude: o `initialize` do `claude -p` (0 tokens, sem sessão gravada), que também traz os
//!   comandos `/` e skills instalados.
//! - Antigravity: `agy models` (`cli_models::fetch_agy`).
//! - Codex: `model/list` do `app-server` já aberto pelo worker de cotas.
//!
//! O OpenCode não passa por aqui: o catálogo dele é por pasta e fica no app
//! (`PrumoApp::refresh_models`).

use std::path::PathBuf;

use crossbeam_channel::{Receiver, Sender};
use eframe::egui;

use super::Update;
use super::codex::{CodexServiceHandle, read_codex_models};
use crate::model::Provider;
use crate::sources::{cli_models, commands};

pub(super) fn spawn_models(
    ctx: egui::Context,
    tx: Sender<Update>,
    requests: Receiver<Provider>,
    probe_dir: PathBuf,
    codex_service: CodexServiceHandle,
) {
    let _ = std::thread::Builder::new()
        .name("modelos".into())
        .spawn(move || {
            let _ = std::fs::create_dir_all(&probe_dir);
            while let Ok(first) = requests.recv() {
                let mut queue = vec![first];
                for next in requests.try_iter() {
                    if !queue.contains(&next) {
                        queue.push(next);
                    }
                }
                for provider in queue {
                    read(provider, &ctx, &tx, &probe_dir, &codex_service);
                    ctx.request_repaint();
                }
            }
        });
}

fn read(
    provider: Provider,
    ctx: &egui::Context,
    tx: &Sender<Update>,
    probe_dir: &std::path::Path,
    codex_service: &CodexServiceHandle,
) {
    match provider {
        Provider::Claude => {
            let result = match commands::probe_claude_init(probe_dir) {
                Ok(Some(response)) => {
                    let cmds = commands::parse_claude_commands(&response);
                    if !cmds.is_empty() {
                        let _ = tx.send(Update::Commands {
                            provider,
                            cwd: None,
                            commands: cmds,
                        });
                    }
                    let models = cli_models::parse_claude(&response);
                    let count = models.len();
                    cli_models::set(provider, models);
                    nonempty(count)
                }
                Ok(None) => Err("O claude não respondeu ao initialize".into()),
                Err(error) => Err(format!("{error:#}")),
            };
            cli_models::finish(provider, result);
        }
        Provider::Antigravity => {
            let result = cli_models::fetch_agy(probe_dir)
                .map_err(|error| error.message)
                .and_then(|models| {
                    let count = models.len();
                    cli_models::set(provider, models);
                    nonempty(count)
                });
            cli_models::finish(provider, result);
        }
        Provider::Codex => {
            // `read_codex_models` registra o resultado em `cli_models::finish`.
            if let Some(update) = read_codex_models(codex_service, probe_dir, ctx) {
                let _ = tx.send(update);
            }
        }
        Provider::Opencode => {}
    }
}

/// Uma lista vazia conta como falha: o seletor continua com a anterior (ou a fixa).
fn nonempty(count: usize) -> Result<usize, String> {
    if count == 0 {
        Err("O CLI não listou nenhum modelo".into())
    } else {
        Ok(count)
    }
}
