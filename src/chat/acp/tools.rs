//! Resumo de ferramentas, argumentos, diffs, resultados e opções de permissão do ACP.

use std::path::Path;

use serde_json::Value;

use super::super::acp_protocol::{PermissionRequest, ToolCall, normalize_path};
use crate::sources::claude_transcript::{self, DiffLine, ToolResult};

pub(super) fn find_option(
    req: &PermissionRequest,
    exact_kind: &str,
    prefix: &str,
) -> Option<String> {
    req.options
        .iter()
        .find(|o| o.kind == exact_kind)
        .or_else(|| {
            if prefix.is_empty() {
                None
            } else {
                req.options.iter().find(|o| o.kind.starts_with(prefix))
            }
        })
        .map(|o| o.option_id.clone())
}

fn rel_path(path: &str, cwd: &Path) -> String {
    let norm = normalize_path(path);
    let p = Path::new(&norm);
    p.strip_prefix(cwd)
        .map(|r| r.display().to_string())
        .unwrap_or(norm)
}

pub(super) fn summarize_tool(tc: &ToolCall, cwd: &Path) -> String {
    if let Some((server, tool)) =
        crate::sources::mcp::format_mcp_tool_name(&tc.name, Some(&tc.args))
    {
        return format!("{server} · {tool}");
    }
    let str_arg = |k: &str| tc.args.get(k).and_then(Value::as_str);
    match tc.name.as_str() {
        "run_command" => {
            let cmd = str_arg("CommandLine").unwrap_or(&tc.title);
            format!("Rodar `{cmd}`")
        }
        "write_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Escrever `{path}`")
        }
        "edit_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Editar `{path}`")
        }
        "read_file" => {
            let path = str_arg("Path")
                .map(|p| rel_path(p, cwd))
                .unwrap_or_else(|| tc.title.clone());
            format!("Ler `{path}`")
        }
        _ if !tc.title.is_empty() => tc
            .title
            .strip_prefix("File ")
            .map(|p| format!("Arquivo {}", rel_path(p, cwd)))
            .unwrap_or_else(|| tc.title.clone()),
        _ => tc.name.clone(),
    }
}

pub(super) fn format_tool_args(args: &Value) -> String {
    if args.is_null() {
        return String::new();
    }
    if let Some(cmd) = args.get("CommandLine").and_then(Value::as_str) {
        return cmd.to_string();
    }
    // Em `call_mcp_tool`, o resumo já exibe `servidor · ferramenta`; foca nos argumentos reais.
    if args.get("ServerName").is_some()
        && args.get("ToolName").is_some()
        && let Some(inner) = args.get("Arguments")
    {
        return serde_json::to_string_pretty(inner).unwrap_or_default();
    }
    serde_json::to_string_pretty(args).unwrap_or_default()
}

pub(super) fn tool_diff(tc: &ToolCall) -> Option<Vec<DiffLine>> {
    if let Some(d) = &tc.diff {
        return Some(claude_transcript::line_diff(&d.old_text, &d.new_text));
    }
    if tc.name == "write_file"
        && let Some(content) = tc.args.get("Content").and_then(Value::as_str)
    {
        return Some(claude_transcript::line_diff("", content));
    }
    None
}

pub(super) fn tool_result(tc: &ToolCall) -> Option<ToolResult> {
    let images = tc
        .raw_output
        .as_ref()
        .map(|o| claude_transcript::result_images(o.get("content").or(Some(o))))
        .unwrap_or_default();
    match tc.status.as_str() {
        "completed" => {
            let text = tc
                .text_output
                .clone()
                .or_else(|| {
                    tc.raw_output
                        .as_ref()
                        .and_then(|o| o.get("output").and_then(Value::as_str))
                        .map(str::to_string)
                })
                .unwrap_or_default();
            Some(ToolResult {
                text,
                is_error: false,
                images,
            })
        }
        "failed" => {
            let text = tc
                .text_output
                .clone()
                .or_else(|| {
                    tc.raw_output
                        .as_ref()
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Ferramenta falhou.".into());
            Some(ToolResult {
                text,
                is_error: true,
                images,
            })
        }
        _ => None,
    }
}
