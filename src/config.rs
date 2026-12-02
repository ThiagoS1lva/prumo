//! Configuração por máquina em `%APPDATA%\prumo\config.toml`. A geometria da janela fica com a
//! persistência do eframe.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_refresh_minutes")]
    pub refresh_minutes: u64,
    /// Notificações do Windows quando uma janela passa do ritmo ou está quase no fim.
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// Conversas fixadas no topo do projeto (chaves de `Thread::key`).
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Conversas arquivadas: somem da lista, mas continuam na busca.
    #[serde(default)]
    pub archived: Vec<String>,
    #[serde(default, rename = "projeto")]
    pub projects: Vec<ProjectConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub path: PathBuf,
    #[serde(default)]
    pub collapsed: bool,
}

fn default_refresh_minutes() -> u64 {
    5
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            refresh_minutes: default_refresh_minutes(),
            notifications: true,
            pinned: Vec::new(),
            archived: Vec::new(),
            projects: Vec::new(),
        }
    }
}

/// `%APPDATA%\prumo`.
pub fn config_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("prumo"))
}

/// `%LOCALAPPDATA%\prumo\sonda`: pasta onde rodam as sondagens de `/usage`. A sondagem do Claude
/// usa `--no-session-persistence`, mas a pasta continua ignorada na sidebar por segurança.
pub fn probe_dir() -> PathBuf {
    let dir = directories::BaseDirs::new()
        .map(|b| b.data_local_dir().join("prumo").join("sonda"))
        .unwrap_or_else(|| std::env::temp_dir().join("prumo-sonda"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

impl Config {
    pub fn load() -> Self {
        config_dir()
            .map(|d| d.join("config.toml"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let dir =
            config_dir().ok_or_else(|| anyhow::anyhow!("pasta de configuração não encontrada"))?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("config.toml"), toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Liga ou desliga a chave na lista (fixar/arquivar).
    pub fn toggle(list: &mut Vec<String>, key: &str) {
        if let Some(i) = list.iter().position(|k| k == key) {
            list.remove(i);
        } else {
            list.push(key.to_string());
        }
    }

    /// Adiciona um projeto, se ainda não existir. Devolve `true` se adicionou.
    pub fn add_project(&mut self, path: &Path) -> bool {
        let key = crate::projects::norm(path);
        if self
            .projects
            .iter()
            .any(|p| crate::projects::norm(&p.path) == key)
        {
            return false;
        }
        self.projects.push(ProjectConfig {
            path: path.to_path_buf(),
            collapsed: false,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta_pelo_toml() {
        let mut cfg = Config::default();
        assert!(cfg.add_project(Path::new(r"D:\Documents\GitHub\prumo")));
        assert!(!cfg.add_project(Path::new(r"d:/documents/github/prumo/")));
        cfg.projects[0].collapsed = true;
        Config::toggle(&mut cfg.pinned, "claude:a");
        Config::toggle(&mut cfg.archived, "antigravity:b");
        Config::toggle(&mut cfg.archived, "antigravity:c");
        Config::toggle(&mut cfg.archived, "antigravity:b");
        assert_eq!(cfg.archived, ["antigravity:c"]);
        let texto = toml::to_string_pretty(&cfg).unwrap();
        let lido: Config = toml::from_str(&texto).unwrap();
        assert_eq!(lido, cfg);
    }

    #[test]
    fn arquivo_vazio_usa_padroes() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg, Config::default());
    }
}
