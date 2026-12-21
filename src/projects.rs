//! Agrupa as threads nos projetos (pastas adicionadas pelo usuário) e sugere pastas novas.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::config::ProjectConfig;
use crate::model::Thread;

/// Caminho normalizado para comparar no Windows: minúsculas, `\` e sem barra no fim.
pub fn norm(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\").to_lowercase();
    s.trim_end_matches('\\').to_string()
}

/// `cwd` está dentro de `dir` (ou é a própria pasta)?
pub fn is_within(cwd: &str, dir: &str) -> bool {
    cwd == dir || (cwd.starts_with(dir) && cwd[dir.len()..].starts_with('\\'))
}

#[derive(Debug, Clone)]
pub struct ProjectView {
    /// Índice em `Config::projects`.
    pub config_index: usize,
    pub name: String,
    pub path: PathBuf,
    pub collapsed: bool,
    /// Mais recentes primeiro.
    pub threads: Vec<Thread>,
    pub last_activity: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub path: PathBuf,
    pub thread_count: usize,
    pub last_activity: DateTime<Utc>,
}

pub fn project_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Monta os projetos com suas threads. Cada thread vai para o projeto mais específico que a
/// contém (o de caminho mais longo). Projetos ordenados por última atividade.
#[cfg(test)]
pub fn group(projects: &[ProjectConfig], threads: &[Thread], manual: bool) -> Vec<ProjectView> {
    group_with(projects, threads, manual, |_| None)
}

pub fn group_with<'a>(
    projects: &[ProjectConfig],
    threads: &[Thread],
    manual: bool,
    logical_project: impl Fn(&Thread) -> Option<&'a Path>,
) -> Vec<ProjectView> {
    let keys: Vec<String> = projects.iter().map(|p| norm(&p.path)).collect();
    let mut views: Vec<ProjectView> = projects
        .iter()
        .enumerate()
        .map(|(i, p)| ProjectView {
            config_index: i,
            name: project_name(&p.path),
            path: p.path.clone(),
            collapsed: p.collapsed,
            threads: Vec::new(),
            last_activity: None,
        })
        .collect();

    for t in threads {
        let project = logical_project(t).map(norm);
        let index = project
            .as_ref()
            .and_then(|path| keys.iter().position(|key| key == path))
            .or_else(|| owner(&norm(&t.cwd), &keys));
        if let Some(i) = index {
            views[i].threads.push(t.clone());
        }
    }
    for v in &mut views {
        v.threads
            .sort_by_key(|t| std::cmp::Reverse(t.last_activity));
        v.last_activity = v.threads.first().map(|t| t.last_activity);
    }
    if manual {
        return views;
    }
    // Projetos sem threads vão para o fim, em ordem alfabética.
    views.sort_by(|a, b| {
        b.last_activity
            .cmp(&a.last_activity)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    views
}

fn owner(cwd: &str, keys: &[String]) -> Option<usize> {
    keys.iter()
        .enumerate()
        .filter(|(_, k)| is_within(cwd, k))
        .max_by_key(|(_, k)| k.len())
        .map(|(i, _)| i)
}

/// Pastas com conversas que não pertencem a nenhum projeto, mais recentes primeiro. Ignora as
/// pastas em `ignored` (sondagem, temporários) e as que não existem mais.
pub fn suggestions(
    projects: &[ProjectConfig],
    threads: &[Thread],
    ignored: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
) -> Vec<Suggestion> {
    let keys: Vec<String> = projects.iter().map(|p| norm(&p.path)).collect();
    let ignored: Vec<String> = ignored.iter().map(|p| norm(p)).collect();
    let mut by_dir: HashMap<String, Suggestion> = HashMap::new();
    for t in threads {
        let key = norm(&t.cwd);
        if owner(&key, &keys).is_some() || ignored.iter().any(|i| is_within(&key, i)) {
            continue;
        }
        let entry = by_dir.entry(key).or_insert_with(|| Suggestion {
            path: t.cwd.clone(),
            thread_count: 0,
            last_activity: t.last_activity,
        });
        entry.thread_count += 1;
        entry.last_activity = entry.last_activity.max(t.last_activity);
    }
    let mut list: Vec<Suggestion> = by_dir.into_values().filter(|s| exists(&s.path)).collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.last_activity));
    list
}

/// Conversas de um projeto já separadas para desenhar: fixadas primeiro, depois as normais; as
/// arquivadas à parte. Cada grupo mantém a ordem de entrada (mais recentes primeiro).
#[derive(Debug, Default)]
pub struct Listing<'a> {
    pub pinned: Vec<&'a Thread>,
    pub normal: Vec<&'a Thread>,
    pub archived: Vec<&'a Thread>,
}

/// Separa as conversas e aplica a busca (sem diferenciar maiúsculas nem acentos).
pub fn arrange<'a>(
    threads: &'a [Thread],
    pinned: &HashSet<String>,
    archived: &HashSet<String>,
    query: &str,
) -> Listing<'a> {
    let query = fold(query.trim());
    let mut listing = Listing::default();
    for t in threads {
        if !query.is_empty() && !fold(&t.title).contains(&query) {
            continue;
        }
        let key = t.key();
        if archived.contains(&key) {
            listing.archived.push(t);
        } else if pinned.contains(&key) {
            listing.pinned.push(t);
        } else {
            listing.normal.push(t);
        }
    }
    listing
}

/// Minúsculas e sem acentos, para a busca: "Análise" casa com "analise".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;
    use chrono::{Duration, TimeZone};

    fn t(id: &str, cwd: &str, horas_atras: i64) -> Thread {
        let base = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        Thread {
            provider: Provider::Claude,
            account_id: None,
            id: id.into(),
            title: id.into(),
            cwd: PathBuf::from(cwd),
            created_at: None,
            last_activity: base - Duration::hours(horas_atras),
            model: None,
            cost_usd: None,
            work_dir: None,
        }
    }

    fn p(path: &str) -> ProjectConfig {
        ProjectConfig {
            path: PathBuf::from(path),
            collapsed: false,
            mcp_disabled: Vec::new(),
            mcp_enabled: Vec::new(),
            skills_disabled: Vec::new(),
            github: None,
            agy_account: None,
        }
    }

    #[test]
    fn normaliza_caminhos_do_windows() {
        assert_eq!(norm(Path::new(r"D:\Docs\X\")), r"d:\docs\x");
        assert_eq!(norm(Path::new("D:/Docs/X")), r"d:\docs\x");
    }

    #[test]
    fn thread_vai_para_o_projeto_mais_especifico() {
        let projetos = [p(r"D:\GitHub"), p(r"D:\GitHub\prumo")];
        let threads = [
            t("a", r"d:\github\prumo\src", 1),
            t("b", r"D:\GitHub\outro", 2),
            t("c", r"D:\GitHub\prumo-velho", 3),
            t("d", r"C:\fora", 0),
        ];
        let views = group(&projetos, &threads, false);
        let manual = group(&projetos, &threads, true);
        assert_eq!(manual[0].name, "GitHub");
        let prumo = views.iter().find(|v| v.name == "prumo").unwrap();
        let github = views.iter().find(|v| v.name == "GitHub").unwrap();
        assert_eq!(
            prumo.threads.iter().map(|t| &t.id[..]).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(
            github.threads.iter().map(|t| &t.id[..]).collect::<Vec<_>>(),
            ["b", "c"]
        );
        // "prumo" tem a atividade mais recente.
        assert_eq!(views[0].name, "prumo");
    }

    #[test]
    fn sugestoes_ignoram_projetos_pastas_ignoradas_e_inexistentes() {
        let projetos = [p(r"D:\GitHub\prumo")];
        let threads = [
            t("a", r"D:\GitHub\prumo", 1),
            t("b", r"D:\GitHub\rio", 5),
            t("c", r"D:\GitHub\rio", 2),
            t("d", r"C:\Temp\x", 0),
            t("e", r"D:\Sumiu", 0),
        ];
        let lista = suggestions(&projetos, &threads, &[PathBuf::from(r"C:\Temp")], |p| {
            !p.ends_with("Sumiu")
        });
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0].path, PathBuf::from(r"D:\GitHub\rio"));
        assert_eq!(lista[0].thread_count, 2);
    }

    #[test]
    fn busca_ignora_acentos_e_maiusculas() {
        assert_eq!(fold("Análise de AÇÃO"), "analise de acao");
    }

    #[test]
    fn arrange_separa_fixadas_normais_e_arquivadas_e_filtra() {
        let mut a = t("a", "D:/x", 1);
        a.title = "Revisar merge".into();
        let mut b = t("b", "D:/x", 2);
        b.title = "Análise do HAR".into();
        let mut c = t("c", "D:/x", 3);
        c.title = "Plano de análise".into();
        let threads = [a, b, c];
        let pinned: HashSet<String> = ["claude:c".to_string()].into();
        let archived: HashSet<String> = ["claude:a".to_string()].into();

        let tudo = arrange(&threads, &pinned, &archived, "");
        assert_eq!(
            tudo.pinned.iter().map(|t| &t.id[..]).collect::<Vec<_>>(),
            ["c"]
        );
        assert_eq!(
            tudo.normal.iter().map(|t| &t.id[..]).collect::<Vec<_>>(),
            ["b"]
        );
        assert_eq!(
            tudo.archived.iter().map(|t| &t.id[..]).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(tudo.pinned.len() + tudo.normal.len(), 2);

        let busca = arrange(&threads, &pinned, &archived, "  ANALISE ");
        assert_eq!(busca.pinned.len() + busca.normal.len(), 2);
        assert!(busca.archived.is_empty());
        let nada = arrange(&threads, &pinned, &archived, "inexistente");
        assert!(nada.pinned.is_empty() && nada.normal.is_empty() && nada.archived.is_empty());
    }
}
