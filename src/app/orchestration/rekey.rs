//! Troca de identidade da conversa raiz e persistência dos índices afetados.

use crate::app::PrumoApp;
use crate::model::Provider;
use crate::orchestration::links::root_key;

impl PrumoApp {
    /// Reindexa todos os mapas de orquestração quando o provider (ex.: ACP) atribui o ID real da
    /// conversa após o primeiro turno.
    pub(in crate::app) fn rekey_orchestration(
        &mut self,
        provider: Provider,
        old_id: &str,
        new_id: &str,
    ) {
        if old_id == new_id || new_id.is_empty() {
            return;
        }
        if let Some(err) = self.orch.errors.remove(old_id) {
            self.orch.errors.insert(new_id.into(), err);
        }
        if let Some(mut run) = self.orch.live.remove(old_id) {
            if let Some(chat) = self.chats.get(new_id) {
                run.driver.notify_external_root_bound(
                    new_id,
                    chat.provider,
                    chat.agy_account.clone(),
                );
            }
            self.orch.live.insert(new_id.to_string(), run);
        }
        if let Some(mut view) = self.orch.views.remove(old_id) {
            view.run_id = new_id.to_string();
            for ap in &mut view.approvals {
                ap.run_id = new_id.to_string();
            }
            self.orch.views.insert(new_id.to_string(), view);
        }
        if let Some(st) = self.orch.ui_state.remove(old_id) {
            self.orch.ui_state.insert(new_id.to_string(), st);
        }
        if let Some(d) = self.orch.delivery.remove(old_id) {
            self.orch.delivery.insert(new_id.to_string(), d);
        }
        if let Some(a) = self.orch.armed.remove(old_id) {
            self.orch.armed.insert(new_id.to_string(), a);
        }
        if let Some(o) = self.orch.draft_objective.remove(old_id) {
            self.orch.draft_objective.insert(new_id.to_string(), o);
        }
        if let Some(rc) = self.orch.recovery_choices.remove(old_id) {
            self.orch.recovery_choices.insert(new_id.to_string(), rc);
        }
        if let Some(src) = self.orch.fetched_sources.remove(old_id) {
            self.orch.fetched_sources.insert(new_id.to_string(), src);
        }
        match &mut self.orch.deferred {
            Some(super::Deferred::Start { chat_id, .. })
            | Some(super::Deferred::Reopen {
                selected: Some(chat_id),
                ..
            }) if chat_id == old_id => {
                *chat_id = new_id.to_string();
            }
            _ => {}
        }
        if let Some(fetch) = &mut self.orch.source_fetch
            && fetch.chat_id == old_id
        {
            fetch.chat_id = new_id.to_string();
        }
        if let Some(q) = self.orch.queued_root_messages.remove(old_id) {
            self.orch.queued_root_messages.insert(new_id.to_string(), q);
        }
        let old_key = root_key(provider, old_id);
        let new_key = root_key(provider, new_id);
        let mut warnings = Vec::new();
        let lang = self.config.language;
        if self.orch.metrics.rekey_run(old_id, new_id)
            && let Some(path) = &self.orch.metrics_path
            && let Err(e) = self.orch.metrics.save(path)
        {
            warnings.push(format!(
                "{} ({e})",
                lang.t("Métricas não gravadas", "Metrics not saved")
            ));
        }
        for cmd in &mut self.orch.pending {
            let run_id = cmd.run_id_mut();
            if run_id == old_id {
                *run_id = new_id.to_string();
            }
        }
        // Um índice antigo não informa o provedor. Só migra quando o histórico
        // não aponta outra conversa que poderia ser a dona do vínculo.
        let legacy = !self.orch.links.children_of(old_id).is_empty()
            && !self
                .threads
                .iter()
                .any(|t| t.id == old_id && t.provider != provider)
            && self.orch.links.rekey_root(old_id, &new_key);
        if (self.orch.links.rekey_root(&old_key, &new_key) || legacy)
            && let Some(path) = self.orch.links_path.as_deref()
            && let Err(e) = self.orch.links.save(path)
        {
            warnings.push(format!(
                "{} ({e})",
                lang.t("Vínculos não gravados", "Links not saved")
            ));
        }
        if !warnings.is_empty() {
            let msg = warnings.join("\n");
            self.status = Some(msg.clone());
            self.orch
                .errors
                .entry(new_id.into())
                .and_modify(|e| {
                    e.push('\n');
                    e.push_str(&msg);
                })
                .or_insert(msg);
        }
        for prefix in ["", "-"] {
            if self
                .orch
                .expanded_groups
                .remove(&format!("{prefix}{old_key}"))
            {
                self.orch
                    .expanded_groups
                    .insert(format!("{prefix}{new_key}"));
            }
        }
        if let Some((rid, _)) = &mut self.orch.inspecting_task
            && rid == old_id
        {
            *rid = new_id.to_string();
        }
    }
}
