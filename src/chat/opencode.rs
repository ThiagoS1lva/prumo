//! Entrada do OpenCode para o cliente ACP. O seletor de chat só entra na etapa 4.
use super::acp::{AcpBackend, Profile};
use super::backend::SessionConfig;
use crate::sources::opencode_bin;
use anyhow::Context;
use std::path::Path;

fn profile(binary: Option<&Path>) -> anyhow::Result<Profile> {
    let binary = opencode_bin::find(binary).context("Executável do OpenCode não encontrado")?;
    Ok(Profile::Opencode { binary })
}

#[allow(dead_code)] // Integração com ChatSession na etapa 4.
pub fn backend(binary: Option<&Path>, cfg: &SessionConfig) -> anyhow::Result<AcpBackend> {
    Ok(AcpBackend::with_profile(
        cfg.session_id.clone(),
        cfg.cwd.clone(),
        cfg.is_new,
        cfg.model.clone(),
        cfg.effort.clone(),
        cfg.mode.clone(),
        profile(binary)?,
    ))
}

#[allow(dead_code)] // Fallback da descoberta de sessões na etapa 3.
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
    }
}
