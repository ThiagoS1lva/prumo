//! Descoberta de comandos `/` e skills por provider.
//!
//! Combina duas fontes:
//! 1. **Leitura local (somente leitura)** de pastas de skills/comandos do usuário e do projeto,
//!    somada a uma lista base de built-ins, para resposta instantânea antes de qualquer processo.
//! 2. **Protocolo ao vivo** (`initialize` do `claude -p` em modo `stream-json` e
//!    `available_commands_update` do `agy acp`), que substitui a lista assim que chega.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::chat::codex_protocol::SkillInvocation;
use crate::i18n::Language;
use crate::model::Provider;
use crate::sources::claude_sessions::claude_dir;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Categoria visual do comando no popup de autocomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandKind {
    /// Comando nativo do harness (ex.: `/plan`, `/compact`).
    Builtin,
    /// Skill ou comando customizado (usuário ou projeto).
    Skill,
    CodexSkill(SkillInvocation),
}

/// Comando ou skill invocável com `/` no compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    /// Nome sem a barra inicial (ex.: `"plan"`, `"grill-me"`).
    pub name: String,
    /// Descrição exibida abaixo do nome no popup.
    pub description: String,
    /// Dica opcional de argumentos (ex.: `"[name]"`).
    pub argument_hint: Option<String>,
    /// Aliases aceitos na busca (ex.: `["reset", "new"]`).
    pub aliases: Vec<String>,
    pub kind: CommandKind,
}

impl SlashCommand {
    pub fn codex_skill(&self) -> Option<&SkillInvocation> {
        match &self.kind {
            CommandKind::CodexSkill(skill) => Some(skill),
            _ => None,
        }
    }
}

#[allow(dead_code)]
pub const CODEX_BUILTINS: [(&str, &str, Option<&str>); 5] = [
    ("skills", "Listar as skills deste projeto", None),
    ("model", "Escolher o modelo e o esforço da conversa", None),
    (
        "artifact",
        "Abrir os artefatos Markdown da conversa",
        Some("[filtro]"),
    ),
    ("compact", "Compactar o histórico da conversa", None),
    ("review", "Revisar as alterações locais do Git", None),
];

/// Remove duplicatas por nome (case-insensitive), preservando a primeira ocorrência.
pub fn dedupe_commands(commands: Vec<SlashCommand>) -> Vec<SlashCommand> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(commands.len());
    for cmd in commands {
        let name = cmd.name.trim().trim_start_matches('/').to_string();
        if name.is_empty() {
            continue;
        }
        let key = name.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(SlashCommand { name, ..cmd });
        }
    }
    out
}

/// Faz o parse do campo `commands` devolvido pelo `control_response` do `initialize` do Claude.
pub fn parse_claude_commands(response: &Value) -> Vec<SlashCommand> {
    let Some(arr) = response.get("commands").and_then(Value::as_array) else {
        return Vec::new();
    };
    let parsed = arr
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let argument_hint = item
                .get("argumentHint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let aliases = item
                .get("aliases")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let is_builtin = item
                .get("builtin")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let kind = if is_builtin {
                CommandKind::Builtin
            } else {
                CommandKind::Skill
            };
            Some(SlashCommand {
                name: name.to_string(),
                description,
                argument_hint,
                aliases,
                kind,
            })
        })
        .collect();
    dedupe_commands(parsed)
}

/// Built-ins do Codex traduzidos para o idioma informado.
pub fn codex_builtins(lang: Language) -> [(&'static str, &'static str, Option<&'static str>); 5] {
    [
        (
            "skills",
            lang.t(
                "Listar as skills deste projeto",
                "List skills in this project",
            ),
            None,
        ),
        (
            "model",
            lang.t(
                "Escolher o modelo e o esforço da conversa",
                "Choose model and reasoning effort",
            ),
            None,
        ),
        (
            "artifact",
            lang.t(
                "Abrir os artefatos Markdown da conversa",
                "Open Markdown artifacts from this conversation",
            ),
            Some(lang.t("[filtro]", "[filter]")),
        ),
        (
            "compact",
            lang.t(
                "Compactar o histórico da conversa",
                "Compact conversation history",
            ),
            None,
        ),
        (
            "review",
            lang.t(
                "Revisar as alterações locais do Git",
                "Review local Git changes",
            ),
            None,
        ),
    ]
}

fn claude_builtins(lang: Language) -> [(&'static str, &'static str, &'static str); 11] {
    [
        (
            "plan",
            lang.t(
                "Entrar em modo de planejamento antes de editar arquivos",
                "Enter planning mode before editing files",
            ),
            "",
        ),
        (
            "compact",
            lang.t(
                "Compactar o histórico da conversa para liberar contexto",
                "Compact conversation history to free up context",
            ),
            lang.t("[instruções]", "[instructions]"),
        ),
        (
            "clear",
            lang.t(
                "Iniciar uma nova conversa com contexto limpo",
                "Start a new conversation with clean context",
            ),
            lang.t("[nome]", "[name]"),
        ),
        (
            "review",
            lang.t("Revisar alterações de código", "Review code changes"),
            "",
        ),
        (
            "doctor",
            lang.t(
                "Diagnosticar a instalação do Claude Code",
                "Diagnose Claude Code installation",
            ),
            "",
        ),
        (
            "cost",
            lang.t(
                "Mostrar gasto estimado da sessão",
                "Show estimated session cost",
            ),
            "",
        ),
        (
            "context",
            lang.t(
                "Visualizar uso da janela de contexto",
                "View context window usage",
            ),
            "",
        ),
        (
            "model",
            lang.t("Trocar o modelo da conversa", "Switch conversation model"),
            lang.t("[modelo]", "[model]"),
        ),
        (
            "memory",
            lang.t(
                "Editar arquivos de memória CLAUDE.md",
                "Edit CLAUDE.md memory files",
            ),
            "",
        ),
        (
            "init",
            lang.t(
                "Inicializar CLAUDE.md no projeto",
                "Initialize CLAUDE.md in the project",
            ),
            "",
        ),
        (
            "verify",
            lang.t(
                "Verificar alterações ponta a ponta",
                "Verify changes end-to-end",
            ),
            "",
        ),
    ]
}

fn agy_builtins(lang: Language) -> [(&'static str, &'static str); 11] {
    [
        (
            "plan",
            lang.t(
                "Planejar cuidadosamente antes de executar a tarefa",
                "Plan carefully before executing the task",
            ),
        ),
        (
            "artifact",
            lang.t(
                "Abrir artefatos .md desta conversa no leitor lateral",
                "Open .md artifacts from this conversation in the side reader",
            ),
        ),
        (
            "compact",
            lang.t(
                "Compactar a conversa agora para liberar janela de contexto",
                "Compact the conversation now to free up context window",
            ),
        ),
        (
            "goal",
            lang.t(
                "Executar até concluir totalmente o objetivo",
                "Run until the goal is fully achieved",
            ),
        ),
        (
            "schedule",
            lang.t(
                "Agendar uma instrução recorrente ou timer único",
                "Schedule a recurring instruction or one-shot timer",
            ),
        ),
        (
            "browser",
            lang.t(
                "Acionar o agente de navegador para tarefas web",
                "Launch the browser agent for web tasks",
            ),
        ),
        (
            "grill-me",
            lang.t(
                "Entrevista para alinhar um plano ou decisão",
                "Interview to align on a plan or decision",
            ),
        ),
        (
            "teamwork",
            lang.t(
                "Acionar time de agentes para projetos grandes",
                "Launch a team of agents for large projects",
            ),
        ),
        (
            "learn",
            lang.t(
                "Refletir sobre correções recentes e capturar skills ou regras",
                "Reflect on recent fixes and capture skills or rules",
            ),
        ),
        (
            "boost",
            lang.t(
                "Acionar o orquestrador multi-agente para tarefas complexas",
                "Launch the multi-agent orchestrator for complex tasks",
            ),
        ),
        (
            "swarm",
            lang.t(
                "Rodar vários agentes em paralelo na mesma tarefa",
                "Run multiple agents in parallel on the same task",
            ),
        ),
    ]
}

/// Lê comandos e skills localmente (somente leitura) para resposta instantânea no compositor.
#[allow(dead_code)]
pub fn local_commands(provider: Provider, cwd: Option<&Path>) -> Vec<SlashCommand> {
    local_commands_for(Language::PtBr, provider, cwd)
}

/// Lê comandos e skills localmente com descrições de built-ins no idioma informado.
pub fn local_commands_for(
    lang: Language,
    provider: Provider,
    cwd: Option<&Path>,
) -> Vec<SlashCommand> {
    let mut cmds = Vec::new();
    match provider {
        Provider::Claude => {
            // Skills do projeto têm prioridade sobre skills globais e built-ins.
            if let Some(dir) = cwd {
                scan_skills_dir(&dir.join(".claude").join("skills"), &mut cmds);
                scan_markdown_commands_dir(&dir.join(".claude").join("commands"), &mut cmds);
            }
            if let Some(cdir) = claude_dir() {
                scan_skills_dir(&cdir.join("skills"), &mut cmds);
                scan_markdown_commands_dir(&cdir.join("commands"), &mut cmds);
            }
            for (name, desc, hint) in claude_builtins(lang) {
                cmds.push(SlashCommand {
                    name: name.to_string(),
                    description: desc.to_string(),
                    argument_hint: (!hint.is_empty()).then(|| hint.to_string()),
                    aliases: Vec::new(),
                    kind: CommandKind::Builtin,
                });
            }
        }
        Provider::Antigravity => {
            for (name, desc) in agy_builtins(lang) {
                cmds.push(SlashCommand {
                    name: name.to_string(),
                    description: desc.to_string(),
                    argument_hint: None,
                    aliases: Vec::new(),
                    kind: CommandKind::Builtin,
                });
            }
            if let Some(dir) = cwd {
                scan_skills_dir(&dir.join(".gemini").join("skills"), &mut cmds);
                scan_skills_dir(&dir.join(".agent").join("skills"), &mut cmds);
            }
            if let Some(home) = home_dir() {
                scan_skills_dir(
                    &home.join(".gemini").join("config").join("skills"),
                    &mut cmds,
                );
                scan_skills_dir(&home.join(".agents").join("skills"), &mut cmds);
                scan_skills_dir(
                    &home
                        .join(".gemini")
                        .join("antigravity-cli")
                        .join("builtin")
                        .join("skills"),
                    &mut cmds,
                );
            }
        }
        Provider::Opencode => {}
        Provider::Codex => {
            cmds.extend(
                codex_builtins(lang).map(|(name, description, hint)| SlashCommand {
                    name: name.into(),
                    description: description.into(),
                    argument_hint: hint.map(str::to_owned),
                    aliases: Vec::new(),
                    kind: CommandKind::Builtin,
                }),
            );
        }
    }
    dedupe_commands(cmds)
}

/// Mescla uma lista base (ex.: probe global) com skills específicas de um projeto `cwd`.
pub fn merge_project_skills(
    provider: Provider,
    base: &[SlashCommand],
    cwd: Option<&Path>,
) -> Vec<SlashCommand> {
    let Some(dir) = cwd else {
        return base.to_vec();
    };
    let mut project = Vec::new();
    match provider {
        Provider::Claude => {
            scan_skills_dir(&dir.join(".claude").join("skills"), &mut project);
            scan_markdown_commands_dir(&dir.join(".claude").join("commands"), &mut project);
        }
        Provider::Antigravity => {
            scan_skills_dir(&dir.join(".gemini").join("skills"), &mut project);
            scan_skills_dir(&dir.join(".agent").join("skills"), &mut project);
        }
        Provider::Opencode => {}
        Provider::Codex => {}
    }
    if project.is_empty() {
        return base.to_vec();
    }
    project.extend(base.iter().cloned());
    dedupe_commands(project)
}

/// Probe leve do Claude Code: envia apenas `initialize` com `--no-session-persistence` (0 tokens)
/// e lê a lista exata de comandos e skills que o harness expõe.
pub fn probe_claude_commands(cwd: &Path) -> anyhow::Result<Vec<SlashCommand>> {
    let mut cmd = Command::new(crate::sources::probe::resolve_binary("claude"));
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
    ])
    .current_dir(cwd)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    crate::process_job::attach(&child);
    if let Some(mut stdin) = child.stdin.take() {
        let req = json!({
            "type": "control_request",
            "request_id": "prumo-cmd-probe",
            "request": { "subtype": "initialize" },
        })
        .to_string();
        let _ = writeln!(stdin, "{req}");
        let _ = stdin.flush();
        // Mantemos o stdin fechado logo após ler a resposta.
        let mut commands = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) == Some("control_response")
                    && v.pointer("/response/request_id").and_then(Value::as_str)
                        == Some("prumo-cmd-probe")
                {
                    if let Some(resp) = v.pointer("/response/response") {
                        commands = parse_claude_commands(resp);
                    }
                    break;
                }
            }
        }
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Ok(commands);
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(Vec::new())
}

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// Lê `<dir>/*/SKILL.md` (somente leitura) extraindo `name` e `description` do frontmatter.
fn scan_skills_dir(dir: &Path, out: &mut Vec<SlashCommand>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    paths.sort();
    for subdir in paths {
        let skill_file = subdir.join("SKILL.md");
        let Ok(content) = std::fs::read_to_string(&skill_file) else {
            continue;
        };
        let fallback_name = subdir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if let Some(cmd) = parse_skill_markdown(&content, &fallback_name) {
            out.push(cmd);
        }
    }
}

/// Lê `<dir>/*.md` (comandos customizados do Claude em `.claude/commands/`).
fn scan_markdown_commands_dir(dir: &Path, out: &mut Vec<SlashCommand>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    paths.sort();
    for file in paths {
        let Ok(content) = std::fs::read_to_string(&file) else {
            continue;
        };
        let fallback_name = file
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if let Some(cmd) = parse_skill_markdown(&content, &fallback_name) {
            out.push(cmd);
        }
    }
}

/// Extrai `name`, `description` e `argument-hint` de um `SKILL.md` ou `command.md`.
pub fn parse_skill_markdown(content: &str, fallback_name: &str) -> Option<SlashCommand> {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut argument_hint: Option<String> = None;

    let trimmed = content.trim_start_matches('\u{feff}');
    if let Some(after_open) = trimmed
        .strip_prefix("---\r\n")
        .or_else(|| trimmed.strip_prefix("---\n"))
        && let Some(end_idx) = find_frontmatter_end(after_open)
    {
        let fm = &after_open[..end_idx];
        let lines: Vec<&str> = fm.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if let Some((raw_key, raw_val)) = line.split_once(':')
                && !raw_key.starts_with([' ', '\t'])
            {
                let key = raw_key.trim();
                let val = raw_val.trim();
                let parsed_val = if matches!(val, ">" | ">-" | "|" | "|-") {
                    let mut parts = Vec::new();
                    i += 1;
                    while i < lines.len()
                        && (lines[i].starts_with([' ', '\t']) || lines[i].trim().is_empty())
                    {
                        let part = lines[i].trim();
                        if !part.is_empty() {
                            parts.push(part);
                        }
                        i += 1;
                    }
                    parts.join(" ")
                } else {
                    i += 1;
                    unquote_yaml(val).to_string()
                };
                match key {
                    "name" if !parsed_val.is_empty() => name = Some(parsed_val),
                    "description" if !parsed_val.is_empty() => description = Some(parsed_val),
                    "argument-hint" | "argumentHint" if !parsed_val.is_empty() => {
                        argument_hint = Some(parsed_val);
                    }
                    _ => {}
                }
                continue;
            }
            i += 1;
        }
    }

    let final_name = name
        .unwrap_or_else(|| fallback_name.to_string())
        .trim()
        .trim_start_matches('/')
        .to_string();
    if final_name.is_empty() {
        return None;
    }

    let final_desc = description.unwrap_or_else(|| {
        // Sem frontmatter: primeira linha útil de texto do markdown.
        trimmed
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("---"))
            .map(|l| l.trim_start_matches('#').trim().to_string())
            .unwrap_or_default()
    });

    Some(SlashCommand {
        name: final_name,
        description: final_desc,
        argument_hint,
        aliases: Vec::new(),
        kind: CommandKind::Skill,
    })
}

fn find_frontmatter_end(s: &str) -> Option<usize> {
    let mut offset = 0;
    for line in s.split_inclusive('\n') {
        if line.trim() == "---" {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

fn unquote_yaml(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_frontmatter_simples_e_dobrado_de_skill_md() {
        let simple = "---\nname: grill-me\ndescription: \"Entrevista para alinhar o plano.\"\nargument-hint: \"[tema]\"\n---\nCorpo";
        let cmd = parse_skill_markdown(simple, "pasta").unwrap();
        assert_eq!(cmd.name, "grill-me");
        assert_eq!(cmd.description, "Entrevista para alinhar o plano.");
        assert_eq!(cmd.argument_hint.as_deref(), Some("[tema]"));
        assert_eq!(cmd.kind, CommandKind::Skill);

        let folded = "---\nname: jev\ndescription: >-\n  Primeira linha\n  segunda linha.\n---\n";
        let cmd2 = parse_skill_markdown(folded, "fallback").unwrap();
        assert_eq!(cmd2.name, "jev");
        assert_eq!(cmd2.description, "Primeira linha segunda linha.");

        let no_fm = "# Meu comando\nFaz algo útil.";
        let cmd3 = parse_skill_markdown(no_fm, "meu-cmd").unwrap();
        assert_eq!(cmd3.name, "meu-cmd");
        assert_eq!(cmd3.description, "Meu comando");
    }

    #[test]
    fn parse_comandos_do_initialize_do_claude_e_deduplica() {
        let resp = json!({
            "commands": [
                {
                    "name": "clear",
                    "description": "Start fresh",
                    "argumentHint": "[name]",
                    "aliases": ["reset", "new"],
                    "builtin": true
                },
                {
                    "name": "grill-me",
                    "description": "Interview (user)",
                    "argumentHint": ""
                },
                {
                    "name": "GRILL-ME",
                    "description": "Duplicado"
                }
            ]
        });
        let cmds = parse_claude_commands(&resp);
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].name, "clear");
        assert_eq!(cmds[0].kind, CommandKind::Builtin);
        assert_eq!(cmds[0].argument_hint.as_deref(), Some("[name]"));
        assert_eq!(cmds[0].aliases, vec!["reset", "new"]);
        assert_eq!(cmds[1].name, "grill-me");
        assert_eq!(cmds[1].kind, CommandKind::Skill);
        assert_eq!(cmds[1].argument_hint, None);
    }
}
