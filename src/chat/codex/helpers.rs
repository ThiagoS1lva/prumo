//! Helpers puros de conversão de ações, entradas de usuário, políticas de sandbox e aprovações.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::attachment::Attachment;
use super::super::backend::{Answer, CodexAction};
use super::super::codex_protocol::SkillInvocation;

pub(super) fn action_request(action: CodexAction, thread_id: &str) -> (&'static str, Value) {
    match action {
        CodexAction::Compact => ("thread/compact/start", json!({"threadId": thread_id})),
        CodexAction::Review => (
            "review/start",
            json!({
                "threadId": thread_id,
                "target": {"type": "uncommittedChanges"},
                "delivery": "inline",
            }),
        ),
    }
}

pub(super) fn user_inputs(
    text: &str,
    images: &[Attachment],
    cwd: &Path,
    temp_dirs: &mut Vec<PathBuf>,
    skill: Option<&SkillInvocation>,
) -> anyhow::Result<Vec<Value>> {
    let mut inputs = Vec::new();
    let mut text_start = 0;
    let mut cursor = 0;
    while cursor < text.len() {
        if text[cursor..].starts_with('@')
            && (cursor == 0
                || text[..cursor]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            let start = cursor;
            let (path_text, end) = if text[cursor..].starts_with("@\"") {
                let from = cursor + 2;
                if let Some(offset) = text[from..].find('"') {
                    (&text[from..from + offset], from + offset + 1)
                } else {
                    cursor += 1;
                    continue;
                }
            } else {
                let from = cursor + 1;
                let end = text[from..]
                    .find(char::is_whitespace)
                    .map_or(text.len(), |offset| from + offset);
                (&text[from..end], end)
            };
            let path = PathBuf::from(path_text);
            let path = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if path.exists() {
                if start > text_start {
                    inputs.push(json!({"type":"text", "text": &text[text_start..start]}));
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path_text.to_owned());
                inputs.push(json!({"type":"mention", "name": name, "path": path}));
                cursor = end;
                text_start = end;
                continue;
            }
        }
        cursor += text[cursor..]
            .chars()
            .next()
            .expect("índice válido")
            .len_utf8();
    }
    if text_start < text.len() || inputs.is_empty() {
        inputs.push(json!({"type":"text", "text": &text[text_start..]}));
    }
    if let Some(skill) = skill {
        inputs.push(json!({"type":"skill", "name": skill.name, "path": skill.path}));
    }
    if !images.is_empty() {
        let dir = std::env::temp_dir()
            .join("prumo-codex-images")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir)?;
        temp_dirs.push(dir.clone());
        for (index, image) in images.iter().enumerate() {
            let extension = if image.mime == "image/jpeg" {
                "jpg"
            } else {
                "png"
            };
            let path = dir.join(format!("image-{index}.{extension}"));
            std::fs::write(&path, &image.data)?;
            inputs.push(json!({"type":"localImage", "path": path}));
        }
    }
    Ok(inputs)
}

// thread/start e thread/resume usam o nome do modo; turn/start usa a política com tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum SandboxPolicy {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

impl SandboxPolicy {
    pub(super) fn thread_mode(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

pub(super) fn permission_policy(mode: &str) -> (&'static str, SandboxPolicy) {
    match mode {
        "default" => ("untrusted", SandboxPolicy::WorkspaceWrite),
        "acceptEdits" => ("on-request", SandboxPolicy::WorkspaceWrite),
        "bypassPermissions" => ("never", SandboxPolicy::DangerFullAccess),
        _ => ("on-request", SandboxPolicy::ReadOnly),
    }
}

pub(super) fn approval_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

pub(super) fn approval_decision(answer: Answer) -> &'static str {
    match answer {
        Answer::Allow => "accept",
        Answer::AllowAlways => "acceptForSession",
        Answer::Deny | Answer::Submit => "decline",
    }
}

#[cfg(test)]
mod tests {
    use super::{permission_policy, user_inputs};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn modos_do_prumo_mapeiam_para_politica_e_sandbox_codex() {
        for (mode, approval, thread_mode, turn_type) in [
            ("plan", "on-request", "read-only", "readOnly"),
            ("default", "untrusted", "workspace-write", "workspaceWrite"),
            (
                "acceptEdits",
                "on-request",
                "workspace-write",
                "workspaceWrite",
            ),
            (
                "bypassPermissions",
                "never",
                "danger-full-access",
                "dangerFullAccess",
            ),
        ] {
            let (approval_policy, sandbox) = permission_policy(mode);
            assert_eq!(approval_policy, approval);
            assert_eq!(sandbox.thread_mode(), thread_mode);
            assert_eq!(
                serde_json::json!(sandbox),
                serde_json::json!({ "type": turn_type })
            );
        }
    }

    #[test]
    fn respostas_de_aprovacao_preservam_id_jsonrpc_e_decisao() {
        let original = serde_json::json!(42);
        let key = super::approval_key(&original);
        let mut pending = std::collections::HashMap::new();
        pending.insert(key.clone(), original.clone());
        assert_eq!(pending.remove(&key), Some(original));
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::Allow),
            "accept"
        );
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::AllowAlways),
            "acceptForSession"
        );
        assert_eq!(
            super::approval_decision(crate::chat::backend::Answer::Deny),
            "decline"
        );
    }

    #[test]
    fn menção_existente_vira_user_input_mention_e_mantem_texto() {
        let dir = std::env::temp_dir().join(format!(
            "prumo-codex-mention-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("arquivo.rs"), "fn main() {}").unwrap();
        let inputs = user_inputs(
            "Veja @arquivo.rs por favor",
            &[],
            &dir,
            &mut Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(inputs[0]["text"], "Veja ");
        assert_eq!(inputs[1]["type"], "mention");
        assert_eq!(inputs[1]["name"], "arquivo.rs");
        assert_eq!(inputs[2]["text"], " por favor");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn action_request_e_options() {
        use super::super::{CodexAction, effort_options, model_options};
        use super::action_request;
        let (method, params) = action_request(CodexAction::Compact, "t1");
        assert_eq!(method, "thread/compact/start");
        assert_eq!(params["threadId"], "t1");

        let (method, params) = action_request(CodexAction::Review, "t2");
        assert_eq!(method, "review/start");
        assert_eq!(params["threadId"], "t2");

        let opts = model_options(&[]);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].value, None);
        assert!(effort_options(&[], None).is_empty());
    }
}
