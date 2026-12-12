//! Particularidades de cada servidor ACP. O transporte não conhece contas nem flags.
use std::path::PathBuf;
use std::process::Command;

use super::{DEFAULT_AGY_EFFORTS, DEFAULT_AGY_MODELS};
use crate::chat::acp_protocol;
use crate::model::Provider;
use crate::sources::{agy_accounts, agy_sessions, probe};
use serde_json::{Value, json};

pub(in crate::chat) enum Profile {
    Antigravity {
        account: Option<String>,
        databases: Vec<PathBuf>,
    },
    Opencode {
        binary: PathBuf,
    },
}

impl Profile {
    pub(super) fn agy(account: Option<String>) -> Self {
        let databases = agy_sessions::db_paths_for_account(account.as_deref());
        Self::Antigravity { account, databases }
    }

    pub(super) fn provider(&self) -> Provider {
        match self {
            Self::Antigravity { .. } => Provider::Antigravity,
            Self::Opencode { .. } => Provider::Opencode,
        }
    }

    pub(super) fn databases(&self) -> Option<&[PathBuf]> {
        match self {
            Self::Antigravity { databases, .. } => Some(databases),
            Self::Opencode { .. } => None,
        }
    }

    pub(super) fn models(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Antigravity { .. } => &DEFAULT_AGY_MODELS,
            Self::Opencode { .. } => &[],
        }
    }

    pub(super) fn efforts(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Antigravity { .. } => &DEFAULT_AGY_EFFORTS,
            Self::Opencode { .. } => &[],
        }
    }

    pub(super) fn effort_id(&self) -> &'static str {
        match self {
            Self::Antigravity { .. } => "thought_level",
            Self::Opencode { .. } => "effort",
        }
    }

    pub(super) fn skip(&self, mode: &str) -> bool {
        matches!(self, Self::Antigravity { .. }) && mode == "bypassPermissions"
    }

    pub(super) fn wire_mode<'a>(&self, mode: &'a str) -> Option<&'a str> {
        match self {
            Self::Antigravity { .. } => Some(acp_protocol::to_acp_mode(mode)),
            Self::Opencode { .. }
                if matches!(mode, "" | "default" | "acceptEdits" | "bypassPermissions") =>
            {
                None
            }
            Self::Opencode { .. } => Some(mode),
        }
    }

    pub(super) fn local_mode(&self, mode: &str) -> String {
        match self {
            Self::Antigravity { .. } => acp_protocol::from_acp_mode(mode).into(),
            Self::Opencode { .. } => mode.into(),
        }
    }

    pub(super) fn command(&self, mode: &str) -> Command {
        match self {
            Self::Antigravity { account, .. } => {
                let mut cmd = Command::new(probe::resolve_binary("agy"));
                cmd.args(agy_accounts::acp_args(account.as_deref(), self.skip(mode)));
                agy_accounts::configure_acp_env(&mut cmd, account.as_deref());
                cmd
            }
            Self::Opencode { binary } => {
                let mut cmd = Command::new(binary);
                cmd.arg("acp");
                cmd
            }
        }
    }

    pub(super) fn initialize(&self) -> Value {
        let mut params = acp_protocol::initialize_params();
        if matches!(self, Self::Opencode { .. }) {
            let caps = &mut params["clientCapabilities"];
            caps["auth"] = json!({"terminal":true});
            caps["elicitation"] = json!({"form":{}});
            caps["session"] = json!({"compaction":{}});
            caps["_meta"] = json!({"terminal-auth":true});
        }
        params
    }
}
