//! Em qual worktree do projeto cada conversa aparece na sidebar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::PrumoApp;
use crate::config::WorktreeBinding;
use crate::model::Thread;
use crate::projects::{is_within, norm};
use crate::sources::git::worktrees::{Inventory, Worktree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Head {
    Branch(String),
    Detached,
    /// O inventário do Git ainda não chegou ou falhou.
    Unknown,
}

/// Lugar de uma conversa fora da pasta principal (sem entrada = pasta principal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Tree { path: PathBuf, head: Head },
    Removed,
}

/// Worktree mais específica que contém a pasta.
fn containing<'a>(list: &'a Inventory, dir: &Path) -> Option<&'a Worktree> {
    let key = norm(dir);
    list.trees
        .iter()
        .filter(|tree| !tree.missing && is_within(&key, &norm(&tree.path)))
        .max_by_key(|tree| tree.path.as_os_str().len())
}

fn place(
    project: &Path,
    cwd: &Path,
    work_dir: Option<&Path>,
    binding: Option<&WorktreeBinding>,
    inventory: Option<&Inventory>,
) -> Option<Place> {
    let folder = binding.map_or(cwd, |b| {
        if b.checkout.as_os_str().is_empty() {
            &b.path
        } else {
            &b.checkout
        }
    });
    let Some(list) = inventory else {
        // Sem inventário não dá para dizer que a pasta sumiu: mantém o grupo pelo vínculo.
        return binding.map(|_| Place::Tree {
            path: folder.to_path_buf(),
            head: Head::Unknown,
        });
    };
    // O agente mudou de worktree: vale a pasta atual dele. Subpasta da inicial não conta, senão
    // uma worktree removida de dentro do projeto cairia na pasta principal.
    let moved = work_dir
        .filter(|dir| !is_within(&norm(dir), &norm(folder)))
        .and_then(|dir| containing(list, dir));
    let tree = if let Some(tree) = moved {
        tree
    } else if let Some(binding) = binding {
        // O vínculo pede a pasta exata: uma worktree removida de dentro do projeto cairia na
        // pasta principal se bastasse estar contida nela.
        let found = (norm(&list.common) == norm(&binding.common))
            .then(|| list.find_checkout(folder))
            .flatten();
        let Some(tree) = found else {
            return Some(Place::Removed);
        };
        tree
    } else {
        containing(list, folder)?
    };
    // A árvore que contém o projeto cadastrado é a base dele, mesmo que seja uma worktree.
    if tree.main || is_within(&norm(project), &norm(&tree.path)) {
        return None;
    }
    Some(Place::Tree {
        path: tree.path.clone(),
        head: tree.branch.clone().map_or(Head::Detached, Head::Branch),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind<'a> {
    Main,
    Tree(&'a Path, &'a Head),
    Removed,
}

impl Kind<'_> {
    /// Chave do grupo em `show_more` e no estado de recolhido.
    pub(crate) fn key(&self, project: &Path) -> PathBuf {
        match self {
            Self::Main => project.to_path_buf(),
            Self::Tree(path, _) => path.to_path_buf(),
            // `<` e `>` não existem em nomes do Windows: não colide com uma pasta real.
            Self::Removed => project.join("<removidas>"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Section<'a> {
    pub kind: Kind<'a>,
    pub threads: Vec<&'a Thread>,
}

/// Divide as conversas (mais recentes primeiro): pasta principal, worktrees por atividade e, no
/// fim, as de worktrees removidas. Só entram grupos com conversa.
pub(crate) fn sections<'a>(
    threads: impl IntoIterator<Item = &'a Thread>,
    places: &'a HashMap<String, Place>,
) -> Vec<Section<'a>> {
    let mut main = Vec::new();
    let mut removed = Vec::new();
    let mut trees: Vec<(String, Section<'a>)> = Vec::new();
    for thread in threads {
        match places.get(&thread.key()) {
            None => main.push(thread),
            Some(Place::Removed) => removed.push(thread),
            Some(Place::Tree { path, head }) => {
                let key = norm(path);
                if let Some((_, section)) = trees.iter_mut().find(|(k, _)| *k == key) {
                    section.threads.push(thread);
                } else {
                    let kind = Kind::Tree(path, head);
                    let threads = vec![thread];
                    trees.push((key, Section { kind, threads }));
                }
            }
        }
    }
    std::iter::once(Section {
        kind: Kind::Main,
        threads: main,
    })
    .chain(trees.into_iter().map(|(_, section)| section))
    .chain(std::iter::once(Section {
        kind: Kind::Removed,
        threads: removed,
    }))
    .filter(|section| !section.threads.is_empty())
    .collect()
}

impl PrumoApp {
    /// Recalcula o grupo de cada conversa. Roda no `regroup`, não a cada quadro.
    pub(in crate::app) fn place_threads(&mut self) {
        let mut places = HashMap::new();
        for view in &self.views {
            let inventory = self.worktrees.inventory(&view.path);
            for thread in &view.threads {
                let key = thread.key();
                let binding = self.config.worktree_bindings.get(&key);
                let work_dir = thread.work_dir.as_deref();
                if let Some(place) = place(&view.path, &thread.cwd, work_dir, binding, inventory) {
                    places.insert(key, place);
                }
            }
        }
        self.worktrees.places = places;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;

    const PROJETO: &str = r"C:\proj";

    fn arvore(path: &str, branch: Option<&str>, main: bool) -> Worktree {
        Worktree {
            path: path.into(),
            branch: branch.map(Into::into),
            main,
            locked: false,
            missing: false,
            git_link: None,
        }
    }

    fn inventario() -> Inventory {
        let mut sumida = arvore(r"C:\sumida", Some("sumida"), false);
        sumida.missing = true;
        Inventory {
            common: r"C:\proj\.git".into(),
            trees: vec![
                arvore(PROJETO, Some("main"), true),
                arvore(r"C:\irma", Some("tarefa"), false),
                arvore(r"C:\proj\.claude\worktrees\x", None, false),
                sumida,
            ],
        }
    }

    fn vinculo(checkout: &str) -> WorktreeBinding {
        WorktreeBinding {
            project: PROJETO.into(),
            path: checkout.into(),
            common: r"C:\proj\.git".into(),
            checkout: checkout.into(),
        }
    }

    fn lugar(cwd: &str, binding: Option<&str>) -> Option<Place> {
        let binding = binding.map(vinculo);
        place(
            Path::new(PROJETO),
            Path::new(cwd),
            None,
            binding.as_ref(),
            Some(&inventario()),
        )
    }

    fn em(path: &str, head: Head) -> Option<Place> {
        Some(Place::Tree {
            path: path.into(),
            head,
        })
    }

    #[test]
    fn conversa_vai_para_a_worktree_mais_especifica() {
        let tarefa = || Head::Branch("tarefa".into());
        assert_eq!(lugar(PROJETO, None), None);
        assert_eq!(lugar(r"C:\proj\src", None), None);
        assert_eq!(lugar(r"c:/IRMA/src", None), em(r"C:\irma", tarefa()));
        assert_eq!(lugar(PROJETO, Some(r"C:\irma")), em(r"C:\irma", tarefa()));
        let aninhada = r"C:\proj\.claude\worktrees\x";
        assert_eq!(lugar(aninhada, None), em(aninhada, Head::Detached));
    }

    #[test]
    fn worktree_que_sumiu_vira_removida_ate_dentro_do_projeto() {
        assert_eq!(lugar(PROJETO, Some(r"C:\sumida")), Some(Place::Removed));
        let aninhada = r"C:\proj\.claude\worktrees\antiga";
        assert_eq!(lugar(aninhada, Some(aninhada)), Some(Place::Removed));
        let mut outro = vinculo(r"C:\irma");
        outro.common = r"C:\outro\.git".into();
        let trocada = place(
            Path::new(PROJETO),
            Path::new(PROJETO),
            None,
            Some(&outro),
            Some(&inventario()),
        );
        assert_eq!(trocada, Some(Place::Removed));
    }

    #[test]
    fn grupo_acompanha_a_pasta_atual_do_agente() {
        let atual = |cwd: &str, dir: &str, vinculado: bool| {
            let binding = vinculado.then(|| vinculo(cwd));
            place(
                Path::new(PROJETO),
                Path::new(cwd),
                Some(Path::new(dir)),
                binding.as_ref(),
                Some(&inventario()),
            )
        };
        let tarefa = || em(r"C:\irma", Head::Branch("tarefa".into()));
        assert_eq!(atual(PROJETO, r"C:\irma\src", false), tarefa());
        assert_eq!(atual(r"C:\irma", PROJETO, true), None, "voltou à principal");
        assert_eq!(atual(PROJETO, r"C:\proj\docs", false), None, "subpasta");
        assert_eq!(atual(r"C:\irma", r"D:\fora", true), tarefa(), "outro lugar");
        // Worktree de dentro do projeto que já foi removida não vira pasta principal.
        let antiga = r"C:\proj\.claude\worktrees\antiga";
        let sub = r"C:\proj\.claude\worktrees\antiga\src";
        assert_eq!(atual(antiga, sub, true), Some(Place::Removed));
    }

    #[test]
    fn sem_inventario_nada_e_dado_como_removido() {
        let projeto = Path::new(PROJETO);
        assert_eq!(place(projeto, projeto, None, None, None), None);
        assert_eq!(
            place(projeto, projeto, None, Some(&vinculo(r"C:\irma")), None),
            em(r"C:\irma", Head::Unknown)
        );
    }

    #[test]
    fn worktree_cadastrada_como_projeto_e_a_base_dele() {
        let irma = Path::new(r"C:\irma");
        assert_eq!(place(irma, irma, None, None, Some(&inventario())), None);
    }

    #[test]
    fn grupos_saem_em_ordem_e_so_com_conversa() {
        let conversa = |id: &str| Thread {
            provider: Provider::Claude,
            account_id: None,
            id: id.into(),
            title: id.into(),
            cwd: PROJETO.into(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        };
        let threads = ["r", "b1", "p", "a", "b2"].map(conversa);
        let tree = |path: &str| em(path, Head::Detached).unwrap();
        let places = HashMap::from([
            (threads[0].key(), Place::Removed),
            (threads[1].key(), tree(r"C:\b")),
            (threads[3].key(), tree(r"C:\a")),
            (threads[4].key(), tree(r"c:\B")),
        ]);
        let ids: Vec<Vec<&str>> = sections(&threads, &places)
            .iter()
            .map(|s| s.threads.iter().map(|t| t.id.as_str()).collect())
            .collect();
        assert_eq!(ids, [vec!["p"], vec!["b1", "b2"], vec!["a"], vec!["r"]]);
        let nenhum = HashMap::new();
        let so_principal = sections(&threads, &nenhum);
        assert_eq!(so_principal.len(), 1);
        assert_eq!(so_principal[0].kind, Kind::Main);
        assert_eq!(so_principal[0].threads.len(), 5);
    }
}
