//! Exibição do comando de um pedido de aprovação do Codex.
//!
//! O `codex app-server` manda o argv juntado com as regras de shell POSIX (aspas simples,
//! aspas duplas com `\\`, `\"`, `\$`), então `C:\Windows` chega como `"C:\\Windows"` e um
//! script com aspas simples vira `'...'"'"'...'`. Aqui o texto é desfeito em argumentos e
//! remontado como se lê no Windows. Só para mostrar: a resposta ao Codex não usa isto.

/// Comando legível. Texto que não segue as regras de shell sai como veio.
pub(super) fn display_command(command: &str) -> String {
    let Some(args) = split_posix(command) else {
        return command.to_owned();
    };
    args.iter()
        .map(|arg| {
            if arg.is_empty() || arg.chars().any(char::is_whitespace) {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Separa como um shell POSIX. `None` com aspas sem fechar ou `\` no fim.
fn split_posix(command: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            '\'' => {
                in_arg = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => current.push(c),
                    }
                }
            }
            '"' => {
                in_arg = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('\\' | '"' | '$' | '`') => current.push(c),
                            '\n' => {}
                            c => {
                                current.push('\\');
                                current.push(c);
                            }
                        },
                        c => current.push(c),
                    }
                }
            }
            '\\' => {
                in_arg = true;
                match chars.next()? {
                    '\n' => {}
                    c => current.push(c),
                }
            }
            c => {
                in_arg = true;
                current.push(c);
            }
        }
    }
    if in_arg {
        args.push(current);
    }
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::display_command;

    #[test]
    fn comando_do_powershell_sai_sem_escapes_de_shell() {
        // Pedidos reais (tests/fixtures/codex/pedidos.ndjson e o ensaio E2E de 16/12/2026).
        assert_eq!(
            display_command(
                r#""C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe" -Command 'echo ola-prumo'"#
            ),
            r#"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -Command "echo ola-prumo""#
        );
        assert_eq!(
            display_command(
                r#""C:\\Windows\\powershell.exe" -Command "Set-Content -LiteralPath 'ola.txt' -Value 'oi'""#
            ),
            r#"C:\Windows\powershell.exe -Command "Set-Content -LiteralPath 'ola.txt' -Value 'oi'""#
        );
        assert_eq!(
            display_command(
                r#"powershell.exe -Command 'Get-Content .\soma.py; exit '"'"'$r'"'"''"#
            ),
            r#"powershell.exe -Command "Get-Content .\soma.py; exit '$r'""#
        );
    }

    #[test]
    fn texto_fora_das_regras_de_shell_sai_como_veio() {
        assert_eq!(display_command(r"aspas 'sem fechar"), r"aspas 'sem fechar");
        assert_eq!(display_command(r"'\\host\share' x"), r"\\host\share x");
    }
}
