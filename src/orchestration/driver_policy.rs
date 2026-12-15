//! Ligação de `FrozenTeam`, `policy::select_target` e `Scheduler` ao `Driver` ao vivo:
//! roteamento por papel/alternativas, registro de exclusões, controle de recursão (nível <= 2),
//! concessão de ponte privada a filhos autorizados e registro de mensagens laterais.

use std::collections::BTreeSet;

use crate::model::Provider;

use super::domain::{DelegateRequest, SessionKey, ToolError};
use super::driver::{Driver, SessionFactory};
use super::policy::{self, CandidateAgent, SelectionRequest};
use super::scheduler::Scheduler;
use super::teams::{Capability, FrozenTeam, RoleSpec};

impl<F: SessionFactory> Driver<F> {
    /// Vincula a equipe congelada e inicializa o agendador (vagas, DAG e recursão) para esta execução.
    pub fn attach_team(&mut self, team: FrozenTeam, root_account: String) {
        let sched = Scheduler::new(team.limits.clone(), 4, root_account);
        self.team = Some(team);
        self.scheduler = Some(sched);
    }

    /// Registro legível das decisões de roteamento e exclusão tomadas pela política.
    pub fn routing_log(&self) -> &[String] {
        &self.routing_log
    }

    /// Aplica política da equipe congelada e valida delegação no agendador antes de despachar.
    pub(super) fn apply_delegation_policy(
        &mut self,
        from: SessionKey,
        req: &mut DelegateRequest,
    ) -> Result<(), ToolError> {
        let Some(team) = self.team.clone() else {
            return Ok(());
        };

        let role_key = req.role.trim();
        let role = team
            .roles
            .iter()
            .find(|r| r.id.eq_ignore_ascii_case(role_key) || r.name.eq_ignore_ascii_case(role_key))
            .cloned()
            .unwrap_or_else(|| RoleSpec {
                id: role_key.to_lowercase(),
                name: if role_key.is_empty() {
                    "executor".into()
                } else {
                    role_key.to_string()
                },
                instructions: String::new(),
                archetype: None,
                preferred: Some(req.target),
                preferred_model: None,
                preferred_effort: None,
                fallbacks: Vec::new(),
                capabilities: Vec::new(),
                can_delegate: false,
                fresh_session: false,
            });

        let candidates: Vec<CandidateAgent> = self
            .orch
            .state
            .agents
            .iter()
            .map(|a| CandidateAgent {
                id: format!("agent:{}", a.provider.label()),
                provider: a.provider,
                account: self
                    .factory
                    .account(a.provider, &self.orch.state.cwd)
                    .unwrap_or_else(|_| "padrao".into()),
                model: a.model.clone().unwrap_or_else(|| "padrao".into()),
                project_allowed: true,
                account_authorized: true,
                model_exists: true,
                enforceable_permissions: BTreeSet::new(),
                capabilities: default_capabilities_for(a.provider),
                quota_margin_pct: None,
                quota_exhausted: false,
                quota_reset_at_ms: None,
                difficulty_fit: 80,
                comparable_cost_score: None,
                active_load: self
                    .orch
                    .state
                    .tasks
                    .values()
                    .filter(|t| t.target == a.provider && !t.state.is_final())
                    .count(),
                supports_hard_token_budget: false,
            })
            .collect();

        let outcome = policy::select_target(
            &SelectionRequest {
                role: role.clone(),
                explicit_target: Some(req.target),
                required_permissions: BTreeSet::new(),
                hard_token_budget: None,
                now_ms: 0,
            },
            &candidates,
        );

        let chosen = match outcome.chosen {
            Some(c) => c,
            None => {
                // Tenta fallback automático se o destino explícito foi excluído mas existem alternativas.
                let auto = policy::select_target(
                    &SelectionRequest {
                        role: role.clone(),
                        explicit_target: None,
                        required_permissions: BTreeSet::new(),
                        hard_token_budget: None,
                        now_ms: 0,
                    },
                    &candidates,
                );
                match auto.chosen {
                    Some(c) => {
                        self.routing_log.push(format!(
                            "Papel '{}': {} substituído por {} (alternativa da equipe)",
                            role.name,
                            req.target.label(),
                            c.provider.label()
                        ));
                        c
                    }
                    None => {
                        let reasons: Vec<String> = auto
                            .exclusions
                            .iter()
                            .map(|e| format!("{}: {}", e.provider.label(), e.reason))
                            .collect();
                        let msg = format!(
                            "nenhum destino elegível para '{}': {}",
                            role.name,
                            reasons.join("; ")
                        );
                        self.routing_log.push(msg.clone());
                        return Err(ToolError::Unavailable(msg));
                    }
                }
            }
        };

        let effective_model_label = role.preferred_model.as_deref().unwrap_or(&chosen.model);
        req.target = chosen.provider;
        self.routing_log.push(format!(
            "Papel '{}' -> {} (modelo {effective_model_label})",
            role.name,
            chosen.provider.label(),
        ));

        if let Some(sched) = &mut self.scheduler {
            let sched_from = if from == self.orch.root() {
                sched.root
            } else {
                from
            };
            let _ = sched.delegate(
                sched_from,
                chosen.provider,
                chosen.account,
                role.can_delegate,
                Vec::new(),
            )?;
        }
        Ok(())
    }

    /// Retorna `(modelo, esforço)` configurados no papel correspondente a esta sessão.
    pub(super) fn role_overrides_for_session(
        &self,
        session: SessionKey,
    ) -> (Option<String>, Option<String>) {
        let Some(team) = &self.team else {
            return (None, None);
        };
        let role_name = if session == self.orch.root() {
            Some("coordenacao".to_string())
        } else {
            self.orch
                .state
                .tasks
                .values()
                .find(|t| t.child == session)
                .and_then(|t| parse_role_from_prompt(&t.prompt))
        };
        role_name
            .as_deref()
            .and_then(|n| {
                team.roles
                    .iter()
                    .find(|r| r.id.eq_ignore_ascii_case(n) || r.name.eq_ignore_ascii_case(n))
            })
            .map(|r| (r.preferred_model.clone(), r.preferred_effort.clone()))
            .unwrap_or((None, None))
    }

    /// Indica se uma sessão recém-aberta pode receber ponte MCP privada (recursão até nível 2).
    pub(super) fn should_grant_child_bridge(&self, session: SessionKey) -> bool {
        let Some(team) = &self.team else {
            return false;
        };
        if team.limits.max_depth < 2 {
            return false;
        }
        let Some(task) = self.orch.state.tasks.values().find(|t| t.child == session) else {
            return false;
        };
        let role_name = parse_role_from_prompt(&task.prompt);
        role_name
            .as_deref()
            .and_then(|n| {
                team.roles
                    .iter()
                    .find(|r| r.id.eq_ignore_ascii_case(n) || r.name.eq_ignore_ascii_case(n))
            })
            .map(|r| r.can_delegate)
            .unwrap_or(false)
    }

    /// Registra mensagem lateral no agendador quando ativo.
    pub(super) fn record_lateral_message(
        &mut self,
        from: SessionKey,
        to: SessionKey,
        topic: String,
        body: String,
        references: Vec<String>,
    ) -> Result<(), ToolError> {
        if let Some(sched) = &mut self.scheduler {
            sched.send_message(from, to, topic, body, references)?;
        }
        Ok(())
    }
}

fn parse_role_from_prompt(prompt: &str) -> Option<String> {
    for line in prompt.lines() {
        if let Some(r) = line.strip_prefix("Papel: ") {
            let trimmed = r.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn default_capabilities_for(provider: Provider) -> BTreeSet<Capability> {
    let mut caps = BTreeSet::new();
    caps.insert(Capability::Coordinate);
    caps.insert(Capability::ReadOnly);
    caps.insert(Capability::WriteFiles);
    caps.insert(Capability::RunTests);
    caps.insert(Capability::Review);
    if matches!(provider, Provider::Antigravity | Provider::Claude) {
        caps.insert(Capability::UiDesign);
    }
    caps
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui;

    use crate::chat::session::ChatSession;
    use crate::model::Provider;
    use crate::orchestration::core::Limits;
    use crate::orchestration::domain::{AgentInfo, DelegateRequest};
    use crate::orchestration::driver::{Driver, SessionFactory};
    use crate::orchestration::teams::{TeamLimits, TeamRegistry};

    struct DummyFactory;
    impl SessionFactory for DummyFactory {
        fn account(&self, _: Provider, _: &Path) -> anyhow::Result<String> {
            Ok("dev@prumo.local".into())
        }
        fn open(&mut self, _: Provider, cwd: &Path) -> anyhow::Result<ChatSession> {
            Ok(ChatSession::new_claude(
                "s1".into(),
                cwd.to_path_buf(),
                true,
                Vec::new(),
                None,
                None,
                "default".into(),
            ))
        }
    }

    #[test]
    fn politica_da_equipe_registra_roteamento_e_valida_agendador() {
        let dir = std::env::temp_dir().join("prumo_orch_policy_driver_test");
        let _ = std::fs::create_dir_all(&dir);
        let mut driver = Driver::start(
            DummyFactory,
            Provider::Claude,
            dir.clone(),
            vec![
                AgentInfo {
                    provider: Provider::Claude,
                    model: Some("haiku".into()),
                },
                AgentInfo {
                    provider: Provider::Codex,
                    model: Some("gpt-5".into()),
                },
            ],
            Limits::default(),
            egui::Context::default(),
        )
        .unwrap();
        let team = TeamRegistry::with_defaults().teams[0].freeze(&dir, &TeamLimits::default());
        driver.attach_team(team, "dev@prumo.local".into());

        let mut req = DelegateRequest {
            request_id: "r1".into(),
            target: Provider::Codex,
            role: "Implementação".into(),
            objective: "Ajustar teste".into(),
            context: String::new(),
            deadline_ms: None,
        };
        driver
            .apply_delegation_policy(driver.root(), &mut req)
            .unwrap();
        assert_eq!(req.target, Provider::Codex);
        assert!(!driver.routing_log().is_empty());
        assert!(driver.routing_log()[0].contains("Implementação"));
    }
}
