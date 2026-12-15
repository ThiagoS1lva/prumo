//! Implementação da trait `ChatBackend` para o adaptador `AcpBackend`.

use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::json;

use super::super::acp_protocol;
use super::super::attachment::Attachment;
use super::super::backend::{
    Answer, Approval, BackendEvent, ChatBackend, SelectOption, SessionConfig, SlashCommand,
};
use super::super::request::RequestKind;
use super::process::AcpIncoming;
use super::{AcpBackend, Phase};
use crate::model::Provider;
use crate::sources::agy_sessions;
use crate::sources::claude_transcript::Item;

impl ChatBackend for AcpBackend {
    fn live_stats(&self) -> Option<&super::super::opencode::LiveStats> {
        (self.provider() == Provider::Opencode).then_some(&self.stats)
    }

    fn agents(&self) -> &[(String, String)] {
        &self.agents
    }

    fn take_auth_retry(&mut self) -> Option<(String, Vec<Attachment>)> {
        self.auth_retry.take()
    }

    fn streaming_thought(&self) -> Option<&str> {
        (self.phase == Phase::Ready && self.chunk_kind == Some(super::ChunkKind::Thought))
            .then_some(self.chunk_buf.as_str())
    }

    fn provider(&self) -> Provider {
        self.profile.provider()
    }

    fn is_alive(&self) -> bool {
        self.process.is_some()
    }

    fn items(&self) -> &[Item] {
        if !self.fallback_items.is_empty() {
            &self.fallback_items
        } else {
            &self.items
        }
    }

    fn push_user_message(&mut self, text: String, images: Vec<Attachment>) {
        if !self.fallback_items.is_empty() {
            self.fallback_items.push(Item::User { text, images });
        } else {
            self.items.push(Item::User { text, images });
        }
    }

    fn start_load(&mut self, cfg: &SessionConfig, ctx: &egui::Context) -> anyhow::Result<()> {
        self.session_id = cfg.session_id.clone();
        self.is_new = false;
        self.configure(cfg);
        if self.process.is_none() {
            self.spawn_and_init(ctx)?;
        }
        Ok(())
    }

    fn send_turn(
        &mut self,
        text: &str,
        images: &[Attachment],
        cfg: &SessionConfig,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.prompt_id.is_none() && self.pending_prompt.is_none(),
            "Já há uma mensagem em andamento"
        );
        self.configure(cfg);
        if self.restart_pending {
            self.shutdown();
            self.restart_pending = false;
        }
        if self.process.is_none() {
            self.settings_dirty = false;
            self.spawn_and_init(ctx)?;
            self.pending_prompt = Some((text.to_string(), images.to_vec()));
            return Ok(());
        }
        if self.phase == Phase::Ready && self.settings_dirty {
            // Não alterar o turno em curso. Confirmar modelo, variante e agente antes do próximo.
            self.queue_settings();
            if let Some((method, params)) = self.settings.pop_front() {
                let req_id = self
                    .process
                    .as_mut()
                    .expect("ACP pronto")
                    .request(method, params)?;
                self.phase = Phase::Configuring {
                    req_id,
                    is_load: false,
                };
            }
            self.settings_dirty = false;
        }
        match self.phase {
            Phase::Ready => self
                .send_prompt_now(text, images)
                .map_err(|e| anyhow::anyhow!("Não foi possível enviar a mensagem: {e}")),
            _ => {
                self.pending_prompt = Some((text.to_string(), images.to_vec()));
                Ok(())
            }
        }
    }

    fn interrupt(&mut self) {
        self.pending_approvals.clear();
        self.cancel_elicitations();
        if self.pending_prompt.is_some() {
            self.shutdown();
            self.cancelled = true;
            return;
        }
        if let Some(p) = &mut self.process
            && self.phase == Phase::Ready
        {
            let _ = p.notify("session/cancel", json!({ "sessionId": self.session_id }));
        }
    }

    fn answer_approval(&mut self, approval: Approval, answer: Answer) {
        if self.pending_elicitations.contains_key(&approval.id) {
            self.answer_elicitation(&approval, answer);
            return;
        }
        let Some(pending) = self.pending_approvals.remove(&approval.id) else {
            return;
        };
        let chosen = match approval.kind {
            RequestKind::Choice {
                chosen: Some(i), ..
            } => pending.option_ids.get(i).cloned(),
            _ => None,
        };
        let option = match answer {
            Answer::Submit if chosen.is_some() => chosen,
            Answer::Allow if self.provider() == Provider::Opencode => pending.allow_once,
            Answer::Allow => pending.allow_once.or(pending.allow_always),
            Answer::AllowAlways => pending.allow_always.or(pending.allow_once),
            Answer::Deny | Answer::Cancel | Answer::Submit => pending.reject_once,
        };
        let line = match option {
            Some(opt_id) => acp_protocol::permission_selected(&pending.rpc_id, &opt_id),
            None => acp_protocol::permission_cancelled(&pending.rpc_id),
        };
        if let Some(p) = &mut self.process {
            let _ = p.send_raw(&line);
        }
    }

    fn set_mode(&mut self, mode: &str, running: bool) {
        let Some(wire_mode) = self.profile.wire_mode(mode) else {
            return;
        };
        if self.provider() == Provider::Opencode && running {
            self.settings_dirty = true;
            return;
        }
        let want_skip = self.profile.skip(mode);
        self.mode = mode.to_string();
        if self.provider() == Provider::Opencode {
            self.settings_dirty = true;
            return;
        }
        if want_skip != self.skip_permissions {
            // Entrar ou sair de Acesso total exige reabrir o processo com/sem flag.
            if self.process.is_some() {
                if running {
                    self.restart_pending = true;
                } else {
                    self.shutdown();
                }
            }
            return;
        }
        if !want_skip
            && self.phase == Phase::Ready
            && let Some(p) = &mut self.process
        {
            let _ = p.request(
                "session/set_mode",
                json!({
                    "sessionId": self.session_id,
                    "modeId": wire_mode,
                }),
            );
        }
    }

    fn set_model_effort(&mut self, model: Option<&str>, effort: Option<&str>, running: bool) {
        if self.provider() == Provider::Opencode && running {
            self.settings_dirty = true;
            return;
        }
        self.model = model.map(str::to_string);
        self.effort = effort.map(str::to_string);
        if self.provider() == Provider::Opencode {
            self.settings_dirty = true;
            return;
        }
        if self.phase != Phase::Ready {
            return;
        }
        let Some(p) = &mut self.process else {
            return;
        };
        if let Some(m) = &self.model {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": "model",
                    "value": m,
                }),
            );
        }
        if let Some(e) = &self.effort {
            let _ = p.request(
                "session/set_config_option",
                json!({
                    "sessionId": self.session_id,
                    "configId": self.profile.effort_id(),
                    "value": e,
                }),
            );
        }
    }

    fn set_mcp_overrides(&mut self, _disabled: &[String], enabled: &[String], running: bool) {
        if self.provider() != Provider::Antigravity || self.mcp_enabled == enabled {
            return;
        }
        self.mcp_enabled = enabled.to_vec();
        if self.process.is_some() {
            if running {
                self.restart_pending = true;
            } else {
                self.shutdown();
            }
        }
    }

    fn shutdown(&mut self) {
        self.stats.retry = None;
        self.compactions.clear();
        self.child_text = None;
        self.process = None;
        self.phase = Phase::Idle;
        self.capabilities = Default::default();
        self.image_support = None;
        self.history_images = None;
        self.chunk_images.clear();
        self.prompt_id = None;
        self.pending_prompt = None;
        self.last_prompt = None;
        self.resources.clear();
        self.settings.clear();
        self.pending_approvals.clear();
        self.pending_elicitations.clear();
        self.chunk_kind = None;
        self.chunk_buf.clear();
        if (self.provider() == Provider::Opencode || self.items.is_empty())
            && !self.fallback_items.is_empty()
        {
            self.items = std::mem::take(&mut self.fallback_items);
        } else {
            self.fallback_items.clear();
        }
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        if std::mem::take(&mut self.cancelled) {
            out.push(BackendEvent::TurnDone {
                failed: false,
                error: None,
            });
        }
        if let Some(rx) = &self.history_images {
            match rx.try_recv() {
                Ok(steps) => {
                    self.history_images = None;
                    super::apply_history_images(&mut self.items, steps);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.history_images = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        while let Some(p) = &self.process {
            let Ok(incoming) = p.rx.try_recv() else {
                break;
            };
            match incoming {
                AcpIncoming::Message(msg) => self.handle_message(*msg, &mut out),
                AcpIncoming::Exited(stderr) => {
                    self.shutdown();
                    out.push(BackendEvent::Exited(stderr));
                }
            }
        }
        out
    }

    fn check_outside(&mut self, busy: bool) -> bool {
        if self.is_new || self.last_check.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.last_check = Instant::now();
        let Some(modified) = self
            .profile
            .databases()
            .and_then(|paths| agy_sessions::last_modified_time(paths, &self.session_id))
        else {
            return false;
        };
        let changed = self
            .known_modified
            .as_deref()
            .is_some_and(|prev| !busy && prev != modified);
        self.known_modified = Some(modified);
        changed
    }

    fn available_models(&self) -> Vec<SelectOption> {
        let mut out = vec![SelectOption {
            value: None,
            label: format!("Padrão do {}", self.provider().label()),
        }];
        out.extend(self.models.iter().map(|(v, l)| SelectOption {
            value: Some(v.clone()),
            label: l.clone(),
        }));
        out
    }

    fn available_efforts(&self) -> Vec<SelectOption> {
        let mut out = vec![SelectOption {
            value: None,
            label: "Padrão".into(),
        }];
        out.extend(self.efforts.iter().map(|(v, l)| SelectOption {
            value: Some(v.clone()),
            label: l.clone(),
        }));
        out
    }

    fn supports_images(&self) -> bool {
        // Antes do handshake não se sabe; as versões atuais do `agy` aceitam.
        self.image_support != Some(false)
    }

    fn available_commands(&self) -> &[SlashCommand] {
        &self.commands
    }
}

impl AcpBackend {
    fn configure(&mut self, cfg: &SessionConfig) {
        self.cwd = cfg.cwd.clone();
        self.model = cfg.model.clone();
        self.effort = cfg.effort.clone();
        self.mode = cfg.mode.clone();
        self.private_mcp = cfg.private_mcp.clone();
        if let super::Profile::Antigravity { account, .. } = &self.profile {
            self.mcp_enabled = cfg.mcp_enabled.clone();
            if account != &cfg.agy_account {
                self.profile = super::Profile::agy(cfg.agy_account.clone());
            }
        }
    }
}
