//! Grupo "CLI" no fim da página de cada provider: a versão instalada e o botão "Atualizar CLI",
//! que roda o comando oficial de atualização (`claude update`, `agy update`, `codex update`,
//! `opencode upgrade`) no modal de terminal dos logins (`cli_login::request_update`). O usuário
//! vê a saída e pode responder ao CLI se ele perguntar algo.
//!
//! A versão é lida com `--version` antes e depois, para dizer se mudou. Depois de atualizar, os
//! modelos são relidos (`PrumoApp::refresh_models`): versão nova costuma trazer modelo novo.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::Ui;

use super::{group, row};
use crate::app::PrumoApp;
use crate::i18n::{self, Language};
use crate::model::Provider;
use crate::sources::{SourceError, codex_bin, probe};
use crate::ui::style;

#[derive(Debug, Clone, Default)]
struct State {
    busy: bool,
    /// Resultado da última atualização e se foi erro.
    message: Option<(String, bool)>,
    /// A atualização terminou: falta reler os modelos (feito no próximo desenho da página).
    reload_models: bool,
}

const IDLE: State = State {
    busy: false,
    message: None,
    reload_models: false,
};
static STATE: Mutex<[State; 4]> = Mutex::new([IDLE; 4]);

fn index(provider: Provider) -> usize {
    Provider::ALL
        .iter()
        .position(|p| *p == provider)
        .unwrap_or(0)
}

fn with_state<T>(provider: Provider, f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE
        .lock()
        .ok()
        .map(|mut all| f(&mut all[index(provider)]))
}

/// O comando de atualização de cada CLI (conferido no `--help` de cada um em 12/2026).
pub(super) fn update_args(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Opencode => &["upgrade"],
        Provider::Claude | Provider::Antigravity | Provider::Codex => &["update"],
    }
}

/// O primeiro trecho com cara de versão da saída do `--version` (`2.1.353 (Claude Code)`,
/// `codex-cli 0.178.0`, `1.5.32`).
pub(super) fn parse_version(out: &str) -> Option<String> {
    out.split_whitespace()
        .map(|w| w.trim_start_matches('v'))
        .find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_string)
}

fn read_version(binary: &Path, cwd: &Path) -> Option<String> {
    let out = probe::run_with(
        &binary.to_string_lossy(),
        &["--version"],
        cwd,
        &[],
        Duration::from_secs(30),
        probe::OnTimeout::KillTree,
    )
    .ok()?;
    parse_version(&out.stdout).or_else(|| parse_version(&out.stderr))
}

pub(super) fn result_message(lang: Language, before: Option<&str>, after: Option<&str>) -> String {
    match (before, after, lang) {
        (Some(b), Some(a), Language::PtBr) if b == a => {
            format!("Já estava na versão mais recente ({a}).")
        }
        (Some(b), Some(a), Language::En) if b == a => {
            format!("Already on the latest version ({a}).")
        }
        (Some(b), Some(a), Language::PtBr) => format!("Atualizado de {b} para {a}."),
        (Some(b), Some(a), Language::En) => format!("Updated from {b} to {a}."),
        (_, Some(a), Language::PtBr) => format!("Versão instalada: {a}."),
        (_, Some(a), Language::En) => format!("Installed version: {a}."),
        (_, None, _) => i18n::login::unavailable(lang).to_string(),
    }
}

impl PrumoApp {
    fn cli_binary(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Claude => Some(probe::resolve_binary("claude")),
            Provider::Antigravity => Some(probe::resolve_binary("agy")),
            Provider::Codex => codex_bin::find(self.config.codex_binary.as_deref()),
            Provider::Opencode => self.opencode_executable.clone(),
        }
    }

    /// O grupo "CLI" no fim da página do provider.
    pub(super) fn cli_update_group(&mut self, ui: &mut Ui, provider: Provider) {
        let lang = self.config.language;
        let state = with_state(provider, |s| {
            let current = s.clone();
            s.reload_models = false;
            current
        })
        .unwrap_or_default();
        if state.reload_models {
            self.refresh_models(provider);
        }
        let binary = self.cli_binary(provider);
        let command = format!(
            "{} {}",
            binary
                .as_deref()
                .and_then(Path::file_stem)
                .map_or_else(|| provider.slug().into(), |s| s.to_string_lossy()),
            update_args(provider).join(" ")
        );
        let desc = match &state.message {
            Some((message, _)) => message.clone(),
            None => i18n::settings::cli_update_desc(lang, &command),
        };
        let mut clicked = false;
        group(ui, Some("CLI"), |ui| {
            row(ui, i18n::settings::cli_update(lang), Some(&desc), |ui| {
                clicked = ui
                    .add_enabled_ui(!state.busy && binary.is_some(), |ui| {
                        style::secondary_button(ui, i18n::settings::cli_update(lang))
                    })
                    .inner
                    .clicked();
            });
        });
        if let (true, Some(binary)) = (clicked, binary) {
            self.start_cli_update(ui, provider, binary);
        }
    }

    fn start_cli_update(&mut self, ui: &Ui, provider: Provider, binary: PathBuf) {
        let lang = self.config.language;
        with_state(provider, |s| {
            s.busy = true;
            s.message = None;
        });
        let versions: Arc<Mutex<(Option<String>, Option<String>)>> = Arc::default();
        let (prepared, checked) = (versions.clone(), versions.clone());
        crate::app::cli_login::request_update(
            ui.ctx(),
            provider.label(),
            lang,
            move || {
                let cwd = std::env::temp_dir();
                let before = read_version(&binary, &cwd);
                if let Ok(mut v) = prepared.lock() {
                    v.0 = before;
                }
                let mut cmd = std::process::Command::new(&binary);
                cmd.current_dir(&cwd).args(update_args(provider));
                if provider == Provider::Antigravity {
                    // Sem o atualizador em segundo plano: o próprio comando atualiza.
                    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
                }
                Ok((
                    cmd,
                    Box::new(move || {
                        let after = read_version(&binary, &cwd);
                        let found = after.is_some();
                        if let Ok(mut v) = checked.lock() {
                            v.1 = after;
                        }
                        found
                            .then_some(())
                            .ok_or_else(|| SourceError::new(i18n::login::unavailable(lang)))
                    }),
                ))
            },
            move |result| {
                let (before, after) = versions.lock().map(|v| v.clone()).unwrap_or_default();
                with_state(provider, |s| {
                    s.busy = false;
                    s.message = Some(match result {
                        Ok(()) => (
                            result_message(lang, before.as_deref(), after.as_deref()),
                            false,
                        ),
                        Err(error) => (error.message, true),
                    });
                    s.reload_models = true;
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versao_sai_da_saida_de_cada_cli() {
        assert_eq!(
            parse_version("2.1.353 (Claude Code)").as_deref(),
            Some("2.1.353")
        );
        assert_eq!(
            parse_version("codex-cli 0.178.0").as_deref(),
            Some("0.178.0")
        );
        assert_eq!(parse_version("1.5.32\n").as_deref(), Some("1.5.32"));
        assert_eq!(parse_version("opencode v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(parse_version("sem versão"), None);
    }

    #[test]
    fn mensagem_diz_se_a_versao_mudou() {
        let mesma = result_message(Language::PtBr, Some("1.0"), Some("1.0"));
        assert!(mesma.starts_with("Já estava"), "{mesma}");
        let nova = result_message(Language::En, Some("1.0"), Some("1.1"));
        assert_eq!(nova, "Updated from 1.0 to 1.1.");
    }

    #[test]
    fn opencode_usa_upgrade_e_os_outros_update() {
        assert_eq!(update_args(Provider::Opencode), ["upgrade"]);
        assert_eq!(update_args(Provider::Codex), ["update"]);
    }
}
