//! Atualizações específicas do OpenCode. Metadados de uma filha nunca mudam a sessão-pai.
use super::{AcpBackend, BackendEvent, Item, Update, Value, acp_protocol};
use crate::i18n::chat;

impl AcpBackend {
    pub(super) fn opencode_update(&mut self, u: &Value, out: &mut Vec<BackendEvent>) {
        let meta = &u["_meta"];
        let child = &meta["opencode/child-session"];
        let child_id = child["id"].as_str();
        let label = child["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(child_id);
        let kind = u["sessionUpdate"].as_str().unwrap_or_default();
        if let Some(retry) = meta.get("opencode/retry")
            && child_id.is_none()
        {
            self.stats.retry = retry["attempt"].as_u64().map(|n| {
                (
                    n,
                    retry["nextRetryAt"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            });
        }
        let marker = meta.get("opencode/compaction");
        if marker.is_some() || matches!(kind, "compaction_update" | "compaction_summary_chunk") {
            self.flush_chunk(out);
            let data = marker.unwrap_or(u);
            let id = data["compactionId"]
                .as_str()
                .or(data["messageId"].as_str())
                .unwrap_or_default();
            let key = format!("{}:{id}", child_id.unwrap_or_default());
            let status = data["status"].as_str().unwrap_or("started");
            let auto = data["reason"] == "auto";
            let text = chat::compaction_status(self.language, status, auto);
            let text = label.map_or_else(|| text.to_string(), |l| format!("{l} · {text}"));
            let index = *self.compactions.entry(key.clone()).or_insert_with(|| {
                let index = self.items.len();
                self.items.push(Item::Notice {
                    text: text.clone(),
                    detail: None,
                });
                index
            });
            if let Some(Item::Notice {
                text: title,
                detail,
            }) = self.items.get_mut(index)
            {
                *title = text;
                if let Some(summary) = data["summary"].as_array() {
                    let full: String = summary.iter().filter_map(|b| b["text"].as_str()).collect();
                    if !full.is_empty() {
                        *detail = Some(full);
                    }
                } else if let Some(chunk) = data["content"]["text"].as_str() {
                    detail.get_or_insert_default().push_str(chunk);
                }
            }
            if status != "started" {
                self.compactions.remove(&key);
            }
            return;
        }
        if let Some(id) = child_id {
            match acp_protocol::parse_update(u) {
                Some(update @ (Update::ToolCall(_) | Update::ToolUpdated(_))) => {
                    self.handle_update(update, out);
                }
                Some(Update::AgentChunk(chunk)) => {
                    self.flush_chunk(out);
                    if let Some((previous, index)) = &self.child_text
                        && previous == id
                        && *index + 1 == self.items.len()
                        && let Some(Item::Notice { detail, .. }) = self.items.last_mut()
                    {
                        detail.get_or_insert_default().push_str(&chunk);
                    } else {
                        self.child_text = Some((id.into(), self.items.len()));
                        self.items.push(Item::Notice {
                            text: format!(
                                "{} · {}",
                                self.language.t("Subagente", "Subagent"),
                                label.unwrap_or(id)
                            ),
                            detail: Some(chunk),
                        });
                    }
                }
                Some(Update::ThoughtChunk(chunk)) => {
                    self.flush_chunk(out);
                    self.items.push(Item::Thinking {
                        text: format!("{} · {chunk}", label.unwrap_or(id)),
                    });
                }
                _ => {}
            }
        } else if let Some(update) = acp_protocol::parse_update(u) {
            self.handle_update(update, out);
        }
    }
}
