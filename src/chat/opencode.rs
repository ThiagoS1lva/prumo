//! Entrada do OpenCode para o cliente ACP.
use super::acp::{AcpBackend, Profile};
use super::backend::SessionConfig;
use crate::i18n::chat as chat_i18n;
use crate::sources::claude_transcript::Item;
use crate::sources::opencode_bin;
use anyhow::Context;
use std::path::Path;

#[derive(Default)]
pub struct LiveStats {
    pub cost_usd: Option<f64>,
    pub tokens: Option<(u64, u64, u64)>,
    pub retry: Option<(u64, String)>,
    pub active_effort: Option<String>,
}

fn profile(binary: Option<&Path>) -> anyhow::Result<Profile> {
    let binary = opencode_bin::find(binary).context("Executável do OpenCode não encontrado")?;
    Ok(Profile::Opencode { binary })
}

pub fn session(
    binary: &Path,
    config: &crate::config::Config,
    id: &str,
    cwd: std::path::PathBuf,
    is_new: bool,
    history: Vec<Item>,
) -> super::session::ChatSession {
    let cfg = SessionConfig {
        cwd,
        session_id: id.into(),
        is_new,
        model: config.opencode_model.clone().filter(|_| is_new),
        effort: config.opencode_effort.clone().filter(|_| is_new),
        mode: config
            .opencode_agent
            .clone()
            .filter(|_| is_new)
            .unwrap_or_default(),
        mcp_disabled: vec![],
        mcp_enabled: vec![],
        agy_account: None,
        skill: None,
        private_mcp: vec![],
    };
    // Histórico lido por inteiro do banco local: retoma sem replay, bem mais rápido em
    // conversas longas. Com trecho ilegível, o replay do `session/load` reconstrói tudo.
    let complete = !history.is_empty()
        && !history.iter().any(|item| {
            matches!(item, Item::Notice { text, .. }
                if text == chat_i18n::opencode_invalid(config.language))
        });
    let backend = backend(binary, &cfg);
    let mut backend = if complete {
        backend.resume_with_history(history)
    } else {
        backend.with_history(history)
    };
    backend.language = config.language;
    super::session::ChatSession::new(
        cfg.session_id,
        cfg.cwd,
        is_new,
        Box::new(backend),
        cfg.model,
        cfg.effort,
        cfg.mode,
    )
}

pub(super) fn backend(binary: &Path, cfg: &SessionConfig) -> AcpBackend {
    AcpBackend::with_profile(
        cfg.session_id.clone(),
        cfg.cwd.clone(),
        cfg.is_new,
        cfg.model.clone(),
        cfg.effort.clone(),
        cfg.mode.clone(),
        Profile::Opencode {
            binary: binary.to_owned(),
        },
    )
}

/// Bifurca a conversa (`session/fork`) e devolve o id da cópia.
pub fn fork(binary: &Path, cwd: &Path, id: &str) -> anyhow::Result<String> {
    Profile::Opencode {
        binary: binary.to_owned(),
    }
    .fork(cwd, id)
}

/// Apaga as conversas no OpenCode (`session/delete`), sem volta.
pub fn delete(binary: &Path, cwd: &Path, ids: &[String]) -> anyhow::Result<()> {
    Profile::Opencode {
        binary: binary.to_owned(),
    }
    .delete(cwd, ids)
}

pub fn list_all(binary: Option<&Path>) -> anyhow::Result<Vec<serde_json::Value>> {
    profile(binary)?.list_all()
}

#[cfg(test)]
pub fn list_sessions(
    binary: Option<&Path>,
    cwd: &Path,
    cursor: Option<&str>,
) -> anyhow::Result<serde_json::Value> {
    profile(binary)?.list_sessions(cwd, cursor)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "consulta apenas initialize e session/list no CLI local"]
    fn dados_reais_opencode() {
        let cwd = std::env::current_dir().unwrap();
        let page = super::list_sessions(None, &cwd, None).unwrap();
        assert!(page["sessions"].is_array());
        let rows = super::list_all(None).unwrap();
        let path = crate::sources::opencode_sessions::db_path().unwrap();
        let indexed = crate::sources::opencode_sessions::from_acp(&path, rows).unwrap();
        let local = crate::sources::opencode_sessions::read_db(&path).unwrap();
        assert!(
            indexed
                .iter()
                .all(|session| local.iter().any(|item| item.id == session.id))
        );
        println!("{} sessões no índice de reserva ACP", indexed.len());
    }
}
