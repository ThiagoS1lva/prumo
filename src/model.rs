//! Tipos de domínio compartilhados entre as fontes de dados e a UI.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Antigravity,
    Codex,
    Opencode,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Antigravity, Self::Codex, Self::Opencode];

    /// Integrações com suporte a cotas, catálogo e edição de MCPs.
    pub const ENABLED: [Self; 3] = [Self::Claude, Self::Antigravity, Self::Codex];
    pub fn chat_providers(opencode: bool) -> &'static [Self] {
        if opencode { &Self::ALL } else { &Self::ENABLED }
    }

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
            Provider::Opencode => "OpenCode",
        }
    }

    /// Identificador estável usado nas chaves guardadas no `config.toml`.
    pub fn slug(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Antigravity => "antigravity",
            Provider::Codex => "codex",
            Provider::Opencode => "opencode",
        }
    }
}

/// Uma conversa (sessão do Claude ou conversa do Antigravity) lida do disco.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub provider: Provider,
    /// Conta isolada do Antigravity (`None` = conta padrão ou outro provider).
    pub account_id: Option<String>,
    pub id: String,
    pub title: String,
    /// Pasta de trabalho onde a conversa rodou.
    pub cwd: PathBuf,
    pub created_at: Option<DateTime<Utc>>,
    pub last_activity: DateTime<Utc>,
    pub model: Option<String>,
    /// Gasto estimado em US$ (só Claude, vindo do registro `cost-state`).
    pub cost_usd: Option<f64>,
    /// Última pasta em que o agente trabalhou, quando não é a `cwd` (só Claude). Serve para
    /// escolher o grupo na sidebar; retomar a conversa usa sempre a `cwd`.
    pub work_dir: Option<PathBuf>,
}

/// Tokens de uma resposta, separados pelo tipo de cobrança.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }
}

/// Uso de uma resposta de um agente, no instante em que ela aconteceu. Alimenta o pace das cotas
/// (`usd`) e o visualizador de uso de tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageEvent {
    pub at: DateTime<Utc>,
    pub provider: Provider,
    /// Gasto equivalente em API; `None` quando o modelo não tem preço conhecido.
    pub usd: Option<f64>,
    pub tokens: Tokens,
    pub model: Arc<str>,
    /// Conversa de origem (a sessão-mãe, no caso de subagentes).
    pub session: Arc<str>,
    /// Pasta de trabalho (`cwd`); vazia quando o arquivo não a registra.
    pub project: Arc<str>,
}

/// Soma o gasto a partir de `since`.
pub fn cost_since(events: &[UsageEvent], since: DateTime<Utc>) -> f64 {
    events
        .iter()
        .filter(|e| e.at >= since)
        .filter_map(|e| e.usd)
        .sum()
}

impl Thread {
    /// Chave estável ("claude:<id>"), usada para fixar e arquivar.
    pub fn key(&self) -> String {
        format!("{}:{}", self.provider.slug(), self.id)
    }
}

/// Dá às conversas sem título (as fontes deixam o título vazio) o rótulo no idioma da
/// interface; ao trocar o idioma, troca também o rótulo do idioma anterior.
pub fn localize_untitled(threads: &mut [Thread], lang: crate::i18n::Language) {
    use crate::i18n::{Language, common::untitled};
    let labels = [untitled(Language::PtBr), untitled(Language::En)];
    for thread in threads {
        if thread.title.is_empty() || labels.contains(&thread.title.as_str()) {
            thread.title = untitled(lang).into();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    /// Janela de 5 horas.
    Session,
    /// Janela de 7 dias.
    Weekly,
    /// Janela mensal (OpenCode). Fica só no painel de Cotas, nunca na sidebar.
    Monthly,
}

impl WindowKind {
    /// Duração fixa da janela. `None` no mês, que varia de tamanho: sem o início conhecido,
    /// não há ritmo nem projeção.
    pub fn duration(self) -> Option<chrono::Duration> {
        match self {
            WindowKind::Session => Some(chrono::Duration::hours(5)),
            WindowKind::Weekly => Some(chrono::Duration::days(7)),
            WindowKind::Monthly => None,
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
            WindowKind::Weekly | WindowKind::Monthly => None,
        };
        if let Some((utilization, resets)) = source {
            window.used_percent = (utilization * 100.0).clamp(0.0, 100.0);
            window.resets_at = DateTime::from_timestamp(resets, 0);
            window.not_started = false;
        }
    }
}

/// Constrói um `ProviderUsage` do Claude direto do evento ao vivo de rate limit, usado quando o
/// chat já respondeu mas a sondagem inicial de `/usage` havia falhado.
pub fn usage_from_rate_limit(
    five_hour: Option<(f64, i64)>,
    seven_day: Option<(f64, i64)>,
) -> Option<ProviderUsage> {
    let mut windows = Vec::new();
    if let Some((utilization, resets)) = five_hour {
        windows.push(UsageWindow {
            label: "Sessão".into(),
            kind: WindowKind::Session,
            used_percent: (utilization * 100.0).clamp(0.0, 100.0),
            resets_at: DateTime::from_timestamp(resets, 0),
            not_started: false,
        });
    }
    if let Some((utilization, resets)) = seven_day {
        windows.push(UsageWindow {
            label: "Semanal".into(),
            kind: WindowKind::Weekly,
            used_percent: (utilization * 100.0).clamp(0.0, 100.0),
            resets_at: DateTime::from_timestamp(resets, 0),
            not_started: false,
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(ProviderUsage {
        groups: vec![UsageGroup {
            name: None,
            windows,
        }],
        details: None,
        spend: None,
    })
}

/// Um grupo de janelas que compartilham cota (ex.: "Gemini" no Antigravity).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageGroup {
    /// `None` quando o provider tem um grupo só (Claude).
    pub name: Option<String>,
    pub windows: Vec<UsageWindow>,
}

/// Chave de cota: um provider (conta padrão) ou uma conta isolada do Antigravity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UsageKey {
    pub provider: Provider,
    pub account_id: Option<String>,
}

impl UsageKey {
    pub const fn provider(provider: Provider) -> Self {
        Self {
            provider,
            account_id: None,
        }
    }

    pub fn agy_account(id: impl Into<String>) -> Self {
        Self {
            provider: Provider::Antigravity,
            account_id: Some(id.into()),
        }
    }
}

/// Resultado de uma sondagem de cota bem-sucedida.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProviderUsage {
    pub groups: Vec<UsageGroup>,
    /// Texto extra para o tooltip (no Claude, "o que está consumindo seu uso").
    pub details: Option<String>,
    /// Gasto estimado em US$ quando não há cota oficial (OpenCode sem a rota de limites).
    pub spend: Option<Spend>,
}

/// Gasto local em US$ (só deste PC). Sem o limite do plano, não vira percentual, ritmo, alerta
/// nem "janela mais cheia".
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spend {
    pub session: f64,
    pub weekly: f64,
    pub monthly: f64,
}

impl Spend {
    pub fn get(&self, kind: WindowKind) -> f64 {
        match kind {
            WindowKind::Session => self.session,
            WindowKind::Weekly => self.weekly,
            WindowKind::Monthly => self.monthly,
        }
    }

    /// Todos os custos zerados (modelos grátis ou plano sem custo por mensagem): "sem dados".
    pub fn is_empty(&self) -> bool {
        self.monthly <= 0.0 && self.weekly <= 0.0 && self.session <= 0.0
    }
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
            spend: None,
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

    #[test]
    fn conversa_sem_titulo_segue_o_idioma() {
        use crate::i18n::Language;
        let thread = |title: &str| Thread {
            provider: Provider::Claude,
            account_id: None,
            id: "s".into(),
            title: title.into(),
            cwd: PathBuf::new(),
            created_at: None,
            last_activity: Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        };
        let mut threads = vec![thread(""), thread("Título")];
        localize_untitled(&mut threads, Language::PtBr);
        assert_eq!(threads[0].title, "(sem título)");
        localize_untitled(&mut threads, Language::En);
        assert_eq!(threads[0].title, "(untitled)");
        assert_eq!(threads[1].title, "Título");
    }

    #[test]
    fn rate_limit_cria_uso_quando_sondagem_inicial_falhou() {
        assert!(usage_from_rate_limit(None, None).is_none());
        let usage =
            usage_from_rate_limit(Some((0.25, 1_796_184_600)), Some((0.6, 1_796_403_600))).unwrap();
        let w = &usage.groups[0].windows;
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].label, "Sessão");
        assert_eq!(w[0].used_percent, 25.0);
        assert_eq!(w[1].label, "Semanal");
        assert_eq!(w[1].used_percent, 60.0);
    }
}
