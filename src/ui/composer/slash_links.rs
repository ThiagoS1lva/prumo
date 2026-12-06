//! Liga `/comando` e `$skill` digitados no compositor aos comandos reais do provider.
//!
//! O realce só vale para o que o CLI de fato reconhece; qualquer outro `/algo` fica sem estilo.

use crate::chat::session::SlashCommand;
use crate::sources::commands::CommandKind;

/// Comandos e skills do provider da conversa, mais a regra de onde eles valem.
pub(super) struct SlashLinks<'a> {
    pub(super) commands: &'a [SlashCommand],
    /// `false` no Antigravity: só executa `/comando` no começo da mensagem.
    pub(super) anywhere: bool,
}

impl SlashLinks<'_> {
    /// `/nome` é um comando real? No começo vale qualquer um (nome ou alias); fora dele, só skills.
    /// `$nome` é uma skill do Codex.
    fn links(&self, sigil: char, name: &str, at_start: bool) -> bool {
        if !at_start && !self.anywhere {
            return false;
        }
        self.commands.iter().any(|cmd| match sigil {
            '$' => cmd.codex_skill().is_some() && cmd.name == name,
            _ => {
                cmd.codex_skill().is_none()
                    && (at_start || cmd.kind != CommandKind::Builtin)
                    && (cmd.name == name || (at_start && cmd.aliases.iter().any(|a| a == name)))
            }
        })
    }
}

/// Fim (em bytes) do token `/nome` ou `$nome` que começa em `start` de `chunk`, se ele for um
/// comando real. Só depois de espaço (ou no começo do trecho); pontuação final fica de fora.
pub(super) fn linked_token_end(
    chunk: &str,
    start: usize,
    links: &SlashLinks<'_>,
    at_start: bool,
) -> Option<usize> {
    let sigil = chunk[start..]
        .chars()
        .next()
        .filter(|c| matches!(c, '/' | '$'))?;
    if chunk[..start]
        .chars()
        .next_back()
        .is_some_and(|prev| !prev.is_whitespace())
    {
        return None;
    }
    let after = &chunk[start + 1..];
    let word = &after[..after.find(char::is_whitespace).unwrap_or(after.len())];
    let name = word.trim_end_matches(['.', ',', ';', '!', '?', ')']);
    if name.is_empty() || !links.links(sigil, name, at_start) {
        return None;
    }
    Some(start + 1 + name.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::codex_protocol::SkillInvocation;

    fn cmd(name: &str, kind: CommandKind, aliases: &[&str]) -> SlashCommand {
        SlashCommand {
            name: name.into(),
            description: String::new(),
            argument_hint: None,
            aliases: aliases.iter().map(|a| (*a).into()).collect(),
            kind,
        }
    }

    fn lista() -> Vec<SlashCommand> {
        vec![
            cmd("plan", CommandKind::Builtin, &["planejar"]),
            cmd("grill-me", CommandKind::Skill, &[]),
            cmd("pdf:ler", CommandKind::Skill, &[]),
            cmd(
                "revisar",
                CommandKind::CodexSkill(SkillInvocation {
                    name: "revisar".into(),
                    path: "x".into(),
                }),
                &[],
            ),
        ]
    }

    #[test]
    fn so_liga_comandos_reais_e_respeita_a_posicao() {
        let cmds = lista();
        let l = SlashLinks {
            commands: &cmds,
            anywhere: true,
        };
        let end = |t: &str, at_start| linked_token_end(t, 0, &l, at_start);
        assert_eq!(end("/plan", true), Some(5));
        assert_eq!(end("/planejar", true), Some(9));
        assert_eq!(end("/plan.", true), Some(5));
        // Comando nativo só vale no começo; skill vale em qualquer lugar.
        assert_eq!(end("/plan", false), None);
        assert_eq!(end("/grill-me,", false), Some(9));
        assert_eq!(end("/pdf:ler", false), Some(8));
        // Inexistente, caminho e skill do Codex com a barra errada ficam sem estilo.
        assert_eq!(end("/xyz", true), None);
        assert_eq!(end("/usr/bin", true), None);
        assert_eq!(end("/revisar", true), None);
        assert_eq!(end("$revisar", false), Some(8));
        assert_eq!(end("$plan", true), None);
        // Colado a outra palavra não conta.
        assert_eq!(linked_token_end("src/plan", 3, &l, false), None);
    }

    #[test]
    fn antigravity_so_liga_no_comeco() {
        let cmds = lista();
        let l = SlashLinks {
            commands: &cmds,
            anywhere: false,
        };
        assert_eq!(linked_token_end("/plan", 0, &l, true), Some(5));
        assert_eq!(linked_token_end("/grill-me", 0, &l, false), None);
    }
}
