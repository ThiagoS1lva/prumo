//! Tipos de domínio compartilhados entre as fontes de dados e a UI.

use std::path::PathBuf;

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Claude,
    Antigravity,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Antigravity => "Antigravity",
        }
    }

    /// Executável oficial do provider, usado para sondar a cota e para "Continuar no terminal".
    pub fn binary(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Antigravity => "agy",
        }
    }

    /// Identificador estável usado nas chaves guardadas no `config.toml`.
    pub fn slug(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Antigravity => "antigravity",
        }
    }
}

/// Uma conversa (sessão do Claude ou conversa do Antigravity) lida do disco.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub provider: Provider,
    pub id: String,
    pub title: String,
    /// Pasta de trabalho onde a conversa rodou.
    pub cwd: PathBuf,
    pub created_at: Option<DateTime<Utc>>,
    pub last_activity: DateTime<Utc>,
    pub model: Option<String>,
    /// Gasto estimado em US$ (só Claude, vindo do registro `cost-state`).
    pub cost_usd: Option<f64>,
}

/// Gasto estimado de uma resposta do Claude, no instante em que ela aconteceu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CostEvent {
    pub at: DateTime<Utc>,
    pub usd: f64,
}

/// Soma o gasto a partir de `since`.
pub fn cost_since(events: &[CostEvent], since: DateTime<Utc>) -> f64 {
    events.iter().filter(|e| e.at >= since).map(|e| e.usd).sum()
}

impl Thread {
    /// Chave estável ("claude:<id>"), usada para fixar e arquivar.
    pub fn key(&self) -> String {
        format!("{}:{}", self.provider.slug(), self.id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    /// Janela de 5 horas.
    Session,
    /// Janela de 7 dias.
    Weekly,
}

impl WindowKind {
    pub fn duration(self) -> chrono::Duration {
        match self {
            WindowKind::Session => chrono::Duration::hours(5),
            WindowKind::Weekly => chrono::Duration::days(7),
        }
    }
}

/// Uma janela de cota (ex.: "Semanal", 68% usado, reseta em 04/12 14:00).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindow {
    pub label: String,
    pub kind: WindowKind,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
    /// A janela ainda não começou a contar (o `agy` devolve reset em 1970).
    pub not_started: bool,
}

/// Um grupo de janelas que compartilham cota (ex.: "Gemini" no Antigravity).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageGroup {
    /// `None` quando o provider tem um grupo só (Claude).
    pub name: Option<String>,
    pub windows: Vec<UsageWindow>,
}

/// Resultado de uma sondagem de cota bem-sucedida.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderUsage {
    pub groups: Vec<UsageGroup>,
    /// Texto extra para o tooltip (no Claude, "o que está consumindo seu uso").
    pub details: Option<String>,
}
