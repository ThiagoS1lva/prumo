//! Modo Orquestração (plano em `docs/orquestracao.md`). O agente decide o que delegar; este
//! núcleo valida quem pode executar, quando e onde, e guarda o estado da execução.
//!
//! O núcleo não conhece `ChatBackend`: recebe chamadas de ferramenta e sinais do adaptador e
//! devolve ações (`journal::Action`). Ainda não está ligado ao app (etapa 1 do plano).

pub mod bridge;
pub mod clock;
pub mod core;
mod core_sched;
pub mod domain;
pub mod driver;
mod driver_external;
mod driver_open;
mod driver_policy;
mod driver_resume;
mod driver_ui;
pub mod github_flow;
pub mod github_source;
pub mod journal;
pub mod links;
pub mod mcp;
pub mod memory;
pub mod metrics;
pub mod policy;
pub mod pool;
pub mod projection;
pub mod reconcile;
pub mod recovery;
pub mod roles;
mod signals;
mod state;
pub mod store;
pub mod teams;
pub mod workspace;

#[cfg(test)]
mod acceptance_tests;
#[cfg(test)]
mod core_sched_tests;
#[cfg(test)]
mod discovery;
#[cfg(test)]
mod driver_resume_tests;
#[cfg(test)]
mod driver_tests;
#[cfg(test)]
mod real;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
pub mod sim;
#[cfg(test)]
mod sim_tests;
