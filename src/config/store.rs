//! Leitura e gravação do `config.toml` sem perder o que o usuário tinha.
//!
//! Um valor inválido (edição à mão, versão mais nova do Prumo) fazia a leitura inteira cair nos
//! padrões, e a próxima gravação apagava projetos, fixadas e arquivadas. Agora a leitura
//! aproveita o que dá, guarda uma cópia do arquivo original e avisa; a gravação passa por um
//! temporário, para um fechamento no meio não deixar o arquivo cortado.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::Config;

/// Ligado quando o arquivo não pôde ser lido nem copiado: gravar por cima perderia o original.
static SAVE_BLOCKED: AtomicBool = AtomicBool::new(false);

/// O que deu errado ao ler o `config.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadProblem {
    /// Mensagem do leitor (TOML ou sistema de arquivos).
    pub error: String,
    /// Linha do erro, quando o TOML informa.
    pub line: Option<usize>,
    /// Cópia do arquivo original; `None` se não deu para copiar (e aí nada é gravado).
    pub backup: Option<PathBuf>,
    /// O resto do arquivo foi aproveitado (o TOML era válido, só alguns valores não).
    pub recovered: bool,
    /// Campos que ficaram de fora (`tool_noise`, `projeto[2]`).
    pub dropped: Vec<String>,
}

/// Lê o arquivo; ausente é a primeira execução (padrões, sem problema).
pub(super) fn load_from(path: &Path) -> (Config, Option<LoadProblem>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
        Err(e) => return (Config::default(), Some(unreadable(e.to_string(), None))),
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => return (Config::default(), Some(problem(path, e.to_string(), None))),
    };
    let error = match toml::from_str::<Config>(&text) {
        Ok(config) => return (config, None),
        Err(e) => e,
    };
    let line = error.span().map(|span| {
        let before = &text.as_bytes()[..span.start.min(text.len())];
        before.iter().filter(|&&b| b == b'\n').count() + 1
    });
    let mut found = problem(path, error.message().to_string(), line);
    let config = match toml::from_str::<toml::Table>(&text) {
        Ok(table) => {
            let (config, dropped) = recover(table);
            found.recovered = true;
            found.dropped = dropped;
            config
        }
        Err(_) => Config::default(),
    };
    (config, Some(found))
}

fn unreadable(error: String, line: Option<usize>) -> LoadProblem {
    LoadProblem {
        error,
        line,
        backup: None,
        recovered: false,
        dropped: Vec::new(),
    }
}

fn problem(path: &Path, error: String, line: Option<usize>) -> LoadProblem {
    LoadProblem {
        backup: backup(path).ok(),
        ..unreadable(error, line)
    }
}

/// `config.invalido-20261213-193000.toml` ao lado do original.
fn backup(path: &Path) -> std::io::Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let target = path.with_file_name(format!("config.invalido-{stamp}.toml"));
    std::fs::copy(path, &target)?;
    Ok(target)
}

/// Monta a config campo a campo: fica cada valor que se lê; nas listas de tabelas
/// (`[[projeto]]`), cada item que se lê.
fn recover(table: toml::Table) -> (Config, Vec<String>) {
    let accepts = |t: &toml::Table| t.clone().try_into::<Config>().is_ok();
    let mut kept = toml::Table::new();
    let mut dropped = Vec::new();
    for (key, value) in table {
        let mut attempt = kept.clone();
        attempt.insert(key.clone(), value.clone());
        if accepts(&attempt) {
            kept = attempt;
            continue;
        }
        let toml::Value::Array(items) = value else {
            dropped.push(key);
            continue;
        };
        let mut good = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let mut attempt = kept.clone();
            let mut list = good.clone();
            list.push(item.clone());
            attempt.insert(key.clone(), toml::Value::Array(list));
            if accepts(&attempt) {
                good.push(item);
            } else {
                dropped.push(format!("{key}[{i}]"));
            }
        }
        if !good.is_empty() {
            kept.insert(key, toml::Value::Array(good));
        }
    }
    (kept.try_into().unwrap_or_default(), dropped)
}

/// Bloqueia a gravação quando a leitura falhou sem cópia do original.
pub(super) fn guard(problem: Option<&LoadProblem>) {
    if problem.is_some_and(|p| p.backup.is_none()) {
        SAVE_BLOCKED.store(true, Ordering::Relaxed);
    }
}

/// Grava num temporário ao lado e troca pelo original.
pub(super) fn save_to(config: &Config, path: &Path) -> anyhow::Result<()> {
    if SAVE_BLOCKED.load(Ordering::Relaxed) {
        anyhow::bail!("o config.toml não pôde ser lido nem copiado; corrija o arquivo e reabra");
    }
    let text = toml::to_string_pretty(config)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_file_name("config.toml.tmp");
    let written = std::fs::File::create(&tmp).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pasta(nome: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "prumo-config-store-{nome}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn com_projetos() -> Config {
        let mut config = Config::default();
        for p in [r"C:\projeto-exemplo", r"C:\outro-projeto"] {
            config.add_project(Path::new(p));
        }
        config.pinned.push("claude:conversa-a".into());
        config
    }

    #[test]
    fn valor_invalido_perde_so_o_campo_e_guarda_copia() {
        let dir = pasta("campo");
        let path = dir.join("config.toml");
        let texto = toml::to_string_pretty(&com_projetos())
            .unwrap()
            .replace("tool_noise = \"show_all\"", "tool_noise = \"zen2\"");
        std::fs::write(&path, &texto).unwrap();

        let (config, problema) = load_from(&path);
        let problema = problema.expect("avisa");
        assert_eq!(config.projects.len(), 2);
        assert_eq!(config.pinned, ["claude:conversa-a"]);
        assert!(problema.recovered);
        assert_eq!(problema.dropped, ["tool_noise"]);
        assert!(problema.line.is_some());
        let copia = problema.backup.expect("copia");
        assert_eq!(std::fs::read_to_string(copia).unwrap(), texto);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn projeto_invalido_sai_sozinho() {
        let dir = pasta("projeto");
        let path = dir.join("config.toml");
        let texto = "[[projeto]]\npath = \"C:/projeto-exemplo\"\n\n\
                     [[projeto]]\npath = \"C:/outro-projeto\"\ngithub = \"talvez\"\n";
        std::fs::write(&path, texto).unwrap();

        let (config, problema) = load_from(&path);
        assert_eq!(config.projects.len(), 1);
        assert_eq!(config.projects[0].path, Path::new("C:/projeto-exemplo"));
        assert_eq!(problema.unwrap().dropped, ["projeto[1]"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn toml_quebrado_usa_padroes_mas_guarda_o_original() {
        let dir = pasta("quebrado");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[[projeto]\npath = ").unwrap();

        let (config, problema) = load_from(&path);
        let problema = problema.unwrap();
        assert_eq!(config, Config::default());
        assert!(!problema.recovered);
        assert!(problema.backup.is_some_and(|b| b.is_file()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sem_arquivo_e_primeira_execucao() {
        let dir = pasta("ausente");
        let (config, problema) = load_from(&dir.join("config.toml"));
        assert_eq!(config, Config::default());
        assert!(problema.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gravacao_passa_por_temporario_e_volta_igual() {
        let dir = pasta("grava");
        let path = dir.join("sub").join("config.toml");
        let config = com_projetos();
        save_to(&config, &path).unwrap();
        save_to(&config, &path).unwrap();
        assert!(!path.with_file_name("config.toml.tmp").exists());
        let (lido, problema) = load_from(&path);
        assert!(problema.is_none());
        assert_eq!(lido, config);
        let _ = std::fs::remove_dir_all(dir);
    }
}
