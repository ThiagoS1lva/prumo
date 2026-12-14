//! OpenCode na página de MCPs: status do serviço local, ligar e desligar pelo JSONC, login
//! OAuth no modal (`opencode mcp auth`) e saída da conta (`opencode mcp logout`). O Prumo
//! nunca lê o token.

use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui;

use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::mcp::opencode::{Edit, OpencodeMcp};
use crate::sources::mcp::{McpScope, McpServer, McpStatus};
use crate::sources::{SourceError, mcp_apply};

use super::save::Binaries;
use super::state::{McpTaskResult, McpUiState};

/// O OpenCode só tem Global e Projeto; o "Local" do Claude, que não vai para o repositório,
/// vira Global.
pub(super) fn scope_for(scope: McpScope) -> McpScope {
    if scope == McpScope::Project {
        McpScope::Project
    } else {
        McpScope::User
    }
}

/// Rótulo do escopo: no OpenCode o de projeto é o `opencode.jsonc` da pasta, não o `.mcp.json`.
pub(super) fn scope_label(provider: Provider, scope: McpScope, lang: Language) -> &'static str {
    if provider == Provider::Opencode && scope == McpScope::Project {
        lang.t("Projeto", "Project")
    } else {
        scope.label_for(lang)
    }
}

pub(super) fn tool(
    binary: Option<&Path>,
    cwd: &Path,
    lang: Language,
) -> Result<OpencodeMcp, SourceError> {
    let binary = binary
        .ok_or_else(|| SourceError::new(lang.t("OpenCode não encontrado", "OpenCode not found")))?;
    Ok(OpencodeMcp::new(binary.to_path_buf(), cwd, lang))
}

/// Edita o JSONC e pede ao serviço que releia. Um reload que falha não desfaz a edição: a
/// próxima sessão já lê o arquivo novo.
pub(super) fn edit(
    bins: &Binaries,
    server: &McpServer,
    edit: &Edit,
    cwd: &Path,
    lang: Language,
) -> Result<(), SourceError> {
    let oc = tool(bins.opencode.as_deref(), cwd, lang)?;
    oc.edit(server, edit)?;
    let _ = oc.reload();
    Ok(())
}

/// A primeira consulta de um diretório volta vazia enquanto o serviço sobe os MCPs.
fn live_status(oc: &OpencodeMcp) -> Vec<(String, McpStatus)> {
    for _ in 0..2 {
        if let Some(list) = oc.live_status().filter(|l| !l.is_empty()) {
            return list;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    oc.live_status().unwrap_or_default()
}

impl McpUiState {
    /// Lê o status dos servidores do OpenCode ativos, sem travar a lista.
    pub(super) fn spawn_opencode_status(&mut self, ctx: &egui::Context) {
        let wanted = self
            .servers
            .iter()
            .any(|s| s.provider == Provider::Opencode && s.enabled);
        let Some(binary) = self.opencode_binary.clone().filter(|_| wanted) else {
            self.opencode_status.clear();
            return;
        };
        // Nos testes, nunca rodar o executável da máquina.
        if cfg!(test) {
            return;
        }
        let cwd = self
            .loaded_for_cwd
            .clone()
            .unwrap_or_else(crate::config::probe_dir);
        let lang = self.language;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("mcp-opencode-status".into())
            .spawn(move || {
                let oc = OpencodeMcp::new(binary, &cwd, lang);
                let _ = tx.send(McpTaskResult::OpencodeStatus(live_status(&oc)));
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_opencode_toggle(
        &mut self,
        server: McpServer,
        enabled: bool,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        let lang = self.language;
        self.busy = Some(i18n::opencode_toggling(lang, &server.name, enabled));
        self.feedback = None;
        let bins = self.binaries();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-opencode-toggle".into())
            .spawn(move || {
                let _guard = mcp_apply::write_lock();
                let res = edit(&bins, &server, &Edit::SetEnabled(enabled), &cwd, lang);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: i18n::opencode_toggled(lang, &server.name, enabled),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    /// Roda o `opencode mcp logout <nome>` sem console; o status é relido depois.
    pub fn spawn_opencode_logout(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        let lang = self.language;
        let bins = self.binaries();
        self.busy = Some(i18n::disconnecting(lang, &name));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-opencode-logout".into())
            .spawn(move || {
                let res =
                    tool(bins.opencode.as_deref(), &cwd, lang).and_then(|oc| oc.logout(&name));
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: i18n::credentials_removed(lang, &name),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    /// Abre o `opencode mcp auth <nome>` no modal e confere a conexão.
    pub fn spawn_opencode_auth(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        let lang = self.language;
        let Some(binary) = self.opencode_binary.clone() else {
            return;
        };
        self.busy = Some(i18n::waiting_claude_auth(lang, &name));
        self.feedback = None;
        let tx = self.tx.clone();
        let refresh_cwd = Some(cwd.clone());
        let ok_message = i18n::claude_auth_done(lang, &name);
        crate::app::cli_login::request(
            ctx,
            name.clone(),
            false,
            false,
            lang,
            move || {
                if name.starts_with('-') || name.is_empty() {
                    return Err(SourceError::new(crate::i18n::login::unavailable(lang)));
                }
                let mut cmd = std::process::Command::new(&binary);
                cmd.current_dir(&cwd).args(["mcp", "auth", &name]);
                Ok((
                    cmd,
                    Box::new(move || {
                        let oc = OpencodeMcp::new(binary, &cwd, lang);
                        live_status(&oc)
                            .iter()
                            .any(|(n, s)| n == &name && *s == McpStatus::Connected)
                            .then_some(())
                            .ok_or_else(|| {
                                SourceError::new(crate::i18n::login::not_connected(lang))
                            })
                    }),
                ))
            },
            move |result| {
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                });
            },
        );
    }
}
