//! Argumentos compartilhados com o diagnóstico. Ele nunca passa o nome de um servidor.
pub const AUTH: [&str; 2] = ["auth", "login"];
pub fn mcp(name: &str) -> [&str; 3] {
    ["mcp", "login", name]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{agy_accounts, codex_bin, opencode_bin, probe};
    use std::{path::PathBuf, time::Duration};

    fn help(binary: PathBuf, subcommand: &[&str]) -> String {
        let mut args = subcommand.to_vec();
        args.push("--help");
        let out = probe::run_raw(
            &binary.to_string_lossy(),
            &args,
            &std::env::temp_dir(),
            Duration::from_secs(30),
        )
        .expect("executar a ajuda do CLI");
        assert!(
            out.success,
            "ajuda de {subcommand:?} saiu com {:?}",
            out.code
        );
        format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase()
    }

    #[test]
    #[ignore = "requer os quatro CLIs instalados e roda apenas --help"]
    fn dados_reais_interface_login() {
        let claude = probe::resolve_binary("claude");
        let codex = codex_bin::find(None).expect("Codex instalado");
        let opencode = opencode_bin::find(None).expect("OpenCode instalado");
        let [group, action, _] = mcp("supabase-app");
        assert_eq!([group, action], ["mcp", "login"]);
        for (cli, binary) in [("claude", claude.clone()), ("codex", codex)] {
            let text = help(binary, &[group, action]);
            assert!(
                text.contains("mcp login") && text.contains("<name>"),
                "{cli} mcp login precisa aceitar o nome"
            );
        }
        assert_eq!(AUTH, ["auth", "login"]);
        for (cli, binary) in [("claude", claude), ("opencode", opencode)] {
            assert!(
                help(binary, &AUTH).contains("auth login"),
                "{cli} auth login ausente"
            );
        }
        let text = help(probe::resolve_binary("agy"), &["acp"]);
        for arg in agy_accounts::login_args(Some("projeto-exemplo"))
            .iter()
            .filter(|a| a.starts_with("--"))
        {
            assert!(
                text.split_whitespace().any(|word| word == arg),
                "agy acp não anuncia {arg}"
            );
        }
    }
}
