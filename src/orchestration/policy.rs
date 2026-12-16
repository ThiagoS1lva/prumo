//! Políticas de seleção de destino, ordenação determinística e substituição controlada.
//!
//! Nunca realiza troca silenciosa de conta, provider ou modelo; cota desconhecida permanece
//! desconhecida e nunca é inferida a partir de custo equivalente.

use std::collections::BTreeSet;

use super::teams::{Capability, RoleSpec};
use crate::model::Provider;

/// Candidato avaliado para executar um papel numa execução.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateAgent {
    pub id: String,
    pub provider: Provider,
    pub account: String,
    pub model: String,
    pub project_allowed: bool,
    pub account_authorized: bool,
    pub model_exists: bool,
    pub enforceable_permissions: BTreeSet<String>,
    pub capabilities: BTreeSet<Capability>,
    /// Margem de cota restante em percentual (`None` = desconhecida).
    pub quota_margin_pct: Option<u8>,
    pub quota_exhausted: bool,
    pub quota_reset_at_ms: Option<u64>,
    /// Adequação à dificuldade (0..=100, maior é melhor).
    pub difficulty_fit: u8,
    /// Consumo histórico comparável (menor é melhor; `None` = sem amostras).
    pub comparable_cost_score: Option<u32>,
    pub active_load: usize,
    pub supports_hard_token_budget: bool,
}

/// Parâmetros de seleção para uma tarefa.
#[derive(Debug, Clone)]
pub struct SelectionRequest {
    pub role: RoleSpec,
    /// Destino explícito fica fixo (sem troca automática).
    pub explicit_target: Option<Provider>,
    pub required_permissions: BTreeSet<String>,
    pub hard_token_budget: Option<u64>,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionReason {
    pub candidate_id: String,
    pub provider: Provider,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionOutcome {
    pub chosen: Option<CandidateAgent>,
    pub exclusions: Vec<ExclusionReason>,
}

/// Filtra candidatos elegíveis e ordena deterministamente pela política do plano (seção 4).
pub fn select_target(req: &SelectionRequest, candidates: &[CandidateAgent]) -> SelectionOutcome {
    let mut eligible = Vec::new();
    let mut exclusions = Vec::new();

    for c in candidates {
        if let Some(explicit) = req.explicit_target
            && c.provider != explicit
        {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: format!("destino explícito fixado em {}", explicit.label()),
            });
            continue;
        }
        if !c.project_allowed {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: "não autorizado para este projeto".into(),
            });
            continue;
        }
        if !c.account_authorized {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: "conta sem login ou não autorizada".into(),
            });
            continue;
        }
        if !c.model_exists {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: format!("modelo {} indisponível", c.model),
            });
            continue;
        }
        let missing_perm = req
            .required_permissions
            .iter()
            .find(|p| !c.enforceable_permissions.contains(*p));
        if let Some(perm) = missing_perm {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: format!("adaptador não impõe permissão obrigatória ({perm})"),
            });
            continue;
        }
        let missing_cap = req
            .role
            .capabilities
            .iter()
            .find(|cap| !c.capabilities.contains(*cap));
        if let Some(cap) = missing_cap {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: format!("capacidade ausente ({cap:?})"),
            });
            continue;
        }
        if req.hard_token_budget.is_some() && !c.supports_hard_token_budget {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: "destino não garante teto rígido de tokens".into(),
            });
            continue;
        }
        if c.quota_exhausted && c.quota_reset_at_ms.is_none_or(|reset| reset > req.now_ms) {
            exclusions.push(ExclusionReason {
                candidate_id: c.id.clone(),
                provider: c.provider,
                reason: "cota esgotada dentro do prazo de recuperação".into(),
            });
            continue;
        }
        eligible.push(c.clone());
    }

    eligible.sort_by(|a, b| {
        preference_rank(&req.role, a.provider)
            .cmp(&preference_rank(&req.role, b.provider))
            // Maior margem de cota conhecida vem antes; desconhecida (None) fica depois de conhecida > 0.
            .then_with(|| {
                quota_sort_key(b.quota_margin_pct).cmp(&quota_sort_key(a.quota_margin_pct))
            })
            .then_with(|| b.difficulty_fit.cmp(&a.difficulty_fit))
            .then_with(|| {
                a.comparable_cost_score
                    .unwrap_or(u32::MAX)
                    .cmp(&b.comparable_cost_score.unwrap_or(u32::MAX))
            })
            .then_with(|| a.active_load.cmp(&b.active_load))
            .then_with(|| a.id.cmp(&b.id))
    });

    SelectionOutcome {
        chosen: eligible.into_iter().next(),
        exclusions,
    }
}

fn preference_rank(role: &RoleSpec, provider: Provider) -> usize {
    if role.preferred == Some(provider) {
        return 0;
    }
    if let Some(idx) = role.fallbacks.iter().position(|&p| p == provider) {
        return idx + 1;
    }
    usize::MAX
}

fn quota_sort_key(margin: Option<u8>) -> (u8, u8) {
    match margin {
        Some(pct) => (1, pct),
        None => (0, 0),
    }
}

/// Resultado de uma tentativa de substituição após falha ou indisponibilidade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubstitutionOutcome {
    Switched {
        old_provider: Provider,
        new_provider: Provider,
        new_candidate_id: String,
        reason: String,
    },
    PauseForUser {
        reason: String,
        options: Vec<Provider>,
    },
}

/// Avalia substituição apenas dentro das alternativas pré-autorizadas para o papel e escopo.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_substitution(
    role: &RoleSpec,
    old_provider: Provider,
    failure_reason: &str,
    may_have_side_effects: bool,
    effective_model_diverged: bool,
    auth_failed: bool,
    req: &SelectionRequest,
    candidates: &[CandidateAgent],
) -> SubstitutionOutcome {
    if auth_failed {
        return SubstitutionOutcome::PauseForUser {
            reason: format!(
                "falha de login em {}: intervenção humana necessária ({failure_reason})",
                old_provider.label()
            ),
            options: role.fallbacks.clone(),
        };
    }
    if may_have_side_effects {
        return SubstitutionOutcome::PauseForUser {
            reason: format!(
                "a tentativa anterior em {} pode ter produzido efeitos; confirme antes de substituir",
                old_provider.label()
            ),
            options: role.fallbacks.clone(),
        };
    }
    if effective_model_diverged {
        return SubstitutionOutcome::PauseForUser {
            reason: "modelo efetivo divergiu do autorizado; pausado para decisão".into(),
            options: role.fallbacks.clone(),
        };
    }

    let allowed: Vec<CandidateAgent> = candidates
        .iter()
        .filter(|c| c.provider != old_provider && role.fallbacks.contains(&c.provider))
        .cloned()
        .collect();
    let mut sub_req = req.clone();
    sub_req.explicit_target = None;
    let outcome = select_target(&sub_req, &allowed);
    if let Some(chosen) = outcome.chosen {
        SubstitutionOutcome::Switched {
            old_provider,
            new_provider: chosen.provider,
            new_candidate_id: chosen.id,
            reason: failure_reason.to_string(),
        }
    } else {
        SubstitutionOutcome::PauseForUser {
            reason: format!(
                "nenhuma alternativa pré-autorizada disponível após falha em {}: {failure_reason}",
                old_provider.label()
            ),
            options: role.fallbacks.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::teams::TeamTemplate;

    fn candidate(id: &str, provider: Provider) -> CandidateAgent {
        CandidateAgent {
            id: id.into(),
            provider,
            account: format!("{id}@exemplo.local"),
            model: "padrao".into(),
            project_allowed: true,
            account_authorized: true,
            model_exists: true,
            enforceable_permissions: ["read".into(), "write".into()].into_iter().collect(),
            capabilities: [
                Capability::Coordinate,
                Capability::WriteFiles,
                Capability::RunTests,
                Capability::ReadOnly,
                Capability::Review,
                Capability::UiDesign,
            ]
            .into_iter()
            .collect(),
            quota_margin_pct: Some(70),
            quota_exhausted: false,
            quota_reset_at_ms: None,
            difficulty_fit: 80,
            comparable_cost_score: Some(100),
            active_load: 0,
            supports_hard_token_budget: false,
        }
    }

    #[test]
    fn selecao_respeita_explicito_teto_rigido_cota_e_ordem_deterministica() {
        let team = TeamTemplate::development();
        let impl_role = team
            .roles
            .iter()
            .find(|r| r.id == "implementacao")
            .unwrap()
            .clone();

        let mut codex = candidate("c-codex", Provider::Codex);
        let claude = candidate("c-claude", Provider::Claude);

        // Prefere Codex pelo papel.
        let req = SelectionRequest {
            role: impl_role.clone(),
            explicit_target: None,
            required_permissions: ["write".into()].into_iter().collect(),
            hard_token_budget: None,
            now_ms: 1000,
        };
        let out = select_target(&req, &[claude.clone(), codex.clone()]);
        assert_eq!(out.chosen.unwrap().id, "c-codex");

        // Cota esgotada dentro do prazo exclui Codex e escolhe fallback Claude.
        codex.quota_exhausted = true;
        codex.quota_reset_at_ms = Some(5000);
        let out = select_target(&req, &[claude.clone(), codex.clone()]);
        assert_eq!(out.chosen.unwrap().id, "c-claude");
        assert_eq!(out.exclusions.len(), 1);

        // Teto rígido de tokens bloqueia quem não garante.
        let hard_req = SelectionRequest {
            hard_token_budget: Some(10_000),
            ..req.clone()
        };
        let out = select_target(&hard_req, &[claude.clone(), codex.clone()]);
        assert!(out.chosen.is_none());

        // Destino explícito nunca troca silenciosamente.
        let explicit_req = SelectionRequest {
            explicit_target: Some(Provider::Codex),
            ..req
        };
        let out = select_target(&explicit_req, &[claude, codex]);
        assert!(out.chosen.is_none());
    }

    #[test]
    fn substituicao_pausa_com_efeitos_ou_falha_de_login_e_troca_com_fallback_autorizado() {
        let team = TeamTemplate::development();
        let impl_role = team
            .roles
            .iter()
            .find(|r| r.id == "implementacao")
            .unwrap()
            .clone();
        let claude = candidate("c-claude", Provider::Claude);
        let req = SelectionRequest {
            role: impl_role.clone(),
            explicit_target: None,
            required_permissions: BTreeSet::new(),
            hard_token_budget: None,
            now_ms: 1000,
        };

        let switched = evaluate_substitution(
            &impl_role,
            Provider::Codex,
            "indisponível",
            false,
            false,
            false,
            &req,
            std::slice::from_ref(&claude),
        );
        assert!(matches!(
            switched,
            SubstitutionOutcome::Switched {
                new_provider: Provider::Claude,
                ..
            }
        ));

        let paused = evaluate_substitution(
            &impl_role,
            Provider::Codex,
            "timeout",
            true,
            false,
            false,
            &req,
            std::slice::from_ref(&claude),
        );
        assert!(matches!(paused, SubstitutionOutcome::PauseForUser { .. }));

        let auth_paused = evaluate_substitution(
            &impl_role,
            Provider::Codex,
            "401",
            false,
            false,
            true,
            &req,
            &[claude],
        );
        assert!(matches!(
            auth_paused,
            SubstitutionOutcome::PauseForUser { .. }
        ));
    }
}
