//! Tipos de domínio compartilhados entre as fontes de dados e a UI.

use std::path::PathBuf;

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Antigravity,
    Codex,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Antigravity, Self::Codex];

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.slug() == slug)
    }
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Antigravity => "Antigravity",
            Provider::Codex => "Codex",
        }
    }

    /// Executável oficial do provider, usado para sondar a cota e para "Continuar no terminal".
    pub fn binary(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Antigravity => "agy",
            Provider::Codex => "codex",
        }
    }

    /// Identificador estável usado nas chaves guardadas no `config.toml`.
    pub fn slug(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Antigravity => "antigravity",
            Provider::Codex => "codex",
        }
    }

    /// Comando mostrado ao retomar a conversa num terminal.
    pub fn resume_command(self, id: &str) -> String {
        match self {
            Provider::Codex => format!("codex resume {id}"),
            _ => format!("{} --resume {id}", self.binary()),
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

/// Aplica o rate limit que o chat recebe ao vivo (utilização de 0 a 1 e reset em segundos Unix)
/// nas janelas "Sessão" e "Semanal" do Claude. As semanais por modelo ficam como estão.
pub fn apply_rate_limit(
    usage: &mut ProviderUsage,
    five_hour: Option<(f64, i64)>,
    seven_day: Option<(f64, i64)>,
) {
    for window in usage.groups.iter_mut().flat_map(|g| g.windows.iter_mut()) {
        let source = match window.kind {
            WindowKind::Session => five_hour,
            WindowKind::Weekly if window.label == "Semanal" => seven_day,
            WindowKind::Weekly => None,
        };
        if let Some((utilization, resets)) = source {
            window.used_percent = (utilization * 100.0).clamp(0.0, 100.0);
            window.resets_at = DateTime::from_timestamp(resets, 0);
            window.not_started = false;
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_atualiza_sessao_e_semanal() {
        let window = |label: &str, kind| UsageWindow {
            label: label.into(),
            kind,
            used_percent: 10.0,
            resets_at: None,
            not_started: true,
        };
        let mut usage = ProviderUsage {
            groups: vec![UsageGroup {
                name: None,
                windows: vec![
                    window("Sessão", WindowKind::Session),
                    window("Semanal", WindowKind::Weekly),
                    window("Semanal · Opus", WindowKind::Weekly),
                ],
            }],
            details: None,
        };
        apply_rate_limit(
            &mut usage,
            Some((0.75, 1_796_184_600)),
            Some((0.4, 1_796_403_600)),
        );
        let w = &usage.groups[0].windows;
        assert_eq!(w[0].used_percent, 75.0);
        assert_eq!(w[0].resets_at.unwrap().timestamp(), 1_796_184_600);
        assert!(!w[0].not_started);
        assert_eq!(w[1].used_percent, 40.0);
        assert_eq!(w[2].used_percent, 10.0);
    }
}
