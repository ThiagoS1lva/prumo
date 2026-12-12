//! Rodadas da sincronização: a operação pedida pela página e a passada do observador. Bloqueiam:
//! chamar fora da thread da UI.

use std::path::{Path, PathBuf};

use super::{SyncOp, SyncView};
use crate::sources::mcp_apply::{self, Signature, SyncReport, SystemProviders, Watched};
use crate::sources::mcp_sync::SyncState;

/// Roda uma operação e grava o histórico. Bloqueia.
pub fn run_sync(
    op: &SyncOp,
    codex_binary: Option<PathBuf>,
    opencode_binary: Option<PathBuf>,
) -> SyncView {
    let Some(mut providers) =
        SystemProviders::discover(codex_binary.as_deref(), opencode_binary.as_deref())
    else {
        return SyncView {
            error: Some("Pasta do usuário não encontrada".into()),
            ..Default::default()
        };
    };
    let _ = std::fs::create_dir_all(&providers.cwd);
    let _guard = mcp_apply::write_lock();
    let path = mcp_apply::sync_dir().join("sync.json");
    let mut state = mcp_apply::load_state(&path);
    let before = state.clone();
    let report = match op {
        SyncOp::Refresh => mcp_apply::refresh(&mut providers, &mut state),
        SyncOp::Approve => mcp_apply::approve(&mut providers, &mut state),
        SyncOp::Now => mcp_apply::run_automatic(&mut providers, &mut state),
        SyncOp::AddOne(name, to) => mcp_apply::add_one(&mut providers, &mut state, name, *to),
        SyncOp::Decide(decision) => mcp_apply::decide(&mut providers, &mut state, decision),
    };
    let error = save_if_changed(&path, &state, &before);
    view_of(&mut providers, &state, report, error)
}

/// Uma passada do observador. `None`: nada mudou. `Some(None)`: mudou, mas nada foi aprovado.
/// Bloqueia.
pub fn run_watched(
    codex_binary: Option<&Path>,
    opencode_binary: Option<&Path>,
    last: &mut Option<Signature>,
) -> Option<Option<SyncView>> {
    let mut providers = SystemProviders::discover(codex_binary, opencode_binary)?;
    let _ = std::fs::create_dir_all(&providers.cwd);
    let _guard = mcp_apply::write_lock();
    let path = mcp_apply::sync_dir().join("sync.json");
    let mut state = mcp_apply::load_state(&path);
    let before = state.clone();
    match mcp_apply::watched(&mut providers, &mut state, last) {
        Watched::Unchanged => None,
        Watched::Changed => Some(None),
        Watched::Synced(report) => {
            let error = save_if_changed(&path, &state, &before);
            Some(Some(view_of(&mut providers, &state, report, error)))
        }
    }
}

fn save_if_changed(path: &Path, state: &SyncState, before: &SyncState) -> Option<String> {
    (state != before)
        .then(|| mcp_apply::save_state(path, state).err())
        .flatten()
        .map(|e| format!("Não foi possível gravar o histórico: {e}"))
}

fn view_of(
    providers: &mut impl mcp_apply::Providers,
    state: &SyncState,
    report: SyncReport,
    error: Option<String>,
) -> SyncView {
    let read = providers.read(state);
    SyncView {
        approved: state.approved,
        auto_off: state.auto_off,
        ignored: state.ignored.iter().cloned().collect(),
        waiting: state.waiting(&read),
        read,
        report,
        error,
    }
}
