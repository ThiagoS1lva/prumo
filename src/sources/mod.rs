//! Fontes de dados: sessões e cotas lidas do disco ou dos binários oficiais.
//!
//! Regra do repo: nada aqui lê ou usa tokens OAuth. Veja `CLAUDE.md`.

pub mod account;
pub mod agy_accounts;
mod agy_cost;
pub mod agy_images;
pub mod agy_sessions;
pub mod agy_tokens;
pub mod agy_transcript;
pub mod agy_usage;
pub mod claude_cost;
pub mod claude_get_usage;
pub mod claude_sessions;
pub mod claude_transcript;
pub mod claude_usage;
pub mod cli_models;
#[allow(dead_code)] // Consumido pelo cliente RPC e pelo worker nas etapas seguintes.
pub mod codex_bin;
pub mod codex_cost;
#[allow(dead_code)] // Integrado ao backend de chat na etapa 6.
pub mod codex_rpc;
pub mod codex_sessions;
pub mod codex_tokens;
pub mod codex_transcript;
pub mod codex_usage;
pub mod commands;
pub mod files;
pub mod git;
pub mod github;
#[cfg(windows)]
pub mod hidden_desktop;
pub mod jsonc;
pub mod login_args;
pub mod mcp;
pub mod mcp_apply;
pub mod mcp_probe;
pub mod mcp_sync;
pub mod opencode_api;
pub mod opencode_bin;
pub mod opencode_sessions;
pub mod opencode_transcript;
pub mod opencode_usage;
pub mod probe;
mod protobuf;
pub mod skills;
pub mod skills_apply;
pub mod skills_sync;

use std::fmt;

/// Erro de uma fonte, já com a mensagem para o usuário em PT-BR.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceError {
    pub message: String,
    /// Saída bruta, mostrada no tooltip para ajudar a diagnosticar.
    pub raw: Option<String>,
    /// Falta login no provider: a UI oferece o botão de entrar.
    pub needs_login: bool,
}

impl SourceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            raw: None,
            needs_login: false,
        }
    }

    pub fn with_raw(message: impl Into<String>, raw: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            raw: Some(raw.into()),
            needs_login: false,
        }
    }

    /// Se a mensagem ou a saída bruta indicam falta de login, troca a mensagem por uma que diga
    /// isso e marca `needs_login` (a saída original continua no tooltip).
    pub fn check_login(mut self, provider: crate::model::Provider) -> Self {
        let hit = account::looks_like_auth_error(&self.message)
            || self
                .raw
                .as_deref()
                .is_some_and(account::looks_like_auth_error);
        if hit {
            if self.raw.is_none() {
                self.raw = Some(std::mem::take(&mut self.message));
            }
            self.message = format!(
                "Sem login no {}: a sessão expirou ou a conta foi desconectada",
                provider.label()
            );
            self.needs_login = true;
        }
        self
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SourceError {}

/// Diagnóstico com os dados reais da máquina: `cargo test dados_reais -- --ignored --nocapture`.
/// Roda os binários oficiais (`claude`/`agy -p /usage`, 0 tokens) e lê as sessões locais.
#[cfg(test)]
mod dados_reais {
    use super::*;

    #[test]
    #[ignore]
    fn dados_reais() {
        let dir = claude_sessions::claude_dir().unwrap().join("projects");
        let inicio = std::time::Instant::now();
        let scan = claude_sessions::ClaudeSessionCache::default().scan(&dir);
        let claude = scan.threads;
        println!(
            "claude: {} sessões, {} respostas com gasto, em {:?}",
            claude.len(),
            scan.costs.len(),
            inicio.elapsed()
        );
        let agora = chrono::Utc::now();
        for (rotulo, horas) in [("5h", 5), ("7d", 24 * 7), ("30d", 24 * 30)] {
            let desde = agora - chrono::Duration::hours(horas);
            println!(
                "  gasto equivalente em API nas últimas {rotulo}: US$ {:.2}",
                crate::model::cost_since(&scan.costs, desde)
            );
        }
        let agy = agy_sessions::read_all(&agy_sessions::db_paths()).unwrap();
        println!("antigravity: {} conversas", agy.len());
        let mut todas: Vec<_> = claude.iter().chain(agy.iter()).collect();
        todas.sort_by_key(|t| std::cmp::Reverse(t.last_activity));
        for t in todas.iter().take(8) {
            println!(
                "  {:?} {} | {} | {}",
                t.provider,
                t.last_activity,
                t.cwd.display(),
                t.title
            );
        }
        let inicio = std::time::Instant::now();
        let codex =
            codex_tokens::CodexTokenCache::default().scan(&codex_tokens::codex_dir().unwrap());
        let tokens: u64 = codex.iter().map(|e| e.tokens.total()).sum();
        println!(
            "codex: {} turnos com tokens ({tokens} no total), em {:?}",
            codex.len(),
            inicio.elapsed()
        );
        let sonda = crate::config::probe_dir();
        println!("claude get_usage: {:#?}", claude_get_usage::fetch(&sonda));
        println!(
            "claude /usage (texto): {:#?}",
            claude_usage::fetch_text(&sonda)
        );
        println!("agy /usage: {:#?}", agy_usage::fetch(&sonda));
    }
}
