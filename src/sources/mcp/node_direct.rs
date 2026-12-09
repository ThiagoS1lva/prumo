//! Troca `npx -y <pacote>` por `node <entrypoint>` quando o pacote já está instalado
//! globalmente (`npm i -g`).
//!
//! Cada MCP por `npx` abre dois `node.exe` (o `npx-cli.js` e o servidor de verdade); chamando
//! o `node` direto sobra um. Aqui fica só a conversão, pura e testável: quem chama informa a
//! pasta global (`npm root -g`) e decide onde usar o resultado. Nada é gravado na config do
//! usuário.
//!
//! Na dúvida (versão pedida diferente da instalada, `bin` ambíguo, entrypoint ausente) devolve
//! `None` e o servidor continua com o `npx`.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::McpTransport;

/// Pacote pedido no `npx`, separado da versão (`@org/pkg@1.2.3` → `@org/pkg` e `1.2.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageSpec {
    name: String,
    version: Option<String>,
}

fn is_npx(command: &str) -> bool {
    let file = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let stem = file.to_ascii_lowercase();
    let stem = stem
        .strip_suffix(".cmd")
        .or_else(|| stem.strip_suffix(".exe"))
        .or_else(|| stem.strip_suffix(".bat"))
        .unwrap_or(&stem);
    stem == "npx"
}

fn parse_spec(spec: &str) -> Option<PackageSpec> {
    // O `@` de escopo está na posição 0; o da versão é o último `@` depois do nome.
    let at = spec.rfind('@').filter(|&i| i > 0);
    let (name, version) = match at {
        Some(i) => (&spec[..i], Some(&spec[i + 1..])),
        None => (spec, None),
    };
    if name.is_empty() || (name.contains(['/', '\\']) && !name.starts_with('@')) {
        return None;
    }
    if name.starts_with('@') && name.matches('/').count() != 1 {
        return None;
    }
    Some(PackageSpec {
        name: name.to_string(),
        version: version
            .filter(|v| !v.is_empty() && *v != "latest")
            .map(str::to_string),
    })
}

/// Acha o pacote e os argumentos que sobram para o servidor. Só aceita as opções simples do
/// `npx` (`-y`, `--yes`, `--no-install`...); `--package`/`-p`, `-c` e afins ficam de fora.
fn split_npx_args(args: &[String]) -> Option<(PackageSpec, &[String])> {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "-y" | "--yes" | "--no-install" | "--prefer-offline" | "-q" | "--quiet" => i += 1,
            a if a.starts_with('-') => return None,
            a => return Some((parse_spec(a)?, &args[i + 1..])),
        }
    }
    None
}

/// Caminho do arquivo executado pelo `bin` do pacote.
fn entrypoint(pkg_dir: &Path, manifest: &Value, name: &str) -> Option<PathBuf> {
    let rel = match manifest.get("bin")? {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            let short = name.rsplit('/').next().unwrap_or(name);
            match map.get(short).or_else(|| {
                if map.len() == 1 {
                    map.values().next()
                } else {
                    None
                }
            }) {
                Some(Value::String(s)) => s.clone(),
                _ => return None,
            }
        }
        _ => return None,
    };
    let path = pkg_dir.join(rel.trim_start_matches("./"));
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    // Só o que o `node` executa: um `.cmd` ou binário nativo precisa do próprio shim.
    if !matches!(ext.as_str(), "js" | "mjs" | "cjs") || !path.is_file() {
        return None;
    }
    Some(path)
}

/// Versão pedida (`pkg@1.2.3`, `pkg@1`) compatível com a instalada? Só prefixo exato por
/// segmentos: intervalos e tags (`^1`, `next`) contam como incompatíveis.
fn version_matches(wanted: &str, installed: &str) -> bool {
    wanted == installed
        || installed
            .strip_prefix(wanted)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Converte um servidor `npx` em `node <entrypoint>`. `global_root` é a saída de `npm root -g`.
/// Devolve `None` quando o servidor não é `npx` ou não dá para trocar com segurança.
pub fn resolve_node_direct(transport: &McpTransport, global_root: &Path) -> Option<McpTransport> {
    let McpTransport::Stdio { command, args, env } = transport else {
        return None;
    };
    if !is_npx(command) {
        return None;
    }
    let (spec, rest) = split_npx_args(args)?;
    let pkg_dir = spec
        .name
        .split('/')
        .fold(global_root.to_path_buf(), |dir, part| dir.join(part));
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(pkg_dir.join("package.json")).ok()?).ok()?;
    if let Some(wanted) = &spec.version {
        let installed = manifest.get("version")?.as_str()?;
        if !version_matches(wanted, installed) {
            return None;
        }
    }
    let entry = entrypoint(&pkg_dir, &manifest, &spec.name)?;
    let mut new_args = vec![entry.to_string_lossy().into_owned()];
    new_args.extend(rest.iter().cloned());
    Some(McpTransport::Stdio {
        command: "node".into(),
        args: new_args,
        env: env.clone(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Pasta global falsa com `<root>/<pacote>/package.json` e o entrypoint.
    struct Fake {
        root: PathBuf,
    }

    impl Fake {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("prumo-node-direct-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn install(&self, name: &str, manifest: &str, files: &[&str]) {
            let dir = name.split('/').fold(self.root.clone(), |d, p| d.join(p));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("package.json"), manifest).unwrap();
            for f in files {
                let path = dir.join(f);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "// servidor").unwrap();
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn npx(args: &[&str]) -> McpTransport {
        McpTransport::Stdio {
            command: "npx.cmd".into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: BTreeMap::from([("CHAVE".to_string(), "valor".to_string())]),
        }
    }

    fn stdio(t: &McpTransport) -> (&str, &[String], &BTreeMap<String, String>) {
        let McpTransport::Stdio { command, args, env } = t else {
            panic!("esperava stdio");
        };
        (command, args, env)
    }

    #[test]
    fn troca_npx_por_node_com_pacote_com_escopo() {
        let fake = Fake::new("escopo");
        fake.install(
            "@org/pkg-exemplo",
            r#"{"version":"1.2.3","bin":{"pkg-exemplo":"dist/index.js"}}"#,
            &["dist/index.js"],
        );
        let out = resolve_node_direct(&npx(&["-y", "@org/pkg-exemplo", "--flag", "x"]), &fake.root)
            .expect("deveria trocar");
        let (cmd, args, env) = stdio(&out);
        assert_eq!(cmd, "node");
        assert!(args[0].ends_with("index.js"), "{args:?}");
        assert_eq!(&args[1..], ["--flag", "x"]);
        assert_eq!(env.get("CHAVE").map(String::as_str), Some("valor"));
    }

    #[test]
    fn bin_em_texto_e_versao_compativel() {
        let fake = Fake::new("texto");
        fake.install(
            "pkg-exemplo",
            r#"{"version":"2.0.5","bin":"./cli.js"}"#,
            &["cli.js"],
        );
        assert!(resolve_node_direct(&npx(&["-y", "pkg-exemplo@2"]), &fake.root).is_some());
        assert!(resolve_node_direct(&npx(&["pkg-exemplo@2.0.5"]), &fake.root).is_some());
        assert!(resolve_node_direct(&npx(&["pkg-exemplo@latest"]), &fake.root).is_some());
    }

    #[test]
    fn versao_diferente_mantem_o_npx() {
        let fake = Fake::new("versao");
        fake.install(
            "pkg-exemplo",
            r#"{"version":"2.0.5","bin":"cli.js"}"#,
            &["cli.js"],
        );
        for spec in [
            "pkg-exemplo@3",
            "pkg-exemplo@2.1",
            "pkg-exemplo@^2",
            "pkg-exemplo@next",
        ] {
            assert!(
                resolve_node_direct(&npx(&["-y", spec]), &fake.root).is_none(),
                "{spec}"
            );
        }
    }

    #[test]
    fn casos_sem_troca_segura() {
        let fake = Fake::new("sem-troca");
        // Não instalado.
        assert!(resolve_node_direct(&npx(&["-y", "pkg-ausente"]), &fake.root).is_none());
        // Entrypoint não existe.
        fake.install(
            "sem-arquivo",
            r#"{"version":"1.0.0","bin":"nao-existe.js"}"#,
            &[],
        );
        assert!(resolve_node_direct(&npx(&["-y", "sem-arquivo"]), &fake.root).is_none());
        // `bin` com vários executáveis, nenhum com o nome do pacote.
        fake.install(
            "varios",
            r#"{"version":"1.0.0","bin":{"a":"a.js","b":"b.js"}}"#,
            &["a.js", "b.js"],
        );
        assert!(resolve_node_direct(&npx(&["-y", "varios"]), &fake.root).is_none());
        // Binário nativo, não JavaScript.
        fake.install(
            "nativo",
            r#"{"version":"1.0.0","bin":"bin/tool.exe"}"#,
            &["bin/tool.exe"],
        );
        assert!(resolve_node_direct(&npx(&["-y", "nativo"]), &fake.root).is_none());
        // Opção do `npx` que não sabemos reproduzir.
        fake.install("ok", r#"{"version":"1.0.0","bin":"i.js"}"#, &["i.js"]);
        assert!(resolve_node_direct(&npx(&["-y", "-p", "outro", "ok"]), &fake.root).is_none());
        // Sem pacote nos args.
        assert!(resolve_node_direct(&npx(&["-y"]), &fake.root).is_none());
    }

    #[test]
    fn so_converte_stdio_de_npx() {
        let fake = Fake::new("nao-npx");
        fake.install("ok", r#"{"version":"1.0.0","bin":"i.js"}"#, &["i.js"]);
        let outro = McpTransport::Stdio {
            command: "python".into(),
            args: vec!["ok".into()],
            env: BTreeMap::new(),
        };
        assert!(resolve_node_direct(&outro, &fake.root).is_none());
        let http = McpTransport::Http {
            url: "https://exemplo.test/mcp".into(),
            headers: BTreeMap::new(),
        };
        assert!(resolve_node_direct(&http, &fake.root).is_none());
        // Variações do nome do comando.
        for cmd in ["npx", "NPX.CMD", r"C:\Program Files\nodejs\npx.cmd"] {
            let t = McpTransport::Stdio {
                command: cmd.into(),
                args: vec!["-y".into(), "ok".into()],
                env: BTreeMap::new(),
            };
            assert!(resolve_node_direct(&t, &fake.root).is_some(), "{cmd}");
        }
    }

    #[test]
    fn parse_spec_separa_escopo_e_versao() {
        assert_eq!(
            parse_spec("@org/pkg@1.2.3"),
            Some(PackageSpec {
                name: "@org/pkg".into(),
                version: Some("1.2.3".into())
            })
        );
        assert_eq!(
            parse_spec("@org/pkg"),
            Some(PackageSpec {
                name: "@org/pkg".into(),
                version: None
            })
        );
        assert_eq!(parse_spec("./local"), None);
        assert_eq!(parse_spec("@so-escopo"), None);
    }
}
