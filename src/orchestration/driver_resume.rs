//! Pausa, retomada e reabertura de uma execução. A pausa em execução fecha só as sessões
//! filhas e mantém o diário aberto; a reabertura depois de fechar o Prumo volta pausada, com a
//! equipe congelada e a base Git gravadas nos metadados do `.sqlite`, e a raiz externa passa a
//! ser a conversa visível (sem raiz escondida).

use std::path::Path;

use eframe::egui;

use crate::chat::backend::PrivateMcp;

use super::clock::SystemClock;
use super::core::Orchestrator;
use super::domain::TaskId;
use super::driver::{Driver, SessionFactory};
use super::journal::Entry;
use super::recovery::DeliveryDecision;
use super::store::Store;
use super::teams::FrozenTeam;
use super::workspace::BaseSnapshot;

const META_TEAM: &str = "team";
const META_BASE: &str = "base";

/// O que a reabertura lê do `.sqlite` antes de montar o condutor.
struct Saved {
    store: Store,
    provider: crate::model::Provider,
    orch: Orchestrator<SystemClock>,
    previous: Vec<super::reconcile::Link>,
    summary: String,
    team: Option<FrozenTeam>,
    base: Option<BaseSnapshot>,
}

fn open_saved(
    factory: &impl SessionFactory,
    path: &Path,
    threads: &[crate::model::Thread],
) -> anyhow::Result<Saved> {
    let (store, provider, journal) = Store::open(path)?;
    let previous = super::reconcile::history(&journal, threads)?;
    let orch = Orchestrator::recover(SystemClock::new(), journal)?;
    let cwd = orch.state.cwd.clone();
    anyhow::ensure!(cwd.is_dir(), "pasta da execução indisponível");
    let scope = super::reconcile::scope(orch.journal())
        .ok_or_else(|| anyhow::anyhow!("diário sem identidade de projeto"))?;
    scope.verify(factory, &cwd)?;
    let mut summary = super::reconcile::summary(orch.journal());
    if scope.revision_changed(&cwd) {
        summary.push_str(
            "\nAviso: o HEAD do projeto mudou desde o início desta execução; confira a base antes de continuar.",
        );
    }
    let team = store
        .get_metadata(META_TEAM)?
        .and_then(|s| serde_json::from_str(&s).ok());
    let base = store
        .get_metadata(META_BASE)?
        .and_then(|s| serde_json::from_str(&s).ok());
    Ok(Saved {
        store,
        provider,
        orch,
        previous,
        summary,
        team,
        base,
    })
}

impl<F: SessionFactory> Driver<F> {
    /// Abre uma raiz nova com credencial nova. A fila fica parada até a retomada explícita.
    pub fn reopen(factory: F, path: &Path, ctx: egui::Context) -> anyhow::Result<Self> {
        Self::reopen_with_history(factory, path, ctx, &[])
    }

    pub fn reopen_with_history(
        factory: F,
        path: &Path,
        ctx: egui::Context,
        threads: &[crate::model::Thread],
    ) -> anyhow::Result<Self> {
        let saved = open_saved(&factory, path, threads)?;
        let state = &saved.orch.state;
        let driver = Self::start(
            factory,
            saved.provider,
            state.cwd.clone(),
            state.agents.clone(),
            state.limits.clone(),
            ctx,
        )?;
        driver.adopt(saved)
    }

    /// Reabre com a raiz na conversa visível do app (sem raiz escondida). Quem chama entrega a
    /// credencial à conversa e registra o vínculo com `notify_external_root_bound`.
    pub fn reopen_external(
        factory: F,
        path: &Path,
        ctx: egui::Context,
        threads: &[crate::model::Thread],
    ) -> anyhow::Result<(Self, PrivateMcp)> {
        let saved = open_saved(&factory, path, threads)?;
        let state = &saved.orch.state;
        let (driver, grant) = Self::start_external_root(
            factory,
            state.cwd.clone(),
            state.agents.clone(),
            state.limits.clone(),
            ctx,
        )?;
        Ok((driver.adopt(saved)?, grant))
    }

    fn adopt(mut self, mut saved: Saved) -> anyhow::Result<Self> {
        saved.store.append(saved.orch.journal())?;
        self.previous = saved.previous;
        self.recovery_summary = saved.summary;
        self.orch = saved.orch;
        if let Some(raw) = saved.store.get_metadata("worktree_pool")? {
            self.pool = super::pool::Pool::restore(&raw)?;
        }
        self.store = Some(saved.store);
        self.team = saved.team;
        if let Some(base) = saved.base {
            self.pool.recover_idle(&base);
            self.enable_worktrees(base);
        }
        Ok(self)
    }

    /// Conversa visível vinculada à raiz no diário (a última, depois de troca de ID).
    pub fn bound_root_chat(&self) -> Option<&str> {
        super::reconcile::bound_root(self.orch.journal())
    }

    /// Equipe congelada desta execução (gravada no `.sqlite` ou anexada no início).
    pub fn frozen_team(&self) -> Option<&FrozenTeam> {
        self.team.as_ref()
    }

    /// Depois de criar o `.sqlite`: sem os metadados a execução não reabre igual, então a
    /// falha desfaz a persistência (a execução segue em memória).
    pub(super) fn finish_persist(&mut self) -> anyhow::Result<()> {
        if let Err(error) = self.save_run_metadata() {
            self.store = None;
            self.orch.journal.records.truncate(1);
            self.bound.clear();
            return Err(error);
        }
        Ok(())
    }

    /// Grava a equipe e a base nos metadados, para a reabertura não depender da equipe padrão
    /// atual nem perder as worktrees.
    pub(super) fn save_run_metadata(&mut self) -> anyhow::Result<()> {
        let team = self.team.as_ref().map(serde_json::to_string).transpose()?;
        let base = self
            .base_snapshot
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let Some(store) = &mut self.store else {
            return Ok(());
        };
        store.set_metadata("worktree_pool", &serde_json::to_string(&self.pool)?)?;
        if let Some(team) = team {
            store.set_metadata(META_TEAM, &team)?;
        }
        if let Some(base) = base {
            store.set_metadata(META_BASE, &base)?;
        }
        Ok(())
    }

    /// Pausa sem fechar a execução: grava a pausa, fecha só as sessões filhas e mantém o diário
    /// aberto. As tarefas em andamento ficam incertas e a retomada pede decisão explícita.
    pub fn pause(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.closed && !self.orch.is_canceled(),
            "execução encerrada"
        );
        anyhow::ensure!(self.storage_error.is_none(), "gravação interrompida");
        anyhow::ensure!(!self.orch.paused(), "execução já pausada");
        self.orch.log(Entry::Paused);
        // Ações ainda não executadas viraram incertas com a pausa: não podem sair depois.
        self.orch.outbox.clear();
        anyhow::ensure!(self.checkpoint(), "falha ao salvar a pausa");
        let waiting: Vec<_> = self.preparing.keys().copied().collect();
        for session in waiting {
            self.discard_preparing(session, "execução pausada");
        }
        let root = self.root();
        let children: Vec<_> = self.slots.keys().copied().filter(|k| *k != root).collect();
        for session in children {
            if let Some(mut slot) = self.slots.remove(&session) {
                slot.chat.shutdown();
            }
            self.bridge.revoke(session);
        }
        self.finish_all_worktrees();
        if let Some(slot) = self.slots.get_mut(&root)
            && slot.chat.running
        {
            slot.chat.interrupt();
        }
        self.pending_root_deliveries.clear();
        self.root_delivery_retry_at = None;
        Ok(())
    }

    pub fn resume(
        &mut self,
        retry: &[TaskId],
        decision: Option<DeliveryDecision>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.closed, "execução fechada: reabra-a");
        anyhow::ensure!(
            self.storage_error.is_none(),
            "reabra a execução após corrigir a gravação"
        );
        // Execução em memória não grava identidade de projeto: não há o que conferir.
        if let Some(scope) = super::reconcile::scope(self.orch.journal()) {
            scope.verify(&self.factory, &self.orch.state.cwd)?;
        } else {
            anyhow::ensure!(self.store.is_none(), "execução sem projeto");
        }
        self.orch.resume(retry, decision)?;
        self.bind(self.root());
        self.drain();
        if let Some(error) = &self.storage_error {
            anyhow::bail!("{error}");
        }
        Ok(())
    }

    /// Texto do resumo aprovado da sessão anterior, pronto para a raiz, depois de conferir que a
    /// execução está retomada e a raiz livre. Não consome o resumo (`mark_recovery_sent`).
    pub fn recovery_message(&self) -> anyhow::Result<String> {
        anyhow::ensure!(
            !self.orch.paused() && !self.orch.is_canceled(),
            "retome a execução antes de enviar o resumo"
        );
        anyhow::ensure!(self.storage_error.is_none(), "gravação interrompida");
        anyhow::ensure!(
            !self.recovery_summary.trim().is_empty(),
            "nenhum resumo de retomada pendente"
        );
        let root = self.root();
        anyhow::ensure!(
            !self.orch.state.sessions[&root].busy,
            "a sessão raiz está ocupada"
        );
        Ok(format!(
            "Retomada de execução interrompida (resumo aprovado pelo usuário):\n\n{}",
            self.recovery_summary
        ))
    }

    /// A raiz recebeu o resumo: ele não é oferecido de novo.
    pub fn mark_recovery_sent(&mut self) {
        self.recovery_summary.clear();
    }

    /// A raiz é a conversa visível do app (o resumo vai pelo compositor, não por `send_user`).
    pub fn has_external_root(&self) -> bool {
        self.external_root
    }

    /// Envia o resumo aprovado da sessão anterior para a raiz própria após a retomada. Com raiz
    /// externa quem envia é o app, pela conversa visível (`recovery_message`).
    pub fn send_recovery_summary(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.external_root,
            "a raiz é a conversa visível: envie o resumo por ela"
        );
        let text = self.recovery_message()?;
        let root = self.root();
        self.send_user(&text);
        if let Some(error) = &self.storage_error {
            anyhow::bail!("{error}");
        }
        anyhow::ensure!(
            self.orch.state.sessions[&root].busy,
            "a sessão raiz não aceitou o resumo"
        );
        self.mark_recovery_sent();
        Ok(())
    }
}
